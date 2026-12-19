use super::*;
use crate::{
    gfx::{TextBlock, fill_rounded, rect},
    start::leading,
};
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;

const TEXT: Color = Color::rgba(249, 250, 255, 255);
const SOFT: Color = Color::rgba(245, 246, 250, 210);
const CARET: Color = Color::rgba(104, 179, 255, 255);

fn draw_text(
    ctx: &ID2D1DeviceContext,
    block: &TextBlock,
    x: f32,
    y: f32,
    color: Color,
) -> Result<()> {
    gfx::draw_text(ctx, block, x, y + 0.8, Color::rgba(0, 0, 0, 90))?;
    gfx::draw_text(ctx, block, x, y, color)
}

pub(super) struct Fonts {
    input: IDWriteTextFormat,
    placeholder: IDWriteTextFormat,
    body: IDWriteTextFormat,
    label: IDWriteTextFormat,
    small: IDWriteTextFormat,
    glyph: IDWriteTextFormat,
    key: IDWriteTextFormat,
}

impl Fonts {
    pub(super) fn new(gfx: &Gfx, config: &Config) -> Result<Self> {
        let font = &config.theme.font;
        let icon = &config.theme.icon_font;
        Ok(Self {
            input: gfx.text_format(font, 24., DWRITE_FONT_WEIGHT_NORMAL)?,
            placeholder: gfx.text_format(font, 21., DWRITE_FONT_WEIGHT_NORMAL)?,
            body: gfx.text_format(font, 15.5, DWRITE_FONT_WEIGHT_MEDIUM)?,
            label: gfx.text_format(font, 12.5, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
            small: gfx.text_format(font, 13., DWRITE_FONT_WEIGHT_NORMAL)?,
            glyph: gfx.text_format(icon, 21., DWRITE_FONT_WEIGHT_NORMAL)?,
            key: gfx.text_format(icon, 11., DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
        })
    }
}

// DirectWrite measures clusters in UTF-16. The editor uses UTF-8 bytes.
fn caret(block: &TextBlock, text: &str, pos: usize) -> Result<f32> {
    if text.is_empty() {
        return Ok(0.);
    }
    let mut x = 0.;
    let mut y = 0.;
    let mut metrics = DWRITE_HIT_TEST_METRICS::default();
    let unit = text[..pos].encode_utf16().count() as u32;
    unsafe {
        block
            .layout
            .HitTestTextPosition(unit, false, &mut x, &mut y, &mut metrics)?;
    }
    Ok(x)
}

impl Panel {
    pub(super) fn place_cursor(&mut self, gfx: &Gfx, x: f32, extend: bool) -> Result<()> {
        let text = self.input.text();
        let block = gfx.layout(text, &self.fonts.input, FIELD)?;
        let mut trailing = BOOL::default();
        let mut inside = BOOL::default();
        let mut metrics = DWRITE_HIT_TEST_METRICS::default();
        unsafe {
            block.layout.HitTestPoint(
                x - TEXT_X + self.scroll_x,
                FIELD / 2.,
                &mut trailing,
                &mut inside,
                &mut metrics,
            )?;
        }
        let units = metrics.textPosition
            + if trailing.as_bool() {
                metrics.length
            } else {
                0
            };
        let mut u = 0;
        let pos = text
            .char_indices()
            .find(|(_, c)| {
                u += c.len_utf16() as u32;
                u > units
            })
            .map_or(text.len(), |(i, _)| i);
        self.input.set_cursor(pos, extend);
        self.draw(gfx)
    }

    pub(super) fn draw(&mut self, gfx: &Gfx) -> Result<()> {
        let fr = self.lang == Lang::Fr;
        let w = self.width;
        let fonts = &self.fonts;
        let typed = self.input.text();
        let block = gfx.layout(typed, &fonts.input, FIELD)?;
        let caret_x = caret(&block, typed, self.input.cursor())?;
        let available = w - TEXT_X - 55.;
        self.scroll_x = self
            .scroll_x
            .min(caret_x)
            .max(caret_x - available)
            .min((block.width - available).max(0.));
        let origin = TEXT_X - self.scroll_x;
        let sel = self.input.selection();
        let s = self.s;
        gfx.draw(&self.surface, s, |ctx| {
            let text =
                |value: &str, fmt: &IDWriteTextFormat, x: f32, y: f32, h: f32, color: Color| {
                    draw_text(ctx, &gfx.layout(value, fmt, h)?, x, y, color)
                };
            let right = |value: &str, x: f32, y: f32, h: f32, color: Color| -> Result<f32> {
                let label = gfx.layout(value, &fonts.small, h)?;
                draw_text(ctx, &label, x - label.width, y, color)?;
                Ok(label.width)
            };
            text("\u{E721}", &fonts.glyph, 21., 0., FIELD, SOFT)?;
            if typed.is_empty() {
                let prompt = if fr {
                    "Rechercher des applications, fichiers…"
                } else {
                    "Search apps, files and more"
                };
                let placeholder = leading(gfx, prompt, &fonts.placeholder, available, FIELD)?;
                draw_text(ctx, &placeholder, TEXT_X + 4., 0., SOFT)?;
            } else {
                let x = w - 31.;
                fill_rounded(
                    ctx,
                    rect(x - 10., FIELD / 2. - 10., 20., 20.),
                    10.,
                    Color::rgba(255, 255, 255, 46),
                )?;
                let cross = gfx.layout("\u{E711}", &fonts.key, FIELD)?;
                draw_text(ctx, &cross, x - cross.width / 2., 0., TEXT)?;
            }
            unsafe {
                ctx.PushAxisAlignedClip(
                    &rect(TEXT_X - 2., 0., available + 6., FIELD),
                    D2D1_ANTIALIAS_MODE_ALIASED,
                );
            }
            let field = (|| -> Result<()> {
                if !sel.is_empty() {
                    let a = caret(&block, typed, sel.start)?;
                    let b = caret(&block, typed, sel.end)?;
                    fill_rounded(
                        ctx,
                        rect(origin + a.min(b), 17., (a - b).abs(), 32.),
                        3.,
                        Color::rgba(50, 134, 250, 170),
                    )?;
                }
                draw_text(ctx, &block, origin, 0., TEXT)?;
                fill_rounded(ctx, rect(origin + caret_x, 18., 2., 30.), 1., CARET)
            })();
            unsafe {
                ctx.PopAxisAlignedClip();
            }
            field?;
            fill_rounded(
                ctx,
                rect(22., FIELD, w - 44., 1. / s),
                0.,
                Color::rgba(255, 255, 255, 60),
            )?;
            if self.rows.is_empty() {
                let msg = match (self.model.waiting, self.model.empty, fr) {
                    (true, _, true) => "Recherche de fichiers…",
                    (true, _, false) => "Searching files…",
                    (_, true, true) => "Tape > pour voir les commandes",
                    (_, true, false) => "Type > to see commands",
                    (_, _, true) if typed.trim().starts_with('=') => {
                        "Saisis un calcul, par exemple = 18 × 4"
                    }
                    (_, _, false) if typed.trim().starts_with('=') => {
                        "Enter a calculation, e.g. = 18 × 4"
                    }
                    _ => self.lang.t("no_results"),
                };
                let note = leading(gfx, msg, &fonts.body, w - 44., 70.)?;
                return draw_text(ctx, &note, 22., FIELD, SOFT);
            }
            for row in &self.rows {
                let item = &self.model.items[row.i];
                let selected = row.i == self.model.selected;
                let y = row.y;
                if let Some(group) = row.heading {
                    if row.i != self.model.first {
                        fill_rounded(
                            ctx,
                            rect(22., y - HEADER - 2., w - 44., 1. / s),
                            0.,
                            Color::rgba(255, 255, 255, 44),
                        )?;
                    }
                    text(
                        group.label(self.lang),
                        &fonts.label,
                        22.,
                        y - HEADER,
                        HEADER,
                        SOFT,
                    )?;
                    if group == Group::Suggested && w >= 380. {
                        right(
                            if fr {
                                "Tape > pour les commandes"
                            } else {
                                "Type > for commands"
                            },
                            w - 23.,
                            y - HEADER,
                            HEADER,
                            SOFT,
                        )?;
                    }
                }
                if let Some(image) = item.icon().and_then(|k| self.icons.get(k)) {
                    let r = rect(25., y + (ROW - ICON) / 2., ICON, ICON);
                    unsafe {
                        ctx.DrawBitmap(
                            &image.bitmap,
                            Some(&r),
                            1.,
                            D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                            Some(&image.src),
                            None,
                        );
                    }
                } else {
                    let symbol = gfx.layout(&item.glyph().to_string(), &fonts.glyph, ROW)?;
                    draw_text(
                        ctx,
                        &symbol,
                        39. - symbol.width / 2.,
                        y,
                        if selected { TEXT } else { SOFT },
                    )?;
                }
                let mut end = w - 24.;
                if selected {
                    let action = match (item, fr) {
                        (Item::Answer(_), true) if self.copy_error => "Réessayer",
                        (Item::Answer(_), false) if self.copy_error => "Retry",
                        (Item::Answer(_), true) => "Copier",
                        (Item::Answer(_), false) => "Copy",
                        (_, true) => "Ouvrir",
                        (_, false) => "Open",
                    };
                    let key = gfx.layout("\u{E751}", &fonts.key, ROW)?;
                    let soft = Color::rgba(255, 255, 255, 231);
                    draw_text(ctx, &key, end - key.width, y, soft)?;
                    end -= key.width + 7.;
                    end -= right(action, end, y, ROW, soft)? + 17.;
                }
                if let Item::File(file) = item
                    && !file.folder.is_empty()
                    && w >= 400.
                {
                    // Prefer the parent name over a truncated user-profile prefix.
                    let name = std::path::Path::new(&file.folder)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(&file.folder);
                    let space = gfx
                        .layout(name, &fonts.small, ROW)?
                        .width
                        .min(((end - 66.) * 0.4).floor());
                    let folder = leading(gfx, name, &fonts.small, space, ROW)?;
                    unsafe {
                        folder
                            .layout
                            .SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING)?;
                    }
                    draw_text(
                        ctx,
                        &folder,
                        end - space,
                        y,
                        if selected {
                            Color::rgba(255, 255, 255, 214)
                        } else {
                            SOFT
                        },
                    )?;
                    end -= space + 14.;
                }
                let title = leading(gfx, item.title(), &fonts.body, end - 66., ROW)?;
                draw_text(ctx, &title, 66., y, TEXT)?;
            }
            // A small scroll indicator when more matches lie off-screen.
            let count = self.model.items.len();
            if count > self.rows.len() {
                let top = FIELD + HEADER + 5.;
                let track = self.height - PAD - top;
                let thumb = (track * self.rows.len() as f32 / count as f32).max(12.);
                let offset =
                    (track - thumb) * self.model.first as f32 / (count - self.rows.len()) as f32;
                fill_rounded(
                    ctx,
                    rect(w - 6.5, top + offset, 2.5, thumb),
                    1.25,
                    Color::rgba(255, 255, 255, 110),
                )?;
            }
            Ok(())
        })
    }
}
