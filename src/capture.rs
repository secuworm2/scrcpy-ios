//! Screenshot of the UxPlay mirror window, for the pointer calibration.
//!
//! The window is rendered with `PrintWindow(PW_RENDERFULLCONTENT)`, so other windows covering it do not matter.
//! UxPlay's window is not DPI aware and this process deliberately is not either: both then use the same logical
//! coordinates (on a 150 % display a 912 px wide window is 608 logical px) and the picture is simply that size.

use crate::calibrate::{Image, Screen};
use std::ffi::c_void;
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, POINT, RECT, TRUE};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, ScreenToClient, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC,
    SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
};
use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClientRect, GetCursorPos, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
};

/// PW_RENDERFULLCONTENT: also captures windows drawn by DirectX / the compositor.
const RENDER_FULL_CONTENT: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(2);

struct Search {
    pid: u32,
    best: Option<(HWND, i64)>,
}

unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: `lparam` is the address of the `Search` that `find_window` keeps alive during the enumeration.
    let search = &mut *(lparam.0 as *mut Search);
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid == search.pid && IsWindowVisible(hwnd).as_bool() {
        let mut r = RECT::default();
        if GetClientRect(hwnd, &mut r).is_ok() {
            let (w, h) = ((r.right - r.left) as i64, (r.bottom - r.top) as i64);
            if w >= 200 && h >= 200 && w * h > search.best.map_or(0, |b| b.1) {
                search.best = Some((hwnd, w * h));
            }
        }
    }
    TRUE
}

/// The largest visible window of process `pid`, i.e. UxPlay's video window once mirroring has started.
pub fn find_window(pid: u32) -> Option<HWND> {
    let mut search = Search { pid, best: None };
    // SAFETY: the callback only dereferences the pointer passed here, which outlives the call.
    unsafe {
        let _ = EnumWindows(Some(visit), LPARAM(&mut search as *mut Search as isize));
    }
    search.best.map(|b| b.0)
}

/// Client area size of `hwnd` in pixels.
pub fn client_size(hwnd: HWND) -> Option<(i32, i32)> {
    let mut r = RECT::default();
    // SAFETY: `r` is a valid RECT for the call to fill in.
    unsafe { GetClientRect(hwnd, &mut r).ok()? };
    Some((r.right - r.left, r.bottom - r.top))
}

/// The mouse cursor in client-area pixels of `hwnd` (it may lie outside), with the client area's size.
pub fn cursor_in_client(hwnd: HWND) -> Option<((f64, f64), (f64, f64))> {
    let (cw, ch) = client_size(hwnd)?;
    let mut p = POINT::default();
    // SAFETY: `p` is a valid POINT for both calls to fill in.
    unsafe {
        GetCursorPos(&mut p).ok()?;
        if !ScreenToClient(hwnd, &mut p).as_bool() {
            return None;
        }
    }
    Some(((p.x as f64, p.y as f64), (cw as f64, ch as f64)))
}

pub struct WindowShot {
    hwnd: HWND,
    /// Directory to write every picture to as a PPM file (SCRCPY_IOS_CAL_DUMP), for debugging the detection.
    dump: Option<std::path::PathBuf>,
    shots: usize,
}

impl WindowShot {
    pub fn new(hwnd: HWND) -> WindowShot {
        WindowShot { hwnd, dump: std::env::var_os("SCRCPY_IOS_CAL_DUMP").map(Into::into), shots: 0 }
    }
}

impl Screen for WindowShot {
    fn grab(&mut self) -> Result<Image, String> {
        // SAFETY: standard GDI sequence; every handle that is created is released before returning.
        unsafe {
            if IsIconic(self.hwnd).as_bool() {
                return Err("the mirror window is minimized".into());
            }
            let mut win = RECT::default();
            GetWindowRect(self.hwnd, &mut win).map_err(|e| format!("GetWindowRect: {e}"))?;
            let (ww, wh) = (win.right - win.left, win.bottom - win.top);
            let (cw, ch) = client_size(self.hwnd).ok_or("GetClientRect failed")?;
            if ww <= 0 || wh <= 0 || cw <= 0 || ch <= 0 {
                return Err("the mirror window has no size".into());
            }
            // where the client area starts inside the whole-window picture
            let mut origin = POINT { x: 0, y: 0 };
            if !ClientToScreen(self.hwnd, &mut origin).as_bool() {
                return Err("ClientToScreen failed".into());
            }
            let (ox, oy) = ((origin.x - win.left).max(0) as usize, (origin.y - win.top).max(0) as usize);

            let screen = GetDC(None);
            let mem = CreateCompatibleDC(screen);
            let bmp = CreateCompatibleBitmap(screen, ww, wh);
            let old = SelectObject(mem, bmp);
            let printed = PrintWindow(self.hwnd, mem, RENDER_FULL_CONTENT);
            let mut info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: ww,
                    biHeight: -wh, // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bgra = vec![0u8; (ww * wh * 4) as usize];
            let lines = GetDIBits(mem, bmp, 0, wh as u32, Some(bgra.as_mut_ptr() as *mut c_void), &mut info, DIB_RGB_COLORS);
            SelectObject(mem, old);
            let _ = DeleteObject(bmp);
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);
            if !printed.as_bool() {
                return Err("PrintWindow failed".into());
            }
            if lines != wh {
                return Err("GetDIBits returned a partial picture".into());
            }

            let (w, h) = (cw as usize, ch as usize);
            let mut rgb = Vec::with_capacity(w * h * 3);
            for y in 0..h {
                for x in 0..w {
                    let (sx, sy) = (ox + x, oy + y);
                    if sx < ww as usize && sy < wh as usize {
                        let i = (sy * ww as usize + sx) * 4;
                        rgb.extend_from_slice(&[bgra[i + 2], bgra[i + 1], bgra[i]]);
                    } else {
                        rgb.extend_from_slice(&[0, 0, 0]);
                    }
                }
            }
            if let Some(dir) = &self.dump {
                self.shots += 1;
                let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
                ppm.extend_from_slice(&rgb);
                let _ = std::fs::write(dir.join(format!("shot{:03}.ppm", self.shots)), ppm);
            }
            Ok(Image { w, h, rgb })
        }
    }
}
