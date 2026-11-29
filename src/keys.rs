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
/// Pastes longer than this many key strokes say how to stop them.
const LONG_PASTE: usize = 200;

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

/// Virtual key and scan code (with the extended flag) of each modifier bit in `MODS`.
const MOD_KEYS: [(u8, u32, u16, bool); 6] = [
    (0b0000_0001, 0xA2, 0x1D, false), // left Ctrl
    (0b0000_0010, 0xA3, 0x1D, true),  // right Ctrl
    (0b0000_0100, 0xA0, 0x2A, false), // left Shift
    (0b0000_1000, 0xA1, 0x36, false), // right Shift
    (0b0001_0000, 0xA4, 0x38, false), // left Alt
    (0b0010_0000, 0xA5, 0x38, true),  // right Alt
];

/// What the hook does with one key event.
#[derive(Debug, PartialEq)]
enum Decision {
    /// Leave it to Windows.
    Pass,
    /// Send it to the iPhone and hide it from Windows.
    Forward,
    /// Ctrl+V: type the PC clipboard on the iPhone.
    Paste,
    /// A window management shortcut (Alt+Tab, ...) pressed in the mirror window: Windows gets it. `inject` are the
    /// modifiers held for it that went to the iPhone, so Windows never saw them go down: they have to be pressed
    /// for Windows before the key, or it would see a plain Tab.
    System { inject: Vec<u32> },
}

/// Decides what happens to a key event. `passed` holds the keys whose press went to Windows: their repeats and
/// release go there too, wherever the focus is by then, or Windows would be left with a key it believes is held
/// (for example the Alt of an Alt+Tab that switched to the mirror window).
fn decide(passed: &mut HashSet<u32>, mods: u8, vk: u32, down: bool, alt_flag: bool, focused: bool) -> Decision {
    if passed.contains(&vk) {
        if !down {
            passed.remove(&vk);
        }
        return Decision::Pass;
    }
    if !focused {
        if down {
            passed.insert(vk);
        }
        return Decision::Pass;
    }
    let alt = mods & MOD_ALT != 0 || alt_flag;
    let ctrl = mods & MOD_CTRL != 0;
    match route(vk, alt, ctrl) {
        // Ctrl+V (also with Shift) pastes the PC clipboard: on iOS Ctrl+V does nothing (paste is Cmd+V)
        Route::Forward if down && vk == VK_V && ctrl && !alt => Decision::Paste,
        Route::Forward => Decision::Forward,
        Route::System if down => {
            passed.insert(vk);
            let inject: Vec<u32> = MOD_KEYS
                .iter()
                .filter(|&&(bit, mvk, _, _)| mods & bit != 0 && !passed.contains(&mvk))
                .map(|&(_, mvk, _, _)| mvk)
                .collect();
            passed.extend(inject.iter().copied());
            Decision::System { inject }
        }
        // the release of a shortcut key whose press went elsewhere (handled above): nothing to undo
        Route::System => Decision::Pass,
    }
}

/// Presses `modifiers` and then the key `vk` for Windows, as injected input (which the hook lets through).
fn inject_shortcut(modifiers: &[u32], vk: u32, scan: u32, extended: bool) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY, VIRTUAL_KEY,
    };
    let key = |vk: u32, scan: u16, extended: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk as u16),
                wScan: scan,
                dwFlags: if extended { KEYEVENTF_EXTENDEDKEY } else { KEYBD_EVENT_FLAGS(0) },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    let mut inputs: Vec<INPUT> = modifiers
        .iter()
        .filter_map(|m| MOD_KEYS.iter().find(|k| k.1 == *m))
        .map(|&(_, mvk, mscan, mext)| key(mvk, mscan, mext))
        .collect();
    inputs.push(key(vk, scan as u16, extended));
    // SAFETY: `inputs` is a valid slice of keyboard INPUTs for the duration of the call.
    unsafe {
        SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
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
    /// Keys whose press was left to Windows (see `decide`).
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
                let extended = kb.flags.0 & LLKHF_EXTENDED.0 != 0;
                let alt_flag = kb.flags.0 & LLKHF_ALTDOWN.0 != 0;
                let decision = match h.passed.lock() {
                    Ok(mut p) => decide(&mut p, mods, kb.vkCode, down, alt_flag, mirror_has_focus(h.pid)),
                    Err(_) => Decision::Pass,
                };
                match decision {
                    Decision::Pass => {}
                    Decision::Paste => {
                        if let Ok(tx) = h.tx.lock() {
                            let _ = tx.send(Msg::Paste);
                        }
                        return LRESULT(1);
                    }
                    Decision::Forward => {
                        let ev = KeyEvent { vk: kb.vkCode, scan: kb.scanCode, extended, down };
                        if let Ok(tx) = h.tx.lock() {
                            let _ = tx.send(Msg::Key(ev));
                        }
                        return LRESULT(1);
                    }
                    Decision::System { inject } => {
                        if let Ok(tx) = h.tx.lock() {
                            let _ = tx.send(Msg::ReleaseAll); // e.g. the Alt that began Alt+Tab was already sent
                        }
                        if !inject.is_empty() {
                            // Injected input is queued behind this event, so this key is swallowed and pressed
                            // again after the modifiers. Its physical release and theirs then go to Windows.
                            inject_shortcut(&inject, kb.vkCode, kb.scanCode, extended);
                            return LRESULT(1);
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
/// `stop` is asked before every stroke; when it says so, typing ends there.
fn type_text(mouse: &BleMouse, text: &str, korean: &mut Option<bool>, stop: &mut dyn FnMut() -> bool) -> Result<(), String> {
    let (strokes, skipped) = crate::paste::strokes(text);
    if skipped > 0 {
        eprintln!("scrcpy-ios: pasting: {skipped} characters cannot be typed (emoji, other scripts) and were left out");
    }
    if strokes.len() > LONG_PASTE {
        println!("scrcpy-ios: typing {} keys on the iPhone; press any key to stop", strokes.len());
    }
    for s in strokes {
        if stop() {
            println!("scrcpy-ios: pasting stopped");
            break;
        }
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
                            // a key pressed meanwhile (in the mirror window) stops the paste
                            let mut stop = || matches!(rx.try_recv(), Ok(Msg::Key(KeyEvent { down: true, .. })));
                            if let Err(e) = type_text(&mouse, &text, &mut korean, &mut stop) {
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

    const LALT: u32 = 0xA4;
    const LCTRL: u32 = 0xA2;
    const TAB: u32 = 0x09;
    const ESC: u32 = 0x1B;
    const ALT: u8 = 0b0001_0000;

    #[test]
    fn alt_tab_in_the_mirror_window_presses_alt_for_windows_first() {
        let mut passed = HashSet::new();
        // Alt goes to the iPhone, so Windows does not know it is held ...
        assert_eq!(decide(&mut passed, 0, LALT, true, false, true), Decision::Forward);
        // ... and has to be pressed for Windows with the Tab
        assert_eq!(decide(&mut passed, ALT, TAB, true, false, true), Decision::System { inject: vec![LALT] });
        // the rest of the shortcut is Windows' own: Tab and Alt releases, more Tabs, wherever the focus is
        assert_eq!(decide(&mut passed, ALT, TAB, false, false, true), Decision::Pass);
        assert_eq!(decide(&mut passed, ALT, TAB, true, false, false), Decision::Pass);
        assert_eq!(decide(&mut passed, ALT, TAB, false, false, false), Decision::Pass);
        assert_eq!(decide(&mut passed, ALT, LALT, false, false, true), Decision::Pass);
        assert!(passed.is_empty());
    }

    #[test]
    fn a_key_pressed_elsewhere_is_released_to_windows_in_the_mirror_window() {
        let mut passed = HashSet::new();
        // Alt+Tab from another window into the mirror window
        assert_eq!(decide(&mut passed, 0, LALT, true, false, false), Decision::Pass);
        assert_eq!(decide(&mut passed, ALT, TAB, true, true, false), Decision::Pass);
        assert_eq!(decide(&mut passed, ALT, TAB, false, true, true), Decision::Pass);
        // the mirror window has focus now, but Windows saw Alt go down, so it must see it go up
        assert_eq!(decide(&mut passed, ALT, LALT, true, true, true), Decision::Pass); // key repeat
        assert_eq!(decide(&mut passed, ALT, LALT, false, true, true), Decision::Pass);
        assert!(passed.is_empty());
        // from then on keys go to the iPhone again
        assert_eq!(decide(&mut passed, 0, 0x41, true, false, true), Decision::Forward);
    }

    #[test]
    fn modifiers_already_known_to_windows_are_not_pressed_again() {
        let mut passed = HashSet::new();
        decide(&mut passed, 0, LALT, true, false, false); // Alt pressed in another window
        assert_eq!(decide(&mut passed, ALT, TAB, true, false, true), Decision::System { inject: vec![] });
    }

    #[test]
    fn ctrl_esc_and_ctrl_v() {
        let mut passed = HashSet::new();
        assert_eq!(decide(&mut passed, 0, LCTRL, true, false, true), Decision::Forward);
        assert_eq!(decide(&mut passed, 0b1, VK_V, true, false, true), Decision::Paste);
        assert_eq!(decide(&mut passed, 0b1, VK_V, false, false, true), Decision::Forward);
        assert_eq!(decide(&mut passed, 0b1, ESC, true, false, true), Decision::System { inject: vec![LCTRL] });
    }
}
