//! The top bar: Start glyph and active app on the left; stats, status icons
//! and the clock on the right. One bar per screen.
//!
//! The whole bar is one surface, redrawn only when its text changes (once
//! per stats tick, on the minute, or when the active app changes).

use crate::config::{Color, Config};
use crate::gfx::{self, Edge, Gfx, Glass, TextBlock};
use crate::hdr;
use crate::shell::appbar;
use crate::win::{self, Monitor};
use taffy::prelude::*;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::Common::D2D1_GRADIENT_STOP;
use windows::Win32::Graphics::Direct2D::{
    D2D1_EXTEND_MODE_CLAMP, D2D1_GAMMA_2_2, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
    D2D1_INTERPOLATION_MODE_LINEAR, D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_ROUNDED_RECT, ID2D1Bitmap1,
    ID2D1DeviceContext, ID2D1LinearGradientBrush, ID2D1RenderTarget,
};
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

pub const TIMER_HIDE: usize = 30;

/// Cross-fade between two looks of the bar background.
const BACKDROP_FADE_MS: i64 = 160;
/// How far the bar reaches over the top of the window below (DIPs), to
/// hide the 1–2 px borders and accent lines many windows draw there.
const OVERLAP: f32 = 2.0;
/// Rows of the window below that the bar samples.
const SAMPLE_ROWS: i32 = 8;
/// Tray icons are drawn at the small icon size (DIPs).
pub const TRAY_ICON: f32 = 16.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StatKind {
    Cpu,
    Gpu,
    Memory,
    Network,
}

impl StatKind {
    pub fn from_module(name: &str) -> Option<Self> {
        match name {
            "cpu" | "cpu_freq" => Some(Self::Cpu),
            "gpu" | "gpu_temp" | "gpu_power" | "vram" => Some(Self::Gpu),
            "ram" => Some(Self::Memory),
            "net" | "net_down" | "net_up" => Some(Self::Network),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone {
    Start,
    App,
    Stat(StatKind),
    /// A tray icon: its index in `Content::tray`.
    Tray(usize),
    /// The arrow that opens the tray icons kept out of the bar.
    TrayMore,
    Sound,
    Network,
    Control,
    Clock,
}

/// A tray icon as the bar draws it.
pub struct TrayGlyph {
    pub key: crate::tray::Key,
    /// Side of `pixels` (premultiplied BGRA).
    pub size: u32,
    pub pixels: Vec<u8>,
}

/// What the bar shows; built by the app from its current state.
pub struct Content {
    pub app: String,
    /// (module name, text) in display order.
    pub modules: Vec<(String, String)>,
    pub clock: String,
    pub network_glyph: char,
    /// The sound icon: the volume's level, or muted.
    pub sound_glyph: char,
    pub lang: crate::format::Lang,
    /// Tray icons, left to right (only on the bar that hosts them).
    pub tray: Vec<TrayGlyph>,
    /// Some icons are kept out of the bar: show the arrow that lists them.
    pub tray_more: bool,
}

enum Piece {
    Logo,
    Text(TextBlock, Color),
    /// An icon font's glyph, as wide as its ink, which starts this far
    /// into its block.
    Glyph(TextBlock, Color, f32),
    /// The tray arrow: a visual of its own, which turns; as a glyph.
    Arrow(TextBlock, f32),
    Control,
    Icon(ID2D1Bitmap1),
}

pub struct TopBar {
    pub hwnd: HWND,
    pub monitor: Monitor,
    scale: f32,
    reserved: bool,
    registered: bool,
    height_px: i32,
    _target: DesktopWindowTarget,
    _glass: Glass,
    stage: ContainerVisual,
    content: SpriteVisual,
    surface: CompositionDrawingSurface,
    width: f32,
    height: f32,
    zones: Vec<(Zone, D2D_RECT_F)>,
    /// Where the last piece (or its capsule) ends, in DIPs: what the
    /// volume indicator lines up with.
    right_edge: f32,
    /// The hover highlight's shape for each zone above: around what is
    /// drawn, where a zone also covers room kept for wider text.
    pills: Vec<D2D_RECT_F>,
    /// Cache the tray arrow with its color and width. Rotate it upwards
    /// while the hidden icons grid is open.
    arrow: Option<(SpriteVisual, Color, f32)>,
    tray_open: bool,
    hover: Option<Zone>,
    tracking: bool,
    font: String,
    icon_font: String,
    font_size: f32,
    text: Color,
    /// Matching the window below: the last color applied, if any.
    adaptive: bool,
    /// Two layers showing the top row of the window below, stretched
    /// down over the bar; they swap with a cross-fade when it changes.
    backdrops: [SpriteVisual; 2],
    front: usize,
    /// Fingerprint of the row last shown (None: plain glass).
    shown_row: Option<u64>,
    theme_text: Color,
    overlap_px: i32,
    /// The dominant color GDI last read below the bar, before any HDR
    /// conversion; None over the desktop.
    raw_background: Option<Color>,
    /// Tray icon bitmaps, kept while their pixels stay the same.
    tray_bitmaps: std::collections::HashMap<crate::tray::Key, (u64, ID2D1Bitmap1)>,
    /// The tray icons drawn last, in `Zone::Tray` order.
    tray_keys: Vec<crate::tray::Key>,
    /// How the bar looks (`topbar.style`).
    style: BarStyle,
    /// The hover highlight: a visual that glides and fades between zones.
    hover_visual: SpriteVisual,
    hover_brush: CompositionColorBrush,
    hover_clip: CompositionRoundedRectangleGeometry,
    hover_shown: bool,
    /// Where the pointer is across the bar (DIPs): which of a zone's
    /// pieces it is over (each stat lights up alone).
    hover_x: f32,
    /// Draw capsules beneath the content over windows and fade them out
    /// over the desktop.
    capsule_surface: CompositionDrawingSurface,
    capsules: SpriteVisual,
    /// A window reaches up against the bar.
    over_window: bool,
    highlight: f32,
    /// The capsules' edge light (nine-grid source: bitmap, side, inset in
    /// pixels), made on first use.
    capsule_light: Option<CapsuleLight>,
}

/// How a capsule is drawn (`--bar-preview` compares them).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapsuleStyle {
    /// A flat veil of the text's color and the dock's faint edge light.
    Veil,
    /// A raised lens: a soft shadow, a body lighter at the top, a sheen
    /// in its upper half and a bevel rim lit from above.
    Lens,
    /// Only the sheen and the rim, over real frosted glass beneath.
    Rim,
    /// A faint wash over the app's own colour, with only reflected light
    /// at the edges. A separate stroke made the groups look like buttons.
    Frost,
}

/// The capsule's edge light, a nine-grid source: bitmap, side and inset
/// in pixels.
pub type CapsuleLight = (ID2D1Bitmap1, f32, f32);

impl CapsuleStyle {
    /// Keep the preview and live bar on the same nine-grid, including
    /// the much softer reflections of the default glass style.
    pub(crate) fn light(
        self, gfx: &Gfx, radius: f32, scale: f32, highlight: f32,
    ) -> Result<Option<CapsuleLight>> {
        let strength = match self {
            Self::Frost => 0.15,
            Self::Veil => 0.8,
            Self::Lens | Self::Rim => return Ok(None),
        };
        let (px, side, inset) =
            crate::refraction::edge_light(radius * scale, scale, highlight * strength);
        Ok(Some((gfx.bitmap_bgra(&px, side, side)?, side as f32, inset as f32)))
    }
}

/// Paints one capsule into `r` (DIPs). `dark_bar`: the bar under it is
/// dark (its text light).
pub fn paint_capsule(
    ctx: &ID2D1DeviceContext,
    r: D2D_RECT_F,
    style: CapsuleStyle,
    dark_bar: bool,
    light: Option<&CapsuleLight>,
    scale: f32,
) -> Result<()> {
    let radius = (r.bottom - r.top) / 2.0;
    if matches!(style, CapsuleStyle::Veil | CapsuleStyle::Frost) {
        let frost = style == CapsuleStyle::Frost;
        let veil = match (dark_bar, frost) {
            (true, true) => Color::rgba(255, 255, 255, 6),
            (false, true) => Color::rgba(0, 0, 0, 9),
            (true, false) => Color::rgba(255, 255, 255, 22),
            (false, false) => Color::rgba(0, 0, 0, 14),
        };
        gfx::fill_rounded(ctx, r, radius, veil)?;
        if let Some((bitmap, side, inset)) = light {
            draw_nine(ctx, bitmap, *side, *inset, r, scale);
        }
        if !dark_bar && !frost {
            let edge = inset_rect(r, 0.5);
            gfx::stroke_rounded(ctx, edge, radius - 0.5, 1.0, Color::rgba(0, 0, 0, 18))?;
        }
        return Ok(());
    }
    let white = |a: f32| Color::rgba(255, 255, 255, (a * 255.0).round() as u8);
    let black = |a: f32| Color::rgba(0, 0, 0, (a * 255.0).round() as u8);
    if style == CapsuleStyle::Lens {
        // A soft shadow, a little lower: the capsule sits above the bar.
        for (grow, dy, a) in [(2.0, 1.5, 0.08), (1.0, 1.0, 0.10), (0.4, 0.6, 0.12)] {
            let s = D2D_RECT_F {
                left: r.left - grow,
                top: r.top - grow + dy,
                right: r.right + grow,
                bottom: r.bottom + grow + dy,
            };
            gfx::fill_rounded(ctx, s, radius + grow, black(a))?;
        }
        let (top, bottom) = if dark_bar {
            (white(0.16), white(0.05))
        } else {
            (white(0.75), Color::rgba(232, 232, 236, 255))
        };
        fill_vertical(ctx, r, radius, &[(0.0, top), (1.0, bottom)])?;
    }
    // A sheen in the upper half: light gathered by the curved top.
    let sheen = D2D_RECT_F {
        left: r.left + 1.5,
        top: r.top + 1.0,
        right: r.right - 1.5,
        bottom: r.top + (r.bottom - r.top) * 0.55,
    };
    let sheen_a = if dark_bar { 0.10 } else { 0.55 };
    fill_vertical(
        ctx,
        sheen,
        radius - 1.5,
        &[(0.0, white(sheen_a)), (1.0, white(0.0))],
    )?;
    // The bevel: bright along the top, faint down the sides, a little
    // light back at the bottom.
    let rim: &[(f32, Color)] = if dark_bar {
        &[
            (0.0, white(0.50)),
            (0.30, white(0.12)),
            (0.70, white(0.05)),
            (1.0, white(0.18)),
        ]
    } else {
        &[
            (0.0, white(1.0)),
            (0.45, black(0.06)),
            (1.0, black(0.16)),
        ]
    };
    stroke_vertical(ctx, inset_rect(r, 0.5), radius - 0.5, 1.0, rim)
}

fn inset_rect(r: D2D_RECT_F, by: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: r.left + by,
        top: r.top + by,
        right: r.right - by,
        bottom: r.bottom - by,
    }
}

fn vertical_brush(
    ctx: &ID2D1DeviceContext,
    r: D2D_RECT_F,
    stops: &[(f32, Color)],
) -> Result<ID2D1LinearGradientBrush> {
    let stops: Vec<D2D1_GRADIENT_STOP> = stops
        .iter()
        .map(|&(position, c)| D2D1_GRADIENT_STOP {
            position,
            color: gfx::d2d_color(c),
        })
        .collect();
    unsafe {
        let target: &ID2D1RenderTarget = ctx;
        let collection =
            target.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
        ctx.CreateLinearGradientBrush(
            &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: windows_numerics::Vector2 {
                    X: r.left,
                    Y: r.top,
                },
                endPoint: windows_numerics::Vector2 {
                    X: r.left,
                    Y: r.bottom,
                },
            },
            None,
            &collection,
        )
    }
}

pub(crate) fn fill_vertical(
    ctx: &ID2D1DeviceContext,
    r: D2D_RECT_F,
    radius: f32,
    stops: &[(f32, Color)],
) -> Result<()> {
    let brush = vertical_brush(ctx, r, stops)?;
    unsafe {
        ctx.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: r,
                radiusX: radius,
                radiusY: radius,
            },
            &brush,
        );
    }
    Ok(())
}

fn stroke_vertical(
    ctx: &ID2D1DeviceContext,
    r: D2D_RECT_F,
    radius: f32,
    width: f32,
    stops: &[(f32, Color)],
) -> Result<()> {
    let brush = vertical_brush(ctx, r, stops)?;
    unsafe {
        ctx.DrawRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: r,
                radiusX: radius,
                radiusY: radius,
            },
            &brush,
            width,
            None,
        );
    }
    Ok(())
}

/// The bar's look (`topbar.style`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarStyle {
    /// Lightly tinted glass over the app's color. Clear over the desktop.
    Glass,
    /// The color of the app below, its groups in lighter capsules.
    Islands,
    Flat,
}

impl BarStyle {
    pub fn parse(s: &str) -> Self {
        match s {
            "islands" => Self::Islands,
            "flat" => Self::Flat,
            _ => Self::Glass,
        }
    }
}

/// Duration in ms for the hover highlight to glide into place or fade.
pub(crate) const HOVER_MS: i64 = 260;
/// The hover highlight grows from this size as it appears, and shrinks a
/// little as it goes.
pub(crate) const HOVER_FROM: f32 = 0.82;
pub(crate) const HOVER_TO: f32 = 0.9;
/// How long the capsules take to fade in or out.
const CAPSULE_FADE_MS: i64 = 220;

/// Capsules sit this far from the bar's top and bottom (DIPs).
const CAPSULE_MARGIN: f32 = 4.0;
/// The tray arrow turning.
const ARROW_TURN_MS: i64 = 220;
/// Room inside a capsule before its first and after its last item.
const CAPSULE_PAD: f32 = 10.0;
/// Space between two capsules.
pub(crate) const CAPSULE_GAP: f32 = 8.0;

/// Which capsule a zone sits in: Start and the app, the stats, then the
/// tray, status icons and clock.
fn group_of(zone: Zone) -> u8 {
    match zone {
        Zone::Start | Zone::App => 0,
        Zone::Stat(_) => 1,
        _ => 2,
    }
}

/// What a bar shows, in `root`: its glass, the two backdrops that take
/// the color of the window below, the hover highlight and the content.
struct BarVisuals {
    glass: Glass,
    backdrops: [SpriteVisual; 2],
    capsule_surface: CompositionDrawingSurface,
    capsules: SpriteVisual,
    hover_brush: CompositionColorBrush,
    hover_visual: SpriteVisual,
    hover_clip: CompositionRoundedRectangleGeometry,
    surface: CompositionDrawingSurface,
    content: SpriteVisual,
}

/// `backdrops`: the ones a bar already shows, kept with what they show,
/// so a restyle does not fade the window's color out and back in.
fn bar_visuals(
    gfx: &Gfx,
    root: &ContainerVisual,
    w: i32,
    h: i32,
    config: &Config,
    backdrops: Option<[SpriteVisual; 2]>,
) -> Result<BarVisuals> {
    let t = &config.topbar;
    let glass = Glass::new(
        gfx,
        0.0,
        config.theme.bar_tint,
        config.theme.glass_highlight,
        Edge::Bottom,
    )?;
    glass.set_bounds(0.0, 0.0, w as f32, h as f32)?;
    root.Children()?.InsertAtTop(&glass.frame)?;
    let c = &gfx.compositor;
    let backdrop = || -> Result<SpriteVisual> {
        let v = c.CreateSpriteVisual()?;
        v.SetRelativeSizeAdjustment(crate::gfx::v2(1.0, 1.0))?;
        v.SetOpacity(0.0)?;
        gfx.implicit(&v.cast()?, &["Opacity"], BACKDROP_FADE_MS)?;
        root.Children()?.InsertAtTop(&v)?;
        Ok(v)
    };
    let backdrops = match backdrops {
        Some(kept) => {
            for v in &kept {
                root.Children()?.InsertAtTop(v)?;
            }
            kept
        }
        None => [backdrop()?, backdrop()?],
    };
    // With glass capsules, only the capsules need glass. The bar matches
    // the app below it and stays clear over the desktop.
    if BarStyle::parse(&t.style) == BarStyle::Glass {
        glass.frame.SetOpacity(0.0)?;
    }
    let capsule_surface = gfx.surface(w as f32, h as f32)?;
    let capsules = gfx.sprite(&capsule_surface)?;
    gfx.implicit(&capsules.cast()?, &["Opacity"], CAPSULE_FADE_MS)?;
    root.Children()?.InsertAtTop(&capsules)?;
    let hover_brush = c.CreateColorBrush()?;
    let hover_visual = c.CreateSpriteVisual()?;
    hover_visual.SetBrush(&hover_brush)?;
    hover_visual.SetOpacity(0.0)?;
    let hover_clip = c.CreateRoundedRectangleGeometry()?;
    gfx.bind(&hover_clip.cast()?, "Size", "frame.Size", &hover_visual.cast()?)?;
    hover_visual.SetClip(&c.CreateGeometricClipWithGeometry(&hover_clip)?)?;
    root.Children()?.InsertAtTop(&hover_visual)?;
    let surface = gfx.surface(w as f32, h as f32)?;
    let content = gfx.sprite(&surface)?;
    root.Children()?.InsertAtTop(&content)?;
    Ok(BarVisuals {
        glass,
        backdrops,
        capsule_surface,
        capsules,
        hover_brush,
        hover_visual,
        hover_clip,
        surface,
        content,
    })
}

impl TopBar {
    pub fn new(
        gfx: &Gfx,
        class: PCWSTR,
        monitor: &Monitor,
        config: &Config,
        callback: u32,
    ) -> Result<Self> {
        let t = &config.topbar;
        let scale = monitor.scale;
        let height_px = (t.height * scale).round() as i32;
        let hwnd = win::create_surface_window(class, "Taskless Bar", monitor.rect)?;
        let mut r = RECT {
            bottom: monitor.rect.top + height_px,
            ..monitor.rect
        };
        // Registered either way, to hear about full-screen apps; the strip is
        // only reserved when asked.
        let registered = appbar::register(hwnd, callback);
        let reserved = registered && t.reserve_space;
        if reserved {
            r = appbar::reserve(hwnd, monitor.rect, appbar::Side::Top, height_px);
        }
        // The window reaches a little below the reserved strip, over the
        // top edge of the window under it.
        let style = BarStyle::parse(&t.style);
        // The glass bar is see-through: no app color, no reach over it.
        let adaptive = t.adaptive_tint;
        let overlap_px = if adaptive {
            (OVERLAP * scale).round() as i32
        } else {
            0
        };
        r.bottom += overlap_px;
        let (w, h) = win::rect_wh(&r);
        unsafe {
            SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                r.left,
                r.top,
                w,
                h,
                SWP_NOACTIVATE,
            )?;
        }
        let (target, base) = gfx.target(hwnd)?;
        // Everything slides together when a full-screen app takes the screen.
        let root = gfx.compositor.CreateContainerVisual()?;
        root.SetRelativeSizeAdjustment(crate::gfx::v2(1.0, 1.0))?;
        base.Children()?.InsertAtTop(&root)?;
        let v = bar_visuals(gfx, &root, w, h, config, None)?;
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        Ok(Self {
            hwnd,
            monitor: monitor.clone(),
            scale,
            reserved,
            registered,
            height_px,
            _target: target,
            _glass: v.glass,
            stage: root,
            content: v.content,
            surface: v.surface,
            width: w as f32 / scale,
            height: (h - overlap_px) as f32 / scale,
            zones: Vec::new(),
            right_edge: 0.0,
            pills: Vec::new(),
            arrow: None,
            tray_open: false,
            hover: None,
            tracking: false,
            font: config.theme.font.clone(),
            icon_font: config.theme.icon_font.clone(),
            font_size: t.font_size,
            text: config.theme.text,
            adaptive,
            backdrops: v.backdrops,
            front: 0,
            shown_row: None,
            theme_text: config.theme.text,
            overlap_px,
            raw_background: None,
            tray_bitmaps: std::collections::HashMap::new(),
            tray_keys: Vec::new(),
            style,
            hover_visual: v.hover_visual,
            hover_brush: v.hover_brush,
            hover_clip: v.hover_clip,
            hover_shown: false,
            hover_x: 0.0,
            capsule_surface: v.capsule_surface,
            capsules: v.capsules,
            over_window: false,
            highlight: config.theme.glass_highlight,
            capsule_light: None,
        })
        .and_then(|bar| {
            bar.show_capsules()?;
            Ok(bar)
        })
    }

    /// Capsules over a window, none over the desktop (or always, when the
    /// bar does not follow the window below).
    fn show_capsules(&self) -> Result<()> {
        let shown = !self.adaptive || self.over_window;
        self.capsules.SetOpacity(if shown { 1.0 } else { 0.0 })
    }

    /// Follows a new config in the same window: its height and reach,
    /// glass, style and text change in place, drawn by the next `render`.
    /// False when it cannot: the screen changed, or the reserved space was
    /// switched (then build a new bar).
    pub fn restyle(&mut self, gfx: &Gfx, monitor: &Monitor, config: &Config) -> Result<bool> {
        let t = &config.topbar;
        if monitor.scale != self.scale
            || monitor.rect != self.monitor.rect
            || (t.reserve_space && self.registered) != self.reserved
        {
            return Ok(false);
        }
        self.monitor = monitor.clone();
        let scale = self.scale;
        let height_px = (t.height * scale).round() as i32;
        let mut r = RECT {
            bottom: monitor.rect.top + height_px,
            ..monitor.rect
        };
        if self.reserved {
            r = appbar::reserve(self.hwnd, monitor.rect, appbar::Side::Top, height_px);
        }
        let adaptive = t.adaptive_tint;
        let overlap_px = if adaptive {
            (OVERLAP * scale).round() as i32
        } else {
            0
        };
        r.bottom += overlap_px;
        let (w, h) = win::rect_wh(&r);
        unsafe {
            SetWindowPos(
                self.hwnd,
                None,
                r.left,
                r.top,
                w,
                h,
                SWP_NOACTIVATE | SWP_NOZORDER,
            )?;
        }
        self.stage.Children()?.RemoveAll()?;
        self.arrow = None;
        let kept = self.backdrops.clone();
        let v = bar_visuals(gfx, &self.stage, w, h, config, Some(kept))?;
        self._glass = v.glass;
        self.backdrops = v.backdrops;
        self.hover_brush = v.hover_brush;
        self.hover_visual = v.hover_visual;
        self.hover_clip = v.hover_clip;
        self.capsule_surface = v.capsule_surface;
        self.capsules = v.capsules;
        self.surface = v.surface;
        self.content = v.content;
        self.height_px = height_px;
        self.width = w as f32 / scale;
        self.height = (h - overlap_px) as f32 / scale;
        self.overlap_px = overlap_px;
        self.adaptive = adaptive;
        self.style = BarStyle::parse(&t.style);
        self.font = config.theme.font.clone();
        self.icon_font = config.theme.icon_font.clone();
        self.font_size = t.font_size;
        self.text = config.theme.text;
        self.theme_text = config.theme.text;
        self.highlight = config.theme.glass_highlight;
        self.capsule_light = None;
        self.hover = None;
        self.hover_shown = false;
        self.zones.clear();
        self.pills.clear();
        self.show_capsules()?;
        Ok(true)
    }

    pub fn registered(&self) -> bool {
        self.registered
    }

    /// The appbar strip excludes the extra pixels used to blend into the
    /// window below. Discard stale geometry during monitor changes.
    pub fn reserved_strip(&self) -> Option<RECT> {
        if !self.reserved {
            return None;
        }
        let mut r = RECT::default();
        unsafe { GetWindowRect(self.hwnd, &mut r).ok()? };
        r.bottom -= self.overlap_px;
        let bounds = self.monitor.rect;
        (r.left >= bounds.left && r.right <= bounds.right
            && r.top >= bounds.top && r.bottom <= bounds.bottom
            && r.bottom - r.top == self.height_px).then_some(r)
    }

    /// Moves the bar if the shell now grants a different strip (the work
    /// area changed under it).
    pub fn reposition(&self) {
        if !self.reserved {
            return;
        }
        let mut want = appbar::query(
            self.hwnd,
            self.monitor.rect,
            appbar::Side::Top,
            self.height_px,
        );
        want.bottom += self.overlap_px;
        let mut current = RECT::default();
        unsafe {
            let _ = GetWindowRect(self.hwnd, &mut current);
        }
        if want == current {
            return;
        }
        let mut r = appbar::reserve(
            self.hwnd,
            self.monitor.rect,
            appbar::Side::Top,
            self.height_px,
        );
        r.bottom += self.overlap_px;
        let (w, h) = win::rect_wh(&r);
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                r.left,
                r.top,
                w,
                h,
                SWP_NOACTIVATE,
            );
        }
    }

    pub fn destroy(&mut self) {
        if self.registered {
            appbar::unregister(self.hwnd);
        }
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }

    /// Slides the bar up out of sight (then hides the window, so nothing
    /// sits above a full-screen app), or shows it and slides it back down.
    pub fn slide(&self, gfx: &Gfx, visible: bool) -> Result<()> {
        let (to, ms) = if visible {
            (0.0, 240)
        } else {
            (-((self.height_px + self.overlap_px) as f32) - 2.0, 280)
        };
        if visible {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_HIDE);
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
        }
        let anim = gfx.compositor.CreateScalarKeyFrameAnimation()?;
        anim.InsertKeyFrameWithEasingFunction(1.0, to, &gfx.ease()?)?;
        anim.SetDuration(windows::Foundation::TimeSpan {
            Duration: ms * 10_000,
        })?;
        self.stage.StartAnimation(h!("Offset.Y"), &anim)?;
        if !visible {
            unsafe {
                SetTimer(Some(self.hwnd), TIMER_HIDE, crate::gfx::anim_ms(ms as u64) + 40, None);
            }
        }
        Ok(())
    }

    pub fn on_timer(&self, id: usize) {
        if id == TIMER_HIDE {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_HIDE);
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }

    pub fn on_appbar_moved(&self) {
        if self.reserved {
            appbar::notify_moved(self.hwnd);
        }
    }

    fn text(
        &self,
        gfx: &Gfx,
        s: &str,
        weight: DWRITE_FONT_WEIGHT,
        family: &str,
    ) -> Result<TextBlock> {
        let format = gfx.text_format(family, self.font_size, weight)?;
        let block = gfx.layout(s, &format, self.height)?;
        unsafe {
            // Tabular figures keep numbers from jiggling as they change.
            let typo = gfx.dwrite.CreateTypography()?;
            typo.AddFontFeature(DWRITE_FONT_FEATURE {
                nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
                parameter: 1,
            })?;
            block.layout.SetTypography(
                &typo,
                DWRITE_TEXT_RANGE {
                    startPosition: 0,
                    length: u32::MAX,
                },
            )?;
        }
        Ok(block)
    }

    pub fn render(&mut self, gfx: &Gfx, c: &Content) -> Result<()> {
        let mut pieces: Vec<(Zone, Piece, f32)> = Vec::new();
        pieces.push((Zone::Start, Piece::Logo, 16.0));
        if !c.app.is_empty() {
            let b = self.text(gfx, &c.app, DWRITE_FONT_WEIGHT_BOLD, &self.font.clone())?;
            let w = b.width;
            pieces.push((Zone::App, Piece::Text(b, self.text), w));
        }
        let left_count = pieces.len();
        for (name, text) in &c.modules {
            let Some(kind) = StatKind::from_module(name) else {
                continue;
            };
            let b = self.text(gfx, text, DWRITE_FONT_WEIGHT_MEDIUM, &self.font.clone())?;
            let reserve = self.text(
                gfx,
                crate::format::template(name, c.lang),
                DWRITE_FONT_WEIGHT_MEDIUM,
                &self.font.clone(),
            )?;
            let w = b.width.max(reserve.width);
            pieces.push((Zone::Stat(kind), Piece::Text(b, self.text), w));
        }
        // Tray icons, after the stats and before the system status icons,
        // like extras in the macOS menu bar; the arrow to the others first,
        // as on Windows (pointing down: the list opens below).
        if c.tray_more {
            let b = self.text(gfx, "\u{E70D}", DWRITE_FONT_WEIGHT_NORMAL, &self.icon_font.clone())?;
            let (left, w) = b.ink();
            pieces.push((Zone::TrayMore, Piece::Arrow(b, left), w));
        }
        let mut bitmaps = std::collections::HashMap::new();
        for (i, t) in c.tray.iter().enumerate() {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            std::hash::Hash::hash(&t.pixels, &mut hasher);
            let hash = std::hash::Hasher::finish(&hasher);
            let bitmap = match self.tray_bitmaps.remove(&t.key) {
                Some((h, b)) if h == hash => b,
                _ => gfx.bitmap_bgra(&t.pixels, t.size, t.size)?,
            };
            pieces.push((Zone::Tray(i), Piece::Icon(bitmap.clone()), TRAY_ICON));
            bitmaps.insert(t.key, (hash, bitmap));
        }
        self.tray_bitmaps = bitmaps;
        self.tray_keys = c.tray.iter().map(|t| t.key).collect();
        // Match status glyphs to the tray icon size. Draw the Control
        // Center icon at the same size with matching 1-DIP strokes.
        let icon = self.icon_size();
        let icon_format = gfx.text_format(&self.icon_font, icon, DWRITE_FONT_WEIGHT_NORMAL)?;
        for (zone, glyph) in [(Zone::Network, c.network_glyph), (Zone::Sound, c.sound_glyph)] {
            let b = gfx.layout(&glyph.to_string(), &icon_format, self.height)?;
            let (left, w) = b.ink();
            pieces.push((zone, Piece::Glyph(b, self.text, left), w));
        }
        pieces.push((Zone::Control, Piece::Control, icon));
        // The clock ends the row: as wide as its ink too, so that the
        // capsule's two margins are its padding alone.
        let b = self.text(gfx, &c.clock, DWRITE_FONT_WEIGHT_MEDIUM, &self.font.clone())?;
        let (left, w) = b.ink();
        pieces.push((Zone::Clock, Piece::Glyph(b, self.text, left), w));

        let islands = self.style != BarStyle::Flat;
        let (xs, capsules) =
            layout_row(self.width, self.height, &pieces, left_count, islands)
                .unwrap_or_default();
        self.zones.clear();
        let (h, glyph, style) = (self.height, self.text, self.style);
        let (top, ch) = (CAPSULE_MARGIN, self.height - 2.0 * CAPSULE_MARGIN);
        let paint = match style {
            BarStyle::Glass => CapsuleStyle::Frost,
            _ => CapsuleStyle::Veil,
        };
        if style != BarStyle::Flat && self.capsule_light.is_none() {
            self.capsule_light = paint.light(gfx, ch / 2.0, self.scale, self.highlight)?;
        }
        let light = self.capsule_light.clone();
        let scale = self.scale;
        // Glass capsules under each group, in their own layer: a veil of
        // the text's color (lighter on a dark bar, darker on a light one)
        // and the dock's edge light. Only Islands adds a hairline on light.
        gfx.draw(&self.capsule_surface, self.scale, |ctx| {
            let dark_bar = glyph.luminance() > 0.5;
            for &(x, w) in &capsules {
                let r = gfx::rect(x, top, w, ch);
                paint_capsule(ctx, r, paint, dark_bar, light.as_ref(), scale)?;
            }
            Ok(())
        })?;
        // Highlight each stat independently.
        let around = |x: f32, w: f32| {
            if capsules.is_empty() {
                gfx::rect(x - 6.0, 3.0, w + 12.0, h - 6.0)
            } else {
                gfx::rect(x - 6.0, top, w + 12.0, ch)
            }
        };
        let zones: Vec<(Zone, D2D_RECT_F)> = pieces
            .iter()
            .zip(&xs)
            .map(|((zone, _, w), x)| (*zone, around(*x, *w)))
            .collect();
        // Reserve each stat's widest value but centre the highlight on its
        // actual text. Align the first and last stats to the outer edges to
        // keep the capsule padding even. Centre the others in their slots.
        let first_stat = pieces
            .iter()
            .position(|(zone, _, _)| matches!(zone, Zone::Stat(_)));
        let last_stat = pieces
            .iter()
            .rposition(|(zone, _, _)| matches!(zone, Zone::Stat(_)));
        let text_x = |i: usize, x: f32, w: f32, bw: f32| {
            if Some(i) == last_stat {
                x + w - bw
            } else if Some(i) == first_stat {
                x
            } else {
                x + (w - bw) / 2.0
            }
        };
        let pills: Vec<D2D_RECT_F> = pieces
            .iter()
            .zip(&xs)
            .enumerate()
            .map(|(i, ((_, piece, w), x))| match piece {
                Piece::Text(block, _) => {
                    let bw = block.width.min(*w);
                    around(text_x(i, *x, *w, bw), bw)
                }
                _ => around(*x, *w),
            })
            .collect();
        gfx.draw(&self.surface, self.scale, |ctx| {
            for (i, ((_, piece, w), x)) in pieces.iter().zip(&xs).enumerate() {
                match piece {
                    Piece::Logo => draw_logo(ctx, *x, h, *w, glyph)?,
                    // In the middle of its room: a stat keeps room for its
                    // widest text, which put all of it on the capsule's
                    // right before.
                    Piece::Text(block, color) => {
                        let bw = block.width.min(*w);
                        gfx::draw_text(ctx, block, text_x(i, *x, *w, bw), 0.0, *color)?
                    }
                    Piece::Glyph(block, color, left) => gfx::draw_text(ctx, block, *x - left, 0.0, *color)?,
                    Piece::Arrow(..) => {}
                    Piece::Control => draw_control(ctx, *x, h, icon, glyph)?,
                    Piece::Icon(bitmap) => unsafe {
                        let top = (h - TRAY_ICON) / 2.0;
                        ctx.DrawBitmap(
                            bitmap,
                            Some(&gfx::rect(*x, top, TRAY_ICON, TRAY_ICON)),
                            1.0,
                            D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                            None,
                            None,
                        );
                    },
                }
            }
            Ok(())
        })?;
        self.right_edge = match (capsules.last(), xs.last(), pieces.last()) {
            (Some(&(x, w)), _, _) => x + w,
            (None, Some(&x), Some((_, _, w))) => x + w,
            _ => self.width,
        };
        let arrow = pieces
            .iter()
            .zip(&xs)
            .find_map(|((_, piece, w), x)| match piece {
                Piece::Arrow(b, left) => Some((b, *x, *w, *left)),
                _ => None,
            });
        self.place_arrow(gfx, arrow)?;
        self.zones = zones;
        self.pills = pills;
        let _ = &self.content;
        self.place_hover(gfx)
    }

    /// Fade in at the first hovered zone, glide between zones and fade out
    /// when the pointer leaves.
    fn place_hover(&mut self, gfx: &Gfx) -> Result<()> {
        let s = self.scale;
        let target = self.hover_rect();
        if cfg!(debug_assertions) && std::env::var("TASKLESS_DEMO_BAR_HOVER").is_ok() {
            crate::log!("bar hover: {:?} at {:?}", self.hover, target);
        }
        let Some(r) = target else {
            // Fades and shrinks a little as it goes.
            self.hover_visual.SetOpacity(0.0)?;
            self.hover_visual
                .SetScale(windows_numerics::Vector3 { X: HOVER_TO, Y: HOVER_TO, Z: 1.0 })?;
            self.hover_shown = false;
            return Ok(());
        };
        let round = if self.style == BarStyle::Flat {
            6.0
        } else {
            (self.height - 2.0 * CAPSULE_MARGIN) / 2.0
        };
        self.hover_clip
            .SetCornerRadius(crate::gfx::v2(round * s, round * s))?;
        let alpha = if self.style == BarStyle::Glass { 0.16 } else { 0.14 };
        self.hover_brush
            .SetColor(crate::gfx::ui_color(self.text.with_alpha(alpha)))?;
        let visual: Visual = self.hover_visual.cast()?;
        let scale = |v: f32| windows_numerics::Vector3 { X: v, Y: v, Z: 1.0 };
        if !self.hover_shown {
            // Placed without animation, small, then grown and faded in.
            visual.SetImplicitAnimations(None)?;
            self.hover_visual.SetScale(scale(HOVER_FROM))?;
        }
        let (w, h) = (((r.right - r.left) * s).round(), ((r.bottom - r.top) * s).round());
        self.hover_visual
            .SetOffset(crate::gfx::v3((r.left * s).round(), (r.top * s).round()))?;
        self.hover_visual.SetSize(crate::gfx::v2(w, h))?;
        self.hover_visual.SetCenterPoint(crate::gfx::v3(w / 2.0, h / 2.0))?;
        if !self.hover_shown {
            gfx.implicit(&visual, &["Offset", "Size", "Opacity", "Scale"], HOVER_MS)?;
        }
        self.hover_visual.SetScale(scale(1.0))?;
        self.hover_visual.SetOpacity(1.0)?;
        self.hover_shown = true;
        Ok(())
    }

    /// The block of screen the bar samples: the top rows of whatever sits
    /// just below it.
    pub fn sample_rect(&self) -> RECT {
        let mut r = RECT::default();
        unsafe {
            let _ = GetWindowRect(self.hwnd, &mut r);
        }
        RECT {
            left: r.left,
            top: r.bottom,
            right: r.right,
            bottom: r.bottom + SAMPLE_ROWS,
        }
    }

    /// The window reaching up against the bar (maximized, or snapped to
    /// the top), if any; None over the desktop.
    pub fn window_below(&self) -> Option<HWND> {
        if !self.adaptive {
            return None;
        }
        let sample = self.sample_rect();
        window_against_bar((sample.left + sample.right) / 2, sample.top)
    }

    /// Hit testing follows the press, independently of colour sampling.
    /// Two snapped windows can share the same top bar.
    pub fn window_at_press(&self, x_px: i32) -> Option<HWND> {
        let sample = self.sample_rect();
        window_against_bar(sample.left + x_px, sample.top)
    }

    /// The dominant color GDI last read below the bar (None over the
    /// desktop).
    pub fn raw_background(&self) -> Option<Color> {
        self.raw_background
    }

    /// Shows the next sample even if it looks like the last one (the way
    /// its colors are converted changed).
    pub fn forget_shown(&mut self) {
        self.shown_row = None;
    }

    /// Makes the bar continue the window below it: the top row of that
    /// window, captured and stretched down over the bar, so every tab,
    /// border and color runs on without a seam. Over the desktop (nothing
    /// maximized against the bar) it stays glass. `tone` gives, for the
    /// dominant color GDI read, how to convert it into what the bar must
    /// paint on an HDR screen. Returns true if the text color flipped,
    /// which needs a redraw.
    pub fn match_window_below(
        &mut self,
        gfx: &Gfx,
        below: Option<HWND>,
        tone: impl FnOnce(Color) -> Option<hdr::Tone>,
    ) -> Result<bool> {
        if !self.adaptive {
            return Ok(false);
        }
        let r = self.sample_rect();
        let width = r.right - r.left;
        // The top few rows of the window, reduced column by column to their
        // dominant pixel: a thin lighter band at a window's very top (common
        // in Chromium apps) must not set the bar's color.
        let row = below.and_then(|_| {
            win::capture_rows(r.left, r.top, width, SAMPLE_ROWS)
                .map(|block| win::column_medians(&block, width as usize, SAMPLE_ROWS as usize))
        });
        let raw_bg = row.as_deref().map(win::median_color);
        self.raw_background = raw_bg;
        let tone = raw_bg.and_then(tone);
        let filtered = row.zip(raw_bg).map(|(mut px, background)| {
            keep_background(&mut px, background);
            smooth_grain(&mut px);
            (px, background)
        });
        let fingerprint = filtered.as_ref().map(|(px, _)| {
            let ratio = tone.map_or(1.0, |t| t.gain / t.white);
            fingerprint(px) ^ ratio.to_bits() as u64
        });
        if fingerprint == self.shown_row {
            return Ok(false);
        }
        self.shown_row = fingerprint;
        let text = match filtered {
            Some((mut px, background)) => {
                if let Some(tone) = tone {
                    tone.apply(&mut px);
                }
                let mut shown = [background.b, background.g, background.r, 255];
                if let Some(tone) = tone {
                    tone.apply(&mut shown);
                }
                let background = Color::rgba(shown[2], shown[1], shown[0], 255);
                let bitmap = gfx.bitmap_bgra(&px, width as u32, 1)?;
                let surface = gfx.surface(width as f32, 1.0)?;
                gfx.draw(&surface, 1.0, |ctx| unsafe {
                    ctx.DrawBitmap(
                        &bitmap,
                        Some(&gfx::rect(0.0, 0.0, width as f32, 1.0)),
                        1.0,
                        D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                        None,
                        None,
                    );
                    Ok(())
                })?;
                let back = 1 - self.front;
                let brush = gfx.compositor.CreateSurfaceBrushWithSurface(&surface)?;
                // Stretch the single row down the whole bar (the default keeps
                // the aspect ratio and shows a 1 px line).
                brush.SetStretch(CompositionStretch::Fill)?;
                // Pixel for pixel across: no smoothing of fine lines.
                brush.SetBitmapInterpolationMode(
                    CompositionBitmapInterpolationMode::NearestNeighbor,
                )?;
                self.backdrops[back].SetBrush(&brush)?;
                self.backdrops[back].SetOpacity(1.0)?;
                self.backdrops[self.front].SetOpacity(0.0)?;
                self.front = back;
                self._glass.set_edge_visible(false)?;
                self.over_window = true;
                self.show_capsules()?;
                background.text_on()
            }
            None => {
                for b in &self.backdrops {
                    b.SetOpacity(0.0)?;
                }
                self._glass.set_edge_visible(true)?;
                self.over_window = false;
                self.show_capsules()?;
                self.theme_text
            }
        };
        let flipped = text != self.text;
        self.text = text;
        Ok(flipped)
    }

    /// The tray icon drawn as `Zone::Tray(i)`.
    pub fn tray_key(&self, i: usize) -> Option<crate::tray::Key> {
        self.tray_keys.get(i).copied()
    }

    pub fn zone_at(&self, x_px: i32, y_px: i32) -> Option<Zone> {
        let (x, y) = (x_px as f32 / self.scale, y_px as f32 / self.scale);
        self.zones
            .iter()
            .find(|(_, r)| x >= r.left && x < r.right && y >= 0.0 && y < self.height)
            .map(|(z, _)| *z)
    }

    /// Updates the hover highlight. Returns true if a redraw is needed.
    pub fn on_mouse_move(&mut self, x_px: i32, y_px: i32) -> bool {
        // Debug builds: TASKLESS_DEMO_BAR_HOVER keeps a posted hover (no
        // leave tracking), to screenshot the highlight without the mouse.
        let demo = cfg!(debug_assertions) && std::env::var("TASKLESS_DEMO_BAR_HOVER").is_ok();
        if !self.tracking && !demo {
            let mut t = windows::Win32::UI::Input::KeyboardAndMouse::TRACKMOUSEEVENT {
                cbSize: size_of::<windows::Win32::UI::Input::KeyboardAndMouse::TRACKMOUSEEVENT>()
                    as u32,
                dwFlags: windows::Win32::UI::Input::KeyboardAndMouse::TME_LEAVE,
                hwndTrack: self.hwnd,
                dwHoverTime: 0,
            };
            unsafe {
                let _ = windows::Win32::UI::Input::KeyboardAndMouse::TrackMouseEvent(&mut t);
            }
            self.tracking = true;
        }
        let before = self.hover_rect();
        self.hover_x = x_px as f32 / self.scale;
        let zone = self.zone_at(x_px, y_px).filter(|z| *z != Zone::App);
        if demo {
            crate::log!(
                "bar move ({x_px}, {y_px}) -> {zone:?}, {} zones, width {}, scale {}",
                self.zones.len(),
                self.width,
                self.scale
            );
        }
        self.hover = zone;
        before.map(|r| (r.left, r.right)) != self.hover_rect().map(|r| (r.left, r.right))
    }

    /// The hovered piece's rectangle: the one of the hovered zone under the
    /// pointer (a zone may have several, e.g. GPU and VRAM share `StatKind::Gpu`).
    fn hover_rect(&self) -> Option<D2D_RECT_F> {
        hover_pill(&self.zones, &self.pills, self.hover?, self.hover_x)
    }

    pub fn hovered(&self) -> Option<Zone> {
        self.hover
    }

    pub fn on_mouse_leave(&mut self) -> bool {
        self.tracking = false;
        self.hover.take().is_some()
    }

    /// Bottom-left screen point under a zone, for anchoring menus.
    /// A zone's rectangle on screen, in pixels.
    pub fn zone_screen_rect(&self, zone: Zone) -> Option<RECT> {
        let r = self.zones.iter().find(|(z, _)| *z == zone)?.1;
        let mut wr = RECT::default();
        unsafe {
            let _ = GetWindowRect(self.hwnd, &mut wr);
        }
        let px = |v: f32| (v * self.scale).round() as i32;
        Some(RECT {
            left: wr.left + px(r.left),
            top: wr.top + px(r.top),
            right: wr.left + px(r.right),
            bottom: wr.top + px(r.bottom),
        })
    }

    /// The tray icons' area (arrow included) on screen, if any is shown.
    pub fn tray_screen_rect(&self) -> Option<RECT> {
        self.zones
            .iter()
            .filter(|(z, _)| matches!(z, Zone::Tray(_) | Zone::TrayMore))
            .filter_map(|(z, _)| self.zone_screen_rect(*z))
            .reduce(|a, b| RECT {
                left: a.left.min(b.left),
                top: a.top.min(b.top),
                right: a.right.max(b.right),
                bottom: a.bottom.max(b.bottom),
            })
    }

    /// Bottom-centre screen point under a zone.
    pub fn zone_centre(&self, zone: Zone) -> POINT {
        let mut wr = RECT::default();
        unsafe {
            let _ = GetWindowRect(self.hwnd, &mut wr);
        }
        let r = self
            .zones
            .iter()
            .find(|(z, _)| *z == zone)
            .map(|(_, r)| *r)
            .unwrap_or_default();
        POINT {
            x: wr.left + ((r.left + r.right) / 2.0 * self.scale) as i32,
            y: wr.bottom,
        }
    }

    /// Bottom-centre screen point under the specific stat pill at client `x_px`.
    pub fn pill_anchor(&self, x_px: i32) -> Option<POINT> {
        let mut wr = RECT::default();
        unsafe {
            let _ = GetWindowRect(self.hwnd, &mut wr);
        }
        pill_anchor_at(&self.zones, &self.pills, wr, self.scale, x_px)
    }

    /// The tray arrow at `x` (DIPs), `w` wide, made or drawn again if its
    /// color or width changed; hidden without one.
    fn place_arrow(&mut self, gfx: &Gfx, arrow: Option<(&TextBlock, f32, f32, f32)>) -> Result<()> {
        let Some((block, x, w, left)) = arrow else {
            if let Some((v, _, _)) = &self.arrow {
                v.SetOpacity(0.0)?;
            }
            return Ok(());
        };
        let s = self.scale;
        let (pw, ph) = ((w * s).ceil(), (self.height * s).ceil());
        let stale = self.arrow.as_ref().is_none_or(|(_, c, aw)| *c != self.text || *aw != w);
        if stale {
            let surface = gfx.surface(pw, ph)?;
            let color = self.text;
            gfx.draw(&surface, s, |ctx| gfx::draw_text(ctx, block, -left, 0.0, color))?;
            let v = match self.arrow.take() {
                Some((v, _, _)) => v,
                None => {
                    let v = gfx.compositor.CreateSpriteVisual()?;
                    v.SetRotationAngleInDegrees(if self.tray_open { 180.0 } else { 0.0 })?;
                    gfx.implicit(&v.cast()?, &["RotationAngleInDegrees"], ARROW_TURN_MS)?;
                    self.stage.Children()?.InsertAtTop(&v)?;
                    v
                }
            };
            v.SetBrush(&gfx.compositor.CreateSurfaceBrushWithSurface(&surface)?)?;
            v.SetSize(crate::gfx::v2(pw, ph))?;
            // Turns about the glyph's middle.
            v.SetCenterPoint(crate::gfx::v3(w * s / 2.0, ph / 2.0))?;
            self.arrow = Some((v, self.text, w));
        }
        if let Some((v, _, _)) = &self.arrow {
            v.SetOffset(crate::gfx::v3((x * s).round(), 0.0))?;
            v.SetOpacity(1.0)?;
        }
        Ok(())
    }

    /// The hidden icons' grid opened or closed: the arrow turns up or back.
    pub fn set_tray_open(&mut self, open: bool) {
        self.tray_open = open;
        if let Some((v, _, _)) = &self.arrow {
            let _ = v.SetRotationAngleInDegrees(if open { 180.0 } else { 0.0 });
        }
    }

    /// Where the bar's last capsule ends on screen (pixels), or its
    /// window's right edge before it is laid out.
    pub fn right_edge(&self) -> i32 {
        let mut wr = RECT::default();
        unsafe {
            let _ = GetWindowRect(self.hwnd, &mut wr);
        }
        if self.right_edge > 0.0 {
            wr.left + (self.right_edge * self.scale).round() as i32
        } else {
            wr.right
        }
    }

    /// The status icons' box (DIPs): the tray icons' at the default text
    /// size, following the text size.
    fn icon_size(&self) -> f32 {
        (TRAY_ICON * self.font_size / 13.0).round()
    }

    /// Pixels per DIP on its screen.
    pub fn scale(&self) -> f32 {
        self.scale
    }

    pub fn zone_point(&self, zone: Zone) -> POINT {
        let mut wr = RECT::default();
        unsafe {
            let _ = GetWindowRect(self.hwnd, &mut wr);
        }
        let r = self
            .zones
            .iter()
            .find(|(z, _)| *z == zone)
            .map(|(_, r)| *r)
            .unwrap_or_default();
        POINT {
            x: wr.left + (r.left * self.scale) as i32,
            y: wr.bottom,
        }
    }
}

/// The hovered piece's pill rectangle: the one of `zone` under `hover_x`
/// (modules that share a `StatKind`, such as GPU and VRAM, each highlight
/// independently).
fn hover_pill(
    zones: &[(Zone, D2D_RECT_F)],
    pills: &[D2D_RECT_F],
    zone: Zone,
    hover_x: f32,
) -> Option<D2D_RECT_F> {
    let mut mine = zones.iter().enumerate().filter(|(_, (z, _))| *z == zone);
    let first = mine.clone().next().map(|(i, _)| i);
    let i = mine
        .find(|(_, (_, r))| hover_x >= r.left && hover_x < r.right)
        .map(|(i, _)| i)
        .or(first)?;
    pills.get(i).copied()
}

/// Bottom-centre screen point (with `y = wr.bottom`) of the specific stat
/// pill under client pixel coordinate `x_px`.
fn pill_anchor_at(
    zones: &[(Zone, D2D_RECT_F)],
    pills: &[D2D_RECT_F],
    wr: RECT,
    scale: f32,
    x_px: i32,
) -> Option<POINT> {
    if scale <= 0.0 {
        return None;
    }
    let x = x_px as f32 / scale;
    let i = zones
        .iter()
        .position(|(z, r)| matches!(z, Zone::Stat(_)) && x >= r.left && x < r.right)?;
    let pill = pills.get(i).copied().unwrap_or(zones[i].1);
    Some(POINT {
        x: wr.left + ((pill.left + pill.right) / 2.0 * scale).round() as i32,
        y: wr.bottom,
    })
}

/// Lays the pieces out in a row: the first `left` pieces at the start, the
/// rest at the end. Returns each piece's x in DIPs.
/// Lays the pieces out: the first `left` on the left, the rest on the
/// right. With `islands`, each run of pieces of one group (`group_of`)
/// gets room for a capsule around it; returns each piece's x and each
/// capsule's (x, width).
#[allow(clippy::type_complexity)]
pub(crate) fn layout_row<T>(
    width: f32,
    height: f32,
    pieces: &[(Zone, T, f32)],
    left: usize,
    islands: bool,
) -> std::result::Result<(Vec<f32>, Vec<(f32, f32)>), taffy::TaffyError> {
    let mut tree: TaffyTree<()> = TaffyTree::new();
    let leaf = |tree: &mut TaffyTree<()>, w: f32| {
        tree.new_leaf(Style {
            size: Size {
                width: length(w),
                height: length(height),
            },
            flex_shrink: 0.0,
            ..Default::default()
        })
    };
    let pad = if islands { CAPSULE_PAD } else { 0.0 };
    let group = |tree: &mut TaffyTree<()>, nodes: &[NodeId], gap: f32, pad: f32| {
        tree.new_with_children(
            Style {
                flex_direction: FlexDirection::Row,
                align_items: Some(AlignItems::Center),
                gap: Size {
                    width: length(gap),
                    height: zero(),
                },
                padding: taffy::Rect {
                    left: length(pad),
                    right: length(pad),
                    top: zero(),
                    bottom: zero(),
                },
                ..Default::default()
            },
            nodes,
        )
    };
    // Pieces in runs of one group, each run a node of its own.
    let mut leaves = Vec::new();
    let mut runs: Vec<(bool, Vec<NodeId>)> = Vec::new();
    for (i, (zone, _, w)) in pieces.iter().enumerate() {
        let n = leaf(&mut tree, *w)?;
        leaves.push(n);
        let on_left = i < left;
        let new_run = i == 0
            || i == left
            || group_of(pieces[i - 1].0) != group_of(*zone);
        if new_run {
            runs.push((on_left, Vec::new()));
        }
        if let Some(run) = runs.last_mut() {
            run.1.push(n);
        }
    }
    let mut run_nodes = Vec::new();
    let (mut left_runs, mut right_runs) = (Vec::new(), Vec::new());
    for (on_left, nodes) in &runs {
        let gap = if *on_left { 14.0 } else { 16.0 };
        let n = group(&mut tree, nodes, gap, pad)?;
        run_nodes.push(n);
        if *on_left {
            left_runs.push(n)
        } else {
            right_runs.push(n)
        }
    }
    let between = |side_gap: f32| if islands { CAPSULE_GAP } else { side_gap };
    let l = group(&mut tree, &left_runs, between(14.0), 0.0)?;
    let r = group(&mut tree, &right_runs, between(16.0), 0.0)?;
    let root = tree.new_with_children(
        Style {
            size: Size {
                width: length(width),
                height: length(height),
            },
            justify_content: Some(JustifyContent::SpaceBetween),
            align_items: Some(AlignItems::Center),
            padding: taffy::Rect {
                left: length(14.0_f32),
                right: length(14.0_f32),
                top: zero(),
                bottom: zero(),
            },
            ..Default::default()
        },
        &[l, r],
    )?;
    tree.compute_layout(root, Size::MAX_CONTENT)?;
    let mut xs = Vec::new();
    let mut capsules = Vec::new();
    let mut piece = 0;
    for ((on_left, nodes), run) in runs.iter().zip(&run_nodes) {
        let side = tree.layout(if *on_left { l } else { r })?.location.x;
        let at = side + tree.layout(*run)?.location.x;
        if islands {
            capsules.push((at, tree.layout(*run)?.size.width));
        }
        for n in nodes {
            xs.push(at + tree.layout(*n)?.location.x);
            piece += 1;
        }
    }
    debug_assert_eq!(piece, leaves.len());
    Ok((xs, capsules))
}

/// Draws a nine-grid source (`side` pixels square, corners `inset`
/// pixels) stretched over `dest` (DIPs, one DIP = `scale` pixels); the
/// corners shrink if `dest` is too small for them.
fn draw_nine(
    ctx: &ID2D1DeviceContext,
    bitmap: &ID2D1Bitmap1,
    side: f32,
    inset: f32,
    dest: D2D_RECT_F,
    scale: f32,
) {
    let half = ((dest.right - dest.left).min(dest.bottom - dest.top)) / 2.0;
    let d = (inset / scale).min(half);
    let src = [0.0, inset, side - inset, side];
    let xs = [dest.left, dest.left + d, dest.right - d, dest.right];
    let ys = [dest.top, dest.top + d, dest.bottom - d, dest.bottom];
    for row in 0..3 {
        for col in 0..3 {
            let to = D2D_RECT_F {
                left: xs[col],
                top: ys[row],
                right: xs[col + 1],
                bottom: ys[row + 1],
            };
            if to.right <= to.left || to.bottom <= to.top {
                continue;
            }
            let from = D2D_RECT_F {
                left: src[col],
                top: src[row],
                right: src[col + 1],
                bottom: src[row + 1],
            };
            unsafe {
                ctx.DrawBitmap(
                    bitmap,
                    Some(&to),
                    1.0,
                    D2D1_INTERPOLATION_MODE_LINEAR,
                    Some(&from),
                    None,
                );
            }
        }
    }
}

pub(crate) fn draw_logo(
    ctx: &windows::Win32::Graphics::Direct2D::ID2D1DeviceContext,
    x: f32,
    h: f32,
    size: f32,
    color: Color,
) -> Result<()> {
    let cell = (size - 1.5) / 2.0;
    let top = (h - size) / 2.0;
    for (cx, cy) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
        let r = gfx::rect(x + cx * (cell + 1.5), top + cy * (cell + 1.5), cell, cell);
        gfx::fill_rounded(ctx, r, 1.2, color)?;
    }
    Ok(())
}

/// Control Center glyph: two toggles, like the macOS menu bar icon.
/// The Control Center icon, two switches, in an `icon`-DIP box centred
/// in the bar's height, with 1-DIP strokes like the icon font's glyphs.
pub(crate) fn draw_control(
    ctx: &windows::Win32::Graphics::Direct2D::ID2D1DeviceContext,
    x: f32,
    h: f32,
    icon: f32,
    color: Color,
) -> Result<()> {
    let (th, gap, stroke) = (icon * 0.38, icon * 0.14, 1.0);
    let top = (h - (2.0 * th + gap)) / 2.0;
    for (row, knob_right) in [(0.0, false), (1.0, true)] {
        let y = top + row * (th + gap);
        let half = stroke / 2.0;
        gfx::stroke_rounded(
            ctx,
            gfx::rect(x + half, y + half, icon - stroke, th - stroke),
            (th - stroke) / 2.0,
            stroke,
            color,
        )?;
        // The knob: a full disc at one end (shrunk to fit the track, it
        // was a dot that hardly showed).
        let kx = if knob_right { x + icon - th } else { x };
        gfx::fill_rounded(ctx, gfx::rect(kx, y, th, th), th / 2.0, color)?;
    }
    Ok(())
}

/// The window reaching the bar at this screen position.
fn window_against_bar(x: i32, y: i32) -> Option<HWND> {
    unsafe {
        let hwnd = WindowFromPoint(POINT { x, y });
        if hwnd.is_invalid() {
            return None;
        }
        let root = GetAncestor(hwnd, GA_ROOT);
        let mut buf = [0u16; 64];
        let len = GetClassNameW(root, &mut buf) as usize;
        let class = String::from_utf16_lossy(&buf[..len]);
        if matches!(class.as_str(), "Progman" | "WorkerW" | "TasklessSurface") {
            return None;
        }
        let mut frame = RECT::default();
        windows::Win32::Graphics::Dwm::DwmGetWindowAttribute(
            root,
            windows::Win32::Graphics::Dwm::DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut frame as *mut _ as _,
            size_of::<RECT>() as u32,
        )
        .ok()?;
        (frame.top <= y).then_some(root)
    }
}

/// A cheap fingerprint of a pixel row, to skip redrawing an unchanged one.
fn fingerprint(px: &[u8]) -> u64 {
    px.iter()
        .step_by(7)
        .enumerate()
        .fold(1469598103934665603u64, |h, (i, b)| {
            (h ^ (*b as u64).wrapping_add(i as u64)).wrapping_mul(1099511628211)
        })
}

fn color_diff(a: &[u8], b: &[u8; 3]) -> i32 {
    (a[0] as i32 - b[0] as i32).abs()
        + (a[1] as i32 - b[1] as i32).abs()
        + (a[2] as i32 - b[2] as i32).abs()
}

struct RowComplexity {
    /// Adjacent block-median transitions with L1 diff >= 8.
    steps: usize,
    /// Consecutive runs departing by L1 > 14 from their anchor color.
    segments: usize,
    /// Distinct greedy color clusters (L1 radius 18) across block medians.
    clusters: usize,
    /// Fraction of blocks covered by the two largest color clusters.
    top2_coverage: f32,
    /// Non-monotonic clamped L1 variation across block medians.
    excess: i32,
    /// Blocks whose intra-block interquartile L1 spread is >= 15.
    noisy_blocks: usize,
    blocks: usize,
}

/// Summarises a row's macroscopic color variation using per-block medians
/// (which ignore 1–2 px dividers and thin glyph stems) plus intra-block
/// interquartile spread (which catches high-frequency textures).
fn row_complexity(pixels: &[[u8; 4]]) -> Option<RowComplexity> {
    if pixels.len() < 64 {
        return None;
    }
    let block_size = (pixels.len() / 80).clamp(8, 48);
    let count = pixels.len() / block_size;
    let mut medians = Vec::with_capacity(count);
    let mut sb = Vec::with_capacity(block_size);
    let mut sg = Vec::with_capacity(block_size);
    let mut sr = Vec::with_capacity(block_size);
    let mut noisy_blocks = 0usize;
    let mid = block_size / 2;
    let q1 = block_size / 4;
    let q3 = (block_size * 3) / 4;

    for b in 0..count {
        sb.clear();
        sg.clear();
        sr.clear();
        for p in &pixels[b * block_size..(b + 1) * block_size] {
            sb.push(p[0]);
            sg.push(p[1]);
            sr.push(p[2]);
        }
        sb.sort_unstable();
        sg.sort_unstable();
        sr.sort_unstable();
        medians.push([sb[mid], sg[mid], sr[mid]]);
        let iqr = (sb[q3] - sb[q1]) as i32 + (sg[q3] - sg[q1]) as i32 + (sr[q3] - sr[q1]) as i32;
        if iqr >= 15 {
            noisy_blocks += 1;
        }
    }

    let mut steps = 0usize;
    let mut ch_sum = [0i32; 3];
    for pair in medians.windows(2) {
        if color_diff(&pair[0], &pair[1]) >= 8 {
            steps += 1;
        }
        for c in 0..3 {
            ch_sum[c] += (pair[1][c] as i32 - pair[0][c] as i32).abs().min(18);
        }
    }
    let first = medians[0];
    let last = medians[count - 1];
    let excess = (0..3)
        .map(|c| (ch_sum[c] - (last[c] as i32 - first[c] as i32).abs()).max(0))
        .sum();

    let mut segments = 1usize;
    let mut anchor = first;
    for &m in &medians[1..] {
        if color_diff(&m, &anchor) > 14 {
            segments += 1;
            anchor = m;
        }
    }

    let mut centers: Vec<([u8; 3], usize)> = Vec::new();
    for &m in &medians {
        if let Some((_, n)) = centers.iter_mut().find(|(c, _)| color_diff(&m, c) <= 18) {
            *n += 1;
        } else {
            centers.push((m, 1));
        }
    }
    centers.sort_unstable_by_key(|a| std::cmp::Reverse(a.1));
    let top2 = centers.iter().take(2).map(|(_, n)| *n).sum::<usize>();

    Some(RowComplexity {
        steps,
        segments,
        clusters: centers.len(),
        top2_coverage: top2 as f32 / count as f32,
        excess,
        noisy_blocks,
        blocks: count,
    })
}

/// Multi-color artwork/wallpapers or pervasive high-frequency textures
/// spanning the title bar (distinct from solid bars, 2–3 pane splits,
/// localized tabs/icons, and monotonic gradients).
fn is_multicolor_artwork(c: &RowComplexity) -> bool {
    (c.clusters >= 5 && c.top2_coverage < 0.75 && c.excess >= 160)
        || (c.blocks >= 8 && c.noisy_blocks * 4 >= c.blocks)
}

/// Residual banded/wavy/high-frequency texture left after foreground removal.
fn is_textured_backdrop(c: &RowComplexity) -> bool {
    (c.steps >= 5 && c.excess >= 120)
        || (c.segments >= 10 && c.excess >= 150)
        || (c.blocks >= 8 && c.noisy_blocks * 4 >= c.blocks)
}

/// Turns a captured row into a clean background: stretches of pixels far
/// from the dominant color (a tab, an icon, text reaching that row) take
/// that color, along with their anti-aliased halos and moderate-contrast
/// bounded tab islands. Busy textured or illustrated titlebars collapse to
/// the uniform dominant color instead of stretching into vertical stripes.
/// Clean solid bars, gentle gradients, 2–3 pane splits and lone 1–2 px
/// dividers continue into the bar untouched.
pub fn keep_background(px: &mut [u8], background: Color) {
    const FAR: i32 = 36;
    const LINE: usize = 2;
    /// Thin runs this close to another far run are text (glyph stems), not
    /// a divider: a divider stands alone. PowerPoint's presenter view has
    /// its toolbar's text against the bar, and the stems ran down the bar
    /// as streaks.
    const CLUSTER: usize = 10;
    /// Maximum width of an anti-aliased edge or neon border beside a tab.
    const HALO: usize = 10;
    /// L1 distance from `bg` still counted as clean background next to a tab.
    const HALO_TOL: i32 = 10;
    /// Minimum L1 departure and peak for a moderate-contrast interior tab.
    const TAB_TOL: i32 = 14;
    const TAB_PEAK: i32 = 16;
    /// Consecutive clean background pixels required on both sides of a
    /// moderate-contrast interior tab (protects multi-pane splits).
    const FLANK: usize = 4;

    let bg = [background.b, background.g, background.r];
    let pixels = px.as_chunks_mut::<4>().0;
    let len = pixels.len();
    let orig: Vec<[u8; 4]> = pixels.to_vec();

    if row_complexity(&orig).is_some_and(|c| is_multicolor_artwork(&c)) {
        for p in pixels.iter_mut() {
            p[..3].copy_from_slice(&bg);
        }
        return;
    }

    let far: Vec<bool> = orig.iter().map(|p| color_diff(p, &bg) > FAR).collect();
    let mut runs = Vec::new();
    let mut x = 0;
    while x < far.len() {
        if far[x] {
            let start = x;
            while x < far.len() && far[x] {
                x += 1;
            }
            runs.push((start, x));
        } else {
            x += 1;
        }
    }
    for (i, &(start, end)) in runs.iter().enumerate() {
        let near_left = i > 0 && start - runs[i - 1].1 <= CLUSTER;
        let near_right = runs.get(i + 1).is_some_and(|n| n.0 - end <= CLUSTER);
        let wide = end - start > LINE;
        if wide || near_left || near_right {
            for p in &mut pixels[start..end] {
                p[..3].copy_from_slice(&bg);
            }
            // Trim anti-aliased borders/glow adjacent to a wide tab only when
            // they settle back to clean background within HALO pixels, so an
            // adjacent sidebar pane is never eroded.
            if wide {
                let mut lo = start;
                while lo > 0 && start - lo < HALO && color_diff(&orig[lo - 1], &bg) > HALO_TOL {
                    lo -= 1;
                }
                if lo > 0 && color_diff(&orig[lo - 1], &bg) <= HALO_TOL {
                    for p in &mut pixels[lo..start] {
                        p[..3].copy_from_slice(&bg);
                    }
                }
                let mut hi = end;
                while hi < len && hi - end < HALO && color_diff(&orig[hi], &bg) > HALO_TOL {
                    hi += 1;
                }
                if hi < len && color_diff(&orig[hi], &bg) <= HALO_TOL {
                    for p in &mut pixels[end..hi] {
                        p[..3].copy_from_slice(&bg);
                    }
                }
            }
        }
    }

    // Suppress moderate-contrast interior tabs (<= FAR from bg) that are
    // strictly flanked by clean background on both original sides; sidebars
    // touch a window edge and multi-pane steps do not return to bg on both
    // sides, while gentle gradients ramp far more slowly than HALO pixels.
    let mut x = 0;
    while x < len {
        if color_diff(&pixels[x], &bg) > TAB_TOL {
            let start = x;
            let mut peak = 0;
            while x < len && color_diff(&pixels[x], &bg) > TAB_TOL {
                peak = peak.max(color_diff(&pixels[x], &bg));
                x += 1;
            }
            let end = x;
            let width = end - start;
            if width > LINE && width <= len * 2 / 5 && peak >= TAB_PEAK && start > 0 && end < len {
                let mut lo = start;
                while lo > 0 && start - lo < HALO && color_diff(&orig[lo - 1], &bg) > HALO_TOL {
                    lo -= 1;
                }
                let left_clean = lo >= FLANK
                    && orig[lo - FLANK..lo]
                        .iter()
                        .all(|p| color_diff(p, &bg) <= HALO_TOL);
                let mut hi = end;
                while hi < len && hi - end < HALO && color_diff(&orig[hi], &bg) > HALO_TOL {
                    hi += 1;
                }
                let right_clean = len - hi >= FLANK
                    && orig[hi..hi + FLANK]
                        .iter()
                        .all(|p| color_diff(p, &bg) <= HALO_TOL);
                if left_clean && right_clean {
                    for p in &mut pixels[lo..hi] {
                        p[..3].copy_from_slice(&bg);
                    }
                }
            }
        } else {
            x += 1;
        }
    }

    if row_complexity(pixels).is_some_and(|c| is_textured_backdrop(&c)) {
        for p in pixels.iter_mut() {
            p[..3].copy_from_slice(&bg);
        }
    }
}

/// Smooth background grain along the sample row. Small variations in column
/// medians become vertical stripes when stretched across the bar. Average
/// neighbouring pixels only up to the nearest distinct edge, preserving
/// dividers. Two wide passes remove residual bands made visible by HDR
/// brightness adjustments near black.
pub fn smooth_grain(px: &mut [u8]) {
    const RADIUS: usize = 32;
    /// Summed B+G+R difference still counted as the same surface.
    const NEAR: i32 = 24;
    if px.as_chunks::<4>().0.windows(2).all(|w| w[0] == w[1]) {
        return;
    }
    let near = |a: &[u8; 4], b: &[u8; 4]| {
        (0..3).map(|i| (a[i] as i32 - b[i] as i32).abs()).sum::<i32>() <= NEAR
    };
    for _ in 0..2 {
        let src: Vec<[u8; 4]> = px.as_chunks::<4>().0.to_vec();
        let out = px.as_chunks_mut::<4>().0;
        for (x, p) in out.iter_mut().enumerate() {
            let me = &src[x];
            let mut lo = x;
            while lo > 0 && x - lo < RADIUS && near(&src[lo - 1], me) {
                lo -= 1;
            }
            let mut hi = x;
            while hi + 1 < src.len() && hi - x < RADIUS && near(&src[hi + 1], me) {
                hi += 1;
            }
            let n = (hi - lo + 1) as u32;
            let mut sum = [0u32; 3];
            for q in &src[lo..=hi] {
                for i in 0..3 {
                    sum[i] += q[i] as u32;
                }
            }
            for i in 0..3 {
                p[i] = ((sum[i] + n / 2) / n) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grain(len: usize, base: u8, spread: u32) -> Vec<u8> {
        let mut seed = 12345u32;
        let mut px = Vec::new();
        for _ in 0..len {
            seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
            let v = base + ((seed >> 16) % spread) as u8;
            px.extend_from_slice(&[v, v, v, 255]);
        }
        px
    }

    #[test]
    fn grain_flattens_instead_of_striping() {
        // Simulate a dark sidebar with pixel values ranging from 1 to 6.
        let mut px = grain(1000, 1, 6);
        smooth_grain(&mut px);
        let values: Vec<u8> = px.as_chunks::<4>().0.iter().map(|p| p[0]).collect();
        let steps = values.windows(2).filter(|p| p[0] != p[1]).count();
        let (lo, hi) = (values.iter().min().unwrap(), values.iter().max().unwrap());
        // The mean (3.5) falls between two levels, the worst case: what is
        // left is a few wide bands one level apart, not stripes.
        assert!(hi - lo <= 1 && steps <= 12, "{lo}..{hi}, {steps} steps");
    }

    #[test]
    fn a_thin_line_in_grain_stays_sharp() {
        let mut px = grain(100, 10, 6);
        px[50 * 4..50 * 4 + 3].copy_from_slice(&[60, 60, 60]);
        smooth_grain(&mut px);
        assert_eq!(&px[50 * 4..50 * 4 + 3], &[60, 60, 60]);
        assert!(px[49 * 4] < 20 && px[51 * 4] < 20);
    }

    #[test]
    fn a_divider_runs_on_into_the_bar() {
        // A grainy sidebar, a 1 px divider at level 20 and a black pane
        // covering most of the row.
        let mut px = grain(40, 2, 3);
        px.extend_from_slice(&[20, 20, 20, 255]);
        for _ in 0..200 {
            px.extend_from_slice(&[0, 0, 0, 255]);
        }
        keep_background(&mut px, Color::rgba(0, 0, 0, 255));
        smooth_grain(&mut px);
        assert_eq!(&px[40 * 4..40 * 4 + 3], &[20, 20, 20]);
        // Nothing of the sidebar or the line bleeds into the black pane.
        assert!(px[41 * 4..].as_chunks::<4>().0.iter().all(|p| p[0] == 0));
        assert!(px[..40 * 4].as_chunks::<4>().0.iter().all(|p| p[0] == 3));
    }

    #[test]
    fn an_edge_stays_sharp() {
        let mut px = Vec::new();
        for i in 0..40 {
            let v = if i < 20 { 20 } else { 60 };
            px.extend_from_slice(&[v, v, v, 255]);
        }
        smooth_grain(&mut px);
        assert_eq!(px[19 * 4], 20);
        assert_eq!(px[20 * 4], 60);
    }

    #[test]
    fn a_tab_in_the_row_becomes_background() {
        // 100 dark brown pixels with a 20-pixel pink tab in the middle.
        let mut px = Vec::new();
        for i in 0..100 {
            let (r, g, b) = if (40..60).contains(&i) {
                (250, 190, 180)
            } else {
                (42, 28, 28)
            };
            px.extend_from_slice(&[b, g, r, 255]);
        }
        keep_background(&mut px, Color::rgba(42, 28, 28, 255));
        for p in px.as_chunks::<4>().0 {
            assert_eq!((p[2], p[1], p[0]), (42, 28, 28));
        }
    }

    #[test]
    fn text_against_the_bar_does_not_streak() {
        // PowerPoint's presenter view: its toolbar's text reaches the row,
        // thin stems a few pixels apart, beside a lone divider.
        let mut px = Vec::new();
        for i in 0..200 {
            let stem = (20..60).contains(&i) && i % 5 == 0;
            let v = if stem || i == 150 { 200 } else { 30 };
            px.extend_from_slice(&[v, v, v, 255]);
        }
        keep_background(&mut px, Color::rgba(30, 30, 30, 255));
        for i in 20..60 {
            assert_eq!(px[i * 4], 30, "stem at {i}");
        }
        assert_eq!(px[150 * 4], 200, "the divider stays");
    }

    #[test]
    fn gentle_gradients_survive() {
        let mut px = Vec::new();
        for i in 0..100u8 {
            px.extend_from_slice(&[30 + i / 10, 30, 30, 255]);
        }
        keep_background(&mut px, Color::rgba(30, 30, 35, 255));
        assert!(px[99 * 4] > px[0]);
    }

    #[test]
    fn wallpapered_titlebar_flattens_instead_of_streaking() {
        // Illustrated browser tab-bar wallpaper: multiple chromatic regions
        // (dark espresso, grey-mauve gap, bright pink active tab, warm orange,
        // crimson, sakura highlights, busy right-side detail) that previously
        // oscillated across FAR and produced vertical barcode stripes.
        let mut px = Vec::with_capacity(2000 * 4);
        for x in 0..2000 {
            let (r, g, b) = match x {
                0..=210 => (34, 26, 24),
                211..=305 => (38, 32, 29),
                306..=440 => (32, 27, 24),
                441..=640 => (162, 92, 82),
                641..=750 => (31, 27, 24),
                751..=1120 => (80, 48, 30),
                1121..=1340 => (54, 29, 28),
                1341..=1450 => (42, 34, 38),
                1451..=1700 => (90, 50, 43),
                1701..=1790 => (65, 36, 36),
                1791..=1860 => (38, 25, 24),
                1861..=1940 => (60, 33, 33),
                _ => (45, 28, 25),
            };
            px.extend_from_slice(&[b, g, r, 255]);
        }
        let bg = win::median_color(&px);
        keep_background(&mut px, bg);
        smooth_grain(&mut px);
        for (x, p) in px.as_chunks::<4>().0.iter().enumerate() {
            assert_eq!((p[2], p[1], p[0]), (bg.r, bg.g, bg.b), "stripe at x={x}");
        }
    }

    #[test]
    fn low_contrast_and_high_freq_textured_wallpapers_flatten() {
        // Every band stays within FAR (36) of the median, yet 16 vertical
        // color shifts across the row would turn into muted vertical stripes.
        let palette = [
            (28u8, 32u8, 42u8),
            (40, 30, 36),
            (32, 38, 34),
            (44, 34, 30),
            (26, 30, 38),
            (38, 28, 42),
        ];
        let mut banded = Vec::with_capacity(1920 * 4);
        for x in 0..1920 {
            let (r, g, b) = palette[(x / 110) % palette.len()];
            banded.extend_from_slice(&[b, g, r, 255]);
        }
        let bg = win::median_color(&banded);
        keep_background(&mut banded, bg);
        smooth_grain(&mut banded);
        assert!(
            banded
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| (p[2], p[1], p[0]) == (bg.r, bg.g, bg.b))
        );

        // High-frequency textured foliage/stripes alternating faster than the
        // block width must also flatten rather than aliasing past block medians.
        let mut fine = Vec::with_capacity(1920 * 4);
        for x in 0..1920 {
            let (r, g, b) = if (x / 8) % 2 == 0 {
                (28, 26, 26)
            } else {
                (44, 34, 32)
            };
            fine.extend_from_slice(&[b, g, r, 255]);
        }
        let bg = win::median_color(&fine);
        keep_background(&mut fine, bg);
        smooth_grain(&mut fine);
        assert!(
            fine.as_chunks::<4>()
                .0
                .iter()
                .all(|p| (p[2], p[1], p[0]) == (bg.r, bg.g, bg.b))
        );
    }

    #[test]
    fn wide_active_tab_with_antialiased_edges_does_not_streak() {
        // 1920 px clean 2-pane window: dark sidebar (0..260), 1 px divider at
        // 260, dark main tab strip (261..1920) with a 280 px bright pink
        // active tab (500..780) and 5 px anti-aliased rounded borders on each
        // side. The active tab and its halo must disappear while the sidebar
        // and divider stay sharp.
        let mut px = Vec::with_capacity(1920 * 4);
        for x in 0..1920usize {
            let (r, g, b) = if x < 260 {
                (22, 22, 24)
            } else if x == 260 {
                (64, 64, 68)
            } else if (500..780).contains(&x) {
                (205, 112, 108)
            } else if (495..500).contains(&x) {
                let f = (x - 494) as f32 / 6.0;
                (
                    (32.0 + 173.0 * f) as u8,
                    (28.0 + 84.0 * f) as u8,
                    (28.0 + 80.0 * f) as u8,
                )
            } else if (780..785).contains(&x) {
                let f = (785 - x) as f32 / 6.0;
                (
                    (32.0 + 173.0 * f) as u8,
                    (28.0 + 84.0 * f) as u8,
                    (28.0 + 80.0 * f) as u8,
                )
            } else {
                (32, 28, 28)
            };
            px.extend_from_slice(&[b, g, r, 255]);
        }
        let bg = win::median_color(&px);
        assert_eq!((bg.r, bg.g, bg.b), (32, 28, 28));
        keep_background(&mut px, bg);
        smooth_grain(&mut px);
        let out = px.as_chunks::<4>().0;
        for (x, p) in out[490..790].iter().enumerate() {
            assert_eq!(
                (p[2], p[1], p[0]),
                (32, 28, 28),
                "tab or halo leaked at x={}",
                490 + x
            );
        }
        assert_eq!((out[260][2], out[260][1], out[260][0]), (64, 64, 68));
        assert_eq!((out[100][2], out[100][1], out[100][0]), (22, 22, 24));
    }

    #[test]
    fn moderate_contrast_wide_active_tab_and_borders_become_background() {
        // A 300 px moderate-contrast active tab (L1 = 26 <= FAR) framed by
        // 2 px neon borders on a clean dark tab strip must collapse cleanly.
        let mut px = Vec::with_capacity(1920 * 4);
        for x in 0..1920usize {
            let (r, g, b) = if (448..450).contains(&x) || (750..752).contains(&x) {
                (220, 100, 100)
            } else if (450..750).contains(&x) {
                (44, 35, 35)
            } else {
                (32, 28, 28)
            };
            px.extend_from_slice(&[b, g, r, 255]);
        }
        let bg = win::median_color(&px);
        keep_background(&mut px, bg);
        smooth_grain(&mut px);
        for (x, p) in px.as_chunks::<4>().0.iter().enumerate() {
            assert_eq!((p[2], p[1], p[0]), (32, 28, 28), "tab leaked at x={x}");
        }
    }

    #[test]
    fn multi_pane_ui_and_full_width_gradients_survive() {
        // 3-pane layout (like Discord: rail + channel list + main chat).
        let mut panes = Vec::with_capacity(1920 * 4);
        for x in 0..1920usize {
            let (r, g, b) = if x < 72 {
                (30, 31, 34)
            } else if x < 312 {
                (43, 45, 49)
            } else {
                (49, 51, 56)
            };
            panes.extend_from_slice(&[b, g, r, 255]);
        }
        let bg = win::median_color(&panes);
        keep_background(&mut panes, bg);
        smooth_grain(&mut panes);
        let out = panes.as_chunks::<4>().0;
        assert_eq!((out[180][2], out[180][1], out[180][0]), (43, 45, 49));
        assert_eq!((out[1000][2], out[1000][1], out[1000][0]), (49, 51, 56));

        // Full-width gentle linear gradient.
        let mut grad = Vec::with_capacity(1920 * 4);
        for x in 0..1920usize {
            let r = (25 + (25 * x) / 1920) as u8;
            let g = (28 + (15 * x) / 1920) as u8;
            let b = (35 + (15 * x) / 1920) as u8;
            grad.extend_from_slice(&[b, g, r, 255]);
        }
        let bg = win::median_color(&grad);
        keep_background(&mut grad, bg);
        smooth_grain(&mut grad);
        let out = grad.as_chunks::<4>().0;
        assert!(out[1919][2] > out[0][2] + 15);

        // Full-width gentle arched Mica gradient.
        let mut arch = Vec::with_capacity(1920 * 4);
        for x in 0..1920usize {
            let t = (std::f32::consts::PI * x as f32 / 1920.0).sin();
            let r = (25.0 + 16.0 * t) as u8;
            let g = (28.0 + 16.0 * t) as u8;
            let b = (35.0 + 16.0 * t) as u8;
            arch.extend_from_slice(&[b, g, r, 255]);
        }
        let bg = win::median_color(&arch);
        keep_background(&mut arch, bg);
        smooth_grain(&mut arch);
        let out = arch.as_chunks::<4>().0;
        assert!(out[960][2] > out[0][2] + 10);
        assert!(out[960][2] > out[1919][2] + 10);
    }

    #[test]
    fn stat_kind_maps_every_module() {
        assert_eq!(StatKind::from_module("cpu"), Some(StatKind::Cpu));
        assert_eq!(StatKind::from_module("cpu_freq"), Some(StatKind::Cpu));
        assert_eq!(StatKind::from_module("gpu"), Some(StatKind::Gpu));
        assert_eq!(StatKind::from_module("gpu_temp"), Some(StatKind::Gpu));
        assert_eq!(StatKind::from_module("gpu_power"), Some(StatKind::Gpu));
        assert_eq!(StatKind::from_module("vram"), Some(StatKind::Gpu));
        assert_eq!(StatKind::from_module("ram"), Some(StatKind::Memory));
        assert_eq!(StatKind::from_module("net"), Some(StatKind::Network));
        assert_eq!(StatKind::from_module("net_down"), Some(StatKind::Network));
        assert_eq!(StatKind::from_module("net_up"), Some(StatKind::Network));
        assert_eq!(StatKind::from_module("unknown"), None);
        assert_eq!(StatKind::from_module(""), None);
    }

    #[test]
    fn stats_share_one_capsule_regardless_of_kind() {
        let pieces = vec![
            (Zone::Start, (), 16.0),
            (Zone::App, (), 60.0),
            (Zone::Stat(StatKind::Cpu), (), 60.0),
            (Zone::Stat(StatKind::Gpu), (), 60.0),
            (Zone::Stat(StatKind::Gpu), (), 80.0),
            (Zone::Stat(StatKind::Memory), (), 60.0),
            (Zone::Stat(StatKind::Network), (), 100.0),
            (Zone::Control, (), 16.0),
            (Zone::Clock, (), 70.0),
        ];
        let (_xs, capsules) = layout_row(1200.0, 32.0, &pieces, 2, true).unwrap();
        // Group 0 (Start+App), Group 1 (all stats in one capsule), Group 2 (Control+Clock).
        assert_eq!(capsules.len(), 3);
    }

    #[test]
    fn hover_pill_distinguishes_shared_stat_kind_pills() {
        let gpu_zone = gfx::rect(500.0, 4.0, 70.0, 24.0);
        let gpu_pill = gfx::rect(504.0, 4.0, 62.0, 24.0);
        let vram_zone = gfx::rect(586.0, 4.0, 96.0, 24.0);
        let vram_pill = gfx::rect(594.0, 4.0, 88.0, 24.0);
        let zones = vec![
            (Zone::Start, gfx::rect(8.0, 4.0, 28.0, 24.0)),
            (Zone::Stat(StatKind::Gpu), gpu_zone),
            (Zone::Stat(StatKind::Gpu), vram_zone),
            (Zone::Clock, gfx::rect(1100.0, 4.0, 80.0, 24.0)),
        ];
        let pills = vec![
            gfx::rect(8.0, 4.0, 28.0, 24.0),
            gpu_pill,
            vram_pill,
            gfx::rect(1100.0, 4.0, 80.0, 24.0),
        ];

        let over_gpu = hover_pill(&zones, &pills, Zone::Stat(StatKind::Gpu), 530.0).unwrap();
        assert_eq!((over_gpu.left, over_gpu.right), (gpu_pill.left, gpu_pill.right));

        let over_vram = hover_pill(&zones, &pills, Zone::Stat(StatKind::Gpu), 620.0).unwrap();
        assert_eq!(
            (over_vram.left, over_vram.right),
            (vram_pill.left, vram_pill.right)
        );
    }

    #[test]
    fn pill_anchor_targets_clicked_stat_pill_with_dpi_and_monitor_offset() {
        let gpu_zone = gfx::rect(500.0, 4.0, 70.0, 24.0);
        let gpu_pill = gfx::rect(500.0, 4.0, 60.0, 24.0); // centre = 530 DIP
        let vram_zone = gfx::rect(586.0, 4.0, 96.0, 24.0);
        let vram_pill = gfx::rect(598.0, 4.0, 84.0, 24.0); // centre = 640 DIP
        let zones = vec![
            (Zone::Start, gfx::rect(8.0, 4.0, 28.0, 24.0)),
            (Zone::Stat(StatKind::Gpu), gpu_zone),
            (Zone::Stat(StatKind::Gpu), vram_zone),
            (Zone::Clock, gfx::rect(1100.0, 4.0, 80.0, 24.0)),
        ];
        let pills = vec![
            gfx::rect(8.0, 4.0, 28.0, 24.0),
            gpu_pill,
            vram_pill,
            gfx::rect(1100.0, 4.0, 80.0, 24.0),
        ];
        let wr = RECT {
            left: 1920,
            top: 0,
            right: 3840,
            bottom: 48,
        };
        let scale = 1.5;

        // Clicking GPU anchors under GPU's visual pill (530 * 1.5 = 795).
        let gpu_pt = pill_anchor_at(&zones, &pills, wr, scale, (520.0 * scale) as i32).unwrap();
        assert_eq!(gpu_pt, POINT { x: 1920 + 795, y: 48 });

        // Clicking VRAM (even in its reserved left padding at 590 DIP) anchors
        // under VRAM's visual pill (640 * 1.5 = 960), not GPU's.
        let vram_pt = pill_anchor_at(&zones, &pills, wr, scale, (590.0 * scale) as i32).unwrap();
        assert_eq!(vram_pt, POINT { x: 1920 + 960, y: 48 });

        // Gap between pills and non-stat zones return None.
        assert_eq!(
            pill_anchor_at(&zones, &pills, wr, scale, (578.0 * scale) as i32),
            None
        );
        assert_eq!(
            pill_anchor_at(&zones, &pills, wr, scale, (20.0 * scale) as i32),
            None
        );
        assert_eq!(
            pill_anchor_at(&zones, &pills, wr, scale, (1120.0 * scale) as i32),
            None
        );
    }
}
