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
    if !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
        return None;
    }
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

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(parse_line("SCRCPYIOS_NAV down 1 1.5 0.5"), None);
        assert_eq!(parse_line("SCRCPYIOS_NAV bogus 1 0.5 0.5"), None);
        assert_eq!(parse_line("raop_rtp video: now = 1.0"), None);
        assert!(is_nav_line("SCRCPYIOS_NAV bogus"));
        assert!(!is_nav_line("hello"));
    }
}
