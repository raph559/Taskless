//! The Alt+Tab switcher on screen (design:
//! docs/superpowers/specs/2026-12-17-alt-tab-design.md). A window over the
//! work area of one monitor (whole monitor for Stage), topmost; takes the
//! foreground focus when opened interactively so games and raw-input apps
//! stop receiving pointer and keyboard input behind it, while the keyboard
//! hook drives navigation (src/shell/winkey.rs). Its visuals go where the
//! style's layout (src/switcher_model.rs) puts them, and implicit animations
//! glide them there with a little overshoot, so a run of Tabs retargets the
//! motion instead of queueing it.
//!
//! - Cards: window stills in a glass panel, the app's icon over each
//!   still's bottom edge, a ring of light on the selected one (over the
//!   stills and under the icons, its soft fill under the stills).
//! - Icons: app icons in a glass capsule, dots under an app with several
//!   windows, a frosted square behind the selected app.
//! - Stage: the desktop dims and blurs; the selected still large in the
//!   middle, its title above, its neighbours smaller and turned on each side.

use crate::config::{Color, Config};
use crate::motion::Motion;
use crate::gfx::{self, Edge, Gfx, Glass, TextBlock, v2, v3};
use crate::icon::IconImage;
use crate::switcher_model::{self as model, Frame, Model, Placement, Style, size};
use crate::switcher_stills::{Still, Stills};
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITORINFO};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;
use windows_numerics::{Matrix4x4, Vector3};

/// How long the selection takes to glide, the opening and the closing.
pub const GLIDE_MS: i64 = 300;
pub const OPEN_MS: i64 = 200;
pub const CLOSE_MS: i64 = 150;
/// The panel closes around the selected preview during `LAND_MS`
/// while other items move aside. Bring the real window forward beneath
/// the preview, hold briefly, then fade the preview away.
pub const LAND_MS: i64 = 180;
const HOLD_MS: i64 = 40;
const CLEAR_MS: i64 = 180;
/// The window's own opening, once its copy is taken: it grows in place
/// from 92 % as it fades in (`COPY_MS`), comes forward under the copy,
/// and the copy goes (`COPY_FADE_MS`).
pub const COPY_MS: i64 = 220;
pub const COPY_FADE_MS: i64 = 90;
const COPY_FROM: f32 = 0.92;
/// How far the other items move away.
const AWAY: f32 = 150.0;
pub const REVEAL_MS: i64 = HOLD_MS + CLEAR_MS;
/// The still's corners, in the cards and on the stage.
const CARD_RADIUS: f32 = 10.0;
const STAGE_RADIUS: f32 = 14.0;
/// The title capsule's height and the room at its ends.
const CAPSULE_H: f32 = size::CAPTION_H;
const CAPSULE_PAD: f32 = 14.0;
const CAPSULE_MAX: f32 = 560.0;
/// The dots under an app with several windows.
const DOT: f32 = 5.0;
const DOT_GAP: f32 = 4.0;

struct Item {
    body: ContainerVisual,
    /// Only Stage. Created the first time this window is selected.
    title: Option<ContainerVisual>,
    still: SpriteVisual,
    /// The dark card with the icon shown until the still comes (kept
    /// under it).
    _placeholder: Option<SpriteVisual>,
    dots: Vec<SpriteVisual>,
    /// The entries it shows (one, or an app's windows in the icons style).
    entries: Vec<usize>,
    has_still: bool,
}

/// Cards and Icons share a moving caption. On Stage, each visited
/// window keeps its own glass and text in the window's visual tree.
struct Caption {
    glass: Glass,
    text: SpriteVisual,
    shown: String,
}

impl Caption {
    fn new(gfx: &Gfx, parent: &ContainerVisual, s: f32, highlight: f32) -> Result<Self> {
        let radius = CAPSULE_H * s / 2.0;
        let glass = Glass::new(gfx, radius, crate::menu::TINT, highlight, Edge::None)?;
        glass.edge_light(gfx, radius, s, highlight)?;
        parent.Children()?.InsertAtTop(&glass.frame)?;
        let text = gfx.compositor.CreateSpriteVisual()?;
        parent.Children()?.InsertAtTop(&text)?;
        Ok(Self { glass, text, shown: String::new() })
    }
}

pub struct Switcher {
    pub hwnd: HWND,
    /// The foreground window before the switcher took focus (restored on cancel).
    pub previous: Option<HWND>,
    /// Whether this switcher took foreground focus.
    pub activated: bool,
    model: Model,
    /// The work area, in DIPs, the window's top left corner (screen
    /// pixels) and pixels per DIP.
    screen: (f32, f32),
    origin: (i32, i32),
    /// Where the work area (the layout's origin) is in the window, in
    /// pixels: below the top bar on the stage, which covers the screen.
    inset: (f32, f32),
    /// The chosen window's copy, opening in place.
    copy: Option<SpriteVisual>,
    /// Wheel movement not yet a whole notch.
    wheel: i32,
    s: f32,
    root: ContainerVisual,
    stage: ContainerVisual,
    items: Vec<Item>,
    icons: Vec<Option<IconImage>>,
    /// The selection: its soft fill under the items, its ring over them.
    marker: Vec<ShapeVisual>,
    /// The cards' icons, over the ring; each follows its card.
    badges: Option<ContainerVisual>,
    shared_caption: Option<Caption>,
    caption_format: IDWriteTextFormat,
    /// The items' drawing order, bottom first.
    order: Vec<usize>,
    /// Where the pointer was at the opening (window pixels): it selects
    /// once it has moved from there, not because the switcher appeared
    /// under it.
    pointer_start: Option<(i32, i32)>,
    /// Stage only: active pointer auto-turn direction (true = right, false = left)
    /// and its current repeat interval (ms), plus whether `WM_MOUSELEAVE` is armed.
    turn_dir: Option<bool>,
    turn_ms: u32,
    tracking_leave: bool,
    text: Color,
    highlight: f32,
    _panel: Option<Glass>,
    _dim: Option<Glass>,
    _target: DesktopWindowTarget,
}

/// How the host should update the Stage auto-turn timer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnTimer {
    Keep,
    Set(u32),
    Stop,
}

impl Switcher {
    /// Shows `model` over `monitor`'s work area. `icons` follow the
    /// model's entries; a window with a still in `stills` shows it at
    /// once, the others their icon until `set_still`.
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        gfx: &Gfx,
        class: PCWSTR,
        config: &Config,
        model: Model,
        icons: Vec<Option<IconImage>>,
        stills: &Stills,
        monitor: HMONITOR,
        previous: Option<HWND>,
        activate: bool,
    ) -> Result<Self> {
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) };
        let s = dx as f32 / 96.0;
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        unsafe {
            let _ = GetMonitorInfoW(monitor, &mut info);
        }
        let work = info.rcWork;
        let screen = (
            (work.right - work.left) as f32 / s,
            (work.bottom - work.top) as f32 / s,
        );
        // Dim the entire monitor, including the top bar and dock, to
        // avoid a hard edge. Keep Stage windows inside the work area.
        let area = if model.style == Style::Stage { info.rcMonitor } else { work };
        let inset = ((work.left - area.left) as f32, (work.top - area.top) as f32);
        let hwnd = crate::win::create_switcher_window(class, area, activate)?;
        let (target, root) = gfx.target(hwnd)?;
        let c = &gfx.compositor;
        let highlight = config.theme.glass_highlight;
        let frame = model::layout(&model, screen);

        // The stage dims and blurs the desktop.
        let dim = if model.style == Style::Stage {
            let g = Glass::new(gfx, 0.0, Color::rgba(6, 8, 16, 92), 0.0, Edge::None)?;
            g.set_bounds(0.0, 0.0, (area.right - area.left) as f32, (area.bottom - area.top) as f32)?;
            root.Children()?.InsertAtTop(&g.frame)?;
            Some(g)
        } else {
            None
        };
        // Everything that opens growing from 94 %, about the middle.
        let stage = c.CreateContainerVisual()?;
        stage.SetSize(v2(screen.0 * s, screen.1 * s))?;
        stage.SetOffset(v3(inset.0, inset.1))?;
        stage.SetCenterPoint(v3(screen.0 * s / 2.0, screen.1 * size::CENTRE_Y * s))?;
        root.Children()?.InsertAtTop(&stage)?;

        let panel = match frame.panel {
            Some((x, y, w, h)) => {
                let radius = if model.style == Style::Icons {
                    (h / 2.0).min(26.0)
                } else {
                    size::PANEL_RADIUS
                } * s;
                let g = Glass::new(gfx, radius, crate::menu::TINT, highlight, Edge::None)?;
                g.edge_light(gfx, radius, s, highlight)?;
                g.set_bounds(x * s, y * s, w * s, h * s)?;
                let shadow = g.shadow(gfx, radius, (24.0 * s).round(), s, true)?;
                stage.Children()?.InsertAtTop(&shadow)?;
                stage.Children()?.InsertAtTop(&g.frame)?;
                Some(g)
            }
            None => None,
        };
        let (radius, stroke, line, fill) = match model.style {
            Style::Cards => (12.0, 2.0, 235, 30),
            Style::Icons => (15.0, 1.0, 90, 56),
            Style::Stage => (0.0, 0.0, 0, 0),
        };
        let marker = if model.style == Style::Stage {
            Vec::new()
        } else {
            let white = |a| Color::rgba(255, 255, 255, a);
            vec![
                marker_shape(gfx, radius * s, stroke * s, None, Some(white(fill)))?,
                marker_shape(gfx, radius * s, stroke * s, Some(white(line)), None)?,
            ]
        };
        if let Some(m) = marker.first() {
            stage.Children()?.InsertAtTop(m)?;
        }
        // The stage's items turn in perspective about the middle.
        let items_layer = c.CreateContainerVisual()?;
        items_layer.SetSize(v2(screen.0 * s, screen.1 * s))?;
        if model.style == Style::Stage {
            let (cx, cy) = (screen.0 * s / 2.0, screen.1 * size::CENTRE_Y * s);
            let d = size::STAGE_DEPTH * s;
            items_layer.SetTransformMatrix(Matrix4x4 {
                M11: 1.0, M12: 0.0, M13: 0.0, M14: 0.0,
                M21: 0.0, M22: 1.0, M23: 0.0, M24: 0.0,
                M31: -cx / d, M32: -cy / d, M33: 1.0, M34: -1.0 / d,
                M41: 0.0, M42: 0.0, M43: 0.0, M44: 1.0,
            })?;
        }
        stage.Children()?.InsertAtTop(&items_layer)?;
        // Draw the selection ring above the previews and their icons.
        if let Some(m) = marker.get(1) {
            stage.Children()?.InsertAtTop(m)?;
        }
        let badges = if model.style == Style::Cards {
            let layer = c.CreateContainerVisual()?;
            layer.SetSize(v2(screen.0 * s, screen.1 * s))?;
            stage.Children()?.InsertAtTop(&layer)?;
            Some(layer)
        } else {
            None
        };

        let shared_caption = (model.style != Style::Stage)
            .then(|| Caption::new(gfx, &stage, s, highlight))
            .transpose()?;
        let caption_format = gfx.text_format(&config.theme.font, size::CAPTION_FONT, DWRITE_FONT_WEIGHT_MEDIUM)?;
        unsafe {
            caption_format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            caption_format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        }

        let mut this = Self {
            hwnd,
            previous,
            activated: false,
            model,
            screen,
            origin: (area.left, area.top),
            inset,
            copy: None,
            wheel: 0,
            s,
            root,
            stage,
            items: Vec::new(),
            icons,
            marker,
            badges,
            shared_caption,
            caption_format,
            order: Vec::new(),
            pointer_start: None,
            turn_dir: None,
            turn_ms: 0,
            tracking_leave: false,
            text: config.theme.text,
            highlight,
            _panel: panel,
            _dim: dim,
            _target: target,
        };
        this.order = (0..this.model.entries.len()).collect();
        let mut at = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut at);
        }
        this.pointer_start = Some((at.x - area.left, at.y - area.top));
        this.build_items(gfx, &items_layer, stills)?;
        this.apply(gfx)?;
        // Placed: from now on the ring and the title glide (set before,
        // they flew in from the corner).
        for m in &this.marker {
            springy(gfx, &m.cast()?, &["Offset", "Size"], GLIDE_MS)?;
        }
        if let Some(caption) = &this.shared_caption {
            springy(gfx, &caption.glass.frame.cast()?, &["Offset", "Size"], GLIDE_MS)?;
            springy(gfx, &caption.text.cast()?, &["Offset"], GLIDE_MS)?;
        }

        // Opens: grows from 94 % as it fades in.
        let root_v: Visual = this.root.cast()?;
        root_v.SetOpacity(0.0)?;
        this.stage.SetScale(Vector3 { X: 0.94, Y: 0.94, Z: 1.0 })?;
        springy(gfx, &root_v, &["Opacity"], OPEN_MS)?;
        springy(gfx, &this.stage.cast()?, &["Scale"], OPEN_MS)?;
        root_v.SetOpacity(1.0)?;
        this.stage.SetScale(Vector3 { X: 1.0, Y: 1.0, Z: 1.0 })?;
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        Ok(this)
    }

    fn build_items(&mut self, gfx: &Gfx, layer: &ContainerVisual, stills: &Stills) -> Result<()> {
        let c = &gfx.compositor;
        let s = self.s;
        let frame = model::layout(&self.model, self.screen);
        let groups: Vec<Vec<usize>> = match self.model.style {
            Style::Icons => self.model.groups().into_iter().map(|g| g.1).collect(),
            _ => (0..self.model.entries.len()).map(|i| vec![i]).collect(),
        };
        for (k, entries) in groups.into_iter().enumerate() {
            let Some(p) = frame.items.get(k) else { break };
            let (w, h) = (p.w * s, p.h * s);
            let body = c.CreateContainerVisual()?;
            body.SetSize(v2(w, h))?;
            body.SetCenterPoint(v3(w / 2.0, h / 2.0))?;
            body.SetRotationAxis(Vector3 { X: 0.0, Y: 1.0, Z: 0.0 })?;
            body.SetOffset(v3(p.x * s, p.y * s))?;
            layer.Children()?.InsertAtTop(&body)?;
            let still = c.CreateSpriteVisual()?;
            still.SetSize(v2(w, h))?;
            let mut placeholder = None;
            let mut dots = Vec::new();
            let first = entries[0];
            let icon = self.icons.get(first).and_then(|i| i.clone());
            match self.model.style {
                Style::Icons => {
                    if let Some(icon) = &icon {
                        still.SetBrush(&icon_brush(gfx, icon, w)?)?;
                    }
                    body.Children()?.InsertAtTop(&still)?;
                    if entries.len() > 1 {
                        let n = entries.len().min(5) as f32;
                        let row = n * DOT + (n - 1.0) * DOT_GAP;
                        for j in 0..entries.len().min(5) {
                            let d = c.CreateSpriteVisual()?;
                            d.SetBrush(&c.CreateColorBrushWithColor(gfx::ui_color(Color::rgba(255, 255, 255, 255)))?)?;
                            let round = c.CreateEllipseGeometry()?;
                            round.SetRadius(v2(DOT * s / 2.0, DOT * s / 2.0))?;
                            round.SetCenter(v2(DOT * s / 2.0, DOT * s / 2.0))?;
                            d.SetClip(&c.CreateGeometricClipWithGeometry(&round)?)?;
                            d.SetSize(v2(DOT * s, DOT * s))?;
                            d.SetOffset(v3(w / 2.0 - row * s / 2.0 + j as f32 * (DOT + DOT_GAP) * s, h + 7.0 * s))?;
                            d.SetOpacity(0.45)?;
                            gfx.implicit(&d.cast()?, &["Opacity"], Motion::AltTab.ms(150))?;
                            body.Children()?.InsertAtTop(&d)?;
                            dots.push(d);
                        }
                    }
                }
                Style::Cards | Style::Stage => {
                    let radius = if self.model.style == Style::Stage { STAGE_RADIUS } else { CARD_RADIUS } * s;
                    let shadow = card_shadow(gfx, w, h, radius, s)?;
                    body.Children()?.InsertAtTop(&shadow)?;
                    // Until its still comes: a dark card with the icon.
                    let ph = c.CreateSpriteVisual()?;
                    ph.SetSize(v2(w, h))?;
                    let surface = gfx.surface(w, h)?;
                    let big = (w.min(h) * 0.42).min(64.0 * s);
                    gfx.draw(&surface, 1.0, |ctx| {
                        gfx::fill_rounded(ctx, gfx::rect(0.0, 0.0, w, h), radius, Color::rgba(34, 36, 46, 235))?;
                        if let Some(icon) = &icon {
                            unsafe {
                                ctx.SetTransform(&windows_numerics::Matrix3x2::translation((w - big) / 2.0, (h - big) / 2.0));
                            }
                            crate::icon::paint(ctx, icon, big);
                            unsafe { ctx.SetTransform(&windows_numerics::Matrix3x2::identity()) };
                        }
                        Ok(())
                    })?;
                    ph.SetBrush(&c.CreateSurfaceBrushWithSurface(&surface)?)?;
                    body.Children()?.InsertAtTop(&ph)?;
                    placeholder = Some(ph);
                    still.SetOpacity(0.0)?;
                    gfx.implicit(&still.cast()?, &["Opacity"], Motion::AltTab.ms(160))?;
                    body.Children()?.InsertAtTop(&still)?;
                    rim(gfx, &body, w, h, radius, self.highlight)?;
                    // The app's icon over the still's bottom edge.
                    if let Some(icon) = &icon {
                        let side = if self.model.style == Style::Stage { size::STAGE_ICON } else { size::CARD_ICON } * s;
                        let badge = c.CreateSpriteVisual()?;
                        badge.SetSize(v2(side, side))?;
                        badge.SetBrush(&icon_brush(gfx, icon, side)?)?;
                        let (bx, by) = ((w - side) / 2.0, h - side / 2.0);
                        match &self.badges {
                            // Where it would be in its card, scaled and
                            // faded with it.
                            Some(over) => {
                                let (cx, cy) = (w / 2.0, h / 2.0);
                                let (dx, dy) = (bx - cx, by - cy);
                                let v: Visual = badge.cast()?;
                                let b: Visual = body.cast()?;
                                gfx.bind(
                                    &v.cast()?,
                                    "Offset",
                                    &format!(
                                        "frame.Offset + Vector3({cx} + {dx} * frame.Scale.X, {cy} + {dy} * frame.Scale.Y, 0)"
                                    ),
                                    &b,
                                )?;
                                gfx.bind(&v.cast()?, "Scale", "frame.Scale", &b)?;
                                gfx.bind(&v.cast()?, "Opacity", "frame.Opacity", &b)?;
                                over.Children()?.InsertAtTop(&badge)?;
                            }
                            None => {
                                badge.SetOffset(v3(bx, by))?;
                                body.Children()?.InsertAtTop(&badge)?;
                            }
                        }
                    }
                }
            }
            let mut item = Item {
                body,
                title: None,
                still,
                _placeholder: placeholder,
                dots,
                entries,
                has_still: false,
            };
            if self.model.style != Style::Icons
                && let Some(e) = self.model.entries.get(first)
                && let Some(st) = stills.get(e.hwnd)
            {
                show_still(gfx, &mut item, st, self.model.style, s)?;
            }
            springy(gfx, &item.body.cast()?, &["Offset", "Scale", "Opacity", "RotationAngleInDegrees"], GLIDE_MS)?;
            self.items.push(item);
        }
        Ok(())
    }

    /// Moves everything to the layout of the current selection (the
    /// implicit animations glide it there).
    fn apply(&mut self, gfx: &Gfx) -> Result<()> {
        let s = self.s;
        let frame: Frame = model::layout(&self.model, self.screen);
        for (item, p) in self.items.iter().zip(&frame.items) {
            place(&item.body, p, s)?;
        }
        // The nearer drawn over the farther (the stage's middle, the
        // selected card): restacked only when that changes.
        let order = model::draw_order(&frame.items);
        if order != self.order
            && let Some(layer) = self.items.first().and_then(|it| it.body.Parent().ok())
        {
            let children = layer.Children()?;
            for &i in &order {
                if let Some(item) = self.items.get(i) {
                    let v: Visual = item.body.cast()?;
                    children.Remove(&v)?;
                    children.InsertAtTop(&v)?;
                }
            }
            self.order = order;
        }
        if let Some((x, y, w, h)) = frame.marker {
            for m in &self.marker {
                m.SetOffset(v3(x * s, y * s))?;
                m.SetSize(v2(w * s, h * s))?;
            }
        }
        // The dots of the selected app: the selected window's brighter.
        if let Some((g, k)) = (self.model.style == Style::Icons).then(|| self.model.selected_group()).flatten() {
            for (gi, item) in self.items.iter().enumerate() {
                for (j, d) in item.dots.iter().enumerate() {
                    d.SetOpacity(if gi == g && j == k { 1.0 } else { 0.45 })?;
                }
            }
        }
        self.set_caption(gfx, &frame)
    }

    fn set_caption(&mut self, gfx: &Gfx, frame: &Frame) -> Result<()> {
        let s = self.s;
        let title = self.model.selected_entry().map_or("", |e| e.title.as_str());
        let draw = |caption: &mut Caption, cx: f32, y: f32, max_width: f32| -> Result<()> {
            let measured = gfx.layout(title, &self.caption_format, CAPSULE_H)?.width;
            let w = (measured + 2.0 * CAPSULE_PAD).clamp(80.0, max_width);
            let x = cx - w / 2.0;
            caption.glass.set_bounds(x * s, y * s, w * s, CAPSULE_H * s)?;
            if title != caption.shown {
                let block = trimmed(gfx, title, &self.caption_format, w - 2.0 * CAPSULE_PAD)?;
                let surface = gfx.surface(w * s, CAPSULE_H * s)?;
                gfx.draw(&surface, s, |ctx| gfx::draw_text(ctx, &block, CAPSULE_PAD, 0.0, self.text))?;
                caption.text.SetBrush(&gfx.compositor.CreateSurfaceBrushWithSurface(&surface)?)?;
                caption.text.SetSize(v2(w * s, CAPSULE_H * s))?;
                title.clone_into(&mut caption.shown);
            }
            caption.text.SetOffset(v3(x * s, y * s))
        };
        if let Some(shared) = &mut self.shared_caption {
            let opacity = if title.is_empty() { 0.0 } else { 1.0 };
            shared.glass.frame.SetOpacity(opacity)?;
            shared.text.SetOpacity(opacity)?;
            if !title.is_empty() {
                draw(shared, frame.caption_x, frame.caption_y, CAPSULE_MAX)?;
            }
            return Ok(());
        }
        // A Stage entry has a single window. Give its title the same
        // transform and depth as its still, including during a reversal.
        let i = self.model.selected;
        let Some(item) = self.items.get_mut(i) else { return Ok(()) };
        if item.title.is_some() || title.is_empty() {
            return Ok(());
        }
        let p = frame.items[i];
        let layer = gfx.compositor.CreateContainerVisual()?;
        gfx.bind(&layer.cast()?, "Opacity", &model::stage_title_fade(), &item.body.cast()?)?;
        let mut caption = Caption::new(gfx, &layer, s, self.highlight)?;
        let limit = model::stage_title_width(self.screen.0).clamp(80.0, CAPSULE_MAX);
        draw(&mut caption, p.w / 2.0, frame.caption_y - p.y, limit)?;
        item.body.Children()?.InsertAtTop(&layer)?;
        item.title = Some(layer);
        Ok(())
    }

    pub fn step(&mut self, gfx: &Gfx, forward: bool) -> Result<()> {
        self.pause_turn();
        self.model.step(forward);
        self.apply(gfx)
    }

    fn can_step(&self, forward: bool) -> bool {
        let len = self.model.entries.len();
        if len <= 1 {
            return false;
        }
        if forward {
            self.model.selected + 1 < len
        } else {
            self.model.selected > 0
        }
    }

    fn step_clamped(&mut self, gfx: &Gfx, forward: bool) -> Result<()> {
        if !self.can_step(forward) {
            return Ok(());
        }
        let next = if forward {
            self.model.selected + 1
        } else {
            self.model.selected - 1
        };
        self.model.select(next);
        self.apply(gfx)
    }

    /// Stops Stage auto-turning and ignores the pointer until it moves again
    /// (after keyboard, wheel or click navigation).
    pub fn pause_turn(&mut self) {
        self.turn_dir = None;
        let mut at = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut at);
        }
        self.pointer_start = Some((at.x - self.origin.0, at.y - self.origin.1));
    }

    /// The item under a point of the window (pixels): its first entry.
    pub fn entry_at(&self, x: i32, y: i32) -> Option<usize> {
        let s = self.s;
        let (x, y) = ((x as f32 - self.inset.0) / s, (y as f32 - self.inset.1) / s);
        let frame = model::layout(&self.model, self.screen);
        let mut hits: Vec<(i32, usize)> = frame
            .items
            .iter()
            .enumerate()
            .filter(|(_, p)| p.opacity > 0.0)
            .filter(|(_, p)| {
                let (w, h) = (p.w * p.scale, p.h * p.scale);
                let (l, t) = (p.x + (p.w - w) / 2.0, p.y + (p.h - h) / 2.0);
                x >= l && x < l + w && y >= t && y < t + h
            })
            .map(|(i, p)| (p.z, i))
            .collect();
        hits.sort();
        let (_, i) = hits.pop()?;
        self.items.get(i).map(|it| it.entries[0])
    }

    pub fn style(&self) -> Style {
        self.model.style
    }

    pub fn selected_entry(&self) -> Option<usize> {
        self.model.selected_entry().map(|_| self.model.selected)
    }

    /// The wheel steps through the windows, a notch at a time (a
    /// touchpad's small steps add up).
    pub fn on_wheel(&mut self, gfx: &Gfx, delta: i16) -> Result<()> {
        self.wheel += delta as i32;
        while self.wheel.abs() >= 120 {
            let forward = self.wheel < 0;
            self.wheel += if forward { 120 } else { -120 };
            self.step(gfx, forward)?;
        }
        Ok(())
    }

    /// Select the hovered item (Cards/Icons), or turn the Stage carousel when
    /// the pointer rests past the centre window's left or right edge.
    pub fn select_at(&mut self, gfx: &Gfx, x: i32, y: i32) -> Result<TurnTimer> {
        if let Some((x0, y0)) = self.pointer_start {
            if (x - x0).abs() + (y - y0).abs() < 6 {
                return Ok(TurnTimer::Keep);
            }
            self.pointer_start = None;
        }
        if self.model.style == Style::Stage {
            if !self.tracking_leave {
                use windows::Win32::UI::Input::KeyboardAndMouse::{
                    TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
                };
                let mut t = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: self.hwnd,
                    dwHoverTime: 0,
                };
                unsafe {
                    let _ = TrackMouseEvent(&mut t);
                }
                self.tracking_leave = true;
            }
            let x_dip = (x as f32 - self.inset.0) / self.s;
            let center_w = model::layout(&self.model, self.screen)
                .items
                .get(self.model.selected)
                .map(|p| p.w)
                .unwrap_or(self.screen.0 * size::STAGE_W);
            let want = model::stage_turn_zone(
                x_dip,
                self.screen.0,
                center_w,
                self.model.selected,
                self.model.entries.len(),
            )
            .map(|(fwd, raw_ms)| (fwd, Motion::AltTab.wait(raw_ms as u64).clamp(180, 700)));
            return match (want, self.turn_dir) {
                (None, Some(_)) => {
                    self.turn_dir = None;
                    Ok(TurnTimer::Stop)
                }
                (None, None) => Ok(TurnTimer::Keep),
                (Some((forward, ms)), Some(cur)) if cur == forward => {
                    // Keep the running timer undisturbed so smooth pointer
                    // motion does not starve the next tick; pick up the new
                    // speed when it fires.
                    self.turn_ms = ms;
                    Ok(TurnTimer::Keep)
                }
                (Some((forward, ms)), _) => {
                    self.step_clamped(gfx, forward)?;
                    if self.can_step(forward) {
                        self.turn_dir = Some(forward);
                        self.turn_ms = ms;
                        Ok(TurnTimer::Set(ms))
                    } else {
                        self.turn_dir = None;
                        Ok(TurnTimer::Stop)
                    }
                }
            };
        }
        let Some(e) = self.entry_at(x, y) else {
            return Ok(TurnTimer::Keep);
        };
        // Within the selected app (icons), the selection stays.
        let same = self.items.iter().any(|it| it.entries.contains(&e) && it.entries.contains(&self.model.selected));
        if e != self.model.selected && !same {
            self.model.select(e);
            self.apply(gfx)?;
        }
        Ok(TurnTimer::Keep)
    }

    /// Advances the Stage one step in the active pointer-turn direction.
    pub fn on_turn_tick(&mut self, gfx: &Gfx) -> Result<TurnTimer> {
        let Some(forward) = self.turn_dir else {
            return Ok(TurnTimer::Stop);
        };
        if !self.can_step(forward) {
            self.turn_dir = None;
            return Ok(TurnTimer::Stop);
        }
        self.step_clamped(gfx, forward)?;
        if self.can_step(forward) {
            Ok(TurnTimer::Set(self.turn_ms))
        } else {
            self.turn_dir = None;
            Ok(TurnTimer::Stop)
        }
    }

    pub fn on_mouse_leave(&mut self) -> TurnTimer {
        self.tracking_leave = false;
        if self.turn_dir.take().is_some() {
            TurnTimer::Stop
        } else {
            TurnTimer::Keep
        }
    }

    pub fn select(&mut self, gfx: &Gfx, entry: usize) -> Result<()> {
        self.pause_turn();
        self.model.select(entry);
        self.apply(gfx)
    }

    pub fn selected(&self) -> Option<HWND> {
        self.model.selected_entry().map(|e| HWND(e.hwnd as _))
    }

    pub fn len(&self) -> usize {
        self.model.entries.len()
    }

    /// The windows listed, most recent first.
    pub fn windows(&self) -> Vec<isize> {
        self.model.entries.iter().map(|e| e.hwnd).collect()
    }

    /// A window went while the switcher shows: its item goes, the others
    /// close up.
    pub fn remove(&mut self, gfx: &Gfx, stills: &Stills, hwnd: HWND) -> Result<()> {
        let key = hwnd.0 as isize;
        let Some(i) = self.model.entries.iter().position(|e| e.hwnd == key) else {
            return Ok(());
        };
        self.model.remove(key);
        self.icons.remove(i);
        let layer: ContainerVisual = match &self.items.first() {
            Some(it) => it.body.Parent()?,
            None => return Ok(()),
        };
        layer.Children()?.RemoveAll()?;
        if let Some(b) = &self.badges {
            b.Children()?.RemoveAll()?;
        }
        self.items.clear();
        self.order = (0..self.model.entries.len()).collect();
        self.build_items(gfx, &layer, stills)?;
        self.apply(gfx)
    }

    /// A still came for `hwnd` (taken while the switcher shows).
    pub fn set_still(&mut self, gfx: &Gfx, hwnd: isize, still: &Still) -> Result<()> {
        if self.model.style == Style::Icons {
            return Ok(());
        }
        let Some(i) = self.model.entries.iter().position(|e| e.hwnd == hwnd) else {
            return Ok(());
        };
        let (style, s) = (self.model.style, self.s);
        if let Some(item) = self.items.iter_mut().find(|it| it.entries.contains(&i)) {
            show_still(gfx, item, still, style, s)?;
        }
        Ok(())
    }

    /// Chosen: the other items slide away from the chosen one and fade,
    /// the panel closes in on it, the window comes forward under it after
    /// `LAND_MS` (the caller's part), then what is left fades; destroy it
    /// once done. Why not, with nothing done, when nothing is selected.
    pub fn begin_open(&mut self, gfx: &Gfx) -> Result<std::result::Result<(), &'static str>> {
        let s = self.s;
        let selected = self.model.selected;
        let Some(k) = self.items.iter().position(|it| it.entries.contains(&selected)) else {
            return Ok(Err("no item"));
        };
        let frame = model::layout(&self.model, self.screen);
        let Some(chosen) = frame.items.get(k).copied() else {
            return Ok(Err("no item"));
        };
        let middle = |p: &Placement| ((p.x + p.w / 2.0) * s, (p.y + p.h / 2.0) * s);
        let (cx, cy) = middle(&chosen);

        let c = &gfx.compositor;
        let ease = gfx.ease()?;
        let span = |ms: i64| Motion::AltTab.span(ms);
        let fade = |ms: i64| -> Result<ScalarKeyFrameAnimation> {
            let a = c.CreateScalarKeyFrameAnimation()?;
            a.InsertKeyFrameWithEasingFunction(1.0, 0.0, &ease)?;
            a.SetDuration(span(ms))?;
            Ok(a)
        };
        // The others away from it, each along the line from it (the row
        // parts sideways, a grid's rows up and down too).
        for (i, (item, p)) in self.items.iter().zip(&frame.items).enumerate() {
            if i == k {
                continue;
            }
            let (x, y) = middle(p);
            let (dx, dy) = (x - cx, y - cy);
            let length = (dx * dx + dy * dy).sqrt();
            let (ux, uy) = if length > 0.5 { (dx / length, dy / length) } else { (1.0, 0.0) };
            let away = c.CreateVector3KeyFrameAnimation()?;
            away.InsertKeyFrameWithEasingFunction(
                1.0,
                v3(p.x * s + ux * AWAY * s, p.y * s + uy * AWAY * s),
                &ease,
            )?;
            away.SetDuration(span(LAND_MS))?;
            item.body.StartAnimation(h!("Offset"), &away)?;
            item.body.StartAnimation(h!("Opacity"), &fade(LAND_MS * 3 / 4)?)?;
        }
        // The panel closes in on it, round its ring.
        if let Some(panel) = &self._panel {
            let (w, h) = (chosen.w * chosen.scale * s, chosen.h * chosen.scale * s);
            let pad = if self.model.style == Style::Icons { 8.0 } else { 16.0 } * s;
            let (x, y) = (cx - w / 2.0 - pad, cy - h / 2.0 - pad);
            let to = c.CreateVector3KeyFrameAnimation()?;
            to.InsertKeyFrameWithEasingFunction(1.0, v3(x, y), &ease)?;
            to.SetDuration(span(LAND_MS))?;
            panel.frame.StartAnimation(h!("Offset"), &to)?;
            let size = c.CreateVector2KeyFrameAnimation()?;
            size.InsertKeyFrameWithEasingFunction(1.0, v2(w + 2.0 * pad, h + 2.0 * pad), &ease)?;
            size.SetDuration(span(LAND_MS))?;
            panel.frame.StartAnimation(h!("Size"), &size)?;
        }
        // The title goes first.
        let hide = fade(LAND_MS / 2)?;
        if let Some(caption) = &self.shared_caption {
            caption.glass.frame.StartAnimation(h!("Opacity"), &hide)?;
            caption.text.StartAnimation(h!("Opacity"), &hide)?;
        }
        for title in self.items.iter().filter_map(|item| item.title.as_ref()) {
            title.StartAnimation(h!("Opacity"), &hide)?;
        }
        // Then, the window forward under it, what is left fades.
        let total = LAND_MS + REVEAL_MS;
        let last = c.CreateScalarKeyFrameAnimation()?;
        last.InsertKeyFrame((LAND_MS + HOLD_MS) as f32 / total as f32, 1.0)?;
        last.InsertKeyFrameWithEasingFunction(1.0, 0.0, &ease)?;
        last.SetDuration(span(total))?;
        self.stage.StartAnimation(h!("Opacity"), &last)?;
        if let Some(dim) = &self._dim {
            dim.frame.StartAnimation(h!("Opacity"), &last)?;
        }
        // When activated, keep the window enabled until the chosen window
        // actually takes foreground at landing; disabling a foreground window
        // immediately hands focus back to the previous app during the fade.
        if !self.activated {
            self.disable();
        }
        Ok(Ok(()))
    }

    pub fn disable(&self) {
        if !self.hwnd.is_invalid() {
            unsafe {
                let _ = windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(self.hwnd, false);
            }
        }
    }

    /// Whether `frame` (screen pixels) is mostly on the switcher's screen.
    pub fn covers(&self, frame: RECT) -> bool {
        let (sw, sh) = (self.screen.0 * self.s, self.screen.1 * self.s);
        let x = (frame.left - self.origin.0) as f32 - self.inset.0;
        let y = (frame.top - self.origin.1) as f32 - self.inset.1;
        let (w, h) = ((frame.right - frame.left) as f32, (frame.bottom - frame.top) as f32);
        let seen = ((x + w).min(sw) - x.max(0.0)).max(0.0) * ((y + h).min(sh) - y.max(0.0)).max(0.0);
        w >= 1.0 && h >= 1.0 && seen >= w * h / 2.0
    }

    pub fn scale(&self) -> f32 {
        self.s
    }

    /// The chosen window opens in place: `surface`, a copy of it at
    /// `frame` (screen pixels), grows from 92 % as it fades in, over all
    /// else; it comes forward under the copy after `COPY_MS`.
    pub fn show_copy(&mut self, gfx: &Gfx, surface: &CompositionDrawingSurface, frame: RECT) -> Result<()> {
        let c = &gfx.compositor;
        let (w, h) = ((frame.right - frame.left) as f32, (frame.bottom - frame.top) as f32);
        let copy = c.CreateSpriteVisual()?;
        let brush = c.CreateSurfaceBrushWithSurface(surface)?;
        brush.SetStretch(CompositionStretch::Fill)?;
        copy.SetBrush(&brush)?;
        copy.SetSize(v2(w, h))?;
        copy.SetOffset(v3((frame.left - self.origin.0) as f32, (frame.top - self.origin.1) as f32))?;
        copy.SetCenterPoint(v3(w / 2.0, h / 2.0))?;
        copy.SetScale(Vector3 { X: COPY_FROM, Y: COPY_FROM, Z: 1.0 })?;
        copy.SetOpacity(0.0)?;
        self.root.Children()?.InsertAtTop(&copy)?;
        let ease = gfx.ease()?;
        let span = Motion::AltTab.span(COPY_MS);
        let grow = c.CreateVector3KeyFrameAnimation()?;
        grow.InsertKeyFrameWithEasingFunction(1.0, Vector3 { X: 1.0, Y: 1.0, Z: 1.0 }, &ease)?;
        grow.SetDuration(span)?;
        copy.StartAnimation(h!("Scale"), &grow)?;
        let show = c.CreateScalarKeyFrameAnimation()?;
        show.InsertKeyFrameWithEasingFunction(0.6, 1.0, &ease)?;
        show.InsertKeyFrame(1.0, 1.0)?;
        show.SetDuration(span)?;
        copy.StartAnimation(h!("Opacity"), &show)?;
        // What is left of the switcher goes as the copy comes, never to
        // show again once the copy is gone.
        let gone = c.CreateScalarKeyFrameAnimation()?;
        gone.InsertKeyFrameWithEasingFunction(1.0, 0.0, &ease)?;
        gone.SetDuration(Motion::AltTab.span(COPY_MS * 6 / 10))?;
        self.stage.StartAnimation(h!("Opacity"), &gone)?;
        if let Some(dim) = &self._dim {
            dim.frame.StartAnimation(h!("Opacity"), &gone)?;
        }
        self.copy = Some(copy);
        Ok(())
    }

    /// The window is forward under its copy: the copy goes.
    pub fn drop_copy(&mut self, gfx: &Gfx) -> Result<()> {
        if let Some(copy) = &self.copy {
            let c = &gfx.compositor;
            let gone = c.CreateScalarKeyFrameAnimation()?;
            gone.InsertKeyFrame(0.0, 1.0)?;
            gone.InsertKeyFrame(1.0, 0.0)?;
            gone.SetDuration(Motion::AltTab.span(COPY_FADE_MS))?;
            copy.StartAnimation(h!("Opacity"), &gone)?;
        }
        Ok(())
    }

    /// Fades out, shrinking a little; destroy it once done.
    pub fn begin_close(&mut self, gfx: &Gfx) -> Result<()> {
        unsafe {
            let _ = windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(self.hwnd, false);
        }
        let root_v: Visual = self.root.cast()?;
        gfx.implicit(&root_v, &["Opacity"], Motion::AltTab.ms(CLOSE_MS))?;
        gfx.implicit(&self.stage.cast()?, &["Scale"], Motion::AltTab.ms(CLOSE_MS))?;
        root_v.SetOpacity(0.0)?;
        self.stage.SetScale(Vector3 { X: 0.97, Y: 0.97, Z: 1.0 })
    }

    pub fn destroy(&mut self) {
        if !self.hwnd.is_invalid() {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
            self.hwnd = HWND::default();
        }
    }
}

/// A switcher never outlives its window: one left on screen, enabled,
/// takes every click over its screen.
impl Drop for Switcher {
    fn drop(&mut self) {
        self.destroy();
    }
}

/// Sets a body where its placement says.
fn place(body: &ContainerVisual, p: &Placement, s: f32) -> Result<()> {
    body.SetOffset(v3(p.x * s, p.y * s))?;
    body.SetScale(Vector3 { X: p.scale, Y: p.scale, Z: 1.0 })?;
    body.SetOpacity(p.opacity)?;
    body.SetRotationAngleInDegrees(p.rot_y)?;
    Ok(())
}

/// Implicit animations of `properties` over `ms`, with a little overshoot
/// for motion (Offset, Size, Scale, rotation), plain for opacity.
fn springy(gfx: &Gfx, visual: &Visual, properties: &[&str], ms: i64) -> Result<()> {
    let c = &gfx.compositor;
    let collection = c.CreateImplicitAnimationCollection()?;
    let spring = c.CreateCubicBezierEasingFunction(v2(0.25, 1.0), v2(0.35, 1.12))?;
    let soft = gfx.ease()?;
    let duration = Motion::AltTab.span(ms);
    for p in properties {
        let target = HSTRING::from(*p);
        let (anim, ease): (KeyFrameAnimation, CompositionEasingFunction) = match *p {
            "Size" => (c.CreateVector2KeyFrameAnimation()?.cast()?, spring.cast()?),
            "Opacity" => (c.CreateScalarKeyFrameAnimation()?.cast()?, soft.cast()?),
            "RotationAngleInDegrees" => (c.CreateScalarKeyFrameAnimation()?.cast()?, spring.cast()?),
            _ => (c.CreateVector3KeyFrameAnimation()?.cast()?, spring.cast()?),
        };
        anim.SetTarget(&target)?;
        anim.InsertExpressionKeyFrameWithEasingFunction(1.0, h!("this.FinalValue"), &ease)?;
        anim.SetDuration(duration)?;
        collection.Insert(&target, &anim)?;
    }
    visual.SetImplicitAnimations(&collection)
}

/// A rounded outline, a light fill or both, whose size follows its
/// visual's (the fill inset as the outline would be, so the two match).
fn marker_shape(gfx: &Gfx, radius: f32, stroke: f32, line: Option<Color>, fill: Option<Color>) -> Result<ShapeVisual> {
    let c = &gfx.compositor;
    let v = c.CreateShapeVisual()?;
    let geometry = c.CreateRoundedRectangleGeometry()?;
    geometry.SetCornerRadius(v2(radius, radius))?;
    geometry.SetOffset(v2(stroke / 2.0, stroke / 2.0))?;
    gfx.bind(
        &geometry.cast()?,
        "Size",
        &format!("frame.Size - Vector2({stroke}, {stroke})"),
        &v.cast()?,
    )?;
    let shape = c.CreateSpriteShapeWithGeometry(&geometry)?;
    if let Some(line) = line {
        shape.SetStrokeBrush(&c.CreateColorBrushWithColor(gfx::ui_color(line))?)?;
        shape.SetStrokeThickness(stroke)?;
    }
    if let Some(fill) = fill {
        shape.SetFillBrush(&c.CreateColorBrushWithColor(gfx::ui_color(fill))?)?;
    }
    v.Shapes()?.Append(&shape)?;
    Ok(v)
}

/// An icon drawn at `side` pixels, as a brush.
fn icon_brush(gfx: &Gfx, icon: &IconImage, side: f32) -> Result<CompositionSurfaceBrush> {
    let surface = gfx.surface(side, side)?;
    gfx.draw(&surface, 1.0, |ctx| {
        crate::icon::paint(ctx, icon, side);
        Ok(())
    })?;
    let brush = gfx.compositor.CreateSurfaceBrushWithSurface(&surface)?;
    brush.SetStretch(CompositionStretch::Fill)?;
    Ok(brush)
}

/// A soft shadow under a still, a little lower, as if lit from above.
fn card_shadow(gfx: &Gfx, w: f32, h: f32, radius: f32, s: f32) -> Result<SpriteVisual> {
    let spread = (16.0 * s).round();
    let surface = gfx.surface(w + 2.0 * spread, h + 2.0 * spread)?;
    gfx.draw(&surface, 1.0, |ctx| {
        let steps = 12;
        for k in 0..steps {
            let t = k as f32 / steps as f32;
            let grow = spread * (1.0 - t);
            let a = (5.0 + 10.0 * t) as u8;
            let r = gfx::rect(spread - grow, spread - grow, w + 2.0 * grow, h + 2.0 * grow);
            gfx::fill_rounded(ctx, r, radius + grow, Color::rgba(0, 0, 0, a))?;
        }
        Ok(())
    })?;
    let v = gfx.sprite(&surface)?;
    v.SetOffset(v3(-spread, -spread + 5.0 * s))?;
    Ok(v)
}

/// A fine rim of light around a still.
fn rim(gfx: &Gfx, body: &ContainerVisual, w: f32, h: f32, radius: f32, highlight: f32) -> Result<()> {
    let c = &gfx.compositor;
    let v = c.CreateShapeVisual()?;
    v.SetSize(v2(w, h))?;
    let geometry = c.CreateRoundedRectangleGeometry()?;
    geometry.SetSize(v2(w - 1.0, h - 1.0))?;
    geometry.SetOffset(v2(0.5, 0.5))?;
    geometry.SetCornerRadius(v2(radius - 0.5, radius - 0.5))?;
    let shape = c.CreateSpriteShapeWithGeometry(&geometry)?;
    shape.SetStrokeBrush(&c.CreateColorBrushWithColor(gfx::ui_color(Color::rgba(
        255,
        255,
        255,
        (60.0 * highlight).round() as u8,
    )))?)?;
    shape.SetStrokeThickness(1.0)?;
    v.Shapes()?.Append(&shape)?;
    body.Children()?.InsertAtTop(&v)
}

/// Shows a still in an item, its corners rounded; the placeholder goes.
fn show_still(gfx: &Gfx, item: &mut Item, still: &Still, style: Style, s: f32) -> Result<()> {
    let c = &gfx.compositor;
    let size = item.still.Size()?;
    let (w, h) = (size.X, size.Y);
    let radius = if style == Style::Stage { STAGE_RADIUS } else { CARD_RADIUS } * s;
    let source = c.CreateSurfaceBrushWithSurface(&still.surface)?;
    source.SetStretch(CompositionStretch::UniformToFill)?;
    let mask_surface = gfx.surface(w, h)?;
    gfx.draw(&mask_surface, 1.0, |ctx| {
        gfx::fill_rounded(ctx, gfx::rect(0.0, 0.0, w, h), radius, Color::rgba(255, 255, 255, 255))
    })?;
    let mask = c.CreateMaskBrush()?;
    mask.SetSource(&source)?;
    mask.SetMask(&c.CreateSurfaceBrushWithSurface(&mask_surface)?)?;
    item.still.SetBrush(&mask)?;
    item.still.SetOpacity(1.0)?;
    item.has_still = true;
    Ok(())
}

/// A title, cut with an ellipsis to `max_w` DIPs.
fn trimmed(gfx: &Gfx, text: &str, format: &IDWriteTextFormat, max_w: f32) -> Result<TextBlock> {
    unsafe {
        let layout = gfx
            .dwrite
            .CreateTextLayout(&gfx::wide(text), format, max_w.max(1.0), CAPSULE_H)?;
        let sign = gfx.dwrite.CreateEllipsisTrimmingSign(format)?;
        let trimming = DWRITE_TRIMMING {
            granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
            delimiter: 0,
            delimiterCount: 0,
        };
        layout.SetTrimming(&trimming, &sign)?;
        layout.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        Ok(TextBlock {
            layout,
            width: max_w,
        })
    }
}
