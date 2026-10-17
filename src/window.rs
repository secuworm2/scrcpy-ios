//! Fits the mirror window to the screen when it appears, and gives it a proper title.
//!
//! UxPlay opens its window at the video size (608x1080 logical pixels for a portrait iPhone), which is taller than
//! many screens, e.g. a 1920x1080 display at 150 % is 720 logical pixels high. Each new window is resized once to
//! a share of the monitor's work area, keeping the video's aspect ratio, at the left edge of the screen and
//! centered vertically; a size or place the user picks afterwards is left alone. The renderer titles the window
//! "Direct3D11 renderer"; it is renamed, and renamed again if the renderer sets its title back.

use crate::capture;
use std::thread;
use std::time::Duration;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::core::HSTRING;
use windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, GetWindowRect, GetWindowTextW, SetWindowPos, SetWindowTextW, SWP_NOACTIVATE, SWP_NOZORDER,
};

/// Share of the work area (height or width, whichever binds) the window takes.
const SHARE_OF_SCREEN: f64 = 0.9;
const POLL: Duration = Duration::from_millis(300);

/// Outer window rectangle (x, y, width, height) that shows a client area shaped like `client` at `share` of the
/// work area `work`, at its left edge and centered vertically. `frame` is the outer size minus the client size
/// (borders and title bar).
fn fit(client: (i32, i32), frame: (i32, i32), work: RECT, share: f64) -> (i32, i32, i32, i32) {
    let (cw, ch) = (client.0 as f64, client.1 as f64);
    let (ww, wh) = (work.right - work.left, work.bottom - work.top);
    let scale = ((ww as f64 * share - frame.0 as f64) / cw).min((wh as f64 * share - frame.1 as f64) / ch);
    let w = (cw * scale).round() as i32 + frame.0;
    let h = (ch * scale).round() as i32 + frame.1;
    (work.left, work.top + (wh - h) / 2, w, h)
}

fn fit_window(hwnd: HWND) -> Option<()> {
    // SAFETY: plain queries and a move/resize of a top-level window; every struct passed lives across its call.
    unsafe {
        let mut outer = RECT::default();
        let mut inner = RECT::default();
        GetWindowRect(hwnd, &mut outer).ok()?;
        GetClientRect(hwnd, &mut inner).ok()?;
        let client = (inner.right - inner.left, inner.bottom - inner.top);
        if client.0 <= 0 || client.1 <= 0 {
            return None;
        }
        let frame = ((outer.right - outer.left) - client.0, (outer.bottom - outer.top) - client.1);
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return None;
        }
        let (x, y, w, h) = fit(client, frame, info.rcWork, SHARE_OF_SCREEN);
        SetWindowPos(hwnd, HWND::default(), x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE).ok()
    }
}

fn set_title(hwnd: HWND, title: &str) {
    let mut buf = [0u16; 256];
    // SAFETY: reads at most `buf.len()` characters into `buf`, then sets the caption of a top-level window.
    unsafe {
        let n = GetWindowTextW(hwnd, &mut buf);
        if n >= 0 && String::from_utf16_lossy(&buf[..n as usize]) == title {
            return;
        }
        let _ = SetWindowTextW(hwnd, &HSTRING::from(title));
    }
}

/// Watches for UxPlay's (process `pid`) mirror window: titles it `title` and, with `fit`, fits each new window to
/// the screen once.
pub fn spawn(pid: u32, fit: bool, title: String) {
    thread::spawn(move || {
        let mut fitted: Option<isize> = None;
        let mut seen: Option<(isize, (i32, i32))> = None;
        loop {
            thread::sleep(POLL);
            let Some(hwnd) = capture::find_window(pid) else {
                seen = None;
                continue;
            };
            set_title(hwnd, &title);
            let id = hwnd.0 as isize;
            if !fit || fitted == Some(id) {
                continue;
            }
            let Some(size) = capture::client_size(hwnd) else { continue };
            // wait until the new window keeps its size for one poll: it may still be settling
            if seen != Some((id, size)) {
                seen = Some((id, size));
                continue;
            }
            if fit_window(hwnd).is_some() {
                fitted = Some(id);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn work(w: i32, h: i32) -> RECT {
        RECT { left: 0, top: 0, right: w, bottom: h }
    }

    #[test]
    fn a_portrait_window_too_tall_for_the_screen_shrinks_to_fit_at_the_left_edge() {
        // 608x1080 video on a 1920x1080 display at 150 % (1280x680 logical work area above the taskbar)
        let (x, y, w, h) = fit((608, 1080), (16, 39), work(1280, 680), 0.9);
        assert_eq!(h, 612); // 90 % of the height
        let (cw, ch) = ((w - 16) as f64, (h - 39) as f64);
        assert!((cw / ch - 608.0 / 1080.0).abs() < 0.005, "aspect {cw}x{ch}");
        assert_eq!((x, y), (0, (680 - h) / 2));
    }

    #[test]
    fn a_landscape_window_is_limited_by_the_width_when_that_binds() {
        let (_, _, w, h) = fit((1920, 1080), (16, 39), work(1280, 1400), 0.9);
        assert_eq!(w, 1152); // 90 % of the width
        assert!(h < 1400 * 9 / 10);
    }

    #[test]
    fn a_small_window_on_a_big_screen_grows() {
        let (_, _, _, h) = fit((304, 540), (16, 39), work(2560, 1400), 0.9);
        assert_eq!(h, 1260);
    }

    #[test]
    fn the_work_area_offset_is_kept() {
        // a second monitor to the right, taskbar on top
        let r = RECT { left: 1920, top: 40, right: 3200, bottom: 760 };
        let (x, y, w, h) = fit((608, 1080), (16, 39), r, 0.9);
        assert!(x >= r.left && x + w <= r.right && y >= r.top && y + h <= r.bottom);
    }
}
