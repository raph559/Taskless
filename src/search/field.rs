//! A single-line text field's text, caret and selection as drawn: what
//! Taskless Search, the Start panel and the settings window share.

use super::input::Input;
use crate::config::Color;
use crate::gfx::{self, Gfx, TextBlock};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::core::*;

const SELECTION: Color = Color::rgba(50, 134, 250, 170);
const CARET: Color = Color::rgba(104, 179, 255, 255);

#[derive(Default)]
pub(crate) struct Field {
    input: Input,
    /// How far the text is scrolled to keep the caret in sight (DIPs).
    scroll: f32,
    /// The pointer is held on the field, selecting.
    pub dragging: bool,
}

/// What a key did to a field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Edit {
    /// Not a key of the field.
    Ignored,
    /// The caret or the selection moved.
    Moved,
    Text,
}

/// The field's text measured, ready to draw.
pub(crate) struct Line {
    pub block: TextBlock,
    caret: f32,
    selection: Option<(f32, f32)>,
    scroll: f32,
}

impl Field {
    pub(crate) fn text(&self) -> &str {
        self.input.text()
    }

    pub(crate) fn clear(&mut self) {
        self.input.clear();
    }

    /// A WM_CHAR unit. True if the text changed.
    pub(crate) fn character(&mut self, unit: u16) -> bool {
        self.input.character(unit)
    }

    pub(crate) fn key(&mut self, hwnd: HWND, vk: u16, ctrl: bool, shift: bool) -> Edit {
        let before = self.input.text().to_owned();
        if !self.input.key(hwnd, vk, ctrl, shift) {
            Edit::Ignored
        } else if before == self.input.text() {
            Edit::Moved
        } else {
            Edit::Text
        }
    }

    /// Puts the caret at `x` DIPs from the field's left edge, extending
    /// the selection if asked.
    pub(crate) fn place(&mut self, gfx: &Gfx, format: &IDWriteTextFormat, height: f32, x: f32, extend: bool) -> Result<()> {
        let block = gfx.layout(self.input.text(), format, height)?;
        let at = index_at(&block, self.input.text(), x + self.scroll, height)?;
        self.input.set_cursor(at, extend);
        Ok(())
    }

    /// Measures the text for a field `width` DIPs wide.
    pub(crate) fn line(&mut self, gfx: &Gfx, format: &IDWriteTextFormat, width: f32, height: f32) -> Result<Line> {
        let text = self.input.text();
        let block = gfx.layout(text, format, height)?;
        let caret = caret(&block, text, self.input.cursor())?;
        let range = self.input.selection();
        let selection = if range.is_empty() {
            None
        } else {
            let (a, b) = (self::caret(&block, text, range.start)?, self::caret(&block, text, range.end)?);
            Some((a.min(b), a.max(b)))
        };
        self.scroll = scrolled(self.scroll, caret, block.width, width);
        Ok(Line { block, caret, selection, scroll: self.scroll })
    }
}

impl Line {
    /// Draws the selection, the text and the caret (`mark` DIPs high) in
    /// the field at `x`, `y`, clipped to it.
    pub(crate) fn draw(&self, ctx: &ID2D1DeviceContext, (x, y, w, h): (f32, f32, f32, f32), mark: f32, color: Color) -> Result<()> {
        let origin = x - self.scroll;
        let top = y + (h - mark) / 2.0;
        unsafe {
            ctx.PushAxisAlignedClip(&gfx::rect(x - 2.0, y, w + 4.0, h), D2D1_ANTIALIAS_MODE_ALIASED);
        }
        let drawn = (|| -> Result<()> {
            if let Some((a, b)) = self.selection {
                gfx::fill_rounded(ctx, gfx::rect(origin + a, top, b - a, mark), 3.0, SELECTION)?;
            }
            gfx::draw_text(ctx, &self.block, origin, y, color)?;
            gfx::fill_rounded(ctx, gfx::rect(origin + self.caret, top, 1.5, mark), 0.75, CARET)
        })();
        unsafe {
            ctx.PopAxisAlignedClip();
        }
        drawn
    }
}

impl Line {
    /// The text alone: the field does not have the focus.
    pub(crate) fn draw_text(&self, ctx: &ID2D1DeviceContext, (x, y, w, h): (f32, f32, f32, f32), color: Color) -> Result<()> {
        unsafe {
            ctx.PushAxisAlignedClip(&gfx::rect(x - 2.0, y, w + 4.0, h), D2D1_ANTIALIAS_MODE_ALIASED);
        }
        let drawn = gfx::draw_text(ctx, &self.block, x - self.scroll, y, color);
        unsafe {
            ctx.PopAxisAlignedClip();
        }
        drawn
    }
}

/// The scroll that keeps the caret in a field `width` wide, moving as
/// little as possible and leaving no gap after the text.
pub(crate) fn scrolled(scroll: f32, caret: f32, text: f32, width: f32) -> f32 {
    scroll.min(caret).max(caret - width).min((text - width).max(0.0))
}

/// Where the caret stands before byte `pos`. DirectWrite measures
/// clusters in UTF-16, the editor uses UTF-8 bytes.
pub(crate) fn caret(block: &TextBlock, text: &str, pos: usize) -> Result<f32> {
    if text.is_empty() {
        return Ok(0.0);
    }
    let (mut x, mut y) = (0.0, 0.0);
    let mut metrics = DWRITE_HIT_TEST_METRICS::default();
    let unit = text[..pos].encode_utf16().count() as u32;
    unsafe {
        block.layout.HitTestTextPosition(unit, false, &mut x, &mut y, &mut metrics)?;
    }
    Ok(x)
}

/// The byte position nearest to `x` in a line of text.
pub(crate) fn index_at(block: &TextBlock, text: &str, x: f32, height: f32) -> Result<usize> {
    let (mut trailing, mut inside) = (BOOL::default(), BOOL::default());
    let mut metrics = DWRITE_HIT_TEST_METRICS::default();
    unsafe {
        block.layout.HitTestPoint(x, height / 2.0, &mut trailing, &mut inside, &mut metrics)?;
    }
    let units = metrics.textPosition + if trailing.as_bool() { metrics.length } else { 0 };
    let mut u = 0;
    Ok(text
        .char_indices()
        .find(|(_, c)| {
            u += c.len_utf16() as u32;
            u > units
        })
        .map_or(text.len(), |(i, _)| i))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_caret_stays_in_sight_without_a_gap_after_the_text() {
        // It all fits: never scrolled.
        assert_eq!(scrolled(0.0, 80.0, 80.0, 100.0), 0.0);
        // Typing past the right edge, then back to the start.
        assert_eq!(scrolled(0.0, 150.0, 150.0, 100.0), 50.0);
        assert_eq!(scrolled(50.0, 120.0, 150.0, 100.0), 50.0);
        assert_eq!(scrolled(50.0, 10.0, 150.0, 100.0), 10.0);
        // Text deleted at the end: no empty room left.
        assert_eq!(scrolled(50.0, 110.0, 110.0, 100.0), 10.0);
        assert_eq!(scrolled(50.0, 20.0, 20.0, 100.0), 0.0);
    }

    #[test]
    fn keys_tell_moves_from_edits() {
        use windows::Win32::UI::Input::KeyboardAndMouse::*;
        let mut f = Field::default();
        for c in "ba".encode_utf16() {
            assert!(f.character(c));
        }
        let mut key = |k: VIRTUAL_KEY, ctrl| f.key(HWND::default(), k.0, ctrl, false);
        assert_eq!(key(VK_LEFT, false), Edit::Moved);
        assert_eq!(key(VK_A, true), Edit::Moved);
        assert_eq!(key(VK_DOWN, false), Edit::Ignored);
        assert_eq!(key(VK_BACK, false), Edit::Text);
        assert_eq!(f.text(), "");
    }
}
