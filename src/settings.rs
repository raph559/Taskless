//! The settings window: Taskless's dark glass, a sidebar of sections and
//! cards of settings, each with its control. Typing looks through every
//! section and shows the settings found. It edits the config file
//! through the app (`Action::Write`), shows the values the app reloads
//! (`sync`), and has sliders act while dragged (`Action::Preview`). What
//! it shows and where comes from `settings_model`.
//!
//! Cards and text are drawn into two surfaces per section. Every control
//! is made of composition shapes (antialiased by the compositor, unlike
//! geometric clips, whose round ends came out jagged), with implicit
//! animations: a click or a hover animates without redrawing.

use crate::config::{Color, Config};
use crate::format::{self, Lang};
use crate::gfx::{self, Edge, Gfx, Glass, v2, v3};
use crate::motion::Motion;
use crate::search::field::{Edit, Field};
use crate::settings_model::{
    self as model, CARD_PAD, CARD_W, CARD_X, CHIP_GAP, CHIP_H, CHIP_W, CHIPS_LABEL_H,
    CLOSE_BUTTON, Control, FILE_BUTTON, HEADER_H, PANE_W, PageLayout, RESET_ALL_BUTTON,
    RESET_SIZE, SEARCH_BOX, SEARCH_TEXT, SETTINGS, SIDE_ITEM_H, SIDE_ROW, SIDE_TOP, SIDE_X,
    SIDEBAR_W, Section, TITLE_H, WIN_H, WIN_W,
};
use crate::updater::{self, UpdateStatus};
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

mod screens;

/// What the app should do after a message. (Short-lived: its size does
/// not matter.)
#[allow(clippy::large_enum_variant)]
pub enum Action {
    Close,
    OpenFile,
    /// Write this value to the file.
    Write {
        table: &'static str,
        key: &'static str,
        value: toml_edit::Value,
    },
    /// Apply this value without writing it (a slider being dragged).
    Preview {
        table: &'static str,
        key: &'static str,
        value: toml_edit::Value,
    },
    /// Write this setting's default.
    Reset {
        table: &'static str,
        key: &'static str,
    },
    /// Write every setting of the window back to its default.
    ResetAll,
    /// Trigger an asynchronous GitHub Releases update check.
    CheckUpdates,
    /// Open a validated GitHub release or installer URL.
    OpenUpdateUrl(String),
}

const WM_MOUSELEAVE: u32 = 0x02A3;
/// "Reset all" waits this long for the confirming click.
const TIMER_CONFIRM: usize = 1;
const CONFIRM_MS: u32 = 4000;
/// Outgoing page and title visuals are dropped once their slide-out finishes.
const TIMER_PAGE_GONE: usize = 2;
const PAGE_OUT_MS: i64 = 150;
const PAGE_IN_MS: i64 = 240;
const PAGE_OUT_SHIFT: f32 = 14.0;
const PAGE_IN_SHIFT: f32 = 22.0;
const TITLE_SHIFT: f32 = 10.0;

/// A rectangle in DIPs: left, top, width, height.
type Rect = (f32, f32, f32, f32);

const TINT: Color = Color::rgba(26, 28, 36, 214);
const CARD: Color = Color::rgba(255, 255, 255, 14);
const CARD_EDGE: Color = Color::rgba(255, 255, 255, 18);
const SEPARATOR: Color = Color::rgba(255, 255, 255, 20);
const TRACK: Color = Color::rgba(0, 0, 0, 64);
const TOGGLE_OFF: Color = Color::rgba(255, 255, 255, 46);
const SLIDER_TRACK: Color = Color::rgba(255, 255, 255, 44);
const CHIP_EDGE: Color = Color::rgba(255, 255, 255, 40);
const PILL: Color = Color::rgba(255, 255, 255, 46);
const SELECTED: Color = Color::rgba(255, 255, 255, 30);
const HOVER: Color = Color::rgba(255, 255, 255, 18);
const ERROR_TEXT: Color = Color::rgba(255, 140, 130, 255);
/// WCAG AA cobalt blue (`#2563EB`, 5.17:1 with white text) for primary update actions.
const UPDATE_PRIMARY: Color = Color::rgba(37, 99, 235, 255);
const UPDATE_PRIMARY_RIM: Color = Color::rgba(147, 197, 253, 120);
const UPDATE_BTN_BG: Color = Color::rgba(255, 255, 255, 16);
const UPDATE_BTN_DISABLED_BG: Color = Color::rgba(255, 255, 255, 8);
const UPDATE_BTN_DISABLED_EDGE: Color = Color::rgba(255, 255, 255, 20);
const UPDATE_OK_ACCENT: Color = Color::rgba(74, 222, 128, 255);
const UPDATE_AVAIL_ACCENT: Color = Color::rgba(96, 165, 250, 255);
const FOCUS_RING: Color = Color::rgba(255, 255, 255, 220);
const UPDATE_BTN_H: f32 = 30.0;
const UPDATE_BTN_GAP: f32 = 8.0;
const UPDATE_ROW_COMPACT_H: f32 = 62.0;
const TOGGLE: (f32, f32) = (40.0, 24.0);
const KNOB: f32 = 20.0;
const THUMB: f32 = 18.0;
const SLIDER_W: f32 = 170.0;
const VALUE_W: f32 = 54.0;
const SEGMENT_H: f32 = 26.0;
/// Scroll step of one mouse wheel notch, in DIPs.
const WHEEL_STEP: f32 = 56.0;
/// The search field, and with the keyboard's focus.
const FIELD: Color = Color::rgba(255, 255, 255, 18);
const FIELD_ON: Color = Color::rgba(255, 255, 255, 30);
/// Its cross, at its right end.
const CLEAR_W: f32 = 28.0;
const RESET_GLYPH: &str = "\u{E777}";

/// Where a row's control is, in page DIPs.
#[derive(Clone, Debug, PartialEq)]
enum Geom {
    Toggle(Rect),
    Choice(Vec<Rect>),
    /// The slider's track.
    Slider(Rect),
    Chips(Vec<Rect>),
}

/// What a point on the page is over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    /// A toggle's row: the whole row flips it.
    Toggle,
    Segment(usize),
    Slider,
    Chip(usize),
    Reset,
}

/// The rectangle a slider can be grabbed by.
fn grab_rect(track: Rect) -> Rect {
    (track.0 - THUMB, track.1 - 14.0, track.2 + 2.0 * THUMB, track.3 + 28.0)
}

/// What is under a page point: the row (index) and the part of it. Pure,
/// for tests. `reset` tells each row's reset button, when it shows.
fn target_at(rows: &[(f32, f32, &Geom, Option<Rect>)], px: f32, py: f32) -> Option<(usize, Target)> {
    if !(CARD_X..CARD_X + CARD_W).contains(&px) {
        return None;
    }
    let i = rows.iter().position(|(y, h, _, _)| py >= *y && py < y + h)?;
    let (_, _, geom, reset) = rows.get(i)?;
    if reset.is_some_and(|r| model::inside(r, px, py)) {
        return Some((i, Target::Reset));
    }
    let hit = |rects: &[Rect]| rects.iter().position(|r| model::inside(*r, px, py));
    let target = match geom {
        Geom::Toggle(_) => Target::Toggle,
        Geom::Choice(segments) => Target::Segment(hit(segments)?),
        Geom::Slider(track) => {
            if !model::inside(grab_rect(*track), px, py) {
                return None;
            }
            Target::Slider
        }
        Geom::Chips(chips) => Target::Chip(hit(chips)?),
    };
    Some((i, target))
}

/// The moving parts of a row's control.
enum Part {
    Toggle {
        on: bool,
        brush: CompositionColorBrush,
        knob: ShapeVisual,
    },
    Choice {
        selected: Option<usize>,
        pill: ShapeVisual,
    },
    Slider {
        value: f64,
        /// What its label says.
        shown: String,
        fill: ShapeVisual,
        thumb: ShapeVisual,
        label: CompositionDrawingSurface,
    },
    Chips {
        on: Vec<bool>,
        fills: Vec<ShapeVisual>,
    },
}

struct Row {
    setting: usize,
    y: f32,
    h: f32,
    geom: Geom,
    part: Part,
    /// Its reset button (page DIPs) and the visual showing it.
    reset: Rect,
    reset_visual: SpriteVisual,
    /// The value differs from the default: the reset button shows.
    resettable: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Button {
    Close,
    File,
    ResetAll,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum UpdateButtonKind {
    CheckNow,
    Download,
    ReleaseNotes,
}

#[derive(Clone, Debug)]
struct UpdateButton {
    kind: UpdateButtonKind,
    rect: Rect,
    primary: bool,
    enabled: bool,
}

#[derive(Clone, Debug)]
struct UpdateBlock {
    y: f32,
    h: f32,
    buttons: Vec<UpdateButton>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hover {
    Button(Button),
    Side(Section),
    Page(usize, Target),
    Update(usize),
}

struct Formats {
    label: IDWriteTextFormat,
    sub: IDWriteTextFormat,
    small: IDWriteTextFormat,
    small_semi: IDWriteTextFormat,
    title: IDWriteTextFormat,
    side_title: IDWriteTextFormat,
    icon: IDWriteTextFormat,
    badge: IDWriteTextFormat,
    close: IDWriteTextFormat,
    reset: IDWriteTextFormat,
    clear: IDWriteTextFormat,
}

pub struct Settings {
    pub hwnd: HWND,
    scale: f32,
    lang: Lang,
    section: Section,
    config: Config,
    /// The config file's error, if it does not parse: nothing is written.
    error: Option<String>,
    /// Live GitHub release update check status shown inside the Updates card.
    update_status: UpdateStatus,
    update_block: Option<UpdateBlock>,
    page: PageLayout,
    screens: screens::Screens,
    /// The search: while it holds text the page shows what it finds.
    search: Field,
    /// Whether the page currently shown is search results rather than a section.
    in_search: bool,
    /// The search has the keyboard's focus (its caret shows).
    searching: bool,
    search_surface: Option<CompositionDrawingSurface>,
    /// The settings on the page, in order.
    listed: Vec<usize>,
    rows: Vec<Row>,
    scroll: f32,
    /// The slider row being dragged.
    dragging: Option<usize>,
    pressed: Option<Button>,
    pressed_update: Option<usize>,
    focused_update: Option<usize>,
    hover: Option<Hover>,
    /// The pointer's last place (window DIPs), to find what is under it
    /// after a scroll.
    pointer: Option<(f32, f32)>,
    /// "Reset all" was clicked once: the next click confirms.
    confirm_reset: bool,
    tracking: bool,
    formats: Formats,
    _target: DesktopWindowTarget,
    root: ContainerVisual,
    side_highlight: Option<ShapeVisual>,
    /// The hover highlight over the sidebar and the buttons.
    hot: Option<ShapeVisual>,
    /// The hover highlight over the page (in the scrolled content).
    page_hover: Option<ShapeVisual>,
    /// Keyboard focus ring over an active page action button.
    focus_ring: Option<ShapeVisual>,
    sidebar: Option<CompositionDrawingSurface>,
    header_clip: Option<ContainerVisual>,
    header: Option<SpriteVisual>,
    leaving_headers: Vec<SpriteVisual>,
    pane: Option<ContainerVisual>,
    page_box: Option<ContainerVisual>,
    leaving_pages: Vec<ContainerVisual>,
    scroller: Option<ContainerVisual>,
    /// The picture under a setting (Alt+Tab's style): where it goes, and
    /// the value it shows.
    mockup: Option<(ContainerVisual, String)>,
    _glass: Option<Glass>,
}

fn formats(gfx: &Gfx, config: &Config) -> Result<Formats> {
    let font = &config.theme.font;
    let icons = &config.theme.icon_font;
    let semi = DWRITE_FONT_WEIGHT_SEMI_BOLD;
    let normal = DWRITE_FONT_WEIGHT_NORMAL;
    Ok(Formats {
        label: gfx.text_format(font, 13.5, normal)?,
        sub: gfx.text_format(font, 11.5, normal)?,
        small: gfx.text_format(font, 12.5, normal)?,
        small_semi: gfx.text_format(font, 12.5, semi)?,
        title: gfx.text_format(font, 19.0, semi)?,
        side_title: gfx.text_format(font, 12.0, semi)?,
        icon: gfx.text_format(icons, 15.0, normal)?,
        badge: gfx.text_format(icons, 13.0, normal)?,
        close: gfx.text_format(icons, 10.0, normal)?,
        reset: gfx.text_format(icons, 12.0, normal)?,
        clear: gfx.text_format(icons, 8.5, normal)?,
    })
}

/// Single-line text clipped cleanly with an ellipsis inside `max_w`.
fn trimmed_text(
    gfx: &Gfx,
    text: &str,
    format: &IDWriteTextFormat,
    max_w: f32,
    height: f32,
) -> Result<gfx::TextBlock> {
    unsafe {
        let layout = gfx
            .dwrite
            .CreateTextLayout(&gfx::wide(text), format, max_w.max(1.0), height)?;
        let sign = gfx.dwrite.CreateEllipsisTrimmingSign(format)?;
        let trimming = DWRITE_TRIMMING {
            granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
            delimiter: 0,
            delimiterCount: 0,
        };
        layout.SetTrimming(&trimming, &sign)?;
        layout.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        layout.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        let mut m = DWRITE_TEXT_METRICS::default();
        layout.GetMetrics(&mut m)?;
        Ok(gfx::TextBlock {
            layout,
            width: m.widthIncludingTrailingWhitespace.ceil().min(max_w.max(1.0)),
        })
    }
}

/// Wrapped multi-line text clipped cleanly with an ellipsis inside `max_w x max_h`.
fn wrapped_text(
    gfx: &Gfx,
    text: &str,
    format: &IDWriteTextFormat,
    max_w: f32,
    max_h: f32,
) -> Result<(gfx::TextBlock, f32)> {
    unsafe {
        let layout = gfx
            .dwrite
            .CreateTextLayout(&gfx::wide(text), format, max_w.max(1.0), max_h.max(1.0))?;
        let sign = gfx.dwrite.CreateEllipsisTrimmingSign(format)?;
        let trimming = DWRITE_TRIMMING {
            granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
            delimiter: 0,
            delimiterCount: 0,
        };
        layout.SetTrimming(&trimming, &sign)?;
        layout.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
        layout.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
        let mut m = DWRITE_TEXT_METRICS::default();
        layout.GetMetrics(&mut m)?;
        let h = m.height.ceil().clamp(16.0, max_h);
        Ok((
            gfx::TextBlock {
                layout,
                width: m.widthIncludingTrailingWhitespace.ceil().min(max_w.max(1.0)),
            },
            h,
        ))
    }
}

/// Expands the card containing `page.rows[row_idx]` by `extra_h` right below
/// that row, shifting subsequent rows, cards and titles down without overlap.
/// Returns the Y coordinate where the inserted block begins.
fn insert_update_row(page: &mut PageLayout, row_idx: usize, extra_h: f32) -> f32 {
    let row = page.rows[row_idx];
    let status_y = row.y + row.h;
    if let Some(card_idx) = page
        .cards
        .iter()
        .position(|(top, h)| row.y >= *top - 0.01 && row.y + row.h <= *top + *h + 0.01)
    {
        page.cards[card_idx].1 += extra_h;
        for (top, _) in page.cards.iter_mut().skip(card_idx + 1) {
            *top += extra_h;
        }
        for (y, _) in page.titles.iter_mut().skip(card_idx + 1) {
            *y += extra_h;
        }
    }
    for (i, r) in page.rows.iter_mut().enumerate() {
        if i != row_idx && r.y >= status_y - 0.01 {
            r.y += extra_h;
        }
    }
    page.height += extra_h;
    status_y
}

/// `r` (DIPs) in whole pixels: edges rounded, so a control never sits
/// across half a pixel.
fn snap(r: Rect, s: f32) -> Rect {
    let (l, t) = ((r.0 * s).round(), (r.1 * s).round());
    (l, t, (( r.0 + r.2) * s).round() - l, ((r.1 + r.3) * s).round() - t)
}

/// A rounded rectangle drawn by the compositor (antialiased), at `r` in
/// pixels, filled or outlined with `color`. Its shape follows the
/// visual's size, so `Size` can animate.
fn shape(gfx: &Gfx, color: Color, r: Rect, radius: f32, stroke: Option<f32>) -> Result<(ShapeVisual, CompositionColorBrush)> {
    let c = &gfx.compositor;
    let brush = c.CreateColorBrushWithColor(gfx::ui_color(color))?;
    let geometry = c.CreateRoundedRectangleGeometry()?;
    geometry.SetCornerRadius(v2(radius, radius))?;
    let sprite = c.CreateSpriteShapeWithGeometry(&geometry)?;
    let visual = c.CreateShapeVisual()?;
    visual.SetOffset(v3(r.0, r.1))?;
    visual.SetSize(v2(r.2, r.3))?;
    match stroke {
        Some(t) => {
            sprite.SetStrokeBrush(&brush)?;
            sprite.SetStrokeThickness(t)?;
            geometry.SetOffset(v2(t / 2.0, t / 2.0))?;
            gfx.bind(&geometry.cast()?, "Size", &format!("frame.Size - Vector2({t}, {t})"), &visual.cast()?)?;
        }
        None => {
            sprite.SetFillBrush(&brush)?;
            gfx.bind(&geometry.cast()?, "Size", "frame.Size", &visual.cast()?)?;
        }
    }
    visual.Shapes()?.Append(&sprite)?;
    Ok((visual, brush))
}

fn animate_color(gfx: &Gfx, brush: &CompositionColorBrush, color: Color) -> Result<()> {
    let anim = gfx.compositor.CreateColorKeyFrameAnimation()?;
    anim.InsertKeyFrameWithEasingFunction(1.0, gfx::ui_color(color), &gfx.ease()?)?;
    anim.SetDuration(windows::Foundation::TimeSpan {
        Duration: 180 * 10_000,
    })?;
    brush.StartAnimation(h!("Color"), &anim)
}

/// Each segment's width for its label.
fn segment_widths(labels: &[gfx::TextBlock]) -> Vec<f32> {
    labels.iter().map(|b| (b.width + 22.0).max(44.0)).collect()
}

/// Initial view and state when opening the settings window.
pub struct OpenOptions {
    pub section: Section,
    pub error: Option<String>,
    pub update_status: UpdateStatus,
    pub activate: bool,
}

impl Settings {
    /// Opens the window centred on the screen under the pointer.
    /// `opts.activate`: take the focus (false for screenshots in debug runs).
    pub fn open(
        gfx: &Gfx,
        class: PCWSTR,
        config: &Config,
        lang: Lang,
        opts: OpenOptions,
    ) -> Result<Self> {
        let OpenOptions {
            section,
            error,
            update_status,
            activate,
        } = opts;
        let mut cursor = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut cursor);
        }
        let monitor = unsafe { MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST) };
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) };
        let scale = dx as f32 / 96.0;
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        unsafe {
            let _ = GetMonitorInfoW(monitor, &mut info);
        }
        let work = info.rcWork;
        let (w, h) = ((WIN_W * scale).round() as i32, (WIN_H * scale).round() as i32);
        let x = work.left + ((work.right - work.left) - w) / 2;
        let y = work.top + ((work.bottom - work.top) - h) / 2;
        let title = if lang == Lang::Fr {
            "Réglages de Taskless"
        } else {
            "Taskless settings"
        };
        let hwnd = crate::win::create_settings_window(
            class,
            title,
            RECT {
                left: x,
                top: y,
                right: x + w,
                bottom: y + h,
            },
        )?;
        unsafe {
            // Creation measured the frame before the window procedure
            // could say there is none: measure again.
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
            let dark: BOOL = TRUE;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &dark as *const _ as _,
                size_of::<BOOL>() as u32,
            );
            let round = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &round as *const _ as _,
                size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
            );
        }
        let (target, root) = gfx.target(hwnd)?;
        let mut me = Self {
            hwnd,
            scale,
            lang,
            section,
            config: config.clone(),
            error,
            update_status,
            update_block: None,
            page: model::page(&[], 0, &|_| (0.0, 0.0)),
            screens: screens::Screens::default(),
            search: Field::default(),
            in_search: false,
            searching: false,
            search_surface: None,
            listed: Vec::new(),
            rows: Vec::new(),
            scroll: 0.0,
            dragging: None,
            pressed: None,
            pressed_update: None,
            focused_update: None,
            hover: None,
            pointer: None,
            confirm_reset: false,
            tracking: false,
            formats: formats(gfx, config)?,
            _target: target,
            root,
            side_highlight: None,
            hot: None,
            page_hover: None,
            focus_ring: None,
            sidebar: None,
            header_clip: None,
            header: None,
            leaving_headers: Vec::new(),
            pane: None,
            page_box: None,
            leaving_pages: Vec::new(),
            scroller: None,
            mockup: None,
            _glass: None,
        };
        if let Err(e) = me.build(gfx) {
            me.destroy();
            return Err(e);
        }
        unsafe {
            let _ = ShowWindow(hwnd, if activate { SW_SHOW } else { SW_SHOWNOACTIVATE });
            if activate {
                let _ = SetForegroundWindow(hwnd);
            }
        }
        Ok(me)
    }

    #[cfg(debug_assertions)]
    pub fn scale(&self) -> f32 {
        self.scale
    }

    pub fn focus(&self) {
        unsafe {
            if IsIconic(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_RESTORE);
            }
            let _ = SetForegroundWindow(self.hwnd);
        }
    }

    pub fn destroy(&self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }

    /// Shows `config`'s values (after a write, or the file edited by hand).
    pub fn sync(&mut self, gfx: &Gfx, config: &Config, lang: Lang, error: Option<String>) {
        let error_changed = error != self.error;
        self.error = error;
        let fallback_changed = self.screens.len() > 0
            && [Section::Dock, Section::Bar].iter().any(|&section| {
                self.screens.offline(screens::setting(config, section))
                    != self.screens.offline(screens::setting(&self.config, section))
            });
        let relayout = lang != self.lang
            || config.theme.font != self.config.theme.font
            || config.theme.icon_font != self.config.theme.icon_font;
        self.lang = lang;
        self.config = config.clone();
        let result = if relayout {
            formats(gfx, config).and_then(|f| {
                self.formats = f;
                self.build(gfx)
            })
        } else if fallback_changed || (self.dragging.is_none() && self.matching() != self.listed) {
            self.build_header(gfx, None).and_then(|_| self.refresh_page(gfx))
        } else if error_changed {
            self.build_header(gfx, None).and_then(|_| self.apply_values(gfx, true))
        } else {
            self.apply_values(gfx, true)
        };
        if let Err(e) = result {
            crate::log!("settings: {e}");
        }
    }

    /// Updates the live GitHub release status card when visible.
    pub fn set_update_status(&mut self, gfx: &Gfx, status: UpdateStatus) {
        if status == self.update_status {
            return;
        }
        self.update_status = status;
        if self.update_block.is_some() {
            let reveal = matches!(self.update_status, UpdateStatus::Available(_));
            let result = self.refresh_page(gfx).and_then(|_| {
                if reveal {
                    self.ensure_update_visible(false)?;
                }
                self.update_hover()
            });
            if let Err(e) = result {
                crate::log!("settings update status: {e}");
            }
        }
    }

    /// Switches to General and scrolls the Updates card into view.
    pub fn focus_updates(&mut self, gfx: &Gfx) {
        if let Err(e) = self.show_section(gfx, Section::General) {
            crate::log!("settings: {e}");
            return;
        }
        if let Err(e) = self.ensure_update_visible(true) {
            crate::log!("settings: {e}");
        }
    }

    /// Everything, at the current scale.
    fn build(&mut self, gfx: &Gfx) -> Result<()> {
        let s = self.scale;
        let c = &gfx.compositor;
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_PAGE_GONE);
        }
        self.leaving_headers.clear();
        self.leaving_pages.clear();
        self.root.Children()?.RemoveAll()?;
        self.hover = None;
        self.in_search = !self.search.text().trim().is_empty();
        let glass = Glass::new(gfx, 0.0, TINT, self.config.theme.glass_highlight, Edge::None)?;
        glass.set_bounds(0.0, 0.0, (WIN_W * s).round(), (WIN_H * s).round())?;
        self.root.Children()?.InsertAtTop(&glass.frame)?;
        self._glass = Some(glass);

        // The sidebar: a lighter band with a hairline on its right.
        let band = c.CreateSpriteVisual()?;
        band.SetBrush(&c.CreateColorBrushWithColor(gfx::ui_color(Color::rgba(255, 255, 255, 9)))?)?;
        band.SetSize(v2((SIDEBAR_W * s).round(), (WIN_H * s).round()))?;
        self.root.Children()?.InsertAtTop(&band)?;
        let line = c.CreateSpriteVisual()?;
        line.SetBrush(&c.CreateColorBrushWithColor(gfx::ui_color(Color::rgba(255, 255, 255, 16)))?)?;
        line.SetOffset(v3((SIDEBAR_W * s).round() - 1.0, 0.0))?;
        line.SetSize(v2(1.0, (WIN_H * s).round()))?;
        self.root.Children()?.InsertAtTop(&line)?;

        let (hot, _) = shape(gfx, HOVER, (0.0, 0.0, 1.0, 1.0), 8.0 * s, None)?;
        hot.SetOpacity(0.0)?;
        self.root.Children()?.InsertAtTop(&hot)?;
        gfx.implicit(&hot.cast()?, &["Opacity"], 120)?;
        self.hot = Some(hot);

        let (highlight, _) = shape(gfx, SELECTED, snap(self.side_rect(self.section), s), 8.0 * s, None)?;
        self.root.Children()?.InsertAtTop(&highlight)?;
        gfx.implicit(&highlight.cast()?, &["Offset"], 200)?;
        self.side_highlight = Some(highlight);

        if self.in_search {
            self.show_side_highlight(false)?;
        }

        let sidebar = gfx.surface((SIDEBAR_W * s).round(), (WIN_H * s).round())?;
        self.root.Children()?.InsertAtTop(&gfx.sprite(&sidebar)?)?;
        self.sidebar = Some(sidebar);
        self.draw_sidebar(gfx)?;
        let field = gfx.surface((SEARCH_BOX.2 * s).round(), (SEARCH_BOX.3 * s).round())?;
        let sprite = gfx.sprite(&field)?;
        sprite.SetOffset(v3((SEARCH_BOX.0 * s).round(), (SEARCH_BOX.1 * s).round()))?;
        self.root.Children()?.InsertAtTop(&sprite)?;
        self.search_surface = Some(field);
        self.draw_search(gfx)?;

        let header_clip = c.CreateContainerVisual()?;
        header_clip.SetOffset(v3((SIDEBAR_W * s).round(), 0.0))?;
        header_clip.SetSize(v2(((CLOSE_BUTTON.0 - SIDEBAR_W - 4.0) * s).round(), (HEADER_H * s).round()))?;
        header_clip.SetClip(&c.CreateInsetClip()?)?;
        self.root.Children()?.InsertAtTop(&header_clip)?;
        self.header_clip = Some(header_clip);

        // Close button stays fixed while section titles animate beside it.
        let close_glyph = gfx.layout("\u{E8BB}", &self.formats.close, CLOSE_BUTTON.3)?;
        let close_surface = gfx.surface((CLOSE_BUTTON.2 * s).round(), (CLOSE_BUTTON.3 * s).round())?;
        let close_color = self.config.theme.text.with_alpha(0.8);
        gfx.draw(&close_surface, s, |ctx| {
            gfx::draw_text(ctx, &close_glyph, (CLOSE_BUTTON.2 - close_glyph.width) / 2.0, 0.0, close_color)
        })?;
        let close_sprite = gfx.sprite(&close_surface)?;
        close_sprite.SetOffset(v3((CLOSE_BUTTON.0 * s).round(), (CLOSE_BUTTON.1 * s).round()))?;
        self.root.Children()?.InsertAtTop(&close_sprite)?;

        let pane = c.CreateContainerVisual()?;
        pane.SetOffset(v3((SIDEBAR_W * s).round(), (HEADER_H * s).round()))?;
        pane.SetSize(v2((PANE_W * s).round(), ((WIN_H - HEADER_H) * s).round()))?;
        pane.SetClip(&c.CreateInsetClip()?)?;
        self.root.Children()?.InsertAtTop(&pane)?;
        self.pane = Some(pane);
        self.page_box = None;
        self.scroller = None;
        self.header = None;
        self.build_header(gfx, None)?;
        self.build_page(gfx, None)
    }

    fn side_rect(&self, section: Section) -> Rect {
        let i = Section::ALL.iter().position(|x| *x == section).unwrap_or(0);
        (SIDE_X, SIDE_TOP + i as f32 * SIDE_ROW, SIDEBAR_W - 2.0 * SIDE_X, SIDE_ITEM_H)
    }

    /// The selection behind the section shown: none over search results.
    fn show_side_highlight(&self, on: bool) -> Result<()> {
        match &self.side_highlight {
            Some(h) => h.SetOpacity(if on { 1.0 } else { 0.0 }),
            None => Ok(()),
        }
    }

    /// The search field: a capsule, a magnifier, what is typed.
    fn draw_search(&mut self, gfx: &Gfx) -> Result<()> {
        let Some(surface) = self.search_surface.clone() else {
            return Ok(());
        };
        let (_, _, w, h) = SEARCH_BOX;
        let text = self.config.theme.text;
        let soft = self.config.theme.text_secondary;
        let typed = !self.search.text().is_empty();
        let room = w - SEARCH_TEXT - if typed { CLEAR_W } else { 10.0 };
        let field = (SEARCH_TEXT, 0.0, room, h);
        let line = self.search.line(gfx, &self.formats.label, room, h)?;
        let glyph = gfx.layout("\u{E721}", &self.formats.reset, h)?;
        let clear = gfx.layout("\u{E8BB}", &self.formats.clear, h)?;
        let hint = if self.lang == Lang::Fr { "Rechercher" } else { "Search" };
        let hint = gfx.layout(hint, &self.formats.label, h)?;
        let focused = self.searching;
        gfx.draw(&surface, self.scale, |ctx| {
            gfx::fill_rounded(ctx, gfx::rect(0.0, 0.0, w, h), 8.0, if focused { FIELD_ON } else { FIELD })?;
            gfx::draw_text(ctx, &glyph, 12.0, 0.0, soft)?;
            if typed {
                gfx::draw_text(ctx, &clear, w - CLEAR_W + (CLEAR_W - clear.width) / 2.0, 0.0, soft)?;
            } else {
                gfx::draw_text(ctx, &hint, SEARCH_TEXT + if focused { 4.0 } else { 0.0 }, 0.0, soft)?;
            }
            if typed && !focused {
                line.draw_text(ctx, field, text)
            } else if focused {
                line.draw(ctx, field, 18.0, text)
            } else {
                Ok(())
            }
        })
    }

    /// The settings for the page: the section's, or those the search finds.
    fn matching(&self) -> Vec<usize> {
        if self.search.text().trim().is_empty() {
            model::section_settings(self.section, &self.config)
        } else {
            model::search(self.search.text())
        }
    }

    /// The search changed: show what it finds, from the top.
    fn searched(&mut self, gfx: &Gfx) -> Result<()> {
        let now_search = !self.search.text().trim().is_empty();
        let dir = search_direction(self.in_search, now_search);
        self.in_search = now_search;
        self.show_side_highlight(!now_search)?;
        self.draw_search(gfx)?;
        self.build_header(gfx, dir)?;
        self.build_page(gfx, dir)?;
        self.update_hover()
    }

    /// Gives the search the keyboard's focus, or takes it back.
    fn focus_search(&mut self, gfx: &Gfx, on: bool) -> Result<()> {
        if self.searching == on {
            return Ok(());
        }
        self.searching = on;
        self.draw_search(gfx)
    }

    /// The sidebar's text: the sections, "reset all" and "open the file".
    fn draw_sidebar(&self, gfx: &Gfx) -> Result<()> {
        let Some(surface) = &self.sidebar else {
            return Ok(());
        };
        let s = self.scale;
        let f = &self.formats;
        let text = self.config.theme.text;
        let soft = self.config.theme.text_secondary;
        let fr = self.lang == Lang::Fr;
        let entries = Section::ALL
            .iter()
            .map(|sec| {
                Ok((
                    gfx.layout(&sec.icon().to_string(), &f.icon, SIDE_ITEM_H)?,
                    gfx.layout(sec.name(self.lang), &f.label, SIDE_ITEM_H)?,
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        let h = FILE_BUTTON.3;
        let file_icon = gfx.layout("\u{E8A7}", &f.icon, h)?;
        let file = gfx.layout(if fr { "Ouvrir le fichier" } else { "Open the file" }, &f.small, h)?;
        let reset_icon = gfx.layout(RESET_GLYPH, &f.icon, h)?;
        let (reset_text, reset_color) = match (self.confirm_reset, fr) {
            (true, true) => ("Cliquer pour confirmer", ERROR_TEXT),
            (true, false) => ("Click to confirm", ERROR_TEXT),
            (false, true) => ("Tout réinitialiser", soft),
            (false, false) => ("Reset all", soft),
        };
        let reset = gfx.layout(reset_text, &f.small, h)?;
        gfx.draw(surface, s, |ctx| {
            for (i, (icon, label)) in entries.iter().enumerate() {
                let y = SIDE_TOP + i as f32 * SIDE_ROW;
                gfx::draw_text(ctx, icon, SIDE_X + 12.0, y, text)?;
                gfx::draw_text(ctx, label, SIDE_X + 40.0, y, text)?;
            }
            let (x, y, _, _) = RESET_ALL_BUTTON;
            gfx::draw_text(ctx, &reset_icon, x + 12.0, y, reset_color)?;
            gfx::draw_text(ctx, &reset, x + 40.0, y, reset_color)?;
            let (x, y, _, _) = FILE_BUTTON;
            gfx::draw_text(ctx, &file_icon, x + 12.0, y, soft)?;
            gfx::draw_text(ctx, &file, x + 40.0, y, soft)?;
            Ok(())
        })
    }

    /// The section's title and, if the file has an error, a line saying so.
    fn build_header(&mut self, gfx: &Gfx, transition: Option<f32>) -> Result<()> {
        let Some(header_clip) = self.header_clip.clone() else {
            return Ok(());
        };
        let s = self.scale;
        let f = &self.formats;
        let fr = self.lang == Lang::Fr;
        let title = match (self.search.text().trim().is_empty(), fr) {
            (true, _) => self.section.name(self.lang),
            (false, true) => "Résultats",
            (false, false) => "Results",
        };
        let title = gfx.layout(title, &f.title, 28.0)?;
        let error = match &self.error {
            Some(_) => Some(gfx.layout(
                if fr {
                    "Le fichier de configuration contient une erreur : rien n'est enregistré"
                } else {
                    "The config file has an error: nothing is saved"
                },
                &f.sub,
                16.0,
            )?),
            None => None,
        };
        let text = self.config.theme.text;
        let w = CLOSE_BUTTON.0 - SIDEBAR_W - 4.0;
        let surface = gfx.surface((w * s).round(), (HEADER_H * s).round())?;
        gfx.draw(&surface, s, |ctx| {
            let y = if error.is_some() { 6.0 } else { 15.0 };
            gfx::draw_text(ctx, &title, CARD_X + 4.0, y, text)?;
            if let Some(e) = &error {
                gfx::draw_text(ctx, e, CARD_X + 4.0, 35.0, ERROR_TEXT)?;
            }
            Ok(())
        })?;
        let sprite = gfx.sprite(&surface)?;
        sprite.SetOffset(v3(0.0, 0.0))?;
        let children = header_clip.Children()?;
        if let Some(dir) = transition {
            if let Some(old) = self.header.take() {
                slide_fade_out(gfx, &old.cast()?, -dir * TITLE_SHIFT * s)?;
                self.leaving_headers.push(old);
            }
            children.InsertAtTop(&sprite)?;
            slide_fade_in(gfx, &sprite.cast()?, dir * TITLE_SHIFT * s)?;
            self.arm_page_cleanup();
        } else {
            if let Some(old) = self.header.take() {
                children.Remove(&old)?;
            }
            children.InsertAtTop(&sprite)?;
        }
        self.header = Some(sprite);
        Ok(())
    }

    /// Called by the host after Windows has settled a display change.
    pub fn refresh_displays(&mut self, gfx: &Gfx) {
        let screens = screens::Screens::read(self.has_screens(), self.lang);
        if screens != self.screens {
            self.screens = screens;
            if let Err(e) = self.refresh_page(gfx) {
                crate::log!("settings displays: {e}");
            }
        }
    }

    fn build_page(&mut self, gfx: &Gfx, transition: Option<f32>) -> Result<()> {
        self.listed = self.matching();
        self.screens = screens::Screens::read(self.has_screens(), self.lang);
        self.scroll = 0.0;
        let Some(pane) = self.pane.clone() else {
            return Err(Error::from(E_FAIL));
        };
        let s = self.scale;
        if let Some(dir) = transition {
            if let Some(v) = &self.page_hover {
                let _ = v.SetOpacity(0.0);
            }
            if let Some(old) = self.page_box.take() {
                slide_fade_out(gfx, &old.cast()?, -dir * PAGE_OUT_SHIFT * s)?;
                self.leaving_pages.push(old);
            }
            let (page_box, scroller) = make_page_box(gfx, s)?;
            pane.Children()?.InsertAtTop(&page_box)?;
            self.page_box = Some(page_box.clone());
            self.scroller = Some(scroller);
            self.refresh_page(gfx)?;
            slide_fade_in(gfx, &page_box.cast()?, dir * PAGE_IN_SHIFT * s)?;
            self.arm_page_cleanup();
            Ok(())
        } else {
            if self.page_box.is_none() {
                let (page_box, scroller) = make_page_box(gfx, s)?;
                pane.Children()?.InsertAtTop(&page_box)?;
                self.page_box = Some(page_box);
                self.scroller = Some(scroller);
            }
            self.refresh_page(gfx)
        }
    }

    fn arm_page_cleanup(&self) {
        unsafe {
            SetTimer(
                Some(self.hwnd),
                TIMER_PAGE_GONE,
                Motion::Panels.wait(PAGE_IN_MS as u64) + 40,
                None,
            );
        }
    }

    fn clear_leaving(&mut self) -> Result<()> {
        if let Some(pane) = &self.pane {
            let children = pane.Children()?;
            for v in self.leaving_pages.drain(..) {
                let _ = children.Remove(&v);
            }
        } else {
            self.leaving_pages.clear();
        }
        if let Some(header_clip) = &self.header_clip {
            let children = header_clip.Children()?;
            for v in self.leaving_headers.drain(..) {
                let _ = children.Remove(&v);
            }
        } else {
            self.leaving_headers.clear();
        }
        Ok(())
    }

    fn has_screens(&self) -> bool {
        self.listed.iter().any(|&i| matches!(SETTINGS[i].control, Control::Screens))
    }

    /// Rebuild the current section's cards and controls without losing
    /// the scroll position if a display disappears or returns.
    fn refresh_page(&mut self, gfx: &Gfx) -> Result<()> {
        let s = self.scale;
        let scroller = self.scroller.clone().ok_or_else(|| Error::from(E_FAIL))?;
        scroller.Children()?.RemoveAll()?;
        self.hover = None;
        self.dragging = None;
        self.pressed_update = None;
        self.focused_update = None;
        self.update_block = None;
        self.focus_ring = None;
        let f = &self.formats;
        let theme = &self.config.theme;
        let (text, soft, accent) = (theme.text, theme.text_secondary, theme.accent);
        let right = CARD_X + CARD_W - CARD_PAD;
        let left = CARD_X + CARD_PAD;

        // Text, measured first: segment widths depend on it. (By the
        // section's settings: `self.page` is still the last section's when
        // switching.)
        struct RowText {
            label: gfx::TextBlock,
            sub: Option<gfx::TextBlock>,
            options: Vec<gfx::TextBlock>,
        }
        self.listed = self.matching();
        let indices = self.listed.clone();
        let mut texts = Vec::new();
        for &i in &indices {
            let st = &SETTINGS[i];
            let options = match &st.control {
                Control::Choice(opts) | Control::Chips(opts) => opts
                    .iter()
                    .map(|o| gfx.layout(o.label(self.lang), &f.small, SEGMENT_H))
                    .collect::<Result<Vec<_>>>()?,
                Control::Screens => self.screens.labels(self.lang)
                    .zip(self.screens.rects(0.0))
                    .map(|(label, rect)| {
                        crate::start::centred(gfx, label, &f.small, rect.2 - 12.0, SEGMENT_H)
                    })
                    .collect::<Result<Vec<_>>>()?,
                _ => Vec::new(),
            };
            let label = if matches!(st.control, Control::Screens)
                && self.screens.offline(screens::setting(&self.config, st.section))
            {
                if self.lang == Lang::Fr { "Écrans · Principal temporaire" } else { "Screens · Using main for now" }
            } else {
                st.label(self.lang)
            };
            texts.push(RowText {
                label: gfx.layout(label, &f.label, 20.0)?,
                sub: match st.sub_label(self.lang) {
                    Some(t) => Some(gfx.layout(t, &f.sub, 16.0)?),
                    None => None,
                },
                options,
            });
        }

        // Rows: a control too wide to sit beside its text (with its reset
        // button) goes under it.
        let widths = |i: usize| {
            let Some(t) = indices.iter().position(|&j| j == i).and_then(|k| texts.get(k)) else {
                return (0.0, 0.0);
            };
            let text_w = t.label.width.max(t.sub.as_ref().map_or(0.0, |b| b.width));
            let control_w = match &SETTINGS[i].control {
                Control::Toggle => TOGGLE.0,
                Control::Slider { .. } | Control::Speed => SLIDER_W + 12.0 + VALUE_W,
                Control::Choice(_) => segment_widths(&t.options).iter().sum::<f32>() + 4.0,
                Control::Chips(_) | Control::Screens => 0.0,
            };
            (text_w, control_w + RESET_SIZE + 8.0)
        };
        self.page = model::page(&indices, self.screens.len(), &widths);

        // Live GitHub release status and action buttons inside the Updates card.
        struct UpdateDraw {
            y: f32,
            icon: Option<(gfx::TextBlock, Color)>,
            title: gfx::TextBlock,
            title_color: Color,
            meta: Option<gfx::TextBlock>,
            sub: Option<(gfx::TextBlock, f32, Color)>,
            buttons: Vec<(UpdateButton, gfx::TextBlock, Color)>,
        }
        let mut update_draw: Option<UpdateDraw> = None;
        if let Some(row_idx) = self.page.rows.iter().position(|r| {
            SETTINGS[r.setting].table == "general" && SETTINGS[r.setting].key == "check_updates"
        }) {
            let fr = self.lang == Lang::Fr;
            let cur = updater::current_version();
            let check_lbl = if matches!(self.update_status, UpdateStatus::Checking) {
                if fr { "Vérification…" } else { "Checking…" }
            } else if fr {
                "Vérifier maintenant"
            } else {
                "Check now"
            };
            let check_block = gfx.layout(check_lbl, &f.small, UPDATE_BTN_H)?;
            let check_w = (check_block.width + 26.0).max(96.0);

            match &self.update_status {
                UpdateStatus::Available(info) => {
                    let ver = info.version.trim_start_matches(['v', 'V']);
                    let meta_text = match info.installer_size {
                        Some(sz) => format!("v{cur} → v{ver} · {}", format::bytes(sz, self.lang)),
                        None => format!("v{cur} → v{ver}"),
                    };
                    let meta_block = gfx.layout(&meta_text, &f.sub, 20.0)?;
                    let badge_block = gfx.layout("\u{E896}", &f.badge, 20.0)?;
                    let title_max = (right - left - meta_block.width - 14.0 - badge_block.width - 8.0).max(120.0);
                    let title_str = if fr {
                        format!("Mise à jour v{ver} disponible")
                    } else {
                        format!("Update v{ver} available")
                    };
                    let title_block = trimmed_text(gfx, &title_str, &f.label, title_max, 20.0)?;

                    let summary = info.summary.trim();
                    let (sub, btn_rel_y) = if !summary.is_empty() {
                        let (sb, sh) = wrapped_text(gfx, summary, &f.sub, right - left, 34.0)?;
                        (Some((sb, 36.0, text.with_alpha(0.84))), 36.0 + sh + 10.0)
                    } else {
                        (None, 42.0)
                    };
                    let extra_h = btn_rel_y + UPDATE_BTN_H + 12.0;
                    let status_y = insert_update_row(&mut self.page, row_idx, extra_h);
                    let btn_y = status_y + btn_rel_y;

                    let dl_lbl = if fr { "Télécharger" } else { "Download" };
                    let dl_block = gfx.layout(dl_lbl, &f.small_semi, UPDATE_BTN_H)?;
                    let dl_w = (dl_block.width + 28.0).max(92.0);
                    let notes_lbl = if fr { "Notes de version" } else { "Release notes" };
                    let notes_block = gfx.layout(notes_lbl, &f.small, UPDATE_BTN_H)?;
                    let notes_w = (notes_block.width + 24.0).max(96.0);

                    let dl_rect = (left, btn_y, dl_w, UPDATE_BTN_H);
                    let notes_rect = (left + dl_w + UPDATE_BTN_GAP, btn_y, notes_w, UPDATE_BTN_H);
                    let check_x = (right - check_w).max(notes_rect.0 + notes_rect.2 + UPDATE_BTN_GAP);
                    let check_rect = (check_x, btn_y, check_w, UPDATE_BTN_H);

                    let buttons = vec![
                        (
                            UpdateButton {
                                kind: UpdateButtonKind::Download,
                                rect: dl_rect,
                                primary: true,
                                enabled: true,
                            },
                            dl_block,
                            Color::rgba(255, 255, 255, 255),
                        ),
                        (
                            UpdateButton {
                                kind: UpdateButtonKind::ReleaseNotes,
                                rect: notes_rect,
                                primary: false,
                                enabled: true,
                            },
                            notes_block,
                            text,
                        ),
                        (
                            UpdateButton {
                                kind: UpdateButtonKind::CheckNow,
                                rect: check_rect,
                                primary: false,
                                enabled: true,
                            },
                            check_block,
                            text,
                        ),
                    ];
                    self.update_block = Some(UpdateBlock {
                        y: status_y,
                        h: extra_h,
                        buttons: buttons.iter().map(|(b, _, _)| b.clone()).collect(),
                    });
                    update_draw = Some(UpdateDraw {
                        y: status_y,
                        icon: Some((badge_block, UPDATE_AVAIL_ACCENT)),
                        title: title_block,
                        title_color: text,
                        meta: Some(meta_block),
                        sub,
                        buttons,
                    });
                }
                other => {
                    let extra_h = UPDATE_ROW_COMPACT_H;
                    let status_y = insert_update_row(&mut self.page, row_idx, extra_h);
                    let btn_rect = (
                        right - check_w,
                        status_y + (extra_h - UPDATE_BTN_H) / 2.0,
                        check_w,
                        UPDATE_BTN_H,
                    );
                    let text_max = (btn_rect.0 - left - 14.0).max(120.0);
                    let enabled = !matches!(other, UpdateStatus::Checking);
                    let (icon, title_str, title_color, sub_str) = match other {
                        UpdateStatus::Idle => (
                            None,
                            if fr {
                                format!("Version actuelle : v{cur}")
                            } else {
                                format!("Current version: v{cur}")
                            },
                            text,
                            if fr {
                                "Vérifier sur GitHub Releases".to_string()
                            } else {
                                "Check GitHub Releases".to_string()
                            },
                        ),
                        UpdateStatus::Checking => (
                            None,
                            if fr {
                                "Recherche de mise à jour…".to_string()
                            } else {
                                "Checking for updates…".to_string()
                            },
                            text,
                            if fr {
                                format!("Version actuelle : v{cur}")
                            } else {
                                format!("Current version: v{cur}")
                            },
                        ),
                        UpdateStatus::UpToDate { current } => {
                            let ver = current.trim_start_matches(['v', 'V']);
                            (
                                Some((gfx.layout("\u{E73E}", &f.badge, 20.0)?, UPDATE_OK_ACCENT)),
                                if fr {
                                    "Taskless est à jour".to_string()
                                } else {
                                    "Taskless is up to date".to_string()
                                },
                                text,
                                if fr {
                                    format!("Version v{ver} installée")
                                } else {
                                    format!("Installed version v{ver}")
                                },
                            )
                        }
                        UpdateStatus::Error(msg) => (
                            None,
                            if fr {
                                "Impossible de vérifier les mises à jour".to_string()
                            } else {
                                "Could not check for updates".to_string()
                            },
                            ERROR_TEXT,
                            msg.clone(),
                        ),
                        UpdateStatus::Available(_) => unreachable!(),
                    };
                    let icon_w = icon.as_ref().map_or(0.0, |(b, _)| b.width + 8.0);
                    let title_block =
                        trimmed_text(gfx, &title_str, &f.label, (text_max - icon_w).max(80.0), 20.0)?;
                    let sub_block = trimmed_text(gfx, &sub_str, &f.sub, text_max, 16.0)?;
                    let btn_text_color = if enabled { text } else { soft.with_alpha(0.7) };
                    let btn = UpdateButton {
                        kind: UpdateButtonKind::CheckNow,
                        rect: btn_rect,
                        primary: false,
                        enabled,
                    };
                    self.update_block = Some(UpdateBlock {
                        y: status_y,
                        h: extra_h,
                        buttons: vec![btn.clone()],
                    });
                    update_draw = Some(UpdateDraw {
                        y: status_y,
                        icon,
                        title: title_block,
                        title_color,
                        meta: None,
                        sub: Some((sub_block, 33.0, soft)),
                        buttons: vec![(btn, check_block, btn_text_color)],
                    });
                }
            }
        }

        // The cards' titles: among results, with their section's name.
        let results = !self.search.text().trim().is_empty();
        let mut titles = Vec::new();
        for &(y, i) in &self.page.titles {
            let title = SETTINGS[i].title.map_or("", |t| t[(self.lang != Lang::Fr) as usize]);
            let section = SETTINGS[i].section.name(self.lang);
            let title = if results && section != title { format!("{section}  ›  {title}") } else { title.to_string() };
            titles.push((y, gfx.layout(&title, &f.side_title, TITLE_H)?));
        }
        let none = if indices.is_empty() {
            let text = if self.lang == Lang::Fr { "Aucun réglage trouvé" } else { "No setting found" };
            Some(gfx.layout(text, &f.label, 60.0)?)
        } else {
            None
        };

        // The reset glyph, drawn once for every row.
        let glyph = gfx.layout(RESET_GLYPH, &f.reset, RESET_SIZE)?;
        let reset_surface = gfx.surface((RESET_SIZE * s).round(), (RESET_SIZE * s).round())?;
        gfx.draw(&reset_surface, s, |ctx| {
            gfx::draw_text(ctx, &glyph, (RESET_SIZE - glyph.width) / 2.0, 0.0, soft)
        })?;
        let reset_brush = gfx.compositor.CreateSurfaceBrushWithSurface(&reset_surface)?;

        // Every control's place, and its shapes: tracks and outlines under
        // the selection, which is under the text; knobs and thumbs on top.
        let mut rows = Vec::new();
        let mut tracks: Vec<ShapeVisual> = Vec::new();
        let mut selections: Vec<ShapeVisual> = Vec::new();
        let mut tops: Vec<Visual> = Vec::new();
        for (r, t) in self.page.rows.iter().zip(&texts) {
            let st = &SETTINGS[r.setting];
            let module_chips = matches!(st.control, Control::Chips(_));
            let cy = match st.control {
                Control::Chips(_) => r.y + CHIPS_LABEL_H / 2.0,
                Control::Screens => r.y + model::SCREENS_LABEL_H / 2.0,
                _ if r.stacked => r.y + model::text_height(st) - 4.0 + SEGMENT_H / 2.0 + 2.0,
                _ => r.y + (r.h - st.preview_h()) / 2.0,
            };
            let (geom, part, control_left) = match &st.control {
                Control::Toggle => {
                    let rect = (right - TOGGLE.0, cy - TOGGLE.1 / 2.0, TOGGLE.0, TOGGLE.1);
                    let px = snap(rect, s);
                    let (track, brush) = shape(gfx, TOGGLE_OFF, px, px.3 / 2.0, None)?;
                    let k = (KNOB * s).round();
                    let inset = ((px.3 - k) / 2.0).round();
                    let (knob, _) = shape(
                        gfx,
                        Color::rgba(255, 255, 255, 255),
                        (px.0 + inset, px.1 + inset, k, k),
                        k / 2.0,
                        None,
                    )?;
                    tops.push(track.cast()?);
                    tops.push(knob.cast()?);
                    (Geom::Toggle(rect), Part::Toggle { on: false, brush, knob }, rect.0)
                }
                Control::Choice(_) => {
                    let widths = segment_widths(&t.options);
                    let total: f32 = widths.iter().sum::<f32>() + 4.0;
                    let start = if r.stacked { left - 2.0 } else { right - total };
                    let mut x = start + 2.0;
                    let segments: Vec<Rect> = widths
                        .iter()
                        .map(|w| {
                            let r = (x, cy - SEGMENT_H / 2.0, *w, SEGMENT_H);
                            x += w;
                            r
                        })
                        .collect();
                    let track = snap((start, cy - SEGMENT_H / 2.0 - 2.0, total, SEGMENT_H + 4.0), s);
                    tracks.push(shape(gfx, TRACK, track, 9.0 * s, None)?.0);
                    let first = segments.first().copied().unwrap_or_default();
                    let (pill, _) = shape(gfx, PILL, snap(first, s), 7.0 * s, None)?;
                    pill.SetOpacity(0.0)?;
                    selections.push(pill.clone());
                    (Geom::Choice(segments), Part::Choice { selected: None, pill }, start)
                }
                Control::Slider { .. } | Control::Speed => {
                    let track = (right - VALUE_W - 12.0 - SLIDER_W, cy - 2.0, SLIDER_W, 4.0);
                    let px = snap(track, s);
                    tracks.push(shape(gfx, SLIDER_TRACK, px, px.3 / 2.0, None)?.0);
                    let (fill, _) = shape(gfx, accent, px, px.3 / 2.0, None)?;
                    selections.push(fill.clone());
                    let d = (THUMB * s).round();
                    let (thumb, _) = shape(
                        gfx,
                        Color::rgba(255, 255, 255, 255),
                        (px.0, (cy * s).round() - (d / 2.0).round(), d, d),
                        d / 2.0,
                        None,
                    )?;
                    thumb.SetCenterPoint(windows_numerics::Vector3 {
                        X: d / 2.0,
                        Y: d / 2.0,
                        Z: 0.0,
                    })?;
                    tops.push(thumb.cast()?);
                    let label = gfx.surface((VALUE_W * s).round(), (20.0 * s).round())?;
                    let sprite = gfx.sprite(&label)?;
                    sprite.SetOffset(v3(
                        ((track.0 + track.2 + 12.0) * s).round(),
                        ((cy - 10.0) * s).round(),
                    ))?;
                    tops.push(sprite.cast()?);
                    let part = Part::Slider {
                        value: f64::NAN,
                        shown: String::new(),
                        fill,
                        thumb,
                        label,
                    };
                    (Geom::Slider(track), part, track.0)
                }
                Control::Chips(_) | Control::Screens => {
                    let (rects, start) = if module_chips {
                        let columns = model::chip_columns();
                        let rects = (0..t.options.len())
                            .map(|i| {
                                let (col, line) = ((i % columns) as f32, (i / columns) as f32);
                                (
                                    left + col * (CHIP_W + CHIP_GAP),
                                    r.y + CHIPS_LABEL_H + line * (CHIP_H + CHIP_GAP),
                                    CHIP_W,
                                    CHIP_H,
                                )
                            })
                            .collect();
                        (rects, right)
                    } else {
                        let rects = self.screens.rects(r.y);
                        let start = rects[0].0;
                        (rects, start)
                    };
                    let mut fills = Vec::new();
                    for rc in &rects {
                        let px = snap(*rc, s);
                        tracks.push(shape(gfx, CHIP_EDGE, px, 8.0 * s, Some(1.0))?.0);
                        let (fill, _) = shape(gfx, accent.with_alpha(0.85), px, 8.0 * s, None)?;
                        fill.SetOpacity(0.0)?;
                        selections.push(fill.clone());
                        fills.push(fill);
                    }
                    let part = Part::Chips {
                        on: vec![false; rects.len()],
                        fills,
                    };
                    (Geom::Chips(rects), part, start)
                }
            };
            // The reset button: left of the control, or at the label
            // line's end when the control sits under the text.
            let reset = if r.stacked || module_chips {
                (right - RESET_SIZE, r.y + 8.0, RESET_SIZE, RESET_SIZE)
            } else {
                (control_left - 8.0 - RESET_SIZE, cy - RESET_SIZE / 2.0, RESET_SIZE, RESET_SIZE)
            };
            let reset_visual = gfx.compositor.CreateSpriteVisual()?;
            reset_visual.SetBrush(&reset_brush)?;
            let rp = snap(reset, s);
            reset_visual.SetOffset(v3(rp.0, rp.1))?;
            reset_visual.SetSize(v2((RESET_SIZE * s).round(), (RESET_SIZE * s).round()))?;
            reset_visual.SetOpacity(0.0)?;
            tops.push(reset_visual.cast()?);
            rows.push(Row {
                setting: r.setting,
                y: r.y,
                h: r.h,
                geom,
                part,
                reset,
                reset_visual,
                resettable: false,
            });
        }

        if let Some(ud) = &update_draw {
            for (btn, _, _) in &ud.buttons {
                let px = snap(btn.rect, s);
                let (bg, edge) = if btn.primary {
                    (UPDATE_PRIMARY, UPDATE_PRIMARY_RIM)
                } else if btn.enabled {
                    (UPDATE_BTN_BG, CHIP_EDGE)
                } else {
                    (UPDATE_BTN_DISABLED_BG, UPDATE_BTN_DISABLED_EDGE)
                };
                tracks.push(shape(gfx, bg, px, 8.0 * s, None)?.0);
                tracks.push(shape(gfx, edge, px, 8.0 * s, Some(1.0))?.0);
            }
        }
        let (focus_ring, _) = shape(gfx, FOCUS_RING, (0.0, 0.0, 1.0, 1.0), 9.5 * s, Some(1.5 * s))?;
        focus_ring.SetOpacity(0.0)?;
        tops.push(focus_ring.clone().cast()?);
        self.focus_ring = Some(focus_ring);

        // Below the controls: cards and separators.
        // Room for the note when there is nothing on it.
        let height = if none.is_some() { 120.0 } else { self.page.height };
        let under = gfx.surface((PANE_W * s).round(), (height * s).round())?;
        let cards = self.page.cards.clone();
        let update_sep_y = update_draw.as_ref().map(|u| u.y);
        gfx.draw(&under, s, |ctx| {
            for (top, h) in &cards {
                gfx::fill_rounded(ctx, gfx::rect(CARD_X, *top, CARD_W, *h), 12.0, CARD)?;
                gfx::stroke_rounded(
                    ctx,
                    gfx::rect(CARD_X + 0.5 / s, top + 0.5 / s, CARD_W - 1.0 / s, h - 1.0 / s),
                    12.0,
                    1.0 / s,
                    CARD_EDGE,
                )?;
            }
            for row in &rows {
                if !cards.iter().any(|(top, _)| (top - row.y).abs() < 0.01) {
                    let y = ((row.y * s).round() - 0.5) / s;
                    let r = gfx::rect(left, y, CARD_W - 2.0 * CARD_PAD, 1.0 / s);
                    gfx::fill_rounded(ctx, r, 0.0, SEPARATOR)?;
                }
            }
            if let Some(uy) = update_sep_y {
                let y = ((uy * s).round() - 0.5) / s;
                let r = gfx::rect(left, y, CARD_W - 2.0 * CARD_PAD, 1.0 / s);
                gfx::fill_rounded(ctx, r, 0.0, SEPARATOR)?;
            }
            Ok(())
        })?;
        let children = scroller.Children()?;
        children.InsertAtTop(&gfx.sprite(&under)?)?;
        for v in &tracks {
            children.InsertAtTop(v)?;
        }
        for v in &selections {
            children.InsertAtTop(v)?;
        }
        let (page_hover, _) = shape(gfx, HOVER, (0.0, 0.0, 1.0, 1.0), 7.0 * s, None)?;
        page_hover.SetOpacity(0.0)?;
        gfx.implicit(&page_hover.cast()?, &["Opacity"], 120)?;
        children.InsertAtTop(&page_hover)?;
        self.page_hover = Some(page_hover);

        // Labels.
        let over = gfx.surface((PANE_W * s).round(), (height * s).round())?;
        gfx.draw(&over, s, |ctx| {
            for (y, title) in &titles {
                gfx::draw_text(ctx, title, CARD_X + 4.0, *y - 1.0, soft)?;
            }
            if let Some(none) = &none {
                gfx::draw_text(ctx, none, CARD_X + (CARD_W - none.width) / 2.0, 60.0, soft)?;
            }
            for (row, t) in rows.iter().zip(&texts) {
                let body = row.h - SETTINGS[row.setting].preview_h();
                let stacked = body > model::text_height(&SETTINGS[row.setting]) + 0.5;
                match (&t.sub, &row.geom) {
                    (_, Geom::Chips(_)) => {
                        let h = if matches!(SETTINGS[row.setting].control, Control::Screens) {
                            model::SCREENS_LABEL_H
                        } else {
                            CHIPS_LABEL_H
                        };
                        gfx::draw_text(ctx, &t.label, left, row.y + (h - 20.0) / 2.0, text)?;
                    }
                    (Some(sub), _) => {
                        gfx::draw_text(ctx, &t.label, left, row.y + 11.0, text)?;
                        gfx::draw_text(ctx, sub, left, row.y + 32.0, soft)?;
                    }
                    (None, _) => {
                        let h = if stacked { body - model::STACKED_H + 6.0 } else { body };
                        gfx::draw_text(ctx, &t.label, left, row.y + (h - 20.0) / 2.0, text)?
                    }
                }
                let rects = match &row.geom {
                    Geom::Choice(segments) => segments,
                    Geom::Chips(rects) => rects,
                    _ => continue,
                };
                for (rc, b) in rects.iter().zip(&t.options) {
                    let x = rc.0 + (rc.2 - b.width) / 2.0;
                    let y = rc.1 + (rc.3 - SEGMENT_H) / 2.0;
                    gfx::draw_text(ctx, b, x, y, text)?;
                }
            }
            if let Some(ud) = &update_draw {
                let title_y = ud.y + 11.0;
                let mut tx = left;
                if let Some((icon, color)) = &ud.icon {
                    gfx::draw_text(ctx, icon, left, title_y, *color)?;
                    tx += icon.width + 8.0;
                }
                gfx::draw_text(ctx, &ud.title, tx, title_y, ud.title_color)?;
                if let Some(meta) = &ud.meta {
                    gfx::draw_text(ctx, meta, right - meta.width, title_y, soft)?;
                }
                if let Some((sub, rel_y, color)) = &ud.sub {
                    gfx::draw_text(ctx, sub, left, ud.y + *rel_y, *color)?;
                }
                for (btn, lbl, color) in &ud.buttons {
                    let x = btn.rect.0 + (btn.rect.2 - lbl.width) / 2.0;
                    let y = btn.rect.1 + (btn.rect.3 - UPDATE_BTN_H) / 2.0;
                    gfx::draw_text(ctx, lbl, x, y, *color)?;
                }
            }
            Ok(())
        })?;
        children.InsertAtTop(&gfx.sprite(&over)?)?;
        for v in &tops {
            children.InsertAtTop(v)?;
        }
        // The picture under its setting, at the bottom of its row.
        self.mockup = None;
        if let Some(r) = rows.iter().find(|r| SETTINGS[r.setting].preview) {
            let holder = gfx.compositor.CreateContainerVisual()?;
            let top = r.y + r.h - model::PREVIEW_H + 2.0;
            holder.SetOffset(v3((left * s).round(), (top * s).round()))?;
            children.InsertAtTop(&holder)?;
            self.mockup = Some((holder, String::new()));
        }

        self.rows = rows;
        self.scroll = self.scroll.min((self.page.height - (WIN_H - HEADER_H)).max(0.0));
        let implicit = scroller.ImplicitAnimations()?;
        scroller.SetImplicitAnimations(None)?;
        scroller.SetOffset(v3(0.0, -(self.scroll * s).round()))?;
        scroller.SetImplicitAnimations(&implicit)?;
        self.apply_values(gfx, false)?;
        for row in &self.rows {
            gfx.implicit(&row.reset_visual.cast()?, &["Opacity"], 150)?;
            match &row.part {
                Part::Toggle { knob, .. } => gfx.implicit(&knob.cast()?, &["Offset"], 180)?,
                Part::Choice { pill, .. } => {
                    gfx.implicit(&pill.cast()?, &["Offset", "Size", "Opacity"], 220)?
                }
                Part::Chips { fills, .. } => {
                    for f in fills {
                        gfx.implicit(&f.cast()?, &["Opacity"], 150)?;
                    }
                }
                Part::Slider { thumb, .. } => gfx.implicit(&thumb.cast()?, &["Scale"], 120)?,
            }
        }
        Ok(())
    }

    /// Moves every control to the value in `self.config`.
    fn apply_values(&mut self, gfx: &Gfx, animate: bool) -> Result<()> {
        for i in 0..self.rows.len() {
            let st: &'static model::Setting = &SETTINGS[self.rows[i].setting];
            let resettable = !st.is_default(&self.config);
            if resettable != self.rows[i].resettable {
                self.rows[i].resettable = resettable;
                self.rows[i]
                    .reset_visual
                    .SetOpacity(if resettable { 1.0 } else { 0.0 })?;
            }
            let Some(value) = st.current(&self.config) else {
                continue;
            };
            match &st.control {
                Control::Toggle => {
                    self.set_toggle(gfx, i, value.as_bool().unwrap_or(false), animate)?
                }
                Control::Choice(opts) => self.set_choice(i, model::choice_index(opts, &value))?,
                Control::Screens => {
                    let active = self.screens.active(screens::setting(&self.config, st.section));
                    self.set_chips(i, &active)?;
                }
                Control::Slider { .. } | Control::Speed => {
                    // Not while it is dragged: the pointer has it.
                    if self.dragging != Some(i) {
                        // A speed that follows the general one stands there.
                        let own = model::number(&value);
                        let v = own.unwrap_or(self.config.general.animation_speed as f64);
                        self.set_slider(gfx, i, v, own.is_none())?;
                    }
                }
                Control::Chips(opts) => {
                    let list = model::strings(&value);
                    let want: Vec<bool> = opts
                        .iter()
                        .map(|o| matches!(o.value, model::Val::S(v) if list.iter().any(|x| x == v)))
                        .collect();
                    self.set_chips(i, &want)?;
                }
            }
        }
        self.show_mockup(gfx)
    }

    /// The picture of the Alt+Tab style chosen, redrawn when it changes.
    fn show_mockup(&mut self, gfx: &Gfx) -> Result<()> {
        let style = self.config.alt_tab.style.clone();
        let s = self.scale;
        let Some((holder, shown)) = self.mockup.as_mut() else {
            return Ok(());
        };
        if *shown == style {
            return Ok(());
        }
        let w = CARD_W - 2.0 * CARD_PAD;
        let picture = crate::switch_mockup::build(gfx, &style, w, model::PREVIEW_H - 14.0, s)?;
        let children = holder.Children()?;
        children.RemoveAll()?;
        children.InsertAtTop(&picture)?;
        *shown = style;
        Ok(())
    }

    fn set_toggle(&mut self, gfx: &Gfx, row: usize, value: bool, animate: bool) -> Result<()> {
        let s = self.scale;
        let accent = self.config.theme.accent;
        let Some(r) = self.rows.get_mut(row) else {
            return Ok(());
        };
        let (Geom::Toggle(rect), Part::Toggle { on, brush, knob }) = (&r.geom, &mut r.part) else {
            return Ok(());
        };
        if *on == value {
            return Ok(());
        }
        *on = value;
        let px = snap(*rect, s);
        let k = (KNOB * s).round();
        let inset = ((px.3 - k) / 2.0).round();
        let x = if value { px.0 + px.2 - inset - k } else { px.0 + inset };
        knob.SetOffset(v3(x, px.1 + inset))?;
        let color = if value { accent } else { TOGGLE_OFF };
        if animate {
            animate_color(gfx, brush, color)
        } else {
            brush.SetColor(gfx::ui_color(color))
        }
    }

    fn set_choice(&mut self, row: usize, index: Option<usize>) -> Result<()> {
        let s = self.scale;
        let Some(r) = self.rows.get_mut(row) else {
            return Ok(());
        };
        let (Geom::Choice(segments), Part::Choice { selected, pill }) = (&r.geom, &mut r.part) else {
            return Ok(());
        };
        if *selected == index && index.is_some() {
            return Ok(());
        }
        *selected = index;
        match index.and_then(|i| segments.get(i)) {
            Some(seg) => {
                let p = snap((seg.0 + 1.0, seg.1 + 1.0, seg.2 - 2.0, seg.3 - 2.0), s);
                pill.SetOffset(v3(p.0, p.1))?;
                pill.SetSize(v2(p.2, p.3))?;
                pill.SetOpacity(1.0)
            }
            None => pill.SetOpacity(0.0),
        }
    }

    fn set_chips(&mut self, row: usize, want: &[bool]) -> Result<()> {
        let Some(Row {
            part: Part::Chips { on, fills },
            ..
        }) = self.rows.get_mut(row)
        else {
            return Ok(());
        };
        for ((o, f), w) in on.iter_mut().zip(fills.iter()).zip(want) {
            if *o != *w {
                *o = *w;
                f.SetOpacity(if *w { 1.0 } else { 0.0 })?;
            }
        }
        Ok(())
    }

    /// Shows `v` on a slider, named "Auto" if it only `follows` another
    /// setting. True if it changed.
    fn set_slider(&mut self, gfx: &Gfx, row: usize, v: f64, follows: bool) -> Result<bool> {
        let s = self.scale;
        let lang = self.lang;
        let text = self.config.theme.text;
        let format = self.formats.label.clone();
        let Some(r) = self.rows.get_mut(row) else {
            return Ok(false);
        };
        let st = &SETTINGS[r.setting];
        let Some(model::Range { min, max, step, unit, .. }) = st.range() else {
            return Ok(false);
        };
        let (Geom::Slider(track), Part::Slider { value, shown, fill, thumb, label }) = (&r.geom, &mut r.part)
        else {
            return Ok(false);
        };
        let name = if follows {
            "Auto".to_string()
        } else if matches!(st.control, Control::Speed) {
            model::speed_name(v, lang)
        } else {
            model::format_number(v, step, unit, lang)
        };
        if *value == v && *shown == name {
            return Ok(false);
        }
        *value = v;
        *shown = name;
        let px = snap(*track, s);
        let fraction = model::slider_fraction(min, max, v) as f32;
        let cx = (px.0 + fraction * px.2).round();
        let d = (THUMB * s).round();
        let cy = px.1 + px.3 / 2.0;
        thumb.SetOffset(v3(cx - (d / 2.0).round(), (cy - d / 2.0).round()))?;
        fill.SetSize(v2((cx - px.0).max(0.0), px.3))?;
        let color = if follows { self.config.theme.text_secondary } else { text.with_alpha(0.85) };
        let block = gfx.layout(shown, &format, 20.0)?;
        gfx.draw(label, s, |ctx| gfx::draw_text(ctx, &block, VALUE_W - block.width, 0.0, color))?;
        Ok(true)
    }

    fn show_section(&mut self, gfx: &Gfx, section: Section) -> Result<()> {
        let results = self.in_search || !self.search.text().is_empty();
        if section == self.section && !results {
            return Ok(());
        }
        let dir = if self.in_search {
            -1.0
        } else {
            section_direction(self.section, section)
        };
        self.section = section;
        self.in_search = false;
        if results {
            self.search.clear();
            self.draw_search(gfx)?;
            self.show_side_highlight(true)?;
        }
        if let Some(h) = &self.side_highlight {
            let r = snap(self.side_rect(section), self.scale);
            h.SetOffset(v3(r.0, r.1))?;
        }
        self.build_header(gfx, Some(dir))?;
        self.build_page(gfx, Some(dir))?;
        self.update_hover()
    }

    fn scroll_by(&mut self, dips: f32) -> Result<()> {
        let max = (self.page.height - (WIN_H - HEADER_H)).max(0.0);
        let to = (self.scroll + dips).clamp(0.0, max);
        if to == self.scroll {
            return Ok(());
        }
        self.scroll = to;
        if let Some(sc) = &self.scroller {
            sc.SetOffset(v3(0.0, -(to * self.scale).round()))?;
        }
        self.update_hover()
    }

    /// The caret goes under the pointer, at `x` in the window.
    fn place_in_search(&mut self, gfx: &Gfx, x: f32, extend: bool) -> Result<()> {
        let x = x - SEARCH_BOX.0 - SEARCH_TEXT;
        self.search.place(gfx, &self.formats.label, SEARCH_BOX.3, x, extend)?;
        self.draw_search(gfx)
    }

    /// A point in window pixels, in DIPs.
    fn dips(&self, lp: LPARAM) -> (f32, f32) {
        (
            crate::win::x_lparam(lp) as f32 / self.scale,
            crate::win::y_lparam(lp) as f32 / self.scale,
        )
    }

    /// A window point in page coordinates, if it is over the pane.
    fn page_point(&self, x: f32, y: f32) -> Option<(f32, f32)> {
        (x >= SIDEBAR_W && y >= HEADER_H).then_some((x - SIDEBAR_W, y - HEADER_H + self.scroll))
    }

    fn button_at(x: f32, y: f32) -> Option<Button> {
        if model::inside(CLOSE_BUTTON, x, y) {
            Some(Button::Close)
        } else if model::inside(FILE_BUTTON, x, y) {
            Some(Button::File)
        } else if model::inside(RESET_ALL_BUTTON, x, y) {
            Some(Button::ResetAll)
        } else {
            None
        }
    }

    /// What is under a page point.
    fn page_target(&self, px: f32, py: f32) -> Option<(usize, Target)> {
        let rows: Vec<_> = self
            .rows
            .iter()
            .map(|r| (r.y, r.h, &r.geom, r.resettable.then_some(r.reset)))
            .collect();
        target_at(&rows, px, py)
    }

    fn update_button_at(&self, px: f32, py: f32) -> Option<usize> {
        let block = self.update_block.as_ref()?;
        block
            .buttons
            .iter()
            .position(|b| b.enabled && model::inside(b.rect, px, py))
    }

    fn activate_update_button(&self, idx: usize) -> Option<Action> {
        let btn = self.update_block.as_ref()?.buttons.get(idx)?;
        if !btn.enabled {
            return None;
        }
        match btn.kind {
            UpdateButtonKind::CheckNow => Some(Action::CheckUpdates),
            UpdateButtonKind::Download => match &self.update_status {
                UpdateStatus::Available(info) => {
                    Some(Action::OpenUpdateUrl(info.download_url().to_string()))
                }
                _ => None,
            },
            UpdateButtonKind::ReleaseNotes => match &self.update_status {
                UpdateStatus::Available(info) => {
                    Some(Action::OpenUpdateUrl(info.release_url.clone()))
                }
                _ => None,
            },
        }
    }

    fn clear_update_focus(&mut self) -> Result<()> {
        if self.focused_update.take().is_some()
            && let Some(ring) = &self.focus_ring
        {
            ring.SetOpacity(0.0)?;
        }
        Ok(())
    }

    fn sync_focus_ring(&self) -> Result<()> {
        let Some(ring) = &self.focus_ring else {
            return Ok(());
        };
        let target = self
            .focused_update
            .and_then(|idx| self.update_block.as_ref()?.buttons.get(idx))
            .filter(|b| b.enabled);
        match target {
            Some(btn) => {
                let p = snap(
                    (btn.rect.0 - 2.0, btn.rect.1 - 2.0, btn.rect.2 + 4.0, btn.rect.3 + 4.0),
                    self.scale,
                );
                ring.SetOffset(v3(p.0, p.1))?;
                ring.SetSize(v2(p.2, p.3))?;
                ring.SetOpacity(1.0)
            }
            None => ring.SetOpacity(0.0),
        }
    }

    fn ensure_update_visible(&mut self, snap_now: bool) -> Result<()> {
        let Some(block) = &self.update_block else {
            return Ok(());
        };
        let view_h = WIN_H - HEADER_H;
        let max_scroll = (self.page.height - view_h).max(0.0);
        let bottom = block.y + block.h + 24.0;
        let top = (block.y - 84.0).max(0.0);
        let target = if bottom > self.scroll + view_h {
            (bottom - view_h).clamp(0.0, max_scroll)
        } else if top < self.scroll {
            top.clamp(0.0, max_scroll)
        } else {
            self.scroll
        };
        if (target - self.scroll).abs() < 0.5 {
            return Ok(());
        }
        if snap_now {
            self.scroll = target;
            if let Some(sc) = &self.scroller {
                let implicit = sc.ImplicitAnimations()?;
                sc.SetImplicitAnimations(None)?;
                sc.SetOffset(v3(0.0, -(target * self.scale).round()))?;
                sc.SetImplicitAnimations(&implicit)?;
            }
            self.update_hover()
        } else {
            self.scroll_by(target - self.scroll)
        }
    }

    fn hover_at(&self, x: f32, y: f32) -> Option<Hover> {
        if let Some(b) = Self::button_at(x, y) {
            return Some(Hover::Button(b));
        }
        if let Some(sec) = model::sidebar_at(x, y) {
            let shown = sec == self.section && self.search.text().is_empty();
            return (!shown).then_some(Hover::Side(sec));
        }
        let (px, py) = self.page_point(x, y)?;
        if let Some(idx) = self.update_button_at(px, py) {
            return Some(Hover::Update(idx));
        }
        let (row, target) = self.page_target(px, py)?;
        Some(Hover::Page(row, target))
    }

    /// Finds what is under the pointer again (after a scroll or a new
    /// page) and highlights it.
    fn update_hover(&mut self) -> Result<()> {
        let hover = match (self.pointer, self.dragging) {
            (Some((x, y)), None) => self.hover_at(x, y),
            _ => None,
        };
        self.set_hover(hover)
    }

    fn set_hover(&mut self, hover: Option<Hover>) -> Result<()> {
        if hover == self.hover {
            return Ok(());
        }
        let s = self.scale;
        // The slider whose thumb was enlarged goes back.
        if let Some(Hover::Page(row, Target::Slider)) = self.hover
            && let Some(Row {
                part: Part::Slider { thumb, .. },
                ..
            }) = self.rows.get(row)
        {
            thumb.SetScale(windows_numerics::Vector3 {
                X: 1.0,
                Y: 1.0,
                Z: 1.0,
            })?;
        }
        self.hover = hover;
        let place = |v: &ShapeVisual, r: Rect| -> Result<()> {
            let p = snap(r, s);
            v.SetOffset(v3(p.0, p.1))?;
            v.SetSize(v2(p.2, p.3))?;
            v.SetOpacity(1.0)
        };
        let (mut hot_rect, mut page_rect) = (None, None);
        match hover {
            Some(Hover::Button(b)) => {
                hot_rect = Some(match b {
                    Button::Close => CLOSE_BUTTON,
                    Button::File => FILE_BUTTON,
                    Button::ResetAll => RESET_ALL_BUTTON,
                })
            }
            Some(Hover::Side(sec)) => hot_rect = Some(self.side_rect(sec)),
            Some(Hover::Page(row, target)) => {
                if let Some(r) = self.rows.get(row) {
                    page_rect = match (target, &r.geom, &r.part) {
                        (Target::Reset, _, _) => Some(r.reset),
                        (Target::Toggle, _, _) => Some((CARD_X + 4.0, r.y + 3.0, CARD_W - 8.0, r.h - 6.0)),
                        (Target::Segment(j), Geom::Choice(segs), Part::Choice { selected, .. }) => {
                            segs.get(j).filter(|_| *selected != Some(j)).map(|g| {
                                (g.0 + 1.0, g.1 + 1.0, g.2 - 2.0, g.3 - 2.0)
                            })
                        }
                        (Target::Chip(j), Geom::Chips(chips), _) => chips.get(j).copied(),
                        (Target::Slider, _, Part::Slider { thumb, .. }) => {
                            thumb.SetScale(windows_numerics::Vector3 {
                                X: 1.2,
                                Y: 1.2,
                                Z: 1.0,
                            })?;
                            None
                        }
                        _ => None,
                    };
                }
            }
            Some(Hover::Update(idx)) => {
                page_rect = self
                    .update_block
                    .as_ref()
                    .and_then(|b| b.buttons.get(idx))
                    .filter(|b| b.enabled)
                    .map(|b| b.rect);
            }
            None => {}
        }
        if let Some(v) = &self.hot {
            match hot_rect {
                Some(r) => place(v, r)?,
                None => v.SetOpacity(0.0)?,
            }
        }
        if let Some(v) = &self.page_hover {
            match page_rect {
                Some(r) => place(v, r)?,
                None => v.SetOpacity(0.0)?,
            }
        }
        Ok(())
    }

    /// A press on the page: the control under it changes (and says what
    /// to write), or a slider starts following the pointer.
    fn press_page(&mut self, gfx: &Gfx, px: f32, py: f32) -> Result<Option<Action>> {
        let Some((i, target)) = self.page_target(px, py) else {
            return Ok(None);
        };
        let st: &'static model::Setting = &SETTINGS[self.rows[i].setting];
        let write = |value: toml_edit::Value| {
            Some(Action::Write {
                table: st.table,
                key: st.key,
                value,
            })
        };
        match (target, &st.control) {
            (Target::Reset, _) => Ok(Some(Action::Reset {
                table: st.table,
                key: st.key,
            })),
            (Target::Toggle, Control::Toggle) => {
                let Part::Toggle { on, .. } = &self.rows[i].part else {
                    return Ok(None);
                };
                let value = !*on;
                self.set_toggle(gfx, i, value, true)?;
                Ok(write(value.into()))
            }
            (Target::Segment(j), Control::Choice(opts)) => {
                let Part::Choice { selected, .. } = &self.rows[i].part else {
                    return Ok(None);
                };
                match opts.get(j) {
                    Some(o) if *selected != Some(j) => {
                        self.set_choice(i, Some(j))?;
                        self.set_hover(None)?;
                        Ok(write(model::opt_value(o)))
                    }
                    _ => Ok(None),
                }
            }
            (Target::Slider, Control::Slider { .. } | Control::Speed) => {
                self.dragging = Some(i);
                self.set_hover(None)?;
                Ok(self.drag_to(gfx, px)?)
            }
            (Target::Chip(j), Control::Screens) => {
                let current = screens::setting(&self.config, st.section);
                Ok(self.screens.press(current, j).and_then(write))
            }
            (Target::Chip(j), Control::Chips(opts)) => {
                let Some(model::Val::S(value)) = opts.get(j).map(|o| o.value) else {
                    return Ok(None);
                };
                let current = st
                    .current(&self.config)
                    .map(|v| model::strings(&v))
                    .unwrap_or_default();
                if let Part::Chips { on, .. } = &self.rows[i].part {
                    let mut want = on.clone();
                    if let Some(w) = want.get_mut(j) {
                        *w = !*w;
                    }
                    self.set_chips(i, &want)?;
                }
                let list = model::toggle_chip(&current, opts, value);
                let array = toml_edit::Array::from_iter(list.iter().map(|s| s.as_str()));
                Ok(write(toml_edit::Value::Array(array)))
            }
            _ => Ok(None),
        }
    }

    /// The dragged slider follows the pointer; a new step is previewed
    /// (applied without writing) when the setting allows it.
    fn drag_to(&mut self, gfx: &Gfx, px: f32) -> Result<Option<Action>> {
        let Some(i) = self.dragging else {
            return Ok(None);
        };
        let Some(r) = self.rows.get(i) else {
            return Ok(None);
        };
        let st: &'static model::Setting = &SETTINGS[r.setting];
        let (Some(range), Geom::Slider(track)) = (st.range(), &r.geom) else {
            return Ok(None);
        };
        let fraction = ((px - track.0) / track.2) as f64;
        let v = model::slider_value(range.min, range.max, range.step, fraction);
        let integer = range.integer;
        if self.set_slider(gfx, i, v, false)? && st.previews() && self.error.is_none() {
            return Ok(Some(Action::Preview {
                table: st.table,
                key: st.key,
                value: model::number_value(v, integer),
            }));
        }
        Ok(None)
    }

    /// The slider let go: its value is written (if it is not the file's).
    fn release_slider(&mut self) -> Option<Action> {
        let i = self.dragging.take()?;
        let r = self.rows.get(i)?;
        let st = &SETTINGS[r.setting];
        let integer = st.range()?.integer;
        let Part::Slider { value, .. } = &r.part else {
            return None;
        };
        Some(Action::Write {
            table: st.table,
            key: st.key,
            value: model::number_value(*value, integer),
        })
    }

    /// Handles a message of the window. The result is the message's
    /// result (None: the default) and what the app should do.
    pub fn handle(
        &mut self,
        gfx: &Gfx,
        msg: u32,
        wp: WPARAM,
        lp: LPARAM,
    ) -> (Option<LRESULT>, Option<Action>) {
        let done = Some(LRESULT(0));
        let result = (|| -> Result<(Option<LRESULT>, Option<Action>)> {
            Ok(match msg {
                WM_MOUSEMOVE => {
                    // Debug builds, TASKLESS_DEMO_SETTINGS_HOVER: no leave
                    // tracking, so a posted move keeps its hover for a
                    // screenshot (the real pointer is elsewhere).
                    let demo = cfg!(debug_assertions)
                        && std::env::var_os("TASKLESS_DEMO_SETTINGS_HOVER").is_some();
                    if !self.tracking && !demo {
                        let mut t = TRACKMOUSEEVENT {
                            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: self.hwnd,
                            dwHoverTime: 0,
                        };
                        unsafe {
                            let _ = TrackMouseEvent(&mut t);
                        }
                        self.tracking = true;
                    }
                    let (x, y) = self.dips(lp);
                    self.pointer = Some((x, y));
                    if self.search.dragging {
                        self.place_in_search(gfx, x, true)?;
                        return Ok((done, None));
                    }
                    if self.dragging.is_some() {
                        let action = self.drag_to(gfx, x - SIDEBAR_W)?;
                        return Ok((done, action));
                    }
                    self.update_hover()?;
                    (done, None)
                }
                WM_MOUSELEAVE => {
                    self.tracking = false;
                    self.pointer = None;
                    if self.dragging.is_none() {
                        self.set_hover(None)?;
                    }
                    (done, None)
                }
                WM_LBUTTONDOWN => {
                    let (x, y) = self.dips(lp);
                    self.clear_update_focus()?;
                    unsafe {
                        SetCapture(self.hwnd);
                    }
                    if model::inside(SEARCH_BOX, x, y) {
                        let right = SEARCH_BOX.0 + SEARCH_BOX.2;
                        self.searching = true;
                        if x >= right - CLEAR_W && !self.search.text().is_empty() {
                            self.search.clear();
                            self.searched(gfx)?;
                        } else {
                            self.search.dragging = true;
                            let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                            self.place_in_search(gfx, x, shift)?;
                        }
                        return Ok((done, None));
                    }
                    self.focus_search(gfx, false)?;
                    if let Some(b) = Self::button_at(x, y) {
                        self.pressed = Some(b);
                        return Ok((done, None));
                    }
                    if let Some(sec) = model::sidebar_at(x, y) {
                        self.show_section(gfx, sec)?;
                        return Ok((done, None));
                    }
                    if let Some((px, py)) = self.page_point(x, y) {
                        if let Some(idx) = self.update_button_at(px, py) {
                            self.pressed_update = Some(idx);
                            return Ok((done, None));
                        }
                        if self.error.is_none() {
                            let action = self.press_page(gfx, px, py)?;
                            return Ok((done, action));
                        }
                    }
                    (done, None)
                }
                WM_LBUTTONUP => {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    let (x, y) = self.dips(lp);
                    if std::mem::take(&mut self.search.dragging) {
                        return Ok((done, None));
                    }
                    if let Some(action) = self.release_slider() {
                        self.update_hover()?;
                        return Ok((done, Some(action)));
                    }
                    if let Some(pressed_idx) = self.pressed_update.take() {
                        let action = self
                            .page_point(x, y)
                            .and_then(|(px, py)| self.update_button_at(px, py))
                            .filter(|&idx| idx == pressed_idx)
                            .and_then(|idx| self.activate_update_button(idx));
                        self.update_hover()?;
                        return Ok((done, action));
                    }
                    let pressed = self.pressed.take();
                    let action = match (pressed, Self::button_at(x, y)) {
                        (Some(Button::Close), Some(Button::Close)) => Some(Action::Close),
                        (Some(Button::File), Some(Button::File)) => Some(Action::OpenFile),
                        (Some(Button::ResetAll), Some(Button::ResetAll)) => {
                            if self.confirm_reset {
                                self.confirm_reset = false;
                                unsafe {
                                    let _ = KillTimer(Some(self.hwnd), TIMER_CONFIRM);
                                }
                                self.draw_sidebar(gfx)?;
                                (self.error.is_none()).then_some(Action::ResetAll)
                            } else {
                                self.confirm_reset = true;
                                unsafe {
                                    SetTimer(Some(self.hwnd), TIMER_CONFIRM, CONFIRM_MS, None);
                                }
                                self.draw_sidebar(gfx)?;
                                None
                            }
                        }
                        _ => None,
                    };
                    (done, action)
                }
                WM_TIMER if wp.0 == TIMER_CONFIRM => {
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_CONFIRM);
                    }
                    self.confirm_reset = false;
                    self.draw_sidebar(gfx)?;
                    (done, None)
                }
                WM_TIMER if wp.0 == TIMER_PAGE_GONE => {
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_PAGE_GONE);
                    }
                    self.clear_leaving()?;
                    (done, None)
                }
                WM_CAPTURECHANGED => {
                    self.search.dragging = false;
                    self.pressed_update = None;
                    let action = self.release_slider();
                    (done, action)
                }
                WM_MOUSEWHEEL => {
                    let delta = ((wp.0 >> 16) & 0xFFFF) as i16 as f32 / 120.0;
                    self.scroll_by(-delta * WHEEL_STEP)?;
                    (done, None)
                }
                WM_KEYDOWN => {
                    let vk = VIRTUAL_KEY(wp.0 as u16);
                    let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
                    // AltGr is Ctrl and Alt: it types characters.
                    let ctrl = down(VK_CONTROL) && !down(VK_MENU);
                    if self.searching && !matches!(vk, VK_UP | VK_DOWN) {
                        match self.search.key(self.hwnd, vk.0, ctrl, down(VK_SHIFT)) {
                            Edit::Ignored => {}
                            Edit::Moved => {
                                self.draw_search(gfx)?;
                                return Ok((done, None));
                            }
                            Edit::Text => {
                                self.searched(gfx)?;
                                return Ok((done, None));
                            }
                        }
                    }
                    match vk {
                        VK_TAB => {
                            let enabled: Vec<usize> = self
                                .update_block
                                .as_ref()
                                .map(|b| {
                                    b.buttons
                                        .iter()
                                        .enumerate()
                                        .filter(|(_, btn)| btn.enabled)
                                        .map(|(i, _)| i)
                                        .collect()
                                })
                                .unwrap_or_default();
                            if enabled.is_empty() {
                                (None, None)
                            } else {
                                self.focus_search(gfx, false)?;
                                let shift = down(VK_SHIFT);
                                let next = match self.focused_update.and_then(|cur| {
                                    enabled.iter().position(|&idx| idx == cur)
                                }) {
                                    Some(pos) if shift => {
                                        enabled[(pos + enabled.len() - 1) % enabled.len()]
                                    }
                                    Some(pos) => enabled[(pos + 1) % enabled.len()],
                                    None if shift => *enabled.last().unwrap(),
                                    None => enabled[0],
                                };
                                self.focused_update = Some(next);
                                self.ensure_update_visible(false)?;
                                self.sync_focus_ring()?;
                                (done, None)
                            }
                        }
                        VK_RETURN | VK_SPACE if !self.searching && self.focused_update.is_some() => {
                            let action = self
                                .focused_update
                                .and_then(|idx| self.activate_update_button(idx));
                            (done, action)
                        }
                        VK_ESCAPE if !self.search.text().is_empty() => {
                            self.clear_update_focus()?;
                            self.search.clear();
                            self.searched(gfx)?;
                            (done, None)
                        }
                        _ if ctrl && vk.0 == b'F' as u16 => {
                            self.clear_update_focus()?;
                            self.searching = true;
                            self.search.key(self.hwnd, VK_A.0, true, false);
                            self.draw_search(gfx)?;
                            (done, None)
                        }
                        VK_ESCAPE => (done, Some(Action::Close)),
                        _ if ctrl && vk.0 == b'W' as u16 => (done, Some(Action::Close)),
                        VK_UP | VK_DOWN => {
                            self.clear_update_focus()?;
                            let i = Section::ALL.iter().position(|x| *x == self.section).unwrap_or(0);
                            let n = Section::ALL.len();
                            let next = if vk == VK_UP { (i + n - 1) % n } else { (i + 1) % n };
                            self.show_section(gfx, Section::ALL[next])?;
                            (done, None)
                        }
                        VK_NEXT => {
                            self.scroll_by(WIN_H / 2.0)?;
                            (done, None)
                        }
                        VK_PRIOR => {
                            self.scroll_by(-WIN_H / 2.0)?;
                            (done, None)
                        }
                        _ => (None, None),
                    }
                }
                // Typing goes to the search, wherever the focus was.
                WM_CHAR => {
                    if self.search.character(wp.0 as u16) {
                        self.clear_update_focus()?;
                        self.searching = true;
                        self.searched(gfx)?;
                    }
                    (done, None)
                }
                WM_CLOSE => (done, Some(Action::Close)),
                WM_DPICHANGED => {
                    let dpi = (wp.0 & 0xFFFF) as f32;
                    let r = unsafe { &*(lp.0 as *const RECT) };
                    unsafe {
                        let _ = SetWindowPos(
                            self.hwnd,
                            None,
                            r.left,
                            r.top,
                            r.right - r.left,
                            r.bottom - r.top,
                            SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                    self.scale = dpi / 96.0;
                    crate::log!("settings: laid out again at scale {}", self.scale);
                    self.build(gfx)?;
                    (done, None)
                }
                WM_MOUSEACTIVATE => (Some(LRESULT(MA_ACTIVATE as isize)), None),
                _ => (None, None),
            })
        })();
        result.unwrap_or_else(|e| {
            crate::log!("settings: {e}");
            (None, None)
        })
    }
}

/// Direction a settings page transition moves (`+1.0` enters from below when
/// stepping down the sidebar, `-1.0` from above when stepping up).
fn section_direction(from: Section, to: Section) -> f32 {
    let index = |sec: Section| Section::ALL.iter().position(|x| *x == sec).unwrap_or(0);
    if index(to) >= index(from) { 1.0 } else { -1.0 }
}

/// Only animate when crossing between a section page and search results;
/// refining a search query updates in place without re-fading on each key.
fn search_direction(was_search: bool, now_search: bool) -> Option<f32> {
    match (was_search, now_search) {
        (false, true) => Some(1.0),
        (true, false) => Some(-1.0),
        _ => None,
    }
}

fn make_page_box(gfx: &Gfx, s: f32) -> Result<(ContainerVisual, ContainerVisual)> {
    let c = &gfx.compositor;
    let size = v2((PANE_W * s).round(), ((WIN_H - HEADER_H) * s).round());
    let page_box = c.CreateContainerVisual()?;
    page_box.SetOffset(v3(0.0, 0.0))?;
    page_box.SetSize(size)?;
    let scroller = c.CreateContainerVisual()?;
    scroller.SetSize(size)?;
    page_box.Children()?.InsertAtTop(&scroller)?;
    gfx.implicit(&scroller.cast()?, &["Offset"], 160)?;
    Ok((page_box, scroller))
}

fn slide_fade_in(gfx: &Gfx, visual: &Visual, from_y: f32) -> Result<()> {
    let c = &gfx.compositor;
    let ease = gfx.ease()?;
    let span = Motion::Panels.span(PAGE_IN_MS);
    let slide = c.CreateScalarKeyFrameAnimation()?;
    slide.InsertKeyFrame(0.0, from_y)?;
    slide.InsertKeyFrameWithEasingFunction(1.0, 0.0, &ease)?;
    slide.SetDuration(span)?;
    let fade = c.CreateScalarKeyFrameAnimation()?;
    fade.InsertKeyFrame(0.0, 0.0)?;
    fade.InsertKeyFrameWithEasingFunction(1.0, 1.0, &ease)?;
    fade.SetDuration(span)?;
    visual.StartAnimation(h!("Offset.Y"), &slide)?;
    visual.StartAnimation(h!("Opacity"), &fade)
}

fn slide_fade_out(gfx: &Gfx, visual: &Visual, to_y: f32) -> Result<()> {
    let c = &gfx.compositor;
    let ease = gfx.ease()?;
    let span = Motion::Panels.span(PAGE_OUT_MS);
    let slide = c.CreateScalarKeyFrameAnimation()?;
    slide.InsertKeyFrameWithEasingFunction(1.0, to_y, &ease)?;
    slide.SetDuration(span)?;
    let fade = c.CreateScalarKeyFrameAnimation()?;
    fade.InsertKeyFrameWithEasingFunction(1.0, 0.0, &ease)?;
    fade.SetDuration(span)?;
    visual.StartAnimation(h!("Offset.Y"), &slide)?;
    visual.StartAnimation(h!("Opacity"), &fade)
}

/// `WM_NCHITTEST` for the settings window, answered without the app (it
/// also comes while the app is busy creating or moving the window): the
/// header and the sidebar's top drag the window, the rest is client.
pub fn hit_test(hwnd: HWND, lp: LPARAM) -> u32 {
    let mut r = RECT::default();
    unsafe {
        let _ = GetWindowRect(hwnd, &mut r);
    }
    let scale = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32 / 96.0;
    let x = (crate::win::x_lparam(lp) - r.left) as f32 / scale;
    let y = (crate::win::y_lparam(lp) - r.top) as f32 / scale;
    if is_caption(x, y) { HTCAPTION } else { HTCLIENT }
}

/// Whether a window point (DIPs) drags the window.
pub fn is_caption(x: f32, y: f32) -> bool {
    if model::inside(CLOSE_BUTTON, x, y) || model::inside(SEARCH_BOX, x, y) {
        return false;
    }
    if x < SIDEBAR_W {
        y < SIDE_TOP - 4.0
    } else {
        y < HEADER_H - 6.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_header_and_sidebar_top_drag_the_window() {
        assert!(is_caption(400.0, 20.0));
        // Around the search field, not on it.
        assert!(is_caption(60.0, 5.0));
        assert!(!is_caption(60.0, 20.0));
        assert!(!is_caption(60.0, SIDE_TOP + 5.0));
        assert!(!is_caption(400.0, HEADER_H + 10.0));
        let (x, y, w, h) = CLOSE_BUTTON;
        assert!(!is_caption(x + w / 2.0, y + h / 2.0));
    }

    #[test]
    fn targets_are_found_under_the_pointer() {
        let toggle = Geom::Toggle((400.0, 10.0, 40.0, 24.0));
        let choice = Geom::Choice(vec![(300.0, 60.0, 60.0, 26.0), (360.0, 60.0, 60.0, 26.0)]);
        let slider = Geom::Slider((250.0, 120.0, 170.0, 4.0));
        let chips = Geom::Chips(vec![(34.0, 190.0, 84.0, 28.0)]);
        let reset = (360.0, 10.0, 24.0, 24.0);
        let rows = vec![
            (0.0, 46.0, &toggle, Some(reset)),
            (46.0, 46.0, &choice, None),
            (92.0, 60.0, &slider, None),
            (152.0, 80.0, &chips, None),
        ];
        // A toggle's whole row, but its reset button first.
        assert_eq!(target_at(&rows, 100.0, 20.0), Some((0, Target::Toggle)));
        assert_eq!(target_at(&rows, 370.0, 20.0), Some((0, Target::Reset)));
        assert_eq!(target_at(&rows, 370.0, 70.0), Some((1, Target::Segment(1))));
        assert_eq!(target_at(&rows, 100.0, 70.0), None);
        // A slider is grabbed a little around its track.
        assert_eq!(target_at(&rows, 245.0, 128.0), Some((2, Target::Slider)));
        assert_eq!(target_at(&rows, 100.0, 122.0), None);
        assert_eq!(target_at(&rows, 50.0, 200.0), Some((3, Target::Chip(0))));
        // Outside the cards: nothing.
        assert_eq!(target_at(&rows, 5.0, 20.0), None);
        let hidden = vec![(0.0, 46.0, &toggle, None)];
        assert_eq!(target_at(&hidden, 370.0, 20.0), Some((0, Target::Toggle)));
    }

    #[test]
    fn controls_land_on_whole_pixels() {
        let r = snap((10.3, 7.7, 40.0, 24.0), 1.25);
        assert_eq!(r, (13.0, 10.0, 50.0, 30.0));
        assert_eq!(r.0.fract(), 0.0);
        assert_eq!((r.0 + r.2).fract(), 0.0);
    }

    #[test]
    fn page_transition_direction_follows_sidebar_and_search_mode() {
        assert_eq!(section_direction(Section::General, Section::Dock), 1.0);
        assert_eq!(section_direction(Section::General, Section::Look), 1.0);
        assert_eq!(section_direction(Section::Look, Section::Animations), -1.0);
        assert_eq!(section_direction(Section::Bar, Section::General), -1.0);
        assert_eq!(search_direction(false, true), Some(1.0));
        assert_eq!(search_direction(true, false), Some(-1.0));
        assert_eq!(search_direction(true, true), None);
        assert_eq!(search_direction(false, false), None);
    }

    #[test]
    fn insert_update_row_expands_card_and_shifts_following_cards_without_overlap() {
        let general = model::section_settings(Section::General, &Config::default());
        let mut p = model::page(&general, 2, &|_| (160.0, 80.0));
        let idx = p
            .rows
            .iter()
            .position(|r| SETTINGS[r.setting].key == "check_updates")
            .unwrap();
        let before_h = p.height;
        let before_cards = p.cards.clone();
        let status_y = insert_update_row(&mut p, idx, 124.0);
        assert!((status_y - (p.rows[idx].y + p.rows[idx].h)).abs() < 0.01);
        assert!((p.height - (before_h + 124.0)).abs() < 0.01);
        let last_card = p.cards.last().unwrap();
        assert!((last_card.1 - (before_cards.last().unwrap().1 + 124.0)).abs() < 0.01);
        assert!(status_y + 124.0 <= last_card.0 + last_card.1 + 0.01);

        // Also when cards appear after the Updates card (e.g., search results).
        let mixed: Vec<usize> = general
            .into_iter()
            .chain(model::section_settings(Section::Bar, &Config::default()))
            .collect();
        let mut p2 = model::page(&mixed, 2, &|_| (140.0, 80.0));
        let idx2 = p2
            .rows
            .iter()
            .position(|r| SETTINGS[r.setting].key == "check_updates")
            .unwrap();
        let status_y2 = insert_update_row(&mut p2, idx2, 90.0);
        for (t, c) in p2.titles.iter().zip(&p2.cards) {
            assert!((t.0 + TITLE_H - c.0).abs() < 0.01);
        }
        for pair in p2.cards.windows(2) {
            assert!(pair[1].0 >= pair[0].0 + pair[0].1 + model::CARD_GAP - 0.01);
        }
        for r in p2.rows.iter().skip(idx2 + 1) {
            assert!(r.y >= status_y2 + 90.0 - 0.01);
        }
    }
}
