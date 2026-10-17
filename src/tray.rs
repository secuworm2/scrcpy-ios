//! Tray icon: shows whether the iPhone is connected over Bluetooth and mirroring, pops up notifications, and offers
//! the common actions (paste, calibrate, check this PC, open the log, restart, quit).
//!
//! The icon lives on its own thread with a hidden window that receives the tray messages. Other threads report
//! events with `notify`, which posts to that window.

use std::cell::RefCell;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIIF_WARNING, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu,
    DispatchMessageW, GetCursorPos, GetMessageW, PostMessageW, RegisterClassW, RegisterWindowMessageW,
    SetForegroundWindow, SetTimer, TrackPopupMenu, TranslateMessage, HICON, ICONINFO, MF_GRAYED, MF_SEPARATOR,
    MF_STRING, MSG, TPM_BOTTOMALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, WINDOW_EX_STYLE, WM_APP,
    WM_CONTEXTMENU, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WM_TIMER, WNDCLASSW, WS_OVERLAPPED,
};

const WM_TRAY: u32 = WM_APP + 1;
const WM_NOTIFY_QUEUE: u32 = WM_APP + 2;
const ICON_ID: u32 = 1;
const TIMER_ID: usize = 1;

/// What the icon shows; refreshed every second from the program's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    /// `None` when Bluetooth control is off.
    pub bluetooth: Option<bool>,
    pub mirroring: bool,
    pub calibrating: bool,
}

pub type Action = Arc<dyn Fn() + Send + Sync>;

/// Menu actions; `None` hides the entry.
pub struct Actions {
    pub show_mirror: Option<Action>,
    pub paste: Option<Action>,
    pub calibrate: Option<Action>,
    pub check: Action,
    pub open_log: Option<Action>,
    pub restart: Action,
    pub quit: Action,
}

struct State {
    hwnd: HWND,
    title: String,
    status: Box<dyn Fn() -> Status>,
    actions: Actions,
    last: Option<Status>,
    icon: HICON,
    taskbar_created: u32,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

static TRAY_HWND: AtomicIsize = AtomicIsize::new(0);
static QUEUE: Mutex<Vec<(String, String, bool)>> = Mutex::new(Vec::new());

/// Shows a notification from the tray icon (from any thread); does nothing without a tray.
pub fn notify(title: &str, text: &str) {
    post(title, text, false);
}

/// Like `notify`, with a warning icon.
pub fn warn(title: &str, text: &str) {
    post(title, text, true);
}

fn post(title: &str, text: &str, warning: bool) {
    let hwnd = TRAY_HWND.load(Ordering::SeqCst);
    if hwnd == 0 {
        return;
    }
    if let Ok(mut q) = QUEUE.lock() {
        q.push((title.to_string(), text.to_string(), warning));
    }
    // SAFETY: posting a message to the tray window, which lives until the program ends.
    unsafe {
        let _ = PostMessageW(HWND(hwnd as *mut _), WM_NOTIFY_QUEUE, WPARAM(0), LPARAM(0));
    }
}

/// Removes the icon (call before the program exits, or it lingers until the mouse passes over it).
pub fn remove() {
    let hwnd = TRAY_HWND.swap(0, Ordering::SeqCst);
    if hwnd != 0 {
        let data = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: HWND(hwnd as *mut _),
            uID: ICON_ID,
            ..Default::default()
        };
        // SAFETY: `data` identifies our icon and lives across the call.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &data);
        }
    }
}

fn copy_wide(dst: &mut [u16], s: &str) {
    let n = dst.len() - 1;
    let mut i = 0;
    for u in s.encode_utf16().take(n) {
        dst[i] = u;
        i += 1;
    }
    dst[i] = 0;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// A 32x32 icon: a phone with a status dot of `dot` (RGB).
fn make_icon(dot: [u8; 3]) -> HICON {
    const N: usize = 32;
    let mut px = vec![0u8; N * N * 4]; // BGRA, transparent
    let mut put = |x: usize, y: usize, rgb: [u8; 3]| {
        let i = (y * N + x) * 4;
        px[i] = rgb[2];
        px[i + 1] = rgb[1];
        px[i + 2] = rgb[0];
        px[i + 3] = 255;
    };
    let (left, right, top, bottom) = (8, 23, 2, 29);
    for y in top..=bottom {
        for x in left..=right {
            let edge = x < left + 2 || x > right - 2 || y < top + 2 || y > bottom - 2;
            let corner = (x == left || x == right) && (y == top || y == bottom);
            if corner {
                continue;
            }
            put(x, y, if edge { [235, 235, 235] } else { [45, 50, 60] });
        }
    }
    // the status dot, bottom right, with a dark rim so it shows on light and dark taskbars
    let (cx, cy, r) = (23.0f32, 23.0f32, 7.0f32);
    for y in 14..N {
        for x in 14..N {
            let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt();
            if d <= r - 1.5 {
                put(x, y, dot);
            } else if d <= r {
                put(x, y, [20, 20, 20]);
            }
        }
    }
    let mask = vec![0u8; N * N / 8];
    // SAFETY: the buffers have the sizes the bitmaps need and outlive the calls; the bitmaps are copied into the
    // icon and deleted afterwards.
    unsafe {
        let color = CreateBitmap(N as i32, N as i32, 1, 32, Some(px.as_ptr() as *const _));
        let mono = CreateBitmap(N as i32, N as i32, 1, 1, Some(mask.as_ptr() as *const _));
        let info = ICONINFO { fIcon: BOOL(1), xHotspot: 0, yHotspot: 0, hbmMask: mono, hbmColor: color };
        let icon = CreateIconIndirect(&info).unwrap_or_default();
        let _ = DeleteObject(color);
        let _ = DeleteObject(mono);
        icon
    }
}

fn dot_color(s: &Status) -> [u8; 3] {
    if s.calibrating {
        [60, 140, 255]
    } else if s.mirroring {
        [40, 200, 80]
    } else if s.bluetooth == Some(true) {
        [255, 170, 0]
    } else {
        [150, 150, 150]
    }
}

fn status_lines(s: &Status) -> Vec<String> {
    let mut lines = Vec::new();
    match s.bluetooth {
        Some(true) => lines.push("Bluetooth: connected".to_string()),
        Some(false) => lines.push("Bluetooth: waiting for the iPhone".to_string()),
        None => {}
    }
    lines.push(if s.mirroring { "Mirroring: on" } else { "Mirroring: waiting for the iPhone" }.to_string());
    if s.calibrating {
        lines.push("Calibrating the pointer...".to_string());
    }
    lines
}

fn icon_data(st: &State) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: st.hwnd,
        uID: ICON_ID,
        uCallbackMessage: WM_TRAY,
        hIcon: st.icon,
        ..Default::default()
    }
}

/// Updates icon and tooltip; `add` puts the icon in the tray (first time, or after Explorer restarted).
fn refresh(st: &mut State, add: bool) {
    let now = (st.status)();
    let changed_color = st.last.map(|l| dot_color(&l)) != Some(dot_color(&now));
    if changed_color || add {
        let old = st.icon;
        st.icon = make_icon(dot_color(&now));
        if !old.is_invalid() {
            // SAFETY: the old icon is ours and no longer used after the update below.
            unsafe {
                let _ = DestroyIcon(old);
            }
        }
    }
    if let Some(before) = st.last {
        if before.bluetooth != now.bluetooth {
            match now.bluetooth {
                Some(true) => notify("scrcpy-ios", "iPhone connected over Bluetooth"),
                Some(false) => notify("scrcpy-ios", "iPhone disconnected from Bluetooth; waiting for it to come back"),
                None => {}
            }
        }
    }
    let mut data = icon_data(st);
    data.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE;
    copy_wide(&mut data.szTip, &format!("{}\n{}", st.title, status_lines(&now).join("\n")));
    // SAFETY: `data` describes our icon and lives across the call.
    unsafe {
        let _ = Shell_NotifyIconW(if add { NIM_ADD } else { NIM_MODIFY }, &data);
    }
    st.last = Some(now);
}

fn show_queue(st: &State) {
    let items: Vec<_> = QUEUE.lock().map(|mut q| q.drain(..).collect()).unwrap_or_default();
    for (title, text, warning) in items {
        let mut data = icon_data(st);
        data.uFlags = NIF_INFO;
        data.dwInfoFlags = if warning { NIIF_WARNING } else { NIIF_INFO };
        copy_wide(&mut data.szInfoTitle, &title);
        copy_wide(&mut data.szInfo, &text);
        // SAFETY: as above.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &data);
        }
    }
}

const CMD_SHOW: usize = 10;
const CMD_PASTE: usize = 11;
const CMD_CALIBRATE: usize = 12;
const CMD_CHECK: usize = 13;
const CMD_LOG: usize = 14;
const CMD_RESTART: usize = 15;
const CMD_QUIT: usize = 16;

/// Pops up the menu and returns the chosen action, if any.
fn menu(hwnd: HWND) -> Option<Action> {
    // Collect what the menu needs, then let go of the state: the menu runs a message loop of its own, which calls
    // back into the window procedure (timer ticks).
    let (lines, entries) = STATE.with(|s| {
        let s = s.borrow();
        let st = s.as_ref()?;
        let lines = status_lines(&st.last.unwrap_or(Status { bluetooth: None, mirroring: false, calibrating: false }));
        let a = &st.actions;
        let mut entries: Vec<(usize, &str, Option<Action>)> = Vec::new();
        if let Some(f) = &a.show_mirror {
            entries.push((CMD_SHOW, "Show the mirror window", Some(f.clone())));
        }
        if let Some(f) = &a.paste {
            entries.push((CMD_PASTE, "Paste PC clipboard on the iPhone\tCtrl+V", Some(f.clone())));
        }
        if let Some(f) = &a.calibrate {
            entries.push((CMD_CALIBRATE, "Calibrate pointer", Some(f.clone())));
        }
        entries.push((CMD_CHECK, "Check this PC...", Some(a.check.clone())));
        if let Some(f) = &a.open_log {
            entries.push((CMD_LOG, "Open log", Some(f.clone())));
        }
        entries.push((0, "", None));
        entries.push((CMD_RESTART, "Restart", Some(a.restart.clone())));
        entries.push((CMD_QUIT, "Quit", Some(a.quit.clone())));
        Some((lines, entries.into_iter().map(|(id, t, f)| (id, t.to_string(), f)).collect::<Vec<_>>()))
    })?;
    // SAFETY: standard popup menu sequence on our own window; the menu is destroyed before returning.
    unsafe {
        let m = CreatePopupMenu().ok()?;
        for line in &lines {
            let text = wide(line);
            let _ = AppendMenuW(m, MF_STRING | MF_GRAYED, 0, PCWSTR(text.as_ptr()));
        }
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
        for (id, text, _) in &entries {
            if *id == 0 {
                let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
            } else {
                let t = wide(text);
                let _ = AppendMenuW(m, MF_STRING, *id, PCWSTR(t.as_ptr()));
            }
        }
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd); // or the menu would not close when clicking elsewhere
        let chosen = TrackPopupMenu(m, TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | TPM_RETURNCMD | TPM_NONOTIFY, pt.x, pt.y, 0, hwnd, None);
        let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(m);
        let chosen = chosen.0 as usize;
        entries.into_iter().find(|(id, _, _)| *id == chosen && chosen != 0).and_then(|(_, _, f)| f)
    }
}

/// Runs an action off the tray thread, so a slow one (the PC check) does not freeze the icon.
fn run(action: Action) {
    thread::spawn(move || action());
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_TRAY => {
            let event = (lparam.0 & 0xFFFF) as u32;
            if event == WM_RBUTTONUP || event == WM_CONTEXTMENU {
                if let Some(action) = menu(hwnd) {
                    run(action);
                }
            } else if event == WM_LBUTTONUP {
                let show = STATE.with(|s| s.borrow().as_ref().and_then(|st| st.actions.show_mirror.clone()));
                match show {
                    Some(action) => run(action),
                    None => {
                        if let Some(action) = menu(hwnd) {
                            run(action);
                        }
                    }
                }
            }
            LRESULT(0)
        }
        WM_TIMER => {
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    refresh(st, false);
                }
            });
            LRESULT(0)
        }
        WM_NOTIFY_QUEUE => {
            STATE.with(|s| {
                if let Some(st) = s.borrow().as_ref() {
                    show_queue(st);
                }
            });
            LRESULT(0)
        }
        _ => {
            let readd = STATE.with(|s| s.borrow().as_ref().is_some_and(|st| st.taskbar_created != 0 && msg == st.taskbar_created));
            if readd {
                // Explorer restarted: the tray is empty again
                STATE.with(|s| {
                    if let Some(st) = s.borrow_mut().as_mut() {
                        refresh(st, true);
                    }
                });
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
    }
}

/// Puts the icon in the tray. `title` heads the tooltip; `status` is polled every second (on the tray thread).
pub fn start(title: String, status: impl Fn() -> Status + Send + 'static, actions: Actions) {
    thread::spawn(move || {
        // SAFETY: creates a hidden window owned by this thread and runs its message loop; the state it uses lives
        // in this thread's local storage.
        unsafe {
            let Ok(module) = GetModuleHandleW(None) else { return };
            let class = w!("scrcpy-ios-tray");
            let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: module.into(), lpszClassName: class, ..Default::default() };
            RegisterClassW(&wc);
            let Ok(hwnd) = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                w!("scrcpy-ios"),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                None,
                None,
                module,
                None,
            ) else {
                return;
            };
            let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
            let mut st = State {
                hwnd,
                title,
                status: Box::new(status),
                actions,
                last: None,
                icon: HICON::default(),
                taskbar_created,
            };
            refresh(&mut st, true);
            STATE.with(|s| *s.borrow_mut() = Some(st));
            TRAY_HWND.store(hwnd.0 as isize, Ordering::SeqCst);
            SetTimer(hwnd, TIMER_ID, 1000, None);
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    });
}
