//! Single-line search editing. Cursor and anchor are UTF-8 byte boundaries.

use std::ops::Range;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::UI::Input::KeyboardAndMouse::*;

const LIMIT: usize = 256;
const CF_UNICODETEXT: u32 = 13;

#[derive(Default)]
pub(crate) struct Input {
    text: String,
    cursor: usize,
    anchor: usize,
    high: Option<u16>,
}

impl Input {
    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    pub(crate) fn cursor(&self) -> usize {
        self.cursor
    }

    pub(crate) fn selection(&self) -> Range<usize> {
        self.anchor.min(self.cursor)..self.anchor.max(self.cursor)
    }

    pub(super) fn set_cursor(&mut self, pos: usize, extend: bool) {
        self.high = None;
        self.cursor = self.text.floor_char_boundary(pos);
        if !extend {
            self.anchor = self.cursor;
        }
    }

    pub(crate) fn clear(&mut self) {
        self.text.clear();
        self.set_cursor(0, false);
    }

    /// WM_CHAR delivers supplementary characters in two messages.
    pub(crate) fn character(&mut self, unit: u16) -> bool {
        if (0xd800..=0xdbff).contains(&unit) {
            self.high = Some(unit);
            return false;
        }
        let units = self.high.take().into_iter().chain([unit]);
        let Some(c) = char::decode_utf16(units).flatten().next() else {
            return false;
        };
        // Backspace and shortcuts have already been handled on WM_KEYDOWN.
        if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
            return false;
        }
        self.replace(c.encode_utf8(&mut [0; 4]))
    }

    fn replace(&mut self, value: &str) -> bool {
        let range = self.selection();
        let kept =
            self.text[..range.start].chars().count() + self.text[range.end..].chars().count();
        let end = value
            .char_indices()
            .nth(LIMIT - kept)
            .map_or(value.len(), |(i, _)| i);
        if end == 0 && range.is_empty() {
            return false;
        }
        let pos = range.start + end;
        self.text.replace_range(range, &value[..end]);
        self.set_cursor(pos, false);
        true
    }

    fn step(&self, left: bool, word: bool) -> usize {
        if left {
            self.cursor - distance(self.text[..self.cursor].chars().rev(), true, word)
        } else {
            self.cursor + distance(self.text[self.cursor..].chars(), false, word)
        }
    }

    /// True for editing keys, including a movement already at the boundary.
    pub(crate) fn key(&mut self, hwnd: HWND, vk: u16, ctrl: bool, shift: bool) -> bool {
        let selection = self.selection();
        match VIRTUAL_KEY(vk) {
            VK_HOME => self.set_cursor(0, shift),
            VK_END => self.set_cursor(self.text.len(), shift),
            key @ (VK_LEFT | VK_RIGHT) => {
                let left = key == VK_LEFT;
                let pos = if shift || ctrl || selection.is_empty() {
                    self.step(left, ctrl)
                } else if left {
                    selection.start
                } else {
                    selection.end
                };
                self.set_cursor(pos, shift);
            }
            key @ (VK_BACK | VK_DELETE) => {
                if selection.is_empty() {
                    self.set_cursor(self.step(key == VK_BACK, ctrl), true);
                }
                self.replace("");
            }
            VK_A if ctrl => {
                self.anchor = 0;
                self.set_cursor(self.text.len(), true);
            }
            key @ (VK_C | VK_X) if ctrl => {
                if !selection.is_empty() && copy(hwnd, &self.text[selection]) && key == VK_X {
                    self.replace("");
                }
            }
            VK_V if ctrl => {
                if let Some(text) = paste(hwnd).filter(|s| !s.is_empty()) {
                    self.replace(&text);
                }
            }
            _ => return false,
        }
        self.high = None;
        true
    }
}

/// Ctrl+arrow stops at the start of a word. Treat path separators and
/// operators as separate runs so a filename or operand can be selected.
fn distance(chars: impl Iterator<Item = char>, left: bool, word: bool) -> usize {
    let mut chars = chars.peekable();
    if !word {
        return chars.next().map_or(0, char::len_utf8);
    }
    let mut bytes = 0;
    if left {
        while let Some(c) = chars.next_if(|c| c.is_whitespace()) {
            bytes += c.len_utf8();
        }
    }
    let is_word = |c: &char| c.is_alphanumeric() || *c == '_';
    if let Some(first) = chars.peek().map(is_word) {
        while let Some(c) = chars.next_if(|c| !c.is_whitespace() && is_word(c) == first) {
            bytes += c.len_utf8();
        }
    }
    if !left {
        while let Some(c) = chars.next_if(|c| c.is_whitespace()) {
            bytes += c.len_utf8();
        }
    }
    bytes
}

struct Clipboard;

impl Clipboard {
    fn open(hwnd: HWND) -> Option<Self> {
        if hwnd.is_invalid() {
            return None;
        }
        unsafe { OpenClipboard(Some(hwnd)).ok()? };
        Some(Self)
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

fn paste(hwnd: HWND) -> Option<String> {
    let _clipboard = Clipboard::open(hwnd)?;
    // The clipboard owns this block. Only read locked memory and never
    // scan beyond its allocation, even if a producer omitted the NUL.
    let mut units = [0u16; LIMIT * 2];
    unsafe {
        let data = HGLOBAL(GetClipboardData(CF_UNICODETEXT).ok()?.0);
        let len = (GlobalSize(data) / size_of::<u16>()).min(units.len());
        let ptr = GlobalLock(data).cast::<u16>();
        if ptr.is_null() {
            return None;
        }
        for (i, unit) in units[..len].iter_mut().enumerate() {
            *unit = *ptr.add(i);
            if *unit == 0 {
                break;
            }
        }
        let _ = GlobalUnlock(data);
    }
    Some(single_line(&units))
}

fn single_line(units: &[u16]) -> String {
    let len = units.iter().position(|u| *u == 0).unwrap_or(units.len());
    let mut line = String::from_utf16_lossy(&units[..len])
        .replace("\r\n", " ")
        .replace(['\r', '\n', '\t', '\u{2028}', '\u{2029}'], " ");
    line.retain(|c| !c.is_control());
    line
}

pub(super) fn copy(hwnd: HWND, text: &str) -> bool {
    if text.is_empty() || text.contains('\0') {
        return false;
    }
    let units: Vec<_> = text.encode_utf16().chain([0]).collect();
    let Some(_clipboard) = Clipboard::open(hwnd) else {
        return false;
    };
    unsafe {
        let size = size_of_val(units.as_slice());
        let Ok(data) = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, size) else {
            return false;
        };
        let ptr = GlobalLock(data).cast::<u16>();
        if !ptr.is_null() {
            ptr.copy_from_nonoverlapping(units.as_ptr(), units.len());
            let _ = GlobalUnlock(data);
            if EmptyClipboard().is_ok()
                && SetClipboardData(CF_UNICODETEXT, Some(HANDLE(data.0))).is_ok()
            {
                // Ownership transfers only on success.
                return true;
            }
        }
        let _ = GlobalFree(Some(data));
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(s: &str) -> Input {
        let mut input = Input::default();
        for unit in s.encode_utf16() {
            input.character(unit);
        }
        input
    }

    fn press(input: &mut Input, key: VIRTUAL_KEY, ctrl: bool, shift: bool) {
        assert!(input.key(HWND::default(), key.0, ctrl, shift));
    }

    #[test]
    fn unicode_selection_moves_both_ways_and_replaces_at_a_byte_boundary() {
        let mut input = typed("aé🐧z");
        input.set_cursor(5, false);
        assert_eq!(input.cursor(), 3);
        press(&mut input, VK_LEFT, false, true);
        assert_eq!(input.selection(), 1..3);
        press(&mut input, VK_RIGHT, false, true);
        press(&mut input, VK_RIGHT, false, true);
        assert_eq!(input.selection(), 3..7);
        assert!(input.character('!' as u16));
        assert_eq!(input.text(), "aé!z");
        assert_eq!(input.selection(), 4..4);
        input.set_cursor(usize::MAX, false);
        assert_eq!(input.cursor(), input.text().len());
    }

    #[test]
    fn arrows_collapse_selections_and_deletion_prefers_the_selection() {
        let mut input = typed("a🎵b");
        press(&mut input, VK_HOME, false, true);
        press(&mut input, VK_RIGHT, false, false);
        assert_eq!(input.cursor(), 6);
        press(&mut input, VK_LEFT, false, true);
        press(&mut input, VK_LEFT, false, false);
        assert_eq!(input.selection(), 5..5);
        press(&mut input, VK_BACK, false, false);
        assert_eq!(input.text(), "ab");
        press(&mut input, VK_END, false, true);
        press(&mut input, VK_DELETE, true, false);
        assert_eq!(input.text(), "a");
        press(&mut input, VK_A, true, false);
        press(&mut input, VK_BACK, false, false);
        assert!(input.text().is_empty());
        press(&mut input, VK_DELETE, false, false);
        press(&mut input, VK_BACK, false, false);
        assert_eq!(input.selection(), 0..0);
    }

    #[test]
    fn ctrl_navigation_and_deletion_respect_words_and_path_separators() {
        let mut input = typed("un  été/fichier");
        press(&mut input, VK_LEFT, true, true);
        assert_eq!(&input.text()[input.selection()], "fichier");
        press(&mut input, VK_BACK, true, false);
        press(&mut input, VK_BACK, true, false);
        assert_eq!(input.text(), "un  été");
        press(&mut input, VK_HOME, false, false);
        press(&mut input, VK_RIGHT, true, false);
        assert_eq!(input.cursor(), 4);
        press(&mut input, VK_DELETE, true, false);
        assert_eq!(input.text(), "un  ");
        press(&mut input, VK_BACK, true, false);
        assert_eq!(input.text(), "");
    }

    #[test]
    fn ignores_controls_and_incomplete_surrogates_without_losing_the_next_input() {
        let mut input = Input::default();
        for unit in [0x01, 0x08, 0x0d, 0x16, 0x7f, 0x2028, 0x2029, 0xdc00, 0xd840] {
            assert!(!input.character(unit));
        }
        assert!(input.character('x' as u16));
        assert_eq!(input.text(), "x");
        assert!(!input.character(0xd83d));
        assert!(input.character(0xdc27));
        assert_eq!(input.text(), "x🐧");
        assert!(!input.character(0xd83d));
        input.clear();
        assert!(!input.character(0xdc27));
        assert_eq!(input.text(), "");
        assert_eq!(input.selection(), 0..0);
    }

    #[test]
    fn pasted_text_is_a_single_line_and_truncates_at_the_first_nul() {
        let units: Vec<_> = "été\r\n2026\t🐧\u{2028}ok\u{7}\0ignored"
            .encode_utf16()
            .collect();
        assert_eq!(single_line(&units), "été 2026 🐧 ok");
        assert_eq!(single_line(&[0x41, 0x42]), "AB");
    }

    #[test]
    fn limit_counts_characters_and_keeps_the_suffix_after_an_insertion() {
        let mut input = typed(&"é".repeat(LIMIT));
        assert!(!input.character('x' as u16));
        input.set_cursor(2, false);
        input.set_cursor(6, true);
        assert!(input.replace("🐧🪶z"));
        assert!(input.text().starts_with("é🐧🪶é"));
        assert_eq!(input.cursor(), 10);
        assert_eq!(input.text().chars().count(), LIMIT);
        press(&mut input, VK_A, true, false);
        assert!(input.replace(&"🪶".repeat(LIMIT + 1)));
        assert_eq!(input.text().len(), LIMIT * 4);
    }

    #[test]
    fn clipboard_unavailable_keeps_selection_and_other_keys_pass_through() {
        let mut input = typed("mot");
        press(&mut input, VK_A, true, false);
        for key in [VK_C, VK_V, VK_X] {
            // A null owner is rejected before OpenClipboard.
            press(&mut input, key, true, false);
            assert_eq!(input.text(), "mot");
            assert_eq!(input.selection(), 0..3);
        }
        for key in [VK_UP, VK_DOWN, VK_RETURN, VK_ESCAPE, VK_C] {
            assert!(!input.key(HWND::default(), key.0, false, false));
        }
    }
}
