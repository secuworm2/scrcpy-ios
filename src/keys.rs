//! Forwards the PC keyboard to the iPhone while the mirror window has focus (`--keyboard`).
//!
//! A low-level keyboard hook sees every key before Windows delivers it. Keys that are forwarded are swallowed so
//! that Windows (and UxPlay's window) do not also act on them; window management shortcuts are left alone
//! (see `keymap::route`). The hook callback only queues the event: a second thread talks to Bluetooth.
//! Ctrl+V types the PC clipboard on the iPhone (see paste.rs).

use crate::ble::BleMouse;
use crate::keymap::{route, usage, KeyEvent, KeyState, Route};
use crate::paste::Lang;
use crate::pointer::Control;
use std::collections::HashSet;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetForegroundWindow, GetMessageW, GetWindowThreadProcessId, SetWindowsHookExW, HC_ACTION, KBDLLHOOKSTRUCT,
    LLKHF_ALTDOWN, LLKHF_EXTENDED, LLKHF_INJECTED, MSG, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

enum Msg {
    Key(KeyEvent),
    ReleaseAll,
    /// Type the text on the PC clipboard.
    Paste,
}

/// Hold and gap of each typed key while pasting.
const KEY_GAP: Duration = Duration::from_millis(8);
/// Pause after switching the iPhone's input language, before typing on.
const AFTER_SWITCH: Duration = Duration::from_millis(150);
/// Caps Lock, pressed briefly: iOS toggles between the Latin and the other keyboard (English <-> Korean).
/// Ctrl+Space is no use for this: it cycles through every keyboard, the emoji one included (tested on iOS 15.6).
const CAPS_LOCK: [u8; 8] = [0, 0, 0x39, 0, 0, 0, 0, 0];
const USAGE_CAPS_LOCK: u8 = 0x39;
const USAGE_SPACE: u8 = 0x2C;
/// Left and right Ctrl in the modifier byte of a keyboard report.
const REPORT_CTRL: u8 = 0x11;
const VK_V: u32 = 0x56;

const MOD_CTRL: u8 = 0b0000_0011;
#[cfg(test)]
const MOD_SHIFT: u8 = 0b0000_1100;
const MOD_ALT: u8 = 0b0011_0000;

/// Modifier keys held on the PC, as seen by the hook. Windows' own key state (GetAsyncKeyState) cannot be used:
/// a key the hook swallows, as it does with every key sent to the iPhone, never reaches it.
static MODS: AtomicU8 = AtomicU8::new(0);

/// `mods` after the press or release of `vk` (left/right Ctrl, Shift and Alt each have a bit).
fn update_mods(mods: u8, vk: u32, down: bool) -> u8 {
    let bit = match vk {
        0xA2 => 0b0000_0001, // left Ctrl
        0xA3 => 0b0000_0010, // right Ctrl
        0xA0 => 0b0000_0100, // left Shift
        0xA1 => 0b0000_1000, // right Shift
        0xA4 => 0b0001_0000, // left Alt
        0xA5 => 0b0010_0000, // right Alt
        _ => return mods,
    };
    if down {
        mods | bit
    } else {
        mods & !bit
    }
}

/// Lets other parts of the program (the tray menu) ask for a paste.
#[derive(Clone)]
pub struct Keys {
    tx: Sender<Msg>,
}

impl Keys {
    pub fn paste_clipboard(&self) {
        let _ = self.tx.send(Msg::Paste);
    }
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
                // the modifiers held before this key, then this key's own effect on them
                let mods = MODS.load(Ordering::SeqCst);
                MODS.store(update_mods(mods, kb.vkCode, down), Ordering::SeqCst);
                let passed_before = h.passed.lock().map(|mut p| up && p.remove(&kb.vkCode)).unwrap_or(false);
                if !passed_before && mirror_has_focus(h.pid) {
                    let alt = mods & MOD_ALT != 0 || kb.flags.0 & LLKHF_ALTDOWN.0 != 0;
                    let ctrl = mods & MOD_CTRL != 0;
                    match route(kb.vkCode, alt, ctrl) {
                        // Ctrl+V (also with Shift) pastes the PC clipboard: on iOS Ctrl+V does nothing (paste is Cmd+V)
                        Route::Forward if down && kb.vkCode == VK_V && ctrl && !alt => {
                            if let Ok(tx) = h.tx.lock() {
                                let _ = tx.send(Msg::Paste);
                            }
                            return LRESULT(1);
                        }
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

fn tap(mouse: &BleMouse, report: [u8; 8]) -> Result<(), String> {
    mouse.send_key(&report)?;
    thread::sleep(KEY_GAP);
    mouse.send_key(&[0; 8])?;
    thread::sleep(KEY_GAP);
    Ok(())
}

/// Types `text` on the iPhone. `korean` is what its input language is believed to be (`None`: not known) and is
/// kept up to date; when it is not known, the iPhone is assumed to be in the language the text starts with.
fn type_text(mouse: &BleMouse, text: &str, korean: &mut Option<bool>) -> Result<(), String> {
    let (strokes, skipped) = crate::paste::strokes(text);
    if skipped > 0 {
        eprintln!("scrcpy-ios: pasting: {skipped} characters cannot be typed (emoji, other scripts) and were left out");
    }
    for s in strokes {
        let want = match s.lang {
            Lang::Hangul => Some(true),
            Lang::Latin => Some(false),
            Lang::Any => None,
        };
        if let Some(want) = want {
            match *korean {
                Some(k) if k == want => {}
                Some(_) => {
                    tap(mouse, CAPS_LOCK)?;
                    thread::sleep(AFTER_SWITCH);
                    *korean = Some(want);
                }
                None => *korean = Some(want),
            }
        }
        tap(mouse, [if s.shift { 0x02 } else { 0 }, 0, s.usage, 0, 0, 0, 0, 0])?;
    }
    Ok(())
}

/// Starts forwarding keys of the window that belongs to process `pid`.
pub fn start(pid: u32, mouse: Arc<BleMouse>, control: Arc<Control>) -> Option<Keys> {
    let (tx, rx) = mpsc::channel();
    let handle = Keys { tx: tx.clone() };
    if HOOK.set(Hook { pid, tx: Mutex::new(tx), passed: Mutex::new(HashSet::new()) }).is_err() {
        return None;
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
        // the iPhone's input language as far as this program can tell: Han/Eng, Caps Lock and pastes toggle it
        // (the iPhone does not report it, not even through the keyboard LEDs)
        let mut korean: Option<bool> = None;
        let mut hangul_held = false;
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
                        // the Han/Eng key is a brief Caps Lock: Korean <-> English (once per press, not on repeat)
                        let press = ev.down && !hangul_held;
                        hangul_held = ev.down;
                        if !press {
                            continue;
                        }
                        if debug {
                            eprintln!("scrcpy-ios[key]: vk=0x15 -> Caps Lock (input language believed korean={korean:?} before)");
                        }
                        korean = korean.map(|k| !k);
                        if let Err(e) = tap(&mouse, CAPS_LOCK) {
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
                    if ev.down && !state.report()[2..].contains(&u) {
                        if u == USAGE_CAPS_LOCK {
                            korean = korean.map(|k| !k);
                        } else if u == USAGE_SPACE && state.report()[0] & REPORT_CTRL != 0 {
                            // Ctrl+Space cycles through all keyboards: where it lands is not known
                            korean = None;
                        }
                    }
                    if state.apply(u, ev.down) {
                        if let Err(e) = mouse.send_key(&state.report()) {
                            eprintln!("scrcpy-ios: sending a key failed: {e}");
                        }
                    }
                }
                Ok(Msg::ReleaseAll) => release(&mut state),
                Ok(Msg::Paste) => {
                    if control.is_calibrating() || !mouse.is_connected() {
                        eprintln!("scrcpy-ios: cannot paste: the iPhone is not connected over Bluetooth");
                        continue;
                    }
                    release(&mut state);
                    match crate::paste::clipboard_text() {
                        Some(text) if !text.is_empty() => {
                            if debug {
                                eprintln!("scrcpy-ios[key]: pasting {} characters, input believed korean={korean:?}", text.chars().count());
                            }
                            if let Err(e) = type_text(&mouse, &text, &mut korean) {
                                eprintln!("scrcpy-ios: pasting failed: {e}");
                            }
                        }
                        _ => println!("scrcpy-ios: the clipboard has no text to paste"),
                    }
                }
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
    Some(handle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modifiers_are_tracked_per_side() {
        let mut m = 0;
        m = update_mods(m, 0xA2, true); // left Ctrl down
        m = update_mods(m, 0xA1, true); // right Shift down
        assert!(m & MOD_CTRL != 0 && m & MOD_SHIFT != 0 && m & MOD_ALT == 0);
        m = update_mods(m, 0x56, true); // V does not change them
        m = update_mods(m, 0xA2, false);
        assert!(m & MOD_CTRL == 0 && m & MOD_SHIFT != 0);
        m = update_mods(m, 0xA3, true); // right Ctrl
        m = update_mods(m, 0xA2, false); // releasing the left one keeps the right one
        assert!(m & MOD_CTRL != 0);
    }
}
