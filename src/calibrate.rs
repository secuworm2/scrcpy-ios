//! Per-user pointer calibration.
//!
//! How far the iPhone's pointer travels for a report of a given size depends on the iPhone's tracking-speed
//! setting, so it is measured: the pointer is pushed against the left screen edge on a row in the middle of the
//! screen, moved with reports of one size, and its position is read from a screenshot of the mirror window (the
//! pointer is a gray disc in the video). The result is the gain table that pointer.rs plans moves with.
//!
//! Facts about the pointer that this relies on (measured on iPhone 8 / iOS 15.6): its centre stops exactly at
//! the screen edge, so at an edge only half of the disc is visible and its centroid sits about 0.42 radii
//! inside; in the top-left corner it is hidden by the status bar and the bottom of a mirror window is often
//! covered by the taskbar, which is why the middle row is used and not the corners.
//!
//! The algorithm only needs two things from the outside, so it can be tested against a simulated iPhone:
//! a `Screen` that returns the current mirror window picture, and a function that sends one mouse report.

use crate::gain::{Gain, SIZES};
use crate::pointer::Pointer;
use std::thread;
use std::time::Duration;

pub struct Image {
    pub w: usize,
    pub h: usize,
    /// 3 bytes per pixel.
    pub rgb: Vec<u8>,
}

pub trait Screen {
    fn grab(&mut self) -> Result<Image, String>;
}

pub struct Params {
    /// How long to wait after moving before taking a picture: video latency plus a margin.
    pub settle: Duration,
    /// Time between reports.
    pub gap: Duration,
}

pub struct Outcome {
    pub gain: Gain,
    /// Mean position error of the check moves, as a fraction of the video width.
    pub mean_error: f64,
    /// Width of the video inside the picture, in pixels.
    pub width: f64,
}

#[derive(Debug, Clone, Copy)]
struct Blob {
    x: f64,
    y: f64,
    /// Number of changed pixels in the spot.
    n: usize,
}

/// Pixels that differ from the previous picture by more than this (largest channel) belong to a moved pointer.
const DIFF_THRESHOLD: i32 = 18;
const MAX_REPORTS: usize = 400;
const HOME_REPORTS: usize = 26;

/// The pointer positions found when comparing two pictures, strongest first (at most 4). Only pixels whose row
/// lies in `band` count: other parts of the screen (the status bar above all) change on their own and would
/// otherwise crowd the pointer out.
fn find_blobs(prev: &Image, now: &Image, scale: f64, band: (f64, f64)) -> Vec<Blob> {
    if prev.w != now.w || prev.h != now.h {
        return Vec::new();
    }
    let cell = ((0.06 * scale) as usize).max(6);
    let (cols, rows) = (now.w / cell + 1, now.h / cell + 1);
    let mut count = vec![0usize; cols * rows];
    let mut sx = vec![0f64; cols * rows];
    let mut sy = vec![0f64; cols * rows];
    let (y0, y1) = (band.0.max(0.0) as usize, (band.1.max(0.0) as usize).min(now.h));
    for y in y0..y1 {
        for x in 0..now.w {
            let i = (y * now.w + x) * 3;
            let d = (0..3).map(|c| (now.rgb[i + c] as i32 - prev.rgb[i + c] as i32).abs()).max().unwrap_or(0);
            if d > DIFF_THRESHOLD {
                let c = (y / cell) * cols + x / cell;
                count[c] += 1;
                sx[c] += x as f64;
                sy[c] += y as f64;
            }
        }
    }
    // a pointer is ~0.05 of the video width across, about 0.002 of its area
    let min_n = ((0.0006 * scale * scale) as usize).max(20);
    let mut out = Vec::new();
    for _ in 0..4 {
        let mut best = (0usize, 0usize, 0usize); // (neighbourhood count, col, row)
        for r in 0..rows {
            for c in 0..cols {
                let n: usize = neighbours(c, r, cols, rows).map(|i| count[i]).sum();
                if n > best.0 {
                    best = (n, c, r);
                }
            }
        }
        if best.0 < min_n {
            break;
        }
        let (mut n, mut x, mut y) = (0usize, 0f64, 0f64);
        for i in neighbours(best.1, best.2, cols, rows).collect::<Vec<_>>() {
            n += count[i];
            x += sx[i];
            y += sy[i];
            count[i] = 0;
        }
        out.push(Blob { x: x / n as f64, y: y / n as f64, n });
    }
    out
}

fn neighbours(c: usize, r: usize, cols: usize, rows: usize) -> impl Iterator<Item = usize> {
    (r.saturating_sub(1)..=(r + 1).min(rows - 1))
        .flat_map(move |rr| (c.saturating_sub(1)..=(c + 1).min(cols - 1)).map(move |cc| rr * cols + cc))
}

struct Rig<'a> {
    screen: &'a mut dyn Screen,
    send: &'a mut dyn FnMut(i8, i8) -> Result<(), String>,
    p: &'a Params,
}

impl Rig<'_> {
    fn reports(&mut self, dx: i8, dy: i8, count: usize) -> Result<(), String> {
        for _ in 0..count {
            (self.send)(dx, dy)?;
            thread::sleep(self.p.gap);
        }
        Ok(())
    }

    /// Parks the pointer in the top-left (`-1`) or bottom-right (`1`) corner, where iOS clamps it.
    fn corner(&mut self, dir: i8) -> Result<(), String> {
        self.reports(127 * dir, 127 * dir, HOME_REPORTS)
    }

    fn picture(&mut self) -> Result<Image, String> {
        thread::sleep(self.p.settle);
        self.screen.grab()
    }
}

/// Centroid offset of a half disc of radius r whose centre is on the clipping edge: 4r / 3pi.
const HALF_DISC_CENTROID: f64 = 0.4244;

const NO_POINTER: &str = "the pointer was not visible in the mirror window. Show a light, still screen (for example the \
Settings list), keep the window fully uncovered, and check that AssistiveTouch is on and the pointer does not hide too fast";

/// Measures the gain table. `say` receives progress messages.
pub fn run(
    screen: &mut dyn Screen,
    send: &mut dyn FnMut(i8, i8) -> Result<(), String>,
    say: &mut dyn FnMut(&str),
    p: &Params,
) -> Result<Outcome, String> {
    let mut rig = Rig { screen, send, p };

    // 0. the iPhone screen must be still, or its changes drown out the pointer: wait until two pictures match
    say("checking that the iPhone screen is still");
    let mut still = false;
    let mut prev = rig.picture()?;
    for _ in 0..60 {
        let now = rig.picture()?;
        let changed = find_blobs(&prev, &now, now.w.min((now.h as f64 * 0.6) as usize) as f64, (0.0, now.h as f64)).len();
        if changed == 0 {
            still = true;
            break;
        }
        prev = now;
    }
    if !still {
        return Err("the iPhone screen keeps changing (animation, video or you are using it). Show a still screen such as the Settings list and try again".into());
    }

    // 1. a row in the middle of the screen: park in the top-left corner, then step down until the pointer is in
    //    the middle band of the picture (it stays against the left edge, because the corner clamped x)
    say("looking for the pointer");
    rig.corner(-1)?;
    let first = rig.picture()?;
    let (cw, ch) = (first.w as f64, first.h as f64);
    let ref_w = cw.min(ch * 0.6);
    let mut row_y = None;
    'search: for s in [64i8, 48, 32, 24, 16, 12] {
        for k in 1..=8usize {
            rig.corner(-1)?;
            let before = rig.picture()?;
            rig.reports(0, s, k)?;
            let now = rig.picture()?;
            // the status bar at the top changes by itself (clock, indicators): never mistake it for the pointer
            let Some(b) = find_blobs(&before, &now, ref_w, (0.08 * ch, ch)).into_iter().next() else { continue };
            if b.y > 0.55 * ch {
                break; // too far down already: try a smaller step
            }
            if b.y >= 0.2 * ch {
                row_y = Some(b.y);
                break 'search;
            }
        }
    }
    let Some(row_y) = row_y else { return Err(NO_POINTER.into()) };
    // from here on only x changes, so the pointer is always on this row: changes elsewhere are not the pointer
    let band = (row_y - 0.05 * ch, row_y + 0.05 * ch);

    // 2. the travel range on that row: left edge, then right edge. The disc centres are at the screen edges, so
    //    the video width is the distance between the half-disc centroids plus both centroid offsets.
    rig.reports(-127, 0, HOME_REPORTS)?;
    let left_pic = rig.picture()?;
    rig.reports(127, 0, HOME_REPORTS)?;
    let right_pic = rig.picture()?;
    let blobs = find_blobs(&left_pic, &right_pic, ref_w, band);
    if blobs.len() < 2 {
        return Err(NO_POINTER.into());
    }
    let l = blobs.iter().copied().min_by(|a, b| a.x.total_cmp(&b.x)).unwrap();
    let r = blobs.iter().copied().max_by(|a, b| a.x.total_cmp(&b.x)).unwrap();
    let half_disc_pixels = (l.n as f64 + r.n as f64) / 2.0;
    let radius = (2.0 * half_disc_pixels / std::f64::consts::PI).sqrt();
    let offset = HALF_DISC_CENTROID * radius;
    let (edge_l, edge_r) = (l.x - offset, r.x + offset);
    let width = edge_r - edge_l;
    say(&format!(
        "pointer {:.0} px across, video {width:.0} px wide in a {cw:.0}x{ch:.0} picture (row at {:.0} %)",
        2.0 * radius,
        100.0 * l.y / ch
    ));
    if width < 0.3 * cw || width > 1.05 * cw || (l.y - r.y).abs() > 0.05 * width {
        return Err(format!(
            "the pointer positions found are not plausible (left {:.0},{:.0}  right {:.0},{:.0}  picture {cw:.0}x{ch:.0}): \
is the window partly covered or resized, or is something moving on the iPhone screen?",
            l.x, l.y, r.x, r.y
        ));
    }

    // 3. travel per report for each size, from the left edge along the row
    let mut measured: Vec<(i32, f64)> = Vec::new();
    let mut prev_per_report = width; // crude start: assume the biggest size crosses the screen
    let mut skipped_in_a_row = 0;
    for &s in SIZES.iter() {
        if measured.is_empty() && skipped_in_a_row >= 4 {
            // the pointer is found at the edges but cannot be followed: wrong kind of screen (dim, moving, ...)
            return Err(NO_POINTER.into());
        }
        let mut k = ((0.5 * width / (0.65 * prev_per_report)).round() as usize).clamp(1, MAX_REPORTS);
        if s == SIZES[0] {
            k = 1;
        }
        let mut result: Option<f64> = None;
        for _ in 0..4 {
            rig.reports(-127, 0, HOME_REPORTS)?;
            let base = rig.picture()?;
            rig.reports(s as i8, 0, k)?;
            let now = rig.picture()?;
            let found = find_blobs(&base, &now, ref_w, band).into_iter().find(|b| b.x - edge_l > 0.1 * width);
            let Some(b) = found else {
                if k >= MAX_REPORTS {
                    break;
                }
                k = (k * 2).min(MAX_REPORTS);
                continue;
            };
            let travel = b.x - edge_l;
            if travel > 0.85 * width {
                if k == 1 {
                    break; // a single report already crosses most of the screen: this size is useless
                }
                k = ((k as f64 * 0.5 * width / travel) as usize).max(1);
            } else if travel < 0.2 * width && k < MAX_REPORTS {
                k = ((k as f64 * 0.5 * width / travel.max(1.0)).round() as usize).clamp(k + 1, MAX_REPORTS);
            } else {
                result = Some(travel / k as f64);
                break;
            }
        }
        match result {
            Some(per_report) => {
                say(&format!("  size {s:>3}: {per_report:7.2} px per report ({:.2} % of the width)", 100.0 * per_report / width));
                measured.push((s, per_report / width));
                prev_per_report = per_report;
                skipped_in_a_row = 0;
            }
            None => {
                say(&format!("  size {s:>3}: skipped (no usable measurement)"));
                skipped_in_a_row += 1;
            }
        }
    }
    let gain = Gain::from_measured(measured).ok_or("too few report sizes could be measured")?;

    // 4. check: plan moves along the row with the new table and compare where the pointer really ends up
    let frame = (width, width * 2.0); // only the width matters: the check moves along x
    let mut pointer = Pointer::with_gain(gain.clone());
    pointer.assume_at((0.0, 0.0)); // the pointer is at the left edge of the row, which is x = 0 for the planner
    rig.reports(-127, 0, HOME_REPORTS)?;
    let mut last = rig.picture()?;
    let mut prev_x = edge_l;
    let (mut sum, mut n) = (0.0, 0usize);
    for fx in [0.5, 0.15, 0.85, 0.3, 0.7, 0.5] {
        for r in pointer.goto((fx * width, 0.0), frame) {
            (rig.send)(r.dx, r.dy)?;
            thread::sleep(p.gap);
        }
        let now = rig.picture()?;
        let est = pointer.pos(frame).map_or(0.0, |e| e.0);
        let found = find_blobs(&last, &now, ref_w, band).into_iter().find(|b| (b.x - prev_x).abs() > 0.1 * width);
        if let Some(b) = found {
            sum += ((b.x - edge_l) - est).abs() / width;
            n += 1;
            prev_x = b.x;
        }
        last = now;
    }
    if n < 4 {
        return Err("the accuracy check could not read the pointer position".into());
    }
    Ok(Outcome { gain, mean_error: sum / n as f64, width })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    const PHONE: (f64, f64) = (750.0, 1334.0);
    const EDGE: f64 = 0.0; // the pointer centre stops exactly at the screen edge, like on a real iPhone

    /// Pointer travel per report in phone pixels: a power curve close to the measured ones (0.37 px for size 1 and
    /// 233 px for size 64 at the default tracking speed), scaled by `speed`.
    fn travel(size: i32, speed: f64) -> f64 {
        speed * 0.37 * (size as f64).powf(1.55)
    }

    struct Phone {
        pos: (f64, f64),
        speed: f64,
        window: (usize, usize),
    }

    impl Phone {
        fn new(speed: f64, window: (usize, usize)) -> Rc<RefCell<Phone>> {
            Rc::new(RefCell::new(Phone { pos: (EDGE, EDGE), speed, window }))
        }
        fn video(&self) -> (f64, f64, f64, f64) {
            let (cw, ch) = (self.window.0 as f64, self.window.1 as f64);
            let aspect = PHONE.0 / PHONE.1;
            let (vw, vh) = if cw / ch > aspect { (ch * aspect, ch) } else { (cw, cw / aspect) };
            ((cw - vw) / 2.0, (ch - vh) / 2.0, vw, vh)
        }
    }

    struct SimScreen(Rc<RefCell<Phone>>);

    impl Screen for SimScreen {
        fn grab(&mut self) -> Result<Image, String> {
            let ph = self.0.borrow();
            let (vx, vy, vw, vh) = ph.video();
            let (w, h) = ph.window;
            let mut rgb = vec![255u8; w * h * 3];
            let k = vw / PHONE.0;
            let (cx, cy) = (vx + ph.pos.0 * k, vy + ph.pos.1 * k);
            let r = 0.027 * vw;
            for y in 0..h {
                for x in 0..w {
                    let inside_video = x as f64 >= vx && (x as f64) < vx + vw && y as f64 >= vy && (y as f64) < vy + vh;
                    if inside_video && (x as f64 - cx).hypot(y as f64 - cy) <= r {
                        let i = (y * w + x) * 3;
                        rgb[i..i + 3].copy_from_slice(&[148, 148, 150]);
                    }
                }
            }
            Ok(Image { w, h, rgb })
        }
    }

    fn calibrate(speed: f64, window: (usize, usize)) -> Result<(Outcome, Rc<RefCell<Phone>>), String> {
        let phone = Phone::new(speed, window);
        let mut screen = SimScreen(phone.clone());
        let sender = phone.clone();
        let mut send = move |dx: i8, dy: i8| -> Result<(), String> {
            let mut p = sender.borrow_mut();
            let sp = p.speed;
            let step = |v: i8| v.signum() as f64 * travel(v.unsigned_abs() as i32, sp);
            p.pos.0 = (p.pos.0 + step(dx)).clamp(EDGE, PHONE.0 - EDGE);
            p.pos.1 = (p.pos.1 + step(dy)).clamp(EDGE, PHONE.1 - EDGE);
            Ok(())
        };
        let mut log = Vec::new();
        let out = run(&mut screen, &mut send, &mut |m| log.push(m.to_string()), &Params { settle: Duration::ZERO, gap: Duration::ZERO })?;
        Ok((out, phone))
    }

    #[test]
    fn measures_the_travel_of_a_simulated_iphone() {
        for speed in [0.6, 1.0, 2.4] {
            let (out, _) = calibrate(speed, (600, 1000)).unwrap_or_else(|e| panic!("speed {speed}: {e}"));
            assert!(out.gain.steps.len() >= 6, "speed {speed}: only {} sizes", out.gain.steps.len());
            for &(s, f) in &out.gain.steps {
                let want = travel(s, speed) / PHONE.0;
                assert!((f - want).abs() <= 0.06 * want + 0.0015, "speed {speed} size {s}: {f} vs {want}");
            }
            assert!(out.mean_error < 0.02, "speed {speed}: mean error {}", out.mean_error);
        }
    }

    #[test]
    fn works_in_a_wide_window_with_letterboxing() {
        let (out, _) = calibrate(1.0, (900, 800)).unwrap();
        assert!(out.mean_error < 0.02, "{}", out.mean_error);
        let vw = 800.0 * PHONE.0 / PHONE.1; // the video is as tall as the window
        assert!((out.width - vw).abs() < 0.03 * vw, "{} vs {vw}", out.width);
    }

    #[test]
    fn reports_a_missing_pointer() {
        struct Blank;
        impl Screen for Blank {
            fn grab(&mut self) -> Result<Image, String> {
                Ok(Image { w: 300, h: 500, rgb: vec![255; 300 * 500 * 3] })
            }
        }
        let err = run(&mut Blank, &mut |_, _| Ok(()), &mut |_| {}, &Params { settle: Duration::ZERO, gap: Duration::ZERO })
            .err()
            .unwrap();
        assert!(err.contains("not visible"), "{err}");
    }

    #[test]
    fn blob_finder_ignores_small_noise() {
        let a = Image { w: 200, h: 300, rgb: vec![255; 200 * 300 * 3] };
        let b_rgb = {
            let mut v = a.rgb.clone();
            v[(10 * 200 + 10) * 3] = 0; // one stray pixel
            v
        };
        let b = Image { w: 200, h: 300, rgb: b_rgb };
        assert!(find_blobs(&a, &b, 200.0, (0.0, 300.0)).is_empty());
    }
}
