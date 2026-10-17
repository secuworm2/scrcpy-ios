//! Turns mouse events on the mirror window into WDA touch gestures.
//!
//! Events come from the patched UxPlay (see `nav.rs`) with coordinates normalized to the video frame.
//! A gesture is sent when the button is released: a short press without movement is a tap
//! (a long one a long-press), anything that moved is a swipe over the same duration.

use crate::nav::{Kind, NavEvent};
use crate::wda::Wda;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

/// Movement below this many points still counts as a tap.
const TAP_SLOP_POINTS: f64 = 12.0;
const SIZE_REFRESH: Duration = Duration::from_secs(3);
/// Holding still this long fires a long-press immediately, without waiting for the release.
const LONG_PRESS_AFTER: Duration = Duration::from_millis(450);
/// Default time the long-press is held on the iPhone (iOS recognizes it at about 0.5 s). WDA can only
/// replay a complete press/release, so the finger is released after this long even if the mouse is held.
pub const DEFAULT_LONG_PRESS_MS: u32 = 1000;
/// WDA replays a whole gesture after the button is released, so keep drags short: the end points
/// matter, not how slowly the mouse moved.
const MAX_SWIPE_MS: u32 = 300;
const MIN_SWIPE_MS: u32 = 80;

#[derive(Debug, PartialEq)]
pub enum Gesture {
    Tap { x: f64, y: f64, hold_ms: u32 },
    Swipe { x1: f64, y1: f64, x2: f64, y2: f64, duration_ms: u32 },
}

/// Decides tap vs swipe from the press/release positions (points) and the press duration.
pub fn classify(start: (f64, f64), end: (f64, f64), held: Duration) -> Gesture {
    let dist = ((end.0 - start.0).powi(2) + (end.1 - start.1).powi(2)).sqrt();
    let ms = held.as_millis().min(u32::MAX as u128) as u32;
    if dist < TAP_SLOP_POINTS {
        // Normally a short click; a long press has already been sent by the worker before the release.
        Gesture::Tap { x: start.0, y: start.1, hold_ms: ms.clamp(30, 400) }
    } else {
        Gesture::Swipe { x1: start.0, y1: start.1, x2: end.0, y2: end.1, duration_ms: ms.clamp(MIN_SWIPE_MS, MAX_SWIPE_MS) }
    }
}

/// Starts the worker thread; send parsed events to the returned channel.
pub fn spawn_worker(wda: Wda, session: String, long_press_ms: u32) -> Sender<NavEvent> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || worker(wda, session, long_press_ms, rx));
    tx
}

fn worker(wda: Wda, mut session: String, long_press_ms: u32, rx: Receiver<NavEvent>) {
    let mut size = wda.window_size(&session).unwrap_or((375.0, 667.0));
    let mut size_at = Instant::now();
    // Current press: start time, start position and latest position (normalized), and whether the
    // long-press was already sent (then the release must not send anything).
    struct Press {
        t0: Instant,
        start: (f64, f64),
        cur: (f64, f64),
        long_sent: bool,
    }
    let mut press: Option<Press> = None;

    loop {
        // While a press could still turn into a long-press, wake up to check the clock.
        let waiting_long = matches!(&press, Some(p) if !p.long_sent);
        let ev = if waiting_long {
            match rx.recv_timeout(Duration::from_millis(40)) {
                Ok(ev) => Some(ev),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
        } else {
            match rx.recv() {
                Ok(ev) => Some(ev),
                Err(_) => return,
            }
        };

        let mut action: Option<(Gesture, bool)> = None; // (gesture, refresh window size first)
        match ev.map(|e| (e.kind, e.x, e.y)) {
            Some((Kind::Down, x, y)) => {
                press = Some(Press { t0: Instant::now(), start: (x, y), cur: (x, y), long_sent: false })
            }
            Some((Kind::Move, x, y)) => {
                if let Some(p) = press.as_mut() {
                    p.cur = (x, y);
                }
            }
            Some((Kind::Up, x, y)) => {
                if let Some(p) = press.take() {
                    if !p.long_sent {
                        let start = (p.start.0 * size.0, p.start.1 * size.1);
                        let end = (x * size.0, y * size.1);
                        action = Some((classify(start, end, p.t0.elapsed()), true));
                    }
                }
            }
            Some((Kind::Wheel(_), _, _)) | Some((Kind::Aux { .. }, _, _)) => {} // not supported by the WDA backend
            None => {
                // timeout tick: fire the long-press if the mouse is still held in place
                if let Some(p) = press.as_mut() {
                    let moved = ((p.cur.0 - p.start.0) * size.0).hypot((p.cur.1 - p.start.1) * size.1);
                    if p.t0.elapsed() >= LONG_PRESS_AFTER && moved < TAP_SLOP_POINTS {
                        p.long_sent = true;
                        let (x, y) = (p.start.0 * size.0, p.start.1 * size.1);
                        action = Some((Gesture::Tap { x, y, hold_ms: long_press_ms }, false));
                    }
                }
            }
        }

        if let Some((gesture, refresh)) = action {
            if refresh && size_at.elapsed() > SIZE_REFRESH {
                if let Ok(s) = wda.window_size(&session) {
                    size = s;
                }
                size_at = Instant::now();
            }
            perform(&wda, &mut session, &gesture);
        }
    }
}

/// Sends a gesture; the session can die when the WDA app restarts, so recreate it once and retry.
fn perform(wda: &Wda, session: &mut String, gesture: &Gesture) {
    let Err(first) = send(wda, session, gesture) else { return };
    match wda.create_session() {
        Ok(new_sid) => {
            wda.apply_fast_settings(&new_sid);
            *session = new_sid;
            if let Err(e) = send(wda, session, gesture) {
                eprintln!("scrcpy-ios: touch failed: {e}");
            }
        }
        Err(e) => eprintln!("scrcpy-ios: touch failed: {first} (new session: {e})"),
    }
}

fn send(wda: &Wda, sid: &str, g: &Gesture) -> Result<(), String> {
    match *g {
        Gesture::Tap { x, y, hold_ms } => wda.tap(sid, x, y, hold_ms),
        Gesture::Swipe { x1, y1, x2, y2, duration_ms } => wda.swipe(sid, x1, y1, x2, y2, duration_ms),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_tap_longpress_and_swipe() {
        let d = Duration::from_millis;
        assert_eq!(classify((10.0, 10.0), (12.0, 11.0), d(5)), Gesture::Tap { x: 10.0, y: 10.0, hold_ms: 30 });
        assert_eq!(classify((10.0, 10.0), (10.0, 10.0), d(5000)), Gesture::Tap { x: 10.0, y: 10.0, hold_ms: 400 });
        assert_eq!(
            classify((10.0, 400.0), (10.0, 100.0), d(20)),
            Gesture::Swipe { x1: 10.0, y1: 400.0, x2: 10.0, y2: 100.0, duration_ms: 80 }
        );
        // a slow drag is replayed quickly
        assert_eq!(
            classify((10.0, 400.0), (10.0, 100.0), d(2500)),
            Gesture::Swipe { x1: 10.0, y1: 400.0, x2: 10.0, y2: 100.0, duration_ms: 300 }
        );
    }
}
