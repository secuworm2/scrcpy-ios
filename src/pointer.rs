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
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const DEFAULT_SIZE: (f64, f64) = (750.0, 1334.0);
/// Measured: 1-8 ms gaps all give the same pointer position and none felt faster, so this is not the latency bottleneck.
const REPORT_GAP: Duration = Duration::from_millis(8);
const HOME_REPORTS: usize = 26; // 26 x 127 units is far more than any screen
const REHOME_AFTER_REPORTS: u32 = 300;
const IDLE_BEFORE_REHOME: Duration = Duration::from_millis(1500);
const SETTLE_BEFORE_PRESS: Duration = Duration::from_millis(20);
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

    /// Pushes the pointer into the top-left corner, where iOS clamps it.
    pub fn home(&mut self) -> Vec<Report> {
        self.pos = Some((0.0, 0.0));
        self.since_home = 0;
        vec![Report { dx: -127, dy: -127 }; HOME_REPORTS]
    }

    /// Reports that move the pointer to `target` (frame pixels) on a frame of `size` pixels.
    pub fn goto(&mut self, target: (f64, f64), size: (f64, f64)) -> Vec<Report> {
        let mut out = Vec::new();
        if self.pos.is_none() {
            out.extend(self.home());
        }
        let tx = target.0.clamp(0.0, size.0);
        let ty = target.1.clamp(0.0, size.1);
        let (mut x, mut y) = self.pos(size).unwrap_or((0.0, 0.0));
        let mut sent = 0u32;

        let (steps, moved) = plan_axis(tx - x, size.0, &self.gain.steps);
        x = (x + moved).clamp(0.0, size.0);
        for s in steps {
            out.push(Report { dx: s as i8, dy: 0 });
            sent += 1;
        }
        let (steps, moved) = plan_axis(ty - y, size.0, &self.gain.steps);
        y = (y + moved).clamp(0.0, size.1);
        for s in steps {
            out.push(Report { dx: 0, dy: s as i8 });
            sent += 1;
        }
        self.pos = Some((x / size.0, y / size.1));
        self.since_home += sent;
        out
    }
}

/// Signed report sizes that move about `dist` pixels along one axis, and the displacement they produce.
/// `steps` holds each size's travel as a fraction of the frame width, which is `width` pixels here.
fn plan_axis(dist: f64, width: f64, steps_table: &[(i32, f64)]) -> (Vec<i32>, f64) {
    let sign = if dist < 0.0 { -1 } else { 1 };
    let mut rest = dist.abs();
    let mut steps = Vec::new();
    let mut moved = 0.0;
    for &(s, fraction) in steps_table {
        let d = fraction * width;
        let n = (rest / d).floor() as usize;
        for _ in 0..n {
            steps.push(sign * s);
        }
        rest -= n as f64 * d;
        moved += n as f64 * d;
    }
    let (s, fraction) = steps_table[steps_table.len() - 1];
    let d = fraction * width;
    if rest >= d / 2.0 {
        steps.push(sign * s);
        moved += d;
    }
    (steps, sign as f64 * moved)
}

/// HID wheel units for a mirror-window wheel delta. The sign is inverted relative to the plain HID mapping
/// because that scrolled the opposite way from what the user wanted (tested on iPhone 8 / iOS 15.6).
fn wheel_units(delta: i32) -> i8 {
    (-delta.signum() * WHEEL_UNITS).clamp(-127, 127) as i8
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
    /// HID mask of the right/middle buttons currently held.
    aux: u8,
    warned: bool,
    failed: bool,
    /// Log every mouse event and the pointer estimate (SCRCPY_IOS_DEBUG_NAV=1).
    debug: bool,
}

impl Ctx {
    fn emit(&mut self, reports: Vec<Report>, buttons: u8) {
        for r in reports {
            match self.mouse.send(buttons, r.dx, r.dy, 0) {
                Ok(()) => self.failed = false,
                Err(e) => {
                    if !self.failed {
                        eprintln!("scrcpy-ios: Bluetooth mouse send failed: {e}");
                    }
                    self.failed = true;
                    return;
                }
            }
            thread::sleep(REPORT_GAP);
        }
    }

    fn buttons(&self) -> u8 {
        (if self.pressed { BUTTON_LEFT } else { 0 }) | self.aux
    }

    fn goto(&mut self, target: (f64, f64)) {
        let buttons = self.buttons();
        let reports = self.pointer.goto(target, self.size);
        self.emit(reports, buttons);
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
                self.goto(target);
                thread::sleep(SETTLE_BEFORE_PRESS);
                self.pressed = true;
                let _ = self.mouse.send(self.buttons(), 0, 0, 0);
            }
            Kind::Move => {
                if self.pressed {
                    self.goto(target);
                }
            }
            Kind::Up => {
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
        size: DEFAULT_SIZE, pressed: false,
        aux: 0,
        warned: false,
        failed: false,
        debug,
    };
    let mut last_target: Option<(f64, f64)> = None;
    let mut last_activity = Instant::now();

    loop {
        let first = match rx.recv_timeout(Duration::from_millis(400)) {
            Ok(e) => Some(e),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };

        if control.calibrating.load(Ordering::SeqCst) {
            // The calibration drives the pointer itself: drop mouse events and forget the position.
            while rx.try_recv().is_ok() {}
            ctx.pointer = Pointer::with_gain(ctx.gain.clone());
            ctx.pressed = false;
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
            ctx.aux = 0;
            if first.is_some() && !ctx.warned {
                eprintln!("scrcpy-ios: iPhone is not connected over Bluetooth yet; mouse input is ignored");
                ctx.warned = true;
            }
            continue;
        }
        ctx.warned = false;

        let Some(first) = first else {
            // Idle: home as soon as connected, and re-home now and then to cancel dead-reckoning drift.
            if !ctx.pointer.is_homed() {
                let reports = ctx.pointer.home();
                ctx.emit(reports, 0);
            } else if !ctx.pressed && ctx.pointer.needs_rehome() && last_activity.elapsed() > IDLE_BEFORE_REHOME {
                let reports = ctx.pointer.home();
                ctx.emit(reports, 0);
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (f64, f64) = (750.0, 1334.0);

    #[test]
    fn home_goes_to_the_corner() {
        let mut p = Pointer::new();
        let r = p.home();
        assert_eq!(r.len(), HOME_REPORTS);
        assert!(r.iter().all(|r| *r == Report { dx: -127, dy: -127 }));
        assert_eq!(p.pos(SIZE), Some((0.0, 0.0)));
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
        p.home();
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
        p.home();
        let r = p.goto((375.0, 667.0), SIZE);
        assert!(r.len() <= 30, "crossing half the screen took {} reports", r.len());
        assert!(p.goto((375.0, 667.0), SIZE).is_empty());
    }

    #[test]
    fn position_survives_a_window_resize() {
        let mut p = Pointer::new();
        p.home();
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
        p.home();
        for r in p.goto((700.0, 1200.0), SIZE).iter().chain(p.goto((20.0, 30.0), SIZE).iter()) {
            assert!(r.dx == 0 || r.dy == 0);
        }
    }

    #[test]
    fn targets_outside_the_frame_are_clamped() {
        let mut p = Pointer::new();
        p.home();
        p.goto((5000.0, -50.0), SIZE);
        let (x, y) = p.pos(SIZE).unwrap();
        assert!(x <= SIZE.0 && y >= 0.0 && (x - SIZE.0).abs() < 4.0 && y < 4.0);
    }

    #[test]
    fn wider_frames_scale_the_steps() {
        let mut a = Pointer::new();
        let mut b = Pointer::new();
        a.home();
        b.home();
        let ra = a.goto((600.0, 0.0), (750.0, 1334.0));
        let rb = b.goto((600.0, 0.0), (1125.0, 2001.0)); // x1.5 width: each unit travels 1.5x as far
        let sum = |r: &[Report]| r.iter().map(|r| r.dx as i32).sum::<i32>();
        assert!(sum(&rb) < sum(&ra), "{} vs {}", sum(&rb), sum(&ra));
    }

    #[test]
    fn rehome_is_needed_after_many_reports() {
        let mut p = Pointer::new();
        p.home();
        assert!(!p.needs_rehome());
        for i in 0..200 {
            p.goto(((i % 2) as f64 * 700.0 + 20.0, 300.0), SIZE);
        }
        assert!(p.needs_rehome());
        p.home();
        assert!(!p.needs_rehome());
    }
}
