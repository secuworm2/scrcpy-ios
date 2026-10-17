//! Forwards the PC keyboard to the iPhone while the mirror window has focus (`--keyboard`).
//!
//! A low-level keyboard hook sees every key before Windows delivers it. Keys that are forwarded are swallowed so
//! that Windows (and UxPlay's window) do not also act on them; window management shortcuts are left alone
//! (see `keymap::route`). The hook callback only queues the event: a second thread talks to Bluetooth.

use crate::ble::BleMouse;
use crate::keymap::{route, usage, KeyEvent, KeyState, Route};
use crate::pointer::Control;
use std::collections::HashSet;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetForegroundWindow, GetMessageW, GetWindowThreadProcessId, SetWindowsHookExW, HC_ACTION, KBDLLHOOKSTRUCT,
    LLKHF_EXTENDED, LLKHF_INJECTED, MSG, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

enum Msg {
    Key(KeyEvent),
    ReleaseAll,
}

struct Hook {
    pid: u32,
    tx: Mutex<Sender<Msg>>,
    /// Keys whose press was left to Windows: their release must be left to Windows too, or it would see a stuck key.
    passed: Mutex<HashSet<u32>>,
}

static HOOK: OnceLock<Hook> = OnceLock::new();

/// True when the foreground window belongs to the UxPlay process (the mirror window).
fn mirror_has_focus(pid: u32) -> bool {
    // SAFETY: plain queries about the foreground window.
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return false;
        }
        let mut owner = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut owner));
        owner == pid
    }
}

fn is_down(vk: u16) -> bool {
    // SAFETY: plain query of the asynchronous key state.
    unsafe { GetAsyncKeyState(vk as i32) < 0 }
}

unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        if let Some(h) = HOOK.get() {
            // SAFETY: for HC_ACTION, `lparam` points to a KBDLLHOOKSTRUCT that is valid during the call.
            let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
            let msg = wparam.0 as u32;
            let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
            let up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
            let injected = kb.flags.0 & LLKHF_INJECTED.0 != 0;
            if (down || up) && !injected {
                let passed_before = h.passed.lock().map(|mut p| up && p.remove(&kb.vkCode)).unwrap_or(false);
                if !passed_before && mirror_has_focus(h.pid) {
                    let alt = is_down(0x12); // VK_MENU
                    let ctrl = is_down(0x11); // VK_CONTROL
                    match route(kb.vkCode, alt, ctrl) {
                        Route::Forward => {
                            let ev = KeyEvent {
                                vk: kb.vkCode,
                                scan: kb.scanCode,
                                extended: kb.flags.0 & LLKHF_EXTENDED.0 != 0,
                                down,
                            };
                            if let Ok(tx) = h.tx.lock() {
                                let _ = tx.send(Msg::Key(ev));
                            }
                            return LRESULT(1);
                        }
                        Route::System => {
                            if down {
                                if let Ok(mut p) = h.passed.lock() {
                                    p.insert(kb.vkCode);
                                }
                                if let Ok(tx) = h.tx.lock() {
                                    let _ = tx.send(Msg::ReleaseAll); // e.g. the Alt that began Alt+Tab was already sent
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

/// Starts forwarding keys of the window that belongs to process `pid`.
pub fn start(pid: u32, mouse: Arc<BleMouse>, control: Arc<Control>) {
    let (tx, rx) = mpsc::channel();
    if HOOK.set(Hook { pid, tx: Mutex::new(tx), passed: Mutex::new(HashSet::new()) }).is_err() {
        return;
    }

    // The hook lives on a thread with a message loop.
    thread::spawn(|| {
        // SAFETY: installs a global low-level hook whose callback is `hook_proc`; the loop keeps it alive.
        unsafe {
            if SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), None, 0).is_err() {
                eprintln!("scrcpy-ios: could not install the keyboard hook, keyboard input is off");
                return;
            }
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {}
        }
    });

    let debug = std::env::var_os("SCRCPY_IOS_DEBUG_NAV").is_some();
    thread::spawn(move || {
        crate::ble::init_thread();
        let mut state = KeyState::default();
        let release = |state: &mut KeyState| {
            if !state.is_idle() {
                state.clear();
                let _ = mouse.send_key(&state.report());
            }
        };
        loop {
            match rx.recv_timeout(Duration::from_millis(300)) {
                Ok(Msg::Key(ev)) => {
                    if control.is_calibrating() || !mouse.is_connected() {
                        continue;
                    }
                    if ev.vk == crate::keymap::VK_HANGUL {
                        // the Han/Eng key sends Ctrl+Space: iOS switches to the next input language
                        if debug {
                            eprintln!("scrcpy-ios[key]: vk=0x15 -> Ctrl+Space {}", if ev.down { "down" } else { "up" });
                        }
                        let sent = if ev.down {
                            mouse.send_key(&[0x01, 0, 0x2C, 0, 0, 0, 0, 0]).and_then(|_| mouse.send_key(&[0; 8]))
                        } else {
                            Ok(())
                        };
                        if let Err(e) = sent {
                            eprintln!("scrcpy-ios: sending a key failed: {e}");
                        }
                        continue;
                    }
                    let Some(u) = usage(&ev) else {
                        if debug {
                            eprintln!("scrcpy-ios[key]: ignored vk=0x{:02X} scan=0x{:02X} ext={}", ev.vk, ev.scan, ev.extended);
                        }
                        continue;
                    };
                    if debug {
                        eprintln!("scrcpy-ios[key]: vk=0x{:02X} scan=0x{:02X} ext={} -> usage 0x{u:02X} {}", ev.vk, ev.scan, ev.extended, if ev.down { "down" } else { "up" });
                    }
                    if state.apply(u, ev.down) {
                        if let Err(e) = mouse.send_key(&state.report()) {
                            eprintln!("scrcpy-ios: sending a key failed: {e}");
                        }
                    }
                }
                Ok(Msg::ReleaseAll) => release(&mut state),
                Err(RecvTimeoutError::Timeout) => {
                    // focus moved to another window while keys were held: let go of them on the iPhone
                    if !state.is_idle() && !mirror_has_focus(pid) {
                        release(&mut state);
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    });
}
