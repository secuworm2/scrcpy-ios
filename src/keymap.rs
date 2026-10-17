//! PC keyboard keys -> USB HID keyboard usages, and the 8-byte HID keyboard input report.
//!
//! Keys are mapped by physical position (scan code), like a real keyboard: the iPhone applies its own layout and
//! input method, so with a Korean keyboard added on the iPhone the keys type Hangul the usual two-set way.

/// A key event as the Windows keyboard hook sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KeyEvent {
    pub vk: u32,
    pub scan: u32,
    pub extended: bool,
    pub down: bool,
}

pub const VK_HANGUL: u32 = 0x15;
pub const VK_HANJA: u32 = 0x19;

/// HID usage for `ev` (Keyboard/Keypad usage page 0x07), or `None` for keys the iPhone has no use for.
pub fn usage(ev: &KeyEvent) -> Option<u8> {
    // The Hangul / Hanja keys have no stable scan code across keyboards: use the virtual key.
    match ev.vk {
        VK_HANGUL => return Some(0x90), // Lang1 (keys.rs sends a brief Caps Lock for it instead, which iOS understands)
        VK_HANJA => return Some(0x91),  // Lang2
        _ => {}
    }
    let s = ev.scan as u8;
    if ev.extended {
        return Some(match s {
            0x1C => 0x58, // keypad Enter
            0x1D => 0xE4, // right Ctrl
            0x35 => 0x54, // keypad /
            0x37 => 0x46, // Print Screen
            0x38 => 0xE6, // right Alt
            0x47 => 0x4A, // Home
            0x48 => 0x52, // Up
            0x49 => 0x4B, // Page Up
            0x4B => 0x50, // Left
            0x4D => 0x4F, // Right
            0x4F => 0x4D, // End
            0x50 => 0x51, // Down
            0x51 => 0x4E, // Page Down
            0x52 => 0x49, // Insert
            0x53 => 0x4C, // Delete
            0x5B => 0xE3, // left Windows (Cmd on the iPhone)
            0x5C => 0xE7, // right Windows
            0x5D => 0x65, // Menu
            _ => return None,
        });
    }
    Some(match s {
        0x01 => 0x29, // Esc
        0x02..=0x0A => 0x1E + (s - 0x02), // 1..9
        0x0B => 0x27, // 0
        0x0C => 0x2D, // -
        0x0D => 0x2E, // =
        0x0E => 0x2A, // Backspace
        0x0F => 0x2B, // Tab
        0x10 => 0x14, // q
        0x11 => 0x1A, // w
        0x12 => 0x08, // e
        0x13 => 0x15, // r
        0x14 => 0x17, // t
        0x15 => 0x1C, // y
        0x16 => 0x18, // u
        0x17 => 0x0C, // i
        0x18 => 0x12, // o
        0x19 => 0x13, // p
        0x1A => 0x2F, // [
        0x1B => 0x30, // ]
        0x1C => 0x28, // Enter
        0x1D => 0xE0, // left Ctrl
        0x1E => 0x04, // a
        0x1F => 0x16, // s
        0x20 => 0x07, // d
        0x21 => 0x09, // f
        0x22 => 0x0A, // g
        0x23 => 0x0B, // h
        0x24 => 0x0D, // j
        0x25 => 0x0E, // k
        0x26 => 0x0F, // l
        0x27 => 0x33, // ;
        0x28 => 0x34, // '
        0x29 => 0x35, // `
        0x2A => 0xE1, // left Shift
        0x2B => 0x31, // backslash
        0x2C => 0x1D, // z
        0x2D => 0x1B, // x
        0x2E => 0x06, // c
        0x2F => 0x19, // v
        0x30 => 0x05, // b
        0x31 => 0x11, // n
        0x32 => 0x10, // m
        0x33 => 0x36, // ,
        0x34 => 0x37, // .
        0x35 => 0x38, // /
        0x36 => 0xE5, // right Shift
        0x37 => 0x55, // keypad *
        0x38 => 0xE2, // left Alt (Option on the iPhone)
        0x39 => 0x2C, // Space
        0x3A => 0x39, // Caps Lock
        0x3B..=0x44 => 0x3A + (s - 0x3B), // F1..F10
        0x45 => 0x53, // Num Lock
        0x46 => 0x47, // Scroll Lock
        0x47 => 0x5F, // keypad 7
        0x48 => 0x60, // keypad 8
        0x49 => 0x61, // keypad 9
        0x4A => 0x56, // keypad -
        0x4B => 0x5C, // keypad 4
        0x4C => 0x5D, // keypad 5
        0x4D => 0x5E, // keypad 6
        0x4E => 0x57, // keypad +
        0x4F => 0x59, // keypad 1
        0x50 => 0x5A, // keypad 2
        0x51 => 0x5B, // keypad 3
        0x52 => 0x62, // keypad 0
        0x53 => 0x63, // keypad .
        0x56 => 0x64, // the extra key of ISO keyboards
        0x57 => 0x44, // F11
        0x58 => 0x45, // F12
        _ => return None,
    })
}

/// What to do with a key press while the mirror window has focus.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Route {
    /// Send it to the iPhone and hide it from Windows.
    Forward,
    /// Leave it to Windows: window switching, closing, fullscreen and the Start menu must keep working.
    System,
}

pub fn route(vk: u32, alt: bool, ctrl: bool) -> Route {
    const TAB: u32 = 0x09;
    const RETURN: u32 = 0x0D;
    const ESCAPE: u32 = 0x1B;
    const F4: u32 = 0x73;
    const LWIN: u32 = 0x5B;
    const RWIN: u32 = 0x5C;
    match vk {
        LWIN | RWIN => Route::System,
        TAB | RETURN | ESCAPE | F4 if alt => Route::System, // Alt+Tab, Alt+Enter (fullscreen), Alt+Esc, Alt+F4
        ESCAPE if ctrl => Route::System,                     // Ctrl+Esc, Ctrl+Shift+Esc
        _ => Route::Forward,
    }
}

/// Which keys the iPhone currently believes are held, as a boot-protocol keyboard report.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct KeyState {
    modifiers: u8,
    keys: Vec<u8>,
}

impl KeyState {
    /// Applies a press or release. Returns true when the report changed.
    pub fn apply(&mut self, usage: u8, down: bool) -> bool {
        let before = self.clone();
        if (0xE0..=0xE7).contains(&usage) {
            let bit = 1u8 << (usage - 0xE0);
            if down {
                self.modifiers |= bit;
            } else {
                self.modifiers &= !bit;
            }
        } else if down {
            if !self.keys.contains(&usage) && self.keys.len() < 6 {
                self.keys.push(usage);
            }
        } else {
            self.keys.retain(|&k| k != usage);
        }
        *self != before
    }

    pub fn is_idle(&self) -> bool {
        self.modifiers == 0 && self.keys.is_empty()
    }

    pub fn clear(&mut self) {
        *self = KeyState::default();
    }

    /// [modifiers, reserved, key1..key6]
    pub fn report(&self) -> [u8; 8] {
        let mut r = [0u8; 8];
        r[0] = self.modifiers;
        for (i, k) in self.keys.iter().take(6).enumerate() {
            r[2 + i] = *k;
        }
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(scan: u32, extended: bool) -> KeyEvent {
        KeyEvent { vk: 0, scan, extended, down: true }
    }

    #[test]
    fn letters_digits_and_punctuation() {
        assert_eq!(usage(&key(0x1E, false)), Some(0x04)); // a
        assert_eq!(usage(&key(0x2C, false)), Some(0x1D)); // z
        assert_eq!(usage(&key(0x32, false)), Some(0x10)); // m
        assert_eq!(usage(&key(0x02, false)), Some(0x1E)); // 1
        assert_eq!(usage(&key(0x0A, false)), Some(0x26)); // 9
        assert_eq!(usage(&key(0x0B, false)), Some(0x27)); // 0
        assert_eq!(usage(&key(0x39, false)), Some(0x2C)); // space
        assert_eq!(usage(&key(0x1C, false)), Some(0x28)); // enter
        assert_eq!(usage(&key(0x3B, false)), Some(0x3A)); // F1
        assert_eq!(usage(&key(0x44, false)), Some(0x43)); // F10
    }

    #[test]
    fn every_letter_has_a_distinct_usage_in_a_to_z() {
        // the three letter rows of the scan code table
        let scans: Vec<u32> = (0x10..=0x19).chain(0x1E..=0x26).chain(0x2C..=0x32).collect();
        let mut usages: Vec<u8> = scans.iter().map(|&s| usage(&key(s, false)).unwrap()).collect();
        usages.sort();
        assert_eq!(usages, (0x04..=0x1D).collect::<Vec<u8>>());
    }

    #[test]
    fn extended_keys_differ_from_the_keypad() {
        assert_eq!(usage(&key(0x48, true)), Some(0x52)); // arrow up
        assert_eq!(usage(&key(0x48, false)), Some(0x60)); // keypad 8
        assert_eq!(usage(&key(0x53, true)), Some(0x4C)); // delete
        assert_eq!(usage(&key(0x1D, true)), Some(0xE4)); // right ctrl
    }

    #[test]
    fn hangul_and_hanja_are_mapped_by_virtual_key() {
        let ev = KeyEvent { vk: VK_HANGUL, scan: 0xF2, extended: false, down: true };
        assert_eq!(usage(&ev), Some(0x90));
        assert_eq!(usage(&KeyEvent { vk: VK_HANJA, scan: 0xF1, extended: false, down: true }), Some(0x91));
    }

    #[test]
    fn unknown_keys_are_ignored() {
        assert_eq!(usage(&key(0x7F, false)), None);
        assert_eq!(usage(&key(0x7F, true)), None);
    }

    #[test]
    fn report_tracks_modifiers_and_up_to_six_keys() {
        let mut s = KeyState::default();
        assert!(s.is_idle());
        assert!(s.apply(0xE1, true)); // shift
        assert!(s.apply(0x04, true)); // a
        assert_eq!(s.report(), [0x02, 0, 0x04, 0, 0, 0, 0, 0]);
        assert!(!s.apply(0x04, true), "key repeat does not change the report");
        assert!(s.apply(0x05, true));
        assert_eq!(s.report(), [0x02, 0, 0x04, 0x05, 0, 0, 0, 0]);
        assert!(s.apply(0x04, false));
        assert_eq!(s.report(), [0x02, 0, 0x05, 0, 0, 0, 0, 0]);
        assert!(s.apply(0xE1, false));
        assert!(s.apply(0x05, false));
        assert!(s.is_idle());
        assert_eq!(s.report(), [0; 8]);
    }

    #[test]
    fn a_seventh_key_is_ignored() {
        let mut s = KeyState::default();
        for u in 0x04..0x0B {
            s.apply(u, true);
        }
        assert_eq!(s.report()[2..], [0x04, 0x05, 0x06, 0x07, 0x08, 0x09]);
    }

    #[test]
    fn window_management_shortcuts_stay_with_windows() {
        assert_eq!(route(0x41, false, false), Route::Forward); // a
        assert_eq!(route(0x41, false, true), Route::Forward); // Ctrl+A goes to the iPhone
        assert_eq!(route(0x20, false, false), Route::Forward); // space
        assert_eq!(route(0x09, true, false), Route::System); // Alt+Tab
        assert_eq!(route(0x0D, true, false), Route::System); // Alt+Enter
        assert_eq!(route(0x73, true, false), Route::System); // Alt+F4
        assert_eq!(route(0x1B, false, true), Route::System); // Ctrl+Esc
        assert_eq!(route(0x5B, false, false), Route::System); // Windows key
        assert_eq!(route(0x09, false, false), Route::Forward); // Tab alone is typed
        assert_eq!(route(0x1B, false, false), Route::Forward); // Esc alone is typed
    }

    #[test]
    fn clear_releases_everything() {
        let mut s = KeyState::default();
        s.apply(0xE0, true);
        s.apply(0x06, true);
        s.clear();
        assert!(s.is_idle());
    }
}
