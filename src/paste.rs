//! Typing text from the PC clipboard on the iPhone through the Bluetooth keyboard.
//!
//! Text becomes key strokes of a US keyboard. Hangul is typed the way a person types it on the iPhone's Korean
//! hardware keyboard (two-set / dubeolsik): each syllable is split into its letters, compound vowels and final
//! consonant clusters into their parts, and the iPhone's Korean input composes them again. Latin letters need the
//! iPhone's English input and Hangul the Korean one; digits, spaces and punctuation are the same in both.

/// Which iPhone input language a stroke needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Latin,
    Hangul,
    Any,
}

/// One key press: HID usage (Keyboard page), with or without Shift.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stroke {
    pub usage: u8,
    pub shift: bool,
    pub lang: Lang,
}

/// Usage of a lowercase Latin letter.
fn letter(c: u8) -> u8 {
    0x04 + (c - b'a')
}

/// US keyboard stroke for a printable ASCII character, tab or newline.
fn ascii(c: char) -> Option<Stroke> {
    let any = |usage, shift| Some(Stroke { usage, shift, lang: Lang::Any });
    match c {
        'a'..='z' => Some(Stroke { usage: letter(c as u8), shift: false, lang: Lang::Latin }),
        'A'..='Z' => Some(Stroke { usage: letter(c.to_ascii_lowercase() as u8), shift: true, lang: Lang::Latin }),
        '1'..='9' => any(0x1E + (c as u8 - b'1'), false),
        '0' => any(0x27, false),
        '!' => any(0x1E, true),
        '@' => any(0x1F, true),
        '#' => any(0x20, true),
        '$' => any(0x21, true),
        '%' => any(0x22, true),
        '^' => any(0x23, true),
        '&' => any(0x24, true),
        '*' => any(0x25, true),
        '(' => any(0x26, true),
        ')' => any(0x27, true),
        '\n' => any(0x28, false),
        '\t' => any(0x2B, false),
        ' ' => any(0x2C, false),
        '-' => any(0x2D, false),
        '_' => any(0x2D, true),
        '=' => any(0x2E, false),
        '+' => any(0x2E, true),
        '[' => any(0x2F, false),
        '{' => any(0x2F, true),
        ']' => any(0x30, false),
        '}' => any(0x30, true),
        '\\' => any(0x31, false),
        '|' => any(0x31, true),
        ';' => any(0x33, false),
        ':' => any(0x33, true),
        '\'' => any(0x34, false),
        '"' => any(0x34, true),
        '`' => any(0x35, false),
        '~' => any(0x35, true),
        ',' => any(0x36, false),
        '<' => any(0x36, true),
        '.' => any(0x37, false),
        '>' => any(0x37, true),
        '/' => any(0x38, false),
        '?' => any(0x38, true),
        _ => None,
    }
}

/// Two-set key of a single Hangul letter (compatibility jamo), as the US key it sits on and whether Shift is held.
fn jamo_key(j: char) -> Option<(u8, bool)> {
    Some(match j {
        'ㄱ' => (b'r', false),
        'ㄲ' => (b'r', true),
        'ㄴ' => (b's', false),
        'ㄷ' => (b'e', false),
        'ㄸ' => (b'e', true),
        'ㄹ' => (b'f', false),
        'ㅁ' => (b'a', false),
        'ㅂ' => (b'q', false),
        'ㅃ' => (b'q', true),
        'ㅅ' => (b't', false),
        'ㅆ' => (b't', true),
        'ㅇ' => (b'd', false),
        'ㅈ' => (b'w', false),
        'ㅉ' => (b'w', true),
        'ㅊ' => (b'c', false),
        'ㅋ' => (b'z', false),
        'ㅌ' => (b'x', false),
        'ㅍ' => (b'v', false),
        'ㅎ' => (b'g', false),
        'ㅏ' => (b'k', false),
        'ㅐ' => (b'o', false),
        'ㅑ' => (b'i', false),
        'ㅒ' => (b'o', true),
        'ㅓ' => (b'j', false),
        'ㅔ' => (b'p', false),
        'ㅕ' => (b'u', false),
        'ㅖ' => (b'p', true),
        'ㅗ' => (b'h', false),
        'ㅛ' => (b'y', false),
        'ㅜ' => (b'n', false),
        'ㅠ' => (b'b', false),
        'ㅡ' => (b'm', false),
        'ㅣ' => (b'l', false),
        _ => return None,
    })
}

/// A compound vowel or final consonant cluster as the letters typed for it.
fn split_compound(j: char) -> &'static [char] {
    match j {
        'ㅘ' => &['ㅗ', 'ㅏ'],
        'ㅙ' => &['ㅗ', 'ㅐ'],
        'ㅚ' => &['ㅗ', 'ㅣ'],
        'ㅝ' => &['ㅜ', 'ㅓ'],
        'ㅞ' => &['ㅜ', 'ㅔ'],
        'ㅟ' => &['ㅜ', 'ㅣ'],
        'ㅢ' => &['ㅡ', 'ㅣ'],
        'ㄳ' => &['ㄱ', 'ㅅ'],
        'ㄵ' => &['ㄴ', 'ㅈ'],
        'ㄶ' => &['ㄴ', 'ㅎ'],
        'ㄺ' => &['ㄹ', 'ㄱ'],
        'ㄻ' => &['ㄹ', 'ㅁ'],
        'ㄼ' => &['ㄹ', 'ㅂ'],
        'ㄽ' => &['ㄹ', 'ㅅ'],
        'ㄾ' => &['ㄹ', 'ㅌ'],
        'ㄿ' => &['ㄹ', 'ㅍ'],
        'ㅀ' => &['ㄹ', 'ㅎ'],
        'ㅄ' => &['ㅂ', 'ㅅ'],
        _ => &[],
    }
}

const INITIALS: [char; 19] =
    ['ㄱ', 'ㄲ', 'ㄴ', 'ㄷ', 'ㄸ', 'ㄹ', 'ㅁ', 'ㅂ', 'ㅃ', 'ㅅ', 'ㅆ', 'ㅇ', 'ㅈ', 'ㅉ', 'ㅊ', 'ㅋ', 'ㅌ', 'ㅍ', 'ㅎ'];
const MEDIALS: [char; 21] = [
    'ㅏ', 'ㅐ', 'ㅑ', 'ㅒ', 'ㅓ', 'ㅔ', 'ㅕ', 'ㅖ', 'ㅗ', 'ㅘ', 'ㅙ', 'ㅚ', 'ㅛ', 'ㅜ', 'ㅝ', 'ㅞ', 'ㅟ', 'ㅠ', 'ㅡ', 'ㅢ', 'ㅣ',
];
const FINALS: [Option<char>; 28] = [
    None,
    Some('ㄱ'),
    Some('ㄲ'),
    Some('ㄳ'),
    Some('ㄴ'),
    Some('ㄵ'),
    Some('ㄶ'),
    Some('ㄷ'),
    Some('ㄹ'),
    Some('ㄺ'),
    Some('ㄻ'),
    Some('ㄼ'),
    Some('ㄽ'),
    Some('ㄾ'),
    Some('ㄿ'),
    Some('ㅀ'),
    Some('ㅁ'),
    Some('ㅂ'),
    Some('ㅄ'),
    Some('ㅅ'),
    Some('ㅆ'),
    Some('ㅇ'),
    Some('ㅈ'),
    Some('ㅊ'),
    Some('ㅋ'),
    Some('ㅌ'),
    Some('ㅍ'),
    Some('ㅎ'),
];

/// The letters of a Hangul syllable or single letter, compounds already split; `None` for anything else.
fn hangul_letters(c: char) -> Option<Vec<char>> {
    let code = c as u32;
    let mut letters = Vec::new();
    let mut push = |j: char| match split_compound(j) {
        [] => letters.push(j),
        parts => letters.extend_from_slice(parts),
    };
    if (0xAC00..=0xD7A3).contains(&code) {
        let i = code - 0xAC00;
        push(INITIALS[(i / 588) as usize]);
        push(MEDIALS[((i % 588) / 28) as usize]);
        if let Some(f) = FINALS[(i % 28) as usize] {
            push(f);
        }
    } else if (0x3131..=0x3163).contains(&code) {
        push(c);
    } else {
        return None;
    }
    Some(letters)
}

/// The strokes that type `text`, and how many characters had to be left out (emoji, other scripts ...).
/// A Windows line break (CR LF) is one Enter.
pub fn strokes(text: &str) -> (Vec<Stroke>, usize) {
    let mut out = Vec::new();
    let mut skipped = 0;
    for c in text.chars() {
        if c == '\r' {
            continue;
        }
        if let Some(s) = ascii(c) {
            out.push(s);
        } else if let Some(letters) = hangul_letters(c) {
            for j in letters {
                if let Some((key, shift)) = jamo_key(j) {
                    out.push(Stroke { usage: letter(key), shift, lang: Lang::Hangul });
                }
            }
        } else {
            skipped += 1;
        }
    }
    (out, skipped)
}

/// Text on the Windows clipboard, if there is any.
#[cfg(windows)]
pub fn clipboard_text() -> Option<String> {
    use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND};
    use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
    use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
    const CF_UNICODETEXT: u32 = 13;
    // SAFETY: the clipboard is opened and closed around the read; the locked memory is a NUL-terminated UTF-16
    // string owned by the clipboard and only read while locked.
    unsafe {
        let mut opened = false;
        for _ in 0..10 {
            // another program may hold the clipboard for a moment
            if OpenClipboard(HWND::default()).is_ok() {
                opened = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        if !opened {
            return None;
        }
        let text = (|| {
            let handle: HANDLE = GetClipboardData(CF_UNICODETEXT).ok()?;
            let global = HGLOBAL(handle.0);
            let ptr = GlobalLock(global) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let mut len = 0;
            while *ptr.add(len) != 0 {
                len += 1;
            }
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len));
            let _ = GlobalUnlock(global);
            Some(s)
        })();
        let _ = CloseClipboard();
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(text: &str) -> String {
        // back to the US keys, uppercase for Shift, to compare with what a person would type
        strokes(text)
            .0
            .iter()
            .map(|s| {
                let c = match s.usage {
                    0x04..=0x1D => (b'a' + s.usage - 0x04) as char,
                    0x2C => ' ',
                    0x28 => '\n',
                    _ => '?',
                };
                if s.shift { c.to_ascii_uppercase() } else { c }
            })
            .collect()
    }

    #[test]
    fn hangul_is_typed_with_two_set_keys() {
        assert_eq!(keys("안녕"), "dkssud");
        assert_eq!(keys("안녕하세요"), "dkssudgktpdy");
        assert_eq!(keys("한글"), "gksrmf");
    }

    #[test]
    fn compound_vowels_and_final_clusters_are_split() {
        assert_eq!(keys("과"), "rhk");
        assert_eq!(keys("의"), "dml");
        assert_eq!(keys("닭"), "ekfr");
        assert_eq!(keys("값"), "rkqt");
        assert_eq!(keys("왜"), "dho");
    }

    #[test]
    fn tense_consonants_and_ye_use_shift() {
        assert_eq!(keys("빠"), "Qk");
        assert_eq!(keys("있"), "dlT");
        assert_eq!(keys("예"), "dP");
    }

    #[test]
    fn single_letters_are_typed_as_is() {
        assert_eq!(keys("ㅋㅋ"), "zz");
        assert_eq!(keys("ㅘ"), "hk");
    }

    #[test]
    fn languages_are_marked() {
        let (s, skipped) = strokes("a1 가");
        assert_eq!(skipped, 0);
        let langs: Vec<Lang> = s.iter().map(|s| s.lang).collect();
        assert_eq!(langs, vec![Lang::Latin, Lang::Any, Lang::Any, Lang::Hangul, Lang::Hangul]);
    }

    #[test]
    fn ascii_uses_the_us_layout() {
        let (s, _) = strokes("Hi!");
        assert_eq!(s[0], Stroke { usage: 0x0B, shift: true, lang: Lang::Latin });
        assert_eq!(s[1], Stroke { usage: 0x0C, shift: false, lang: Lang::Latin });
        assert_eq!(s[2], Stroke { usage: 0x1E, shift: true, lang: Lang::Any });
    }

    #[test]
    fn crlf_is_one_enter_and_unknown_characters_are_counted() {
        let (s, skipped) = strokes("a\r\nb😀中");
        assert_eq!(s.iter().filter(|s| s.usage == 0x28).count(), 1);
        assert_eq!(skipped, 2);
    }
}
