//! Moves the iPhone's AssistiveTouch pointer to where the PC mouse is on the mirror window.
//!
//! The BLE mouse is relative, so the pointer position is tracked by dead reckoning. What makes this work
//! (measured, see docs/touch-input-notes.md): iOS pointer acceleration depends only on the size of a
//! single report, not on timing, it is linear for a fixed size and the same on both axes, and a large
//! negative move clamps the pointer at the screen corner (0, 0), which gives a reliable origin.
//! Movement therefore uses single-axis reports of a few fixed sizes with known gain, and the position
//! estimate is advanced by the *predicted* displacement so quantization error does not accumulate.
//! The gain table depends on the iPhone's tracking-speed setting and is measured per user (calibrate.rs).

use crate::ble::{BleMouse, BUTTON_LEFT};
use crate::gain::Gain;
use crate::nav::{Kind, NavEvent};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const DEFAULT_SIZE: (f64, f64) = (750.0, 1334.0);
/// Gap after each homing report.
const REPORT_GAP: Duration = Duration::from_millis(8);
/// Gap after each report that moves the pointer to a target. Measured: 1-8 ms gaps all give the same pointer
/// position, and a short gap keeps a drag close behind the mouse (a move takes 2-8 reports).
const MOVE_GAP: Duration = Duration::from_millis(2);
const HOME_REPORTS: usize = 26; // 26 x 127 units is far more than any screen
/// Reports that push the pointer against one edge once it is near it.
const EDGE_REPORTS: usize = 4;
/// Where the edges are pushed against while homing: the left edge at this share of the height, the top edge at
/// this share of the width. Both are clear of the rounded display corners of Face ID iPhones (radius up to about
/// 55 pt), where iOS stops the pointer short of the corner, and of the iPhone X notch.
const EDGE_ROW: f64 = 0.25;
const EDGE_COLUMN: f64 = 0.16;
const REHOME_AFTER_REPORTS: u32 = 300;
const IDLE_BEFORE_REHOME: Duration = Duration::from_millis(1500);
const SETTLE_BEFORE_PRESS: Duration = Duration::from_millis(20);
/// The mirror window gets no release when the mouse leaves it while a button is held. A button that has been up on
/// the PC this long without its release arriving is released here.
const LOST_RELEASE_AFTER: Duration = Duration::from_millis(30);
/// Wake-up interval while a button is held, to notice such a release.
const HELD_POLL: Duration = Duration::from_millis(10);
/// HID wheel units per wheel notch.
const WHEEL_UNITS: i32 = 3;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Report {
    pub dx: i8,
    pub dy: i8,
}

pub struct Pointer {
    /// Estimated position as a fraction of the frame (0..1), so it stays valid when the mirror window,
    /// and with it the reported frame size, is resized.
    pos: Option<(f64, f64)>,
    since_home: u32,
    gain: Gain,
}

impl Default for Pointer {
    fn default() -> Self {
        Self::new()
    }
}

impl Pointer {
    pub fn new() -> Self {
        Self::with_gain(Gain::builtin())
    }

    pub fn with_gain(gain: Gain) -> Self {
        Pointer { pos: None, since_home: 0, gain }
    }

    /// Estimated pointer position in pixels of a frame of `size`, `None` until homed.
    pub fn pos(&self, size: (f64, f64)) -> Option<(f64, f64)> {
        self.pos.map(|(nx, ny)| (nx * size.0, ny * size.1))
    }

    pub fn is_homed(&self) -> bool {
        self.pos.is_some()
    }

    /// Enough reports have been sent since the last homing that dead reckoning may have drifted.
    pub fn needs_rehome(&self) -> bool {
        self.since_home >= REHOME_AFTER_REPORTS
    }

    /// Brings the pointer to a known place, `(EDGE_COLUMN of the width, 0)`, on a frame of `size` pixels.
    ///
    /// Pushed into the top-left corner, the pointer stops at (0, 0) on an iPhone with square display corners, but
    /// about 11 pt inside both edges on an iPhone X, whose corners are rounded (measured). So the corner only gets
    /// it close; each axis is then set against a straight stretch of edge: the left edge a quarter down, the top
    /// edge a bit to the right of the corner.
    pub fn home(&mut self, size: (f64, f64)) -> Vec<Report> {
        let mut out = vec![Report { dx: -127, dy: -127 }; HOME_REPORTS];
        self.pos = Some((0.0, 0.0)); // close enough to plan the next move; both axes are set exactly below
        while let Some(r) = self.step((0.0, size.1 * EDGE_ROW), size) {
            out.push(r);
        }
        out.extend(vec![Report { dx: -127, dy: 0 }; EDGE_REPORTS]);
        let y = self.pos.map_or(0.0, |p| p.1);
        self.pos = Some((0.0, y));
        while let Some(r) = self.step((size.0 * EDGE_COLUMN, y * size.1), size) {
            out.push(r);
        }
        out.extend(vec![Report { dx: 0, dy: -127 }; EDGE_REPORTS]);
        let x = self.pos.map_or(0.0, |p| p.0);
        self.pos = Some((x, 0.0));
        self.since_home = 0;
        out
    }

    /// Takes the pointer to be at `pos` (a fraction of the frame), e.g. after the caller pushed it against an edge.
    pub fn assume_at(&mut self, pos: (f64, f64)) {
        self.pos = Some(pos);
        self.since_home = 0;
    }

    /// Reports that move the pointer to `target` (frame pixels) on a frame of `size` pixels.
    pub fn goto(&mut self, target: (f64, f64), size: (f64, f64)) -> Vec<Report> {
        let mut out = Vec::new();
        if self.pos.is_none() {
            out.extend(self.home(size));
        }
        while let Some(r) = self.step(target, size) {
            out.push(r);
        }
        out
    }

    /// The next single report toward `target`, or `None` when the pointer is there (or not homed yet).
    /// Each report moves the axis with the longer way to go, so a diagonal move zigzags along the straight line
    /// instead of running one axis and then the other.
    pub fn step(&mut self, target: (f64, f64), size: (f64, f64)) -> Option<Report> {
        let (x, y) = self.pos(size)?;
        let dx = target.0.clamp(0.0, size.0) - x;
        let dy = target.1.clamp(0.0, size.1) - y;
        let sx = first_step(dx, size.0, &self.gain.steps);
        let sy = first_step(dy, size.0, &self.gain.steps);
        let (report, x, y) = match (sx, sy) {
            (None, None) => return None,
            (Some((s, d)), None) => (Report { dx: s as i8, dy: 0 }, x + d, y),
            (None, Some((s, d))) => (Report { dx: 0, dy: s as i8 }, x, y + d),
            (Some((s, d)), Some(_)) if dx.abs() >= dy.abs() => (Report { dx: s as i8, dy: 0 }, x + d, y),
            (Some(_), Some((s, d))) => (Report { dx: 0, dy: s as i8 }, x, y + d),
        };
        self.pos = Some((x.clamp(0.0, size.0) / size.0, y.clamp(0.0, size.1) / size.1));
        self.since_home += 1;
        Some(report)
    }
}

/// The largest report size that does not overshoot `dist` pixels along one axis (or the smallest one when that
/// gets closer), with the signed displacement it produces; `None` when the remaining distance is at most half the
/// smallest step (strictly less is left after rounding up, so repeated calls cannot bounce back and forth).
/// `steps_table` holds each size's travel as a fraction of the frame width, `width` pixels here.
fn first_step(dist: f64, width: f64, steps_table: &[(i32, f64)]) -> Option<(i32, f64)> {
    let sign = if dist < 0.0 { -1 } else { 1 };
    let rest = dist.abs();
    let found = steps_table.iter().find(|&&(_, fraction)| fraction * width <= rest).copied();
    let (s, fraction) = match found {
        Some(step) => step,
        None => {
            let smallest = steps_table[steps_table.len() - 1];
            if rest <= smallest.1 * width / 2.0 {
                return None;
            }
            smallest
        }
    };
    Some((sign * s, sign as f64 * fraction * width))
}

/// HID wheel units for a mirror-window wheel delta. The sign is inverted relative to the plain HID mapping
/// because that scrolled the opposite way from what the user wanted (tested on iPhone 8 / iOS 15.6).
fn wheel_units(delta: i32) -> i8 {
    (-delta.signum() * WHEEL_UNITS).clamp(-127, 127) as i8
}

/// HID masks (left 1, right 2, middle 4) of the mouse buttons held on the PC right now, wherever the mouse is.
#[cfg(windows)]
fn physically_held() -> u8 {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VIRTUAL_KEY, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON};
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SWAPBUTTON};
    // GetAsyncKeyState reads the physical buttons; with swapped buttons the physical right one is the logical left,
    // which is what the mirror window reports as button 1.
    // SAFETY: plain queries of the system metrics and the asynchronous key state.
    let swapped = unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0;
    let down = |vk: VIRTUAL_KEY| unsafe { GetAsyncKeyState(vk.0 as i32) } < 0;
    let (left, right) = if swapped { (VK_RBUTTON, VK_LBUTTON) } else { (VK_LBUTTON, VK_RBUTTON) };
    (if down(left) { 1 } else { 0 }) | (if down(right) { 2 } else { 0 }) | (if down(VK_MBUTTON) { 4 } else { 0 })
}

#[cfg(not(windows))]
fn physically_held() -> u8 {
    0xFF
}

/// Starts the worker; send mouse events from the mirror window to the returned channel.
pub fn spawn_worker(mouse: Arc<BleMouse>, gain: Gain) -> (Sender<NavEvent>, Arc<Control>) {
    let (tx, rx) = mpsc::channel();
    let control = Arc::new(Control::default());
    let shared = control.clone();
    thread::spawn(move || worker(mouse, rx, gain, shared));
    (tx, control)
}

/// Takes everything that is queued after `first`, keeping only the latest of consecutive moves.
fn coalesce(first: NavEvent, rx: &Receiver<NavEvent>) -> Vec<NavEvent> {
    let mut out = vec![first];
    while let Ok(next) = rx.try_recv() {
        match (out.last().map(|e| e.kind), next.kind) {
            (Some(Kind::Move), Kind::Move) => *out.last_mut().unwrap() = next,
            _ => out.push(next),
        }
    }
    out
}

/// Lets the calibration thread take over the Bluetooth mouse and hand the worker a new gain table.
#[derive(Default)]
pub struct Control {
    calibrating: AtomicBool,
    new_gain: Mutex<Option<Gain>>,
}

impl Control {
    /// Mouse events are ignored and the pointer is left alone until `finish_calibration`.
    pub fn begin_calibration(&self) {
        self.calibrating.store(true, Ordering::SeqCst);
    }

    pub fn is_calibrating(&self) -> bool {
        self.calibrating.load(Ordering::SeqCst)
    }

    /// Resumes normal operation, with `gain` if the calibration produced one.
    pub fn finish_calibration(&self, gain: Option<Gain>) {
        if let Some(g) = gain {
            *self.new_gain.lock().unwrap_or_else(|e| e.into_inner()) = Some(g);
        }
        self.calibrating.store(false, Ordering::SeqCst);
    }
}

struct Ctx {
    mouse: Arc<BleMouse>,
    gain: Gain,
    pointer: Pointer,
    size: (f64, f64),
    pressed: bool,
    /// While pressed: the latest mouse position the pointer still has to reach, one report at a time.
    drag_target: Option<(f64, f64)>,
    /// When that position arrived, and how many reports have gone toward it (for the debug log).
    drag_since: Option<Instant>,
    drag_reports: u32,
    /// HID mask of the right/middle buttons currently held.
    aux: u8,
    /// Since when a button held here has been up on the PC (its release may have happened outside the window).
    lost_since: Option<Instant>,
    warned: bool,
    failed: bool,
    /// Log every mouse event and the pointer estimate (SCRCPY_IOS_DEBUG_NAV=1).
    debug: bool,
}

impl Ctx {
    fn emit(&mut self, reports: Vec<Report>, buttons: u8, gap: Duration) {
        for r in reports {
            match self.mouse.send(buttons, r.dx, r.dy, 0) {
                Ok(()) => self.failed = false,
                Err(e) => {
                    if !self.failed {
                        eprintln!("scrcpy-ios: Bluetooth mouse send failed: {e}");
                        if e.contains("timed out") {
                            // seen when the iPhone was paired again while this PC kept the old pairing
                            let hint = "If this keeps happening: remove the iPhone from this PC's Bluetooth devices and this PC \
                                        from the iPhone's, restart scrcpy-ios, then pair again";
                            eprintln!("  {hint}");
                            #[cfg(windows)]
                            crate::tray::warn("Bluetooth is not getting through", hint);
                        }
                    }
                    self.failed = true;
                    // The position estimate already counts the reports that were not sent: forget it, so the
                    // pointer is homed again instead of every later click landing off by the missing distance.
                    self.pointer = Pointer::with_gain(self.gain.clone());
                    return;
                }
            }
            thread::sleep(gap);
        }
    }

    fn buttons(&self) -> u8 {
        (if self.pressed { BUTTON_LEFT } else { 0 }) | self.aux
    }

    fn goto(&mut self, target: (f64, f64)) {
        let buttons = self.buttons();
        let homing = !self.pointer.is_homed();
        if homing && buttons != 0 {
            // the position was lost while a button is held (a failed send): homing now would drag the finger into
            // the corner, so the pointer stays put until the button is let go
            return;
        }
        if homing {
            let reports = self.pointer.home(self.size);
            self.emit(reports, buttons, REPORT_GAP);
        }
        let reports = self.pointer.goto(target, self.size);
        self.emit(reports, buttons, MOVE_GAP);
    }

    fn is_dragging(&self) -> bool {
        self.pressed && self.drag_target.is_some()
    }

    /// Sends one report toward the latest mouse position of a drag, so that a newer position is picked up after
    /// every report instead of after a whole move.
    fn drag_step(&mut self) {
        let Some(target) = self.drag_target else { return };
        match self.pointer.step(target, self.size) {
            Some(r) => {
                let buttons = self.buttons();
                self.emit(vec![r], buttons, MOVE_GAP);
                self.drag_reports += 1;
            }
            None => {
                if self.debug {
                    if let Some(since) = self.drag_since {
                        eprintln!("scrcpy-ios[drag]: on target {} ms after the latest move ({} reports)", since.elapsed().as_millis(), self.drag_reports);
                    }
                }
                self.end_drag_move();
            }
        }
    }

    fn end_drag_move(&mut self) {
        self.drag_target = None;
        self.drag_since = None;
        self.drag_reports = 0;
    }

    /// Lets go of buttons that are no longer held on the PC although the mirror window never reported the release
    /// (the mouse left the window while held). A drag ends at `last`, the last position the window reported.
    fn release_lost_buttons(&mut self, last: Option<(f64, f64)>) {
        let held_here = self.buttons();
        let lost = held_here & !physically_held();
        if lost == 0 {
            self.lost_since = None;
            return;
        }
        let since = *self.lost_since.get_or_insert_with(Instant::now);
        if since.elapsed() < LOST_RELEASE_AFTER {
            return;
        }
        self.lost_since = None;
        if self.debug {
            eprintln!("scrcpy-ios[nav]: buttons {lost:#x} were released outside the mirror window, releasing them on the iPhone");
        }
        if lost & BUTTON_LEFT != 0 {
            let target = self.drag_target.or(last);
            self.end_drag_move();
            if let Some(t) = target {
                self.goto(t);
            }
            self.pressed = false;
        }
        self.aux &= !lost;
        let _ = self.mouse.send(self.buttons(), 0, 0, 0);
        if lost & !BUTTON_LEFT != 0 && !self.pressed {
            // as for a normal right/middle release: the action may have moved the pointer, re-home it
            self.pointer = Pointer::with_gain(self.gain.clone());
        }
    }

    fn handle(&mut self, e: NavEvent) {
        if let Some((w, h)) = e.size {
            self.size = (w as f64, h as f64);
        }
        let target = (e.x * self.size.0, e.y * self.size.1);
        if self.debug {
            eprintln!(
                "scrcpy-ios[nav]: {:?} norm=({:.4},{:.4}) frame={}x{} target_px=({:.1},{:.1}) pointer_est_before={:?}",
                e.kind, e.x, e.y, self.size.0, self.size.1, target.0, target.1, self.pointer.pos(self.size).map(|(x, y)| (x.round(), y.round()))
            );
        }
        match e.kind {
            Kind::Down => {
                self.end_drag_move();
                self.goto(target);
                thread::sleep(SETTLE_BEFORE_PRESS);
                self.pressed = true;
                let _ = self.mouse.send(self.buttons(), 0, 0, 0);
            }
            Kind::Move => {
                // the worker loop moves toward it one report at a time (drag_step)
                if self.pressed {
                    self.drag_target = Some(target);
                    self.drag_since = Some(Instant::now());
                }
            }
            Kind::Up => {
                self.end_drag_move();
                if self.pressed {
                    self.goto(target);
                }
                self.pressed = false;
                let _ = self.mouse.send(self.buttons(), 0, 0, 0);
            }
            Kind::Aux { mask, down } => {
                // The action (Home, ...) does not depend on the pointer position, so the pointer is left alone.
                if down { self.aux |= mask } else { self.aux &= !mask }
                let _ = self.mouse.send(self.buttons(), 0, 0, 0);
                if !down && !self.pressed {
                    // Home / App Switcher change the screen under the pointer and iOS may reposition it, so the
                    // dead-reckoned position can no longer be trusted: the idle loop re-homes it in the corner.
                    self.pointer = Pointer::with_gain(self.gain.clone());
                }
            }
            Kind::Wheel(d) => {
                if !self.pressed {
                    self.goto(target);
                }
                let units = wheel_units(d);
                let _ = self.mouse.send(self.buttons(), 0, 0, units);
            }
        }
    }
}

fn worker(mouse: Arc<BleMouse>, rx: Receiver<NavEvent>, gain: Gain, control: Arc<Control>) {
    crate::ble::init_thread();
    // Without this a sleep is rounded up to the 15.6 ms system tick on some PCs, which would stretch the gaps.
    #[cfg(windows)]
    unsafe {
        windows::Win32::Media::timeBeginPeriod(1);
    }
    let debug = std::env::var_os("SCRCPY_IOS_DEBUG_NAV").is_some();
    let mut ctx = Ctx {
        mouse,
        pointer: Pointer::with_gain(gain.clone()),
        gain,
        size: DEFAULT_SIZE,
        pressed: false,
        drag_target: None,
        drag_since: None,
        drag_reports: 0,
        aux: 0,
        lost_since: None,
        warned: false,
        failed: false,
        debug,
    };
    let mut last_target: Option<(f64, f64)> = None;
    let mut last_activity = Instant::now();

    loop {
        // During a drag the pointer is still on its way: only look for newer events, then send the next report.
        let dragging = ctx.is_dragging();
        let first = if dragging {
            match rx.try_recv() {
                Ok(e) => Some(e),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => return,
            }
        } else {
            let held = ctx.pressed || ctx.aux != 0;
            match rx.recv_timeout(if held { HELD_POLL } else { Duration::from_millis(400) }) {
                Ok(e) => Some(e),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        };

        if control.calibrating.load(Ordering::SeqCst) {
            // The calibration drives the pointer itself: drop mouse events and forget the position.
            while rx.try_recv().is_ok() {}
            ctx.pointer = Pointer::with_gain(ctx.gain.clone());
            ctx.pressed = false;
            ctx.end_drag_move();
            ctx.aux = 0;
            continue;
        }
        let fresh = control.new_gain.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(g) = fresh {
            ctx.gain = g;
            ctx.pointer = Pointer::with_gain(ctx.gain.clone());
        }

        if !ctx.mouse.is_connected() {
            // The iPhone's pointer may have moved while it was away: forget the position, re-home on return.
            ctx.pointer = Pointer::with_gain(ctx.gain.clone());
            ctx.pressed = false;
            ctx.end_drag_move();
            ctx.aux = 0;
            if first.is_some() && !ctx.warned {
                eprintln!("scrcpy-ios: iPhone is not connected over Bluetooth yet; mouse input is ignored");
                ctx.warned = true;
            }
            continue;
        }
        ctx.warned = false;
        ctx.release_lost_buttons(last_target);

        let Some(first) = first else {
            if dragging {
                ctx.drag_step();
                continue;
            }
            // Idle: home as soon as connected, and re-home now and then to cancel dead-reckoning drift. Not while a
            // button is held: homing would drag the finger into the corner, or let go of it.
            if ctx.buttons() != 0 {
                continue;
            }
            if !ctx.pointer.is_homed() {
                let reports = ctx.pointer.home(ctx.size);
                ctx.emit(reports, 0, REPORT_GAP);
            } else if ctx.pointer.needs_rehome() && last_activity.elapsed() > IDLE_BEFORE_REHOME {
                let reports = ctx.pointer.home(ctx.size);
                ctx.emit(reports, 0, REPORT_GAP);
                if let Some(t) = last_target {
                    ctx.goto(t);
                }
            }
            continue;
        };

        for e in coalesce(first, &rx) {
            last_target = Some((e.x * ctx.size.0, e.y * ctx.size.1));
            ctx.handle(e);
        }
        last_activity = Instant::now();
        if ctx.is_dragging() {
            ctx.drag_step();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (f64, f64) = (750.0, 1334.0);

    #[test]
    fn home_sets_each_axis_against_a_straight_edge() {
        let mut p = Pointer::new();
        let r = p.home(SIZE);
        // into the corner first
        assert!(r[..HOME_REPORTS].iter().all(|r| *r == Report { dx: -127, dy: -127 }));
        let rest = &r[HOME_REPORTS..];
        let left = rest.iter().position(|r| *r == Report { dx: -127, dy: 0 }).unwrap();
        let up = rest.iter().position(|r| *r == Report { dx: 0, dy: -127 }).unwrap();
        // down before pushing left, right before pushing up: away from the rounded corner
        assert!(left > 0 && rest[..left].iter().all(|r| r.dx == 0 && r.dy > 0), "{rest:?}");
        let between = &rest[left + EDGE_REPORTS..up];
        assert!(!between.is_empty() && between.iter().all(|r| r.dy == 0 && r.dx > 0), "{rest:?}");
        assert_eq!(rest.len(), up + EDGE_REPORTS);
        let (x, y) = p.pos(SIZE).unwrap();
        let tol = Gain::builtin().steps.last().unwrap().1 * SIZE.0 / 2.0 + 0.001;
        assert!((x - SIZE.0 * EDGE_COLUMN).abs() <= tol && y == 0.0, "({x}, {y})");
    }

    #[test]
    fn first_goto_homes_first() {
        let mut p = Pointer::new();
        let r = p.goto((375.0, 667.0), SIZE);
        assert!(r.len() > HOME_REPORTS);
        assert_eq!(r[0], Report { dx: -127, dy: -127 });
    }

    #[test]
    fn goto_lands_within_half_a_smallest_step() {
        let mut p = Pointer::new();
        p.home(SIZE);
        for target in [(375.0, 667.0), (10.0, 1300.0), (740.0, 5.0), (222.0, 481.0), (223.0, 481.0), (0.0, 0.0)] {
            p.goto(target, SIZE);
            let (x, y) = p.pos(SIZE).unwrap();
            let tol = Gain::builtin().steps.last().unwrap().1 * SIZE.0 / 2.0 + 0.001;
            assert!((x - target.0).abs() <= tol && (y - target.1).abs() <= tol, "{target:?} -> ({x}, {y})");
        }
    }

    #[test]
    fn crossing_the_screen_takes_few_reports_and_repeating_is_free() {
        let mut p = Pointer::new();
        p.home(SIZE);
        let r = p.goto((375.0, 667.0), SIZE);
        assert!(r.len() <= 30, "crossing half the screen took {} reports", r.len());
        assert!(p.goto((375.0, 667.0), SIZE).is_empty());
    }

    #[test]
    fn position_survives_a_window_resize() {
        let mut p = Pointer::new();
        p.home(SIZE);
        p.goto((375.0, 667.0), (750.0, 1334.0)); // the middle of the screen
        // the mirror window shrinks, so the frame is reported as 608x1080: still the middle, no movement needed
        assert!(p.goto((304.0, 540.0), (608.0, 1080.0)).len() <= 1);
    }

    #[test]
    fn wheel_direction_is_inverted_and_notch_sized() {
        assert_eq!(wheel_units(120), -(WHEEL_UNITS as i8));
        assert_eq!(wheel_units(-120), WHEEL_UNITS as i8);
        assert_eq!(wheel_units(0), 0);
    }

    #[test]
    fn reports_are_single_axis_and_fit_in_i8() {
        let mut p = Pointer::new();
        p.home(SIZE);
        for r in p.goto((700.0, 1200.0), SIZE).iter().chain(p.goto((20.0, 30.0), SIZE).iter()) {
            assert!(r.dx == 0 || r.dy == 0);
        }
    }

    #[test]
    fn a_diagonal_move_alternates_axes_instead_of_one_axis_then_the_other() {
        let mut p = Pointer::new();
        p.assume_at((0.0, 0.0));
        let r = p.goto((400.0, 400.0), SIZE);
        assert!(r.len() >= 2);
        assert!(r[0].dx != 0 && r[1].dy != 0, "first reports: {:?}", &r[..2]);
    }

    #[test]
    fn step_by_step_reaches_the_same_place_as_goto_and_then_stops() {
        let mut a = Pointer::new();
        let mut b = Pointer::new();
        a.home(SIZE);
        b.home(SIZE);
        let target = (523.0, 911.0);
        let n = a.goto(target, SIZE).len();
        let mut m = 0;
        while b.step(target, SIZE).is_some() {
            m += 1;
            assert!(m < 100, "step does not settle");
        }
        assert_eq!(n, m);
        assert_eq!(a.pos(SIZE), b.pos(SIZE));
        assert!(b.step(target, SIZE).is_none());
    }

    #[test]
    fn goto_settles_for_any_target_and_retargeting_mid_way() {
        let mut p = Pointer::new();
        p.home(SIZE);
        for i in 0..400 {
            let target = ((i * 37 % 751) as f64 + 0.25 * (i % 4) as f64, (i * 91 % 1335) as f64 + 0.5);
            // a drag changes its mind after a few reports
            for _ in 0..(i % 3) {
                p.step(target, SIZE);
            }
            let r = p.goto(((i * 53 % 751) as f64, (i * 29 % 1335) as f64), SIZE);
            assert!(r.len() < 60, "{} reports for one move", r.len());
        }
    }

    #[test]
    fn step_needs_a_homed_pointer() {
        let mut p = Pointer::new();
        assert!(p.step((100.0, 100.0), SIZE).is_none());
    }

    #[test]
    fn targets_outside_the_frame_are_clamped() {
        let mut p = Pointer::new();
        p.home(SIZE);
        p.goto((5000.0, -50.0), SIZE);
        let (x, y) = p.pos(SIZE).unwrap();
        assert!(x <= SIZE.0 && y >= 0.0 && (x - SIZE.0).abs() < 4.0 && y < 4.0);
    }

    #[test]
    fn wider_frames_scale_the_steps() {
        let mut a = Pointer::new();
        let mut b = Pointer::new();
        a.home((750.0, 1334.0));
        b.home((1125.0, 2001.0));
        let ra = a.goto((600.0, 0.0), (750.0, 1334.0));
        let rb = b.goto((600.0, 0.0), (1125.0, 2001.0)); // x1.5 width: each unit travels 1.5x as far
        let sum = |r: &[Report]| r.iter().map(|r| r.dx as i32).sum::<i32>();
        assert!(sum(&rb) < sum(&ra), "{} vs {}", sum(&rb), sum(&ra));
    }

    #[test]
    fn rehome_is_needed_after_many_reports() {
        let mut p = Pointer::new();
        p.home(SIZE);
        assert!(!p.needs_rehome());
        for i in 0..200 {
            p.goto(((i % 2) as f64 * 700.0 + 20.0, 300.0), SIZE);
        }
        assert!(p.needs_rehome());
        p.home(SIZE);
        assert!(!p.needs_rehome());
    }
}
