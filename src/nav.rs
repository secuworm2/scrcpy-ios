//! Mouse events on the mirror window, as printed by the patched UxPlay (patches/uxplay-navigation-events.patch):
//!
//! ```text
//! SCRCPYIOS_NAV <down|move|up> <button> <x> <y> [<w> <h>]
//! SCRCPYIOS_NAV wheel <delta_y> <x> <y> [<w> <h>]
//! ```
//!
//! x and y are normalized to the video frame (0..1); w and h are the frame size in pixels.

pub const PREFIX: &str = "SCRCPYIOS_NAV ";

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Down,
    Move,
    Up,
    /// Right (HID mask 2) or middle (mask 4) button going down or up: forwarded as is, so that the iPhone's
    /// AssistiveTouch "Customize Pointer Buttons" can map them to Home, App Switcher and so on.
    Aux { mask: u8, down: bool },
    /// Scroll wheel; positive is away from the user (scroll up).
    Wheel(i32),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NavEvent {
    pub kind: Kind,
    pub x: f64,
    pub y: f64,
    /// Video frame size in pixels, when the sender reported it.
    pub size: Option<(u32, u32)>,
}

/// True for lines that belong to this protocol (even if they do not parse), so callers can drop them from the log.
pub fn is_nav_line(line: &str) -> bool {
    line.starts_with(PREFIX)
}

/// Parses one line; only the left mouse button (1) is used for down/move/up.
pub fn parse_line(line: &str) -> Option<NavEvent> {
    let mut it = line.strip_prefix(PREFIX)?.split_whitespace();
    let kind = it.next()?;
    let arg: i32 = it.next()?.parse().ok()?;
    let x: f64 = it.next()?.parse().ok()?;
    let y: f64 = it.next()?.parse().ok()?;
    if !x.is_finite() || !y.is_finite() || x < 0.0 || y < 0.0 {
        return None;
    }
    // The sink reports window pixels, not frame pixels, whenever the window is not exactly as large as the video
    // (measured with GStreamer's d3d11videosink), so a value beyond 1 is a click in a window larger than the
    // video and not noise. The launcher works the position out again from the cursor (`video_point`).
    let (x, y) = (x.min(1.0), y.min(1.0));
    let size = match (it.next().and_then(|v| v.parse::<u32>().ok()), it.next().and_then(|v| v.parse::<u32>().ok())) {
        (Some(w), Some(h)) if w > 0 && h > 0 => Some((w, h)),
        _ => None,
    };
    let kind = match kind {
        "down" if arg == 1 => Kind::Down,
        // GStreamer's mouse-move carries no button (the patch prints 0); it is only reported while one is held
        "move" if arg == 0 || arg == 1 => Kind::Move,
        "up" if arg == 1 => Kind::Up,
        // GStreamer numbers the buttons 1 left, 2 right, 3 middle; HID bits are left 1, right 2, middle 4
        "down" if arg == 2 || arg == 3 => Kind::Aux { mask: if arg == 2 { 2 } else { 4 }, down: true },
        "up" if arg == 2 || arg == 3 => Kind::Aux { mask: if arg == 2 { 2 } else { 4 }, down: false },
        "wheel" if arg != 0 => Kind::Wheel(arg),
        _ => return None,
    };
    Some(NavEvent { kind, x, y, size })
}

/// Where `cursor` (client-area pixels of the mirror window) is on the video, as fractions of the frame (0..1).
/// The renderer shows the `frame` scaled to fit the `client` area, centered, with black bars on the two sides
/// that are left over; a cursor on a bar counts as the nearest edge of the video.
pub fn video_point(cursor: (f64, f64), client: (f64, f64), frame: (f64, f64)) -> Option<(f64, f64)> {
    if client.0 <= 0.0 || client.1 <= 0.0 || frame.0 <= 0.0 || frame.1 <= 0.0 {
        return None;
    }
    let scale = (client.0 / frame.0).min(client.1 / frame.1);
    let (vw, vh) = (frame.0 * scale, frame.1 * scale);
    let (left, top) = ((client.0 - vw) / 2.0, (client.1 - vh) / 2.0);
    Some((((cursor.0 - left) / vw).clamp(0.0, 1.0), ((cursor.1 - top) / vh).clamp(0.0, 1.0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cursor_is_mapped_through_the_scaled_centered_video() {
        let close = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() < 1e-3 && (a.1 - b.1).abs() < 1e-3;
        // a 406x720 video shown in a 499x885 window: same shape, so plain fractions of the window
        assert!(close(video_point((249.5, 442.5), (499.0, 885.0), (406.0, 720.0)).unwrap(), (0.5, 0.5)));
        assert!(close(video_point((499.0, 855.0), (499.0, 885.0), (406.0, 720.0)).unwrap(), (1.0, 0.9661)));
        // a 608x1080 video in a wider 514x885 window: 498 px wide with an 8 px bar on each side
        let p = video_point((8.0 + 124.5, 442.5), (514.0, 885.0), (608.0, 1080.0)).unwrap();
        assert!(close(p, (0.25, 0.5)), "{p:?}");
        // on a bar: the edge of the video
        assert_eq!(video_point((2.0, 0.0), (514.0, 885.0), (608.0, 1080.0)), Some((0.0, 0.0)));
        assert_eq!(video_point((1.0, 1.0), (0.0, 885.0), (608.0, 1080.0)), None);
    }

    #[test]
    fn parses_buttons_with_and_without_frame_size() {
        assert_eq!(
            parse_line("SCRCPYIOS_NAV down 1 0.5 0.25"),
            Some(NavEvent { kind: Kind::Down, x: 0.5, y: 0.25, size: None })
        );
        assert_eq!(
            parse_line("SCRCPYIOS_NAV up 1 1.0 0.0 750 1334"),
            Some(NavEvent { kind: Kind::Up, x: 1.0, y: 0.0, size: Some((750, 1334)) })
        );
        assert_eq!(parse_line("SCRCPYIOS_NAV move 1 0.1 0.2").map(|e| e.kind), Some(Kind::Move));
        // what the sink patch really prints for a drag
        assert_eq!(parse_line("SCRCPYIOS_NAV move 0 0.1 0.2 750 1334").map(|e| e.kind), Some(Kind::Move));
    }

    #[test]
    fn parses_right_and_middle_buttons() {
        assert_eq!(parse_line("SCRCPYIOS_NAV down 2 0.5 0.5").map(|e| e.kind), Some(Kind::Aux { mask: 2, down: true }));
        assert_eq!(parse_line("SCRCPYIOS_NAV up 2 0.5 0.5").map(|e| e.kind), Some(Kind::Aux { mask: 2, down: false }));
        assert_eq!(parse_line("SCRCPYIOS_NAV down 3 0.5 0.5").map(|e| e.kind), Some(Kind::Aux { mask: 4, down: true }));
    }

    #[test]
    fn parses_wheel() {
        let e = parse_line("SCRCPYIOS_NAV wheel -1 0.5 0.5 750 1334").unwrap();
        assert_eq!(e.kind, Kind::Wheel(-1));
        assert_eq!(parse_line("SCRCPYIOS_NAV wheel 0 0.5 0.5"), None);
    }

    #[test]
    fn ignores_other_buttons_noise_and_out_of_range() {
        assert_eq!(parse_line("SCRCPYIOS_NAV down 4 0.5 0.5"), None);
        assert_eq!(parse_line("SCRCPYIOS_NAV down 1 -0.5 0.5"), None);
        // beyond 1: a click in a window larger than the video (the sink reports window pixels), kept
        assert_eq!(parse_line("SCRCPYIOS_NAV down 1 1.5 0.5").map(|e| (e.x, e.y)), Some((1.0, 0.5)));
        assert_eq!(parse_line("SCRCPYIOS_NAV bogus 1 0.5 0.5"), None);
        assert_eq!(parse_line("raop_rtp video: now = 1.0"), None);
        assert!(is_nav_line("SCRCPYIOS_NAV bogus"));
        assert!(!is_nav_line("hello"));
    }
}
