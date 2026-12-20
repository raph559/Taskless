//! Display the volume icon, gauge and level in a glass capsule below
//! the top right of the bar. Volume keys handled by `src/shell/winkey.rs`
//! and external volume changes trigger the same slide and fade. Hide the
//! capsule `HIDE_AFTER_MS` after the last change.
//!
//! It never takes the focus nor a click. The text is drawn again at each
//! change; the gauge's fill is a visual the compositor glides.

use crate::config::{Color, Config};
use crate::motion::Motion;
use crate::gfx::{self, Edge, Gfx, Glass, v2, v3};
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

/// The capsule's size, the gauge (left, right inset, height), the room
/// for the shadow and from the screen's right edge and the bar (DIPs).
const W: f32 = 232.0;
const H: f32 = 40.0;
const TRACK_LEFT: f32 = 44.0;
const TRACK_RIGHT: f32 = 56.0;
const TRACK_H: f32 = 4.0;
const SHADOW: f32 = 20.0;
const MARGIN: f32 = 10.0;
/// Coming in, going out, the gauge's glide, and how long it stays.
const SHOW_MS: i64 = 180;
pub const HIDE_MS: i64 = 220;
const GLIDE_MS: i64 = 120;
pub const HIDE_AFTER_MS: u32 = 1500;
/// How far it slides down as it comes.
const SLIDE: f32 = 8.0;

pub struct VolumeOsd {
    pub hwnd: HWND,
    /// The bar it is under (its index), the right edge it lines up with
    /// and the bar's bottom (it is made again if they move).
    pub bar: usize,
    pub right: i32,
    pub top: i32,
    s: f32,
    text: Color,
    shown: bool,
    surface: CompositionDrawingSurface,
    fill: SpriteVisual,
    glyph_format: IDWriteTextFormat,
    number_format: IDWriteTextFormat,
    root: ContainerVisual,
    _target: DesktopWindowTarget,
    _glass: Glass,
}

impl VolumeOsd {
    /// Made hidden, under the bar whose screen rectangle is `bar_rect`,
    /// its right edge on the rectangle's (the bar's last capsule's).
    pub fn new(gfx: &Gfx, class: PCWSTR, config: &Config, bar: usize, bar_rect: RECT, s: f32) -> Result<Self> {
        let (pw, ph, m) = ((W * s).round(), (H * s).round(), (SHADOW * s).round());
        let x = bar_rect.right - pw as i32;
        let y = bar_rect.bottom + (MARGIN * s) as i32;
        let window = RECT {
            left: x - m as i32,
            top: y - m as i32,
            right: x + (pw + m) as i32,
            bottom: y + (ph + m) as i32,
        };
        let hwnd = crate::win::create_peek_window(class, window)?;
        let (target, root) = gfx.target(hwnd)?;
        let c = &gfx.compositor;
        let radius = ph / 2.0;
        let highlight = config.theme.glass_highlight;
        let glass = Glass::new(gfx, radius, crate::menu::TINT, highlight, Edge::None)?;
        glass.edge_light(gfx, radius, s, highlight)?;
        glass.set_bounds(m, m, pw, ph)?;
        let shadow = glass.shadow(gfx, radius, m, s, true)?;
        root.Children()?.InsertAtTop(&shadow)?;
        root.Children()?.InsertAtTop(&glass.frame)?;

        let surface = gfx.surface(pw, ph)?;
        let content = gfx.sprite(&surface)?;
        content.SetOffset(v3(m, m))?;
        root.Children()?.InsertAtTop(&content)?;

        let px = |v: f32| (v * s).round();
        let (tx, tw, ty) = (px(TRACK_LEFT), px(W - TRACK_LEFT - TRACK_RIGHT), px((H - TRACK_H) / 2.0));
        let rounded = |v: &SpriteVisual| -> Result<()> {
            let geometry = c.CreateRoundedRectangleGeometry()?;
            geometry.SetCornerRadius(v2(px(TRACK_H) / 2.0, px(TRACK_H) / 2.0))?;
            gfx.bind(&geometry.cast()?, "Size", "frame.Size", &v.cast()?)?;
            v.SetClip(&c.CreateGeometricClipWithGeometry(&geometry)?)
        };
        let track = c.CreateSpriteVisual()?;
        track.SetBrush(&c.CreateColorBrushWithColor(gfx::ui_color(Color::rgba(255, 255, 255, 46)))?)?;
        track.SetOffset(v3(m + tx, m + ty))?;
        track.SetSize(v2(tw, px(TRACK_H)))?;
        rounded(&track)?;
        root.Children()?.InsertAtTop(&track)?;
        let fill = c.CreateSpriteVisual()?;
        fill.SetBrush(&c.CreateColorBrushWithColor(gfx::ui_color(Color::rgba(255, 255, 255, 235)))?)?;
        fill.SetOffset(v3(m + tx, m + ty))?;
        fill.SetSize(v2(0.0, px(TRACK_H)))?;
        rounded(&fill)?;
        gfx.implicit(&fill.cast()?, &["Size"], Motion::Panels.ms(GLIDE_MS))?;
        root.Children()?.InsertAtTop(&fill)?;

        let glyph_format = gfx.text_format(&config.theme.icon_font, 16.0, DWRITE_FONT_WEIGHT_NORMAL)?;
        let number_format = gfx.text_format(&config.theme.font, 13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        for f in [&glyph_format, &number_format] {
            unsafe {
                f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            }
        }
        root.SetOpacity(0.0)?;
        Ok(Self {
            hwnd,
            bar,
            right: bar_rect.right,
            top: bar_rect.bottom,
            s,
            text: config.theme.text,
            shown: false,
            surface,
            fill,
            glyph_format,
            number_format,
            root,
            _target: target,
            _glass: glass,
        })
    }

    /// Shows `level` (0 to 1) and `muted`, coming in if it was away.
    pub fn show(&mut self, gfx: &Gfx, level: f32, muted: bool) -> Result<()> {
        let s = self.s;
        let glyph = gfx.layout(
            &crate::shell::media::glyph(level, muted).to_string(),
            &self.glyph_format,
            H,
        )?;
        let percent = (level * 100.0).round() as i32;
        let number = gfx.layout(&percent.to_string(), &self.number_format, H)?;
        let text = self.text;
        let dim = if muted { 0.45 } else { 1.0 };
        gfx.draw(&self.surface, s, |ctx| {
            gfx::draw_text(ctx, &glyph, 15.0, 0.0, text)?;
            gfx::draw_text(ctx, &number, W - 16.0 - number.width, 0.0, text.with_alpha(dim))
        })?;
        let tw = ((W - TRACK_LEFT - TRACK_RIGHT) * s).round();
        let shown = if muted { 0.0 } else { level.clamp(0.0, 1.0) };
        self.fill.SetSize(v2((tw * shown).round(), (TRACK_H * s).round()))?;
        if !self.shown {
            self.shown = true;
            let c = &gfx.compositor;
            let ease = gfx.ease()?;
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
            let fade = c.CreateScalarKeyFrameAnimation()?;
            fade.InsertKeyFrameWithEasingFunction(1.0, 1.0, &ease)?;
            fade.SetDuration(span(SHOW_MS))?;
            self.root.StartAnimation(h!("Opacity"), &fade)?;
            let slide = c.CreateVector3KeyFrameAnimation()?;
            slide.InsertKeyFrame(0.0, v3(0.0, -SLIDE * s))?;
            slide.InsertKeyFrameWithEasingFunction(1.0, v3(0.0, 0.0), &ease)?;
            slide.SetDuration(span(SHOW_MS))?;
            self.root.StartAnimation(h!("Offset"), &slide)?;
        }
        Ok(())
    }

    /// Goes, fading as it rises a little; the window is hidden by `gone`
    /// once that is done.
    pub fn hide(&mut self, gfx: &Gfx) -> Result<()> {
        if !self.shown {
            return Ok(());
        }
        self.shown = false;
        let c = &gfx.compositor;
        let ease = gfx.ease()?;
        let fade = c.CreateScalarKeyFrameAnimation()?;
        fade.InsertKeyFrameWithEasingFunction(1.0, 0.0, &ease)?;
        fade.SetDuration(span(HIDE_MS))?;
        self.root.StartAnimation(h!("Opacity"), &fade)?;
        let rise = c.CreateVector3KeyFrameAnimation()?;
        rise.InsertKeyFrameWithEasingFunction(1.0, v3(0.0, -SLIDE * self.s / 2.0), &ease)?;
        rise.SetDuration(span(HIDE_MS))?;
        self.root.StartAnimation(h!("Offset"), &rise)
    }

    /// Hidden for good, unless it came back meanwhile.
    pub fn gone(&self) {
        if !self.shown {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }

}

impl Drop for VolumeOsd {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn span(ms: i64) -> windows::Foundation::TimeSpan {
    Motion::Panels.span(ms)
}

/// `taskless --osd-preview [seconds]`: the indicator at 68 %, under a
/// pretend bar 200 DIPs down the primary screen, beside a running
/// Taskless without touching it (it shows the indicator's look only).
pub fn preview(seconds: u64) -> Result<()> {
    const CLASS: PCWSTR = w!("TasklessOsdPreview");
    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
    }
    let gfx = Gfx::new(false)?;
    crate::win::register_class(CLASS, Some(proc))?;
    let monitor = crate::win::monitors()
        .into_iter()
        .find(|m| m.primary)
        .ok_or_else(|| Error::from(E_FAIL))?;
    let s = monitor.scale;
    let bar = RECT {
        left: monitor.rect.left,
        top: monitor.rect.top,
        right: monitor.rect.right - (MARGIN * s) as i32,
        bottom: monitor.rect.top + (200.0 * s) as i32,
    };
    let mut osd = VolumeOsd::new(&gfx, CLASS, &Config::default(), 0, bar, s)?;
    osd.show(&gfx, 0.68, false)?;
    unsafe {
        SetTimer(None, 1, (seconds * 1000) as u32, None);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.message == WM_TIMER && msg.hwnd.is_invalid() {
                break;
            }
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}
