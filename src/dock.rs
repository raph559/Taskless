//! The dock: a floating glass shelf at the bottom of a screen.
//!
//! Magnification runs on the compositor. Every item's position and size is
//! an expression of two numbers in a property set: the pointer's x and the
//! magnification amount. A mouse move writes one number; the compositor
//! re-evaluates the layout every frame, at the display's refresh rate. The
//! amount fades in and out with a keyframe animation on enter and leave.
//!
//! Each icon is drawn once, into a mipmapped surface whose second level is
//! exactly the rest size, so icons are pixel-sharp at rest and smooth when
//! magnified. The window spans the screen width; its hit region covers only
//! the shelf (and the space above it while hovered), so clicks elsewhere
//! reach the windows below.

use crate::config::{Color, Config};
use crate::dock_layout;
use crate::dock_model::{Item, Kind};
use crate::format::Lang;
use crate::gfx::{self, Edge, Gfx, Glass, GlassStyle, v2, v3};
use crate::icon::{self, IconImage};
use crate::motion::Motion;
use crate::shell::appbar;
use crate::win::{self, Monitor};
use std::collections::HashMap;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT_MEDIUM;
use crate::refraction::{Device, Lens, Refraction};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::Input::{
    RAWINPUTDEVICE, RIDEV_INPUTSINK, RIDEV_REMOVE, RegisterRawInputDevices,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

pub type IconCache = HashMap<String, Option<IconImage>>;

thread_local! {
    /// True while a dock drag owns the process-wide raw mouse and keyboard
    /// input sink. Hidden-dock hint tracking defers its own registration until
    /// the drag ends so neither overwrites the other.
    static DRAG_RAW_INPUT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Starts or stops the raw mouse and keyboard input sink used during a dock
/// icon drag so pointer moves, releases and Escape still arrive when the
/// pointer leaves the non-activating dock window over another app or a
/// borderless full-screen window.
pub fn set_drag_raw_input(target: Option<HWND>) {
    match target {
        Some(hwnd) => {
            DRAG_RAW_INPUT.with(|d| d.set(true));
            let devices = [
                RAWINPUTDEVICE {
                    usUsagePage: 0x01,
                    usUsage: 0x02,
                    dwFlags: RIDEV_INPUTSINK,
                    hwndTarget: hwnd,
                },
                RAWINPUTDEVICE {
                    usUsagePage: 0x01,
                    usUsage: 0x06,
                    dwFlags: RIDEV_INPUTSINK,
                    hwndTarget: hwnd,
                },
            ];
            unsafe {
                if let Err(e) = RegisterRawInputDevices(&devices, size_of::<RAWINPUTDEVICE>() as u32) {
                    crate::log!("dock: no drag raw input ({e})");
                }
            }
        }
        None => {
            if !DRAG_RAW_INPUT.with(|d| d.replace(false)) {
                return;
            }
            let devices = [
                RAWINPUTDEVICE {
                    usUsagePage: 0x01,
                    usUsage: 0x02,
                    dwFlags: RIDEV_REMOVE,
                    hwndTarget: HWND::default(),
                },
                RAWINPUTDEVICE {
                    usUsagePage: 0x01,
                    usUsage: 0x06,
                    dwFlags: RIDEV_REMOVE,
                    hwndTarget: HWND::default(),
                },
            ];
            unsafe {
                let _ = RegisterRawInputDevices(&devices, size_of::<RAWINPUTDEVICE>() as u32);
            }
        }
    }
}

/// How far the shelf's shadow reaches (DIPs).
const SHADOW_SPREAD: f32 = 10.0;
pub const TIMER_SHRINK: usize = 20;
pub const TIMER_AUTOHIDE: usize = 21;
pub const TIMER_FULLSCREEN: usize = 22;
/// The dock has been out of sight a while: let the refraction's GPU
/// device go (it takes ~90 MB), until it shows again.
pub const TIMER_RELEASE: usize = 23;
/// Removed items have faded out: drop their visuals.
pub const TIMER_LEAVING: usize = 24;
/// The hint stirs again while a notification waits (see `nudge_hint`).
pub const TIMER_NUDGE: usize = 25;
/// A smoke puff has played: its visuals go.
pub const TIMER_PUFF: usize = 26;
const NUDGE_EVERY_MS: u32 = 6000;
/// How long items take to slide to new places, appear or leave.
const LAYOUT_MS: i64 = 260;
const FORGET_MS: i64 = 310;
const RELEASE_AFTER_MS: u32 = 60_000;
/// How long the dock stays after the pointer leaves it, when it should hide.
const AUTOHIDE_DELAY_MS: u32 = 450;
const SLIDE_OUT_MS: i64 = 300;
const SLIDE_IN_MS: i64 = 240;
const TRASH: &str = "::{645FF040-5081-101B-9F08-00AA002F954E}";
const LABEL_HEIGHT: f32 = 26.0;
/// The smoke of an icon pulled off the dock, and the icon fading into it.
const PUFF_MS: i64 = 360;
const VANISH_MS: i64 = 200;
const LABEL_GAP: f32 = 10.0;
const ENTER_MS: i64 = 150;
const LEAVE_MS: i64 = 220;

/// What a flight goes in or out of: the item holding its window, or an
/// item named by key (the Recycle Bin, whose window is File Explorer's).
#[derive(Clone, Debug)]
pub enum Aim {
    Window(HWND),
    Item(String),
}

enum Departure {
    Unpin,
    Forget { dragged: bool },
}

struct ItemVisual {
    container: ContainerVisual,
    /// The item's rest slot (`L`, `R`), animated when the layout changes.
    slot: CompositionPropertySet,
    /// The slot has been set once (a new item appears in place).
    placed: bool,
    /// Holds the icon images; the launch bounce moves it.
    art: ContainerVisual,
    indicator: SpriteVisual,
    indicator_brush: CompositionColorBrush,
    /// The red dot of an app asking for attention.
    badge: SpriteVisual,
    /// The app's overlay icon (an unread count), at the icon's top right,
    /// and a hash of the pixels shown.
    overlay: SpriteVisual,
    overlay_shown: Option<u64>,
    /// The app's progress, a bar along the icon's bottom.
    progress: ContainerVisual,
    progress_brush: CompositionColorBrush,
}

pub struct Dock {
    pub hwnd: HWND,
    pub monitor: Monitor,
    scale: f32,
    reserved: bool,
    registered: bool,
    /// An app is full screen on this screen: the dock is slid away and its
    /// window hidden.
    fullscreen: bool,
    /// A context menu is open for one of this dock's items: stay up.
    menu_open: bool,
    /// Keep the dock visible until this time so changes made through its
    /// menu are visible after it closes.
    linger_until: Option<std::time::Instant>,
    /// A window is pouring into the dock or out of it: stay up.
    receiving: bool,
    _target: DesktopWindowTarget,
    /// The window's root visual: the hint, then the stage.
    base: ContainerVisual,
    glass: Glass,
    /// The shelf's shadow, just under the glass.
    shadow: SpriteVisual,
    /// What the glass was made from: style, corner radius (pixels),
    /// highlight and tint.
    look: (GlassStyle, f32, f32, Color),
    layer: ContainerVisual,
    label: Glass,
    label_text: SpriteVisual,
    props: CompositionPropertySet,
    visuals: HashMap<String, ItemVisual>,
    /// Items showing the attention dot (keys).
    attention: std::collections::HashSet<String>,
    /// Items removed and fading out, dropped by `TIMER_LEAVING`.
    leaving: Vec<ContainerVisual>,
    /// A pinned icon pulled off the dock (its key): see-through, and the
    /// label over it says it will be removed.
    removing: Option<String>,
    /// Only explicit removals have a special exit. A recent disappearing
    /// because its app opened should keep the ordinary layout transition.
    departure: Option<(String, Departure)>,
    /// SetWindowRgn clips the drawing as well as pointer input. Leave room
    /// for the old shelf and the rising icon until TIMER_LEAVING.
    exit_regions: Vec<RECT>,
    /// Smoke puffs playing, dropped by `TIMER_PUFF`.
    puffs: Vec<ContainerVisual>,
    /// The layout has been bound once: later changes animate.
    laid_out: bool,
    pub items: Vec<Item>,
    /// Rest [left, right] of each item, in window pixels.
    slots: Vec<(f32, f32)>,
    pill: (f32, f32),
    hovered: Option<usize>,
    hover: bool,
    /// A window covers the dock's place, so it should slide out of sight.
    covered: bool,
    /// Shown by the pointer at the screen edge despite being covered.
    peeking: bool,
    /// Currently slid out of sight.
    hidden: bool,
    /// Holds everything that slides when the dock hides.
    stage: ContainerVisual,
    /// Refracting glass (`dock.glass = "refraction"`): the live backdrop,
    /// the brush and sprite showing it, its place in the window.
    refraction: Option<Refraction>,
    refraction_view: Option<(CompositionSurfaceBrush, SpriteVisual, RECT)>,
    /// Failed starts in a row (after three, the frosted glass stays) and
    /// when the last one failed.
    refraction_failures: (u32, Option<std::time::Instant>),
    /// Counts of refractions already released, for the activity log.
    refraction_past: (u64, u64, u64),
    refracting: bool,
    /// Laid out for a slider being dragged: the refraction waits.
    quick_layout: bool,
    hdr: bool,
    /// Corner radius of the shelf (pixels).
    corner: f32,
    /// Where magnification is centred, as last asked.
    pointer_x: f32,
    /// The small bar shown at the edge while the dock is hidden.
    hint: Option<ShapeVisual>,
    /// The pointer is near the hint, which is then brighter. Raw mouse
    /// input is on meanwhile, to notice it leave (see `approach`).
    near: std::cell::Cell<bool>,
    /// The hint is tucked away (the dock is up): it shrank into its
    /// middle as it went, and grows back out of it.
    hint_tucked: std::cell::Cell<bool>,
    /// Approaches and raw inputs read, for the activity log.
    approaches: std::cell::Cell<(u64, u64)>,
    /// Hidden, but the window region still waits for the slide to end.
    sliding_out: bool,
    demo: bool,
    // Geometry in window pixels.
    icon: f32,
    spacing: f32,
    padding: f32,
    separator: f32,
    pill_top: f32,
    /// Room kept around the shelf at rest for its shadow (pixels).
    halo: f32,
    pill_h: f32,
    radius: f32,
    amount: f32,
    snap: bool,
    snap_ms: i64,
    win_w: f32,
    win_h: f32,
    margin: f32,
    text: Color,
    font: String,
    lang: Lang,
}

/// The dock's sizes in pixels, from its settings at a scale.
struct Geometry {
    icon: f32,
    padding: f32,
    pill_h: f32,
    amount: f32,
    /// Room above the shelf for magnified icons and the name label.
    headroom: f32,
    margin: f32,
    win_h: f32,
    spacing: f32,
    radius: f32,
    corner: f32,
}

fn geometry(d: &crate::config::Dock, s: f32) -> Geometry {
    let icon = (d.icon_size * s).round();
    let padding = (d.padding * s).round();
    let pill_h = icon + padding * 2.0;
    let amount = d.magnification - 1.0;
    let headroom = (icon * amount + (LABEL_HEIGHT + LABEL_GAP + 8.0) * s).ceil();
    let margin = (d.margin_bottom * s).round();
    Geometry {
        icon,
        padding,
        pill_h,
        amount,
        headroom,
        margin,
        win_h: headroom + pill_h + margin,
        spacing: (d.spacing * s).round(),
        radius: icon * d.magnification_spread,
        corner: d.corner_radius * s,
    }
}

/// The dock and Search share the same glass, rim and shadow.
pub(crate) fn make_glass(
    gfx: &Gfx,
    style: GlassStyle,
    corner: f32,
    config: &Config,
    halo: f32,
    s: f32,
) -> Result<(Glass, SpriteVisual)> {
    let glass = if style == GlassStyle::Frosted {
        Glass::new(
            gfx,
            corner,
            config.theme.glass_tint,
            config.theme.glass_highlight,
            Edge::Rim,
        )?
    } else {
        Glass::styled(gfx, corner, style, config.theme.glass_highlight, s)?
    };
    let shadow = glass.shadow(gfx, corner, halo, s, style == GlassStyle::Frosted)?;
    Ok((glass, shadow))
}

fn make_label(gfx: &Gfx, s: f32, highlight: f32) -> Result<(Glass, SpriteVisual)> {
    let label = Glass::new(
        gfx,
        8.0 * s,
        Color::rgba(20, 22, 30, 150),
        highlight,
        Edge::Rim,
    )?;
    label.frame.SetOpacity(0.0)?;
    gfx.implicit(&label.frame.cast()?, &["Opacity"], 120)?;
    let label_text = gfx.compositor.CreateSpriteVisual()?;
    label_text.SetRelativeSizeAdjustment(v2(1.0, 1.0))?;
    label.frame.Children()?.InsertAtTop(&label_text)?;
    Ok((label, label_text))
}

impl Dock {
    pub fn new(
        gfx: &Gfx,
        class: PCWSTR,
        monitor: &Monitor,
        config: &Config,
        callback: u32,
        lang: Lang,
    ) -> Result<Self> {
        let d = &config.dock;
        let s = monitor.scale;
        let g = geometry(d, s);
        let (icon, padding, pill_h, amount, headroom, margin, win_h) = (
            g.icon, g.padding, g.pill_h, g.amount, g.headroom, g.margin, g.win_h,
        );
        let (mon_w, _) = win::rect_wh(&monitor.rect);
        let hwnd = win::create_surface_window(class, "Taskless Dock", monitor.rect)?;

        // When Taskless replaces the taskbar, its strip is handed back to
        // windows a moment later: sit on the screen edge, not above the
        // strip the hidden taskbar still reserves right now.
        let mut bottom = if config.general.hide_native_taskbar {
            monitor.rect.bottom
        } else {
            monitor.work.bottom
        };
        let mut reserved = false;
        // Registered either way: app bars hear about full-screen apps on
        // their screen, and a screen without a top bar still needs that.
        let registered = appbar::register(hwnd, callback);
        if d.reserve_space && registered {
            reserved = true;
            let thickness = (pill_h + margin) as i32;
            let granted = appbar::reserve(hwnd, monitor.rect, appbar::Side::Bottom, thickness);
            // Windows grants the strip above its own hidden taskbar's (48
            // DIP up): the dock stays on the edge that taskbar left.
            if !config.general.hide_native_taskbar {
                bottom = granted.bottom;
            }
        }
        unsafe {
            SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                monitor.rect.left,
                bottom - win_h as i32,
                mon_w,
                win_h as i32,
                SWP_NOACTIVATE,
            )?;
        }

        let (target, base) = gfx.target(hwnd)?;
        let c = &gfx.compositor;
        let stage = c.CreateContainerVisual()?;
        stage.SetRelativeSizeAdjustment(v2(1.0, 1.0))?;
        base.Children()?.InsertAtTop(&stage)?;
        let hint = if d.hint {
            Some(make_hint(gfx, s)?)
        } else {
            None
        };
        // Under the dock: as the dock rises it passes over the hint, which
        // then draws itself away below it. (On top, the hint's line sliced
        // across the rising icons.)
        if let Some(h) = &hint {
            base.Children()?.InsertBelow(h, &stage)?;
        }
        let root = stage.clone();
        let style = GlassStyle::parse(&d.glass);
        let halo = (SHADOW_SPREAD * s).round();
        let (glass, shadow) = make_glass(gfx, style, g.corner, config, halo, s)?;
        root.Children()?.InsertAtTop(&shadow)?;
        root.Children()?.InsertAtTop(&glass.frame)?;
        let layer = c.CreateContainerVisual()?;
        layer.SetRelativeSizeAdjustment(v2(1.0, 1.0))?;
        root.Children()?.InsertAtTop(&layer)?;

        let (label, label_text) = make_label(gfx, s, config.theme.glass_highlight)?;
        root.Children()?.InsertAtTop(&label.frame)?;

        let props = c.CreatePropertySet()?;
        props.InsertScalar(h!("PointerX"), mon_w as f32 / 2.0)?;
        props.InsertScalar(h!("Amount"), 0.0)?;
        props.InsertScalar(h!("PL"), 0.0)?;
        props.InsertScalar(h!("PR"), 0.0)?;

        let dock = Self {
            hwnd,
            monitor: monitor.clone(),
            scale: s,
            reserved,
            registered,
            fullscreen: false,
            menu_open: false,
            linger_until: None,
            receiving: false,
            _target: target,
            base,
            glass,
            shadow,
            look: (style, g.corner, config.theme.glass_highlight, config.theme.glass_tint),
            layer,
            label,
            label_text,
            props,
            visuals: HashMap::new(),
            leaving: Vec::new(),
            removing: None,
            departure: None,
            exit_regions: Vec::new(),
            puffs: Vec::new(),
            attention: std::collections::HashSet::new(),
            laid_out: false,
            items: Vec::new(),
            slots: Vec::new(),
            pill: (0.0, 0.0),
            hovered: None,
            hover: false,
            covered: false,
            peeking: false,
            hidden: false,
            stage,
            refraction: None,
            refraction_view: None,
            refraction_failures: (0, None),
            refraction_past: (0, 0, 0),
            refracting: style == GlassStyle::Refraction,
            quick_layout: false,
            hdr: crate::hdr::sdr_white(&monitor.name).is_some(),
            corner: g.corner,
            pointer_x: mon_w as f32 / 2.0,
            hint,
            near: std::cell::Cell::new(false),
            hint_tucked: std::cell::Cell::new(false),
            approaches: std::cell::Cell::new((0, 0)),
            sliding_out: false,
            demo: false,
            icon,
            spacing: g.spacing,
            halo: halo + 1.0,
            padding,
            separator: (7.0 * s).round(),
            pill_top: headroom,
            pill_h,
            radius: g.radius,
            snap: d.magnification_snap,
            snap_ms: d.magnification_snap_ms as i64,
            amount,
            win_w: mon_w as f32,
            win_h,
            margin,
            text: config.theme.text,
            font: config.theme.font.clone(),
            lang,
        };
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        Ok(dock)
    }

    /// Follows a new config in the same window: its size and place, the
    /// glass, the hint, the name label and magnification change in place,
    /// and the items are drawn anew at their new size by the next
    /// `set_items`. State (hidden, covered, full screen, the refraction's
    /// capture) is kept. False when it cannot: the screen changed, or the
    /// reserved space was switched (then build a new dock).
    ///
    /// `quick` (a slider being dragged): the items keep their images,
    /// stretched to the new layout at once; drawing them anew at each step
    /// took 200-400 ms in a debug build.
    pub fn restyle(
        &mut self,
        gfx: &Gfx,
        monitor: &Monitor,
        config: &Config,
        lang: Lang,
        quick: bool,
    ) -> Result<bool> {
        let d = &config.dock;
        if monitor.scale != self.scale
            || monitor.rect != self.monitor.rect
            || (d.reserve_space && self.registered) != self.reserved
        {
            return Ok(false);
        }
        self.monitor = monitor.clone();
        let s = self.scale;
        let g = geometry(d, s);

        let (mon_w, _) = win::rect_wh(&monitor.rect);
        let mut bottom = if config.general.hide_native_taskbar {
            monitor.rect.bottom
        } else {
            monitor.work.bottom
        };
        if self.reserved {
            let thickness = (g.pill_h + g.margin) as i32;
            let granted = appbar::reserve(self.hwnd, monitor.rect, appbar::Side::Bottom, thickness);
            if !config.general.hide_native_taskbar {
                bottom = granted.bottom;
            }
        }
        unsafe {
            SetWindowPos(
                self.hwnd,
                None,
                monitor.rect.left,
                bottom - g.win_h as i32,
                mon_w,
                g.win_h as i32,
                SWP_NOACTIVATE | SWP_NOZORDER,
            )?;
        }

        // The items, drawn anew by the next `set_items`.
        if !quick {
            let layer = self.layer.Children()?;
            for (_, v) in self.visuals.drain() {
                let _ = layer.Remove(&v.container);
            }
            for c in self.leaving.drain(..) {
                let _ = layer.Remove(&c);
            }
            self.exit_regions.clear();
            self.departure = None;
            self.items.clear();
            self.slots.clear();
        }
        self.laid_out = false;
        self.hovered = None;

        let style = GlassStyle::parse(&d.glass);
        let look = (style, g.corner, config.theme.glass_highlight, config.theme.glass_tint);
        if look != self.look {
            let children = self.stage.Children()?;
            let halo = self.halo - 1.0;
            let (glass, shadow) = make_glass(gfx, style, g.corner, config, halo, s)?;
            children.Remove(&self.glass.frame)?;
            children.Remove(&self.shadow)?;
            children.InsertAtBottom(&glass.frame)?;
            children.InsertAtBottom(&shadow)?;
            // The refraction's sprite went with the old glass; the next
            // layout shows it in the new one, or stops it.
            self.refraction_view = None;
            if style != GlassStyle::Refraction {
                self.refraction = None;
            }
            self.refracting = style == GlassStyle::Refraction;
            self.glass = glass;
            self.shadow = shadow;
            if look.2 != self.look.2 {
                let (label, label_text) = make_label(gfx, s, config.theme.glass_highlight)?;
                children.Remove(&self.label.frame)?;
                children.InsertAtTop(&label.frame)?;
                self.label = label;
                self.label_text = label_text;
            }
            self.look = look;
        }
        self.label.frame.SetOpacity(0.0)?;

        match (d.hint, self.hint.is_some()) {
            (true, false) => {
                let hint = make_hint(gfx, s)?;
                self.base.Children()?.InsertBelow(&hint, &self.stage)?;
                self.hint = Some(hint);
                self.hint_tucked.set(false);
            }
            (false, true) => {
                self.leave_near();
                if let Some(hint) = self.hint.take() {
                    self.base.Children()?.Remove(&hint)?;
                }
            }
            _ => {}
        }

        self.icon = g.icon;
        self.padding = g.padding;
        self.pill_h = g.pill_h;
        self.amount = g.amount;
        self.pill_top = g.headroom;
        self.margin = g.margin;
        self.win_h = g.win_h;
        self.spacing = g.spacing;
        self.radius = g.radius;
        self.corner = g.corner;
        self.snap = d.magnification_snap;
        self.snap_ms = d.magnification_snap_ms as i64;
        self.text = config.theme.text;
        self.font = config.theme.font.clone();
        self.lang = lang;
        if self.out_of_sight() {
            // Out of sight by the new height.
            self.slide_stage(gfx, true)?;
        }
        self.show_hint()?;
        // The refraction follows a new shelf by making its capture anew
        // (40-70 ms a dock): while a slider is dragged, the frosted glass
        // under it shows instead, until the value is written.
        if let Some((_, sprite, _)) = &self.refraction_view {
            sprite.SetOpacity(if quick { 0.0 } else { 1.0 })?;
        }
        if quick && !self.items.is_empty() {
            self.quick_layout = true;
            let laid = self.bind_layout(gfx);
            self.quick_layout = false;
            laid?;
            self.update_region(self.hover);
        }
        Ok(true)
    }

    pub fn destroy(&mut self) {
        self.refraction = None;
        if self.registered {
            appbar::unregister(self.hwnd);
        }
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }

    /// Slides the dock away when an app goes full screen on its screen (then
    /// hides the window, so nothing sits above the app), and back after.
    pub fn set_fullscreen(&mut self, gfx: &Gfx, on: bool) -> Result<()> {
        if on == self.fullscreen {
            return Ok(());
        }
        self.fullscreen = on;
        if on {
            self.leave_near();
            self.show_hint()?;
            if !self.menu_open {
                if let Some(key) = self.removing.take() {
                    let _ = self.lift(gfx, &key, false);
                }
                self.slide_stage(gfx, true)?;
                self.pause_refraction();
                self.label.frame.SetOpacity(0.0)?;
                unsafe {
                    SetTimer(
                        Some(self.hwnd),
                        TIMER_FULLSCREEN,
                        Motion::Dock.wait(SLIDE_OUT_MS as u64) + 40,
                        None,
                    );
                }
            }
        } else {
            self.hidden = self.should_hide();
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_FULLSCREEN);
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
            if self.hidden {
                self.show_hint()?;
            } else {
                self.slide_stage(gfx, false)?;
                self.resume_refraction(gfx);
            }
            self.update_region(self.hover);
        }
        Ok(())
    }

    /// Animates everything out of sight below the edge, or back in place.
    fn slide_stage(&self, gfx: &Gfx, out: bool) -> Result<()> {
        let (to, ms) = if out {
            // Past the window's bottom edge, rim and all.
            (self.pill_h + self.margin + 4.0 * self.scale, SLIDE_OUT_MS)
        } else {
            (0.0, SLIDE_IN_MS)
        };
        let anim = gfx.compositor.CreateScalarKeyFrameAnimation()?;
        anim.InsertKeyFrameWithEasingFunction(1.0, to, &gfx.ease()?)?;
        anim.SetDuration(Motion::Dock.span(ms))?;
        self.stage.StartAnimation(h!("Offset.Y"), &anim)
    }

    /// The strip this dock reserves at the screen's bottom, on screen, if
    /// it reserves one (`dock.reserve_space`).
    pub fn reserved_strip(&self) -> Option<RECT> {
        if !self.reserved {
            return None;
        }
        let mut r = RECT::default();
        unsafe { GetWindowRect(self.hwnd, &mut r).ok()? };
        Some(RECT {
            top: r.bottom - (self.pill_h + self.margin) as i32,
            ..r
        })
    }

    pub fn on_appbar_moved(&self) {
        if self.reserved {
            appbar::notify_moved(self.hwnd);
        }
    }

    /// Replaces the items, reusing visuals for items that stay. The layout is
    /// re-bound to the compositor only when the list of items changed.
    /// Returns whether it was.
    pub fn set_items(
        &mut self,
        gfx: &Gfx,
        items: Vec<Item>,
        icons: &mut IconCache,
    ) -> Result<bool> {
        let departure = self.departure.take();
        if items == self.items {
            return Ok(false);
        }
        let layout_changed = items.len() != self.items.len()
            || items.iter().zip(&self.items).any(|(a, b)| a.key != b.key);
        let keep: Vec<&str> = items.iter().map(|i| i.key.as_str()).collect();
        let gone: Vec<String> = self
            .visuals
            .keys()
            .filter(|k| !keep.contains(&k.as_str()))
            .cloned()
            .collect();
        for key in gone {
            if let Some(v) = self.visuals.remove(&key) {
                // Shrinks and fades where it was while the others close up.
                match &departure {
                    Some((k, Departure::Forget { dragged })) if *k == key => {
                        self.leave_recent(gfx, &v, &key, *dragged)?;
                    }
                    Some((k, Departure::Unpin)) if *k == key => self.vanish(gfx, &v)?,
                    _ => self.pop(gfx, &v.container, false)?,
                }
                self.leaving.push(v.container);
                unsafe {
                    SetTimer(
                        Some(self.hwnd),
                        TIMER_LEAVING,
                        Motion::Icons.wait(LAYOUT_MS.max(FORGET_MS) as u64) + 40,
                        None,
                    );
                }
            }
        }
        for item in &items {
            if !self.visuals.contains_key(&item.key) {
                let v = self.make_visual(gfx, item, icons)?;
                self.visuals.insert(item.key.clone(), v);
            }
            let v = &self.visuals[&item.key];
            let (w, h, a) = match (item.running(), item.active) {
                (_, true) => (12.0, 4.0, 1.0),
                (true, false) => (4.0, 4.0, 0.8),
                (false, false) => (4.0, 4.0, 0.0),
            };
            let s = self.scale;
            v.indicator.SetSize(v2((w * s).round(), (h * s).round()))?;
            v.indicator
                .SetOffset(v3(-(w * s / 2.0).round(), (3.0 * s).round()))?;
            v.indicator_brush.SetColor(gfx::ui_color(Color::rgba(
                255,
                255,
                255,
                (a * 235.0) as u8,
            )))?;
        }
        if reconcile_removing_on_items(&mut self.removing, &items) {
            self.label.frame.SetOpacity(0.0)?;
        }
        if self
            .hovered
            .is_some_and(|h| items.get(h).map(|i| &i.key) != self.items.get(h).map(|i| &i.key))
        {
            self.hovered = None;
            if self.removing.is_none() {
                self.label.frame.SetOpacity(0.0)?;
            }
        }
        self.items = items;
        if layout_changed {
            self.bind_layout(gfx)?;
            self.update_region(self.hover);
        }
        Ok(layout_changed)
    }

    fn make_visual(&mut self, gfx: &Gfx, item: &Item, icons: &mut IconCache) -> Result<ItemVisual> {
        let c = &gfx.compositor;
        let container = c.CreateContainerVisual()?;
        let art = c.CreateContainerVisual()?;
        art.SetRelativeSizeAdjustment(v2(1.0, 1.0))?;
        container.Children()?.InsertAtTop(&art)?;
        // The icon squashes and stretches about its bottom centre (a
        // window pouring into it or out of it), whatever its magnified
        // size.
        let centre = c.CreateExpressionAnimationWithExpression(h!(
            "Vector3(c.Size.X * 0.5, c.Size.Y, 0.0)"
        ))?;
        centre.SetReferenceParameter(h!("c"), &container)?;
        art.StartAnimation(h!("CenterPoint"), &centre)?;

        let image = match item.kind {
            Kind::Trash => Some(TRASH.to_string()),
            Kind::Pinned | Kind::Running | Kind::Recent => {
                item.app.as_ref().map(|a| a.icon.clone())
            }
            Kind::Start | Kind::Separator => None,
        }
        .and_then(|source| {
            icons
                .entry(source.clone())
                .or_insert_with(|| icon::load(gfx, &source))
                .clone()
        });
        let paint = |ctx: &ID2D1DeviceContext, size: f32| -> Result<()> {
            match (&image, item.kind) {
                (Some(img), _) => {
                    icon::paint(ctx, img, size);
                    Ok(())
                }
                (None, Kind::Start) => draw_start_logo(ctx, size),
                (None, _) => gfx::fill_rounded(
                    ctx,
                    gfx::rect(size * 0.1, size * 0.1, size * 0.8, size * 0.8),
                    size * 0.2,
                    Color::rgba(255, 255, 255, 60),
                ),
            }
        };
        if item.kind == Kind::Separator {
            let line = c.CreateSpriteVisual()?;
            line.SetBrush(
                &c.CreateColorBrushWithColor(gfx::ui_color(Color::rgba(255, 255, 255, 70)))?,
            )?;
            line.SetRelativeOffsetAdjustment(windows_numerics::Vector3 {
                X: 0.5,
                Y: 0.15,
                Z: 0.0,
            })?;
            line.SetRelativeSizeAdjustment(v2(0.0, 0.7))?;
            line.SetSize(v2(self.scale.round().max(1.0), 0.0))?;
            art.Children()?.InsertAtTop(&line)?;
        } else {
            // Two images drawn at exact sizes: rest and fully magnified. The
            // larger one fades in as the icon grows, so the icon is sharp at
            // rest and when magnified, never a rescaled blur.
            let rest = self.icon;
            let large = (self.icon * (1.0 + self.amount)).round().max(rest + 1.0);
            let t = format!("Clamp((c.Size.X - {rest}) / {}, 0, 1)", large - rest);
            for (px, opacity) in [
                (rest, format!("1 - Clamp({t} * 3 - 1, 0, 1)")),
                (large, format!("Clamp({t} * 3, 0, 1)")),
            ] {
                let sprite = c.CreateSpriteVisual()?;
                sprite.SetRelativeSizeAdjustment(v2(1.0, 1.0))?;
                sprite.SetBrush(&icon::surface_brush(gfx, px as u32, paint)?)?;
                if self.amount > 0.0 {
                    let anim =
                        c.CreateExpressionAnimationWithExpression(&HSTRING::from(opacity))?;
                    anim.SetReferenceParameter(h!("c"), &container)?;
                    sprite.StartAnimation(h!("Opacity"), &anim)?;
                }
                art.Children()?.InsertAtTop(&sprite)?;
            }
        }

        let indicator_brush =
            c.CreateColorBrushWithColor(gfx::ui_color(Color::rgba(255, 255, 255, 0)))?;
        let indicator = c.CreateSpriteVisual()?;
        indicator.SetBrush(&indicator_brush)?;
        indicator.SetRelativeOffsetAdjustment(windows_numerics::Vector3 {
            X: 0.5,
            Y: 1.0,
            Z: 0.0,
        })?;
        let geometry = c.CreateRoundedRectangleGeometry()?;
        geometry.SetCornerRadius(v2(2.0 * self.scale, 2.0 * self.scale))?;
        gfx.bind(&geometry.cast()?, "Size", "frame.Size", &indicator.cast()?)?;
        indicator.SetClip(&c.CreateGeometricClipWithGeometry(&geometry)?)?;
        container.Children()?.InsertAtTop(&indicator)?;

        // The attention dot, at the icon's top right, sized with it (it
        // grows with magnification and bounces with the icon).
        let badge = c.CreateSpriteVisual()?;
        badge.SetBrush(&c.CreateColorBrushWithColor(gfx::ui_color(Color::rgba(255, 59, 48, 255)))?)?;
        badge.SetOpacity(0.0)?;
        for (property, expression) in [
            ("Size", "Vector2(c.Size.X * 0.3, c.Size.X * 0.3)"),
            ("Offset", "Vector3(c.Size.X * 0.76, c.Size.X * -0.06, 0)"),
        ] {
            let anim = c.CreateExpressionAnimationWithExpression(&HSTRING::from(expression))?;
            anim.SetReferenceParameter(h!("c"), &container)?;
            badge.StartAnimation(&HSTRING::from(property), &anim)?;
        }
        let dot = c.CreateRoundedRectangleGeometry()?;
        for (property, expression) in [("Size", "frame.Size"), ("CornerRadius", "frame.Size * 0.5")] {
            gfx.bind(&dot.cast()?, property, expression, &badge.cast()?)?;
        }
        badge.SetClip(&c.CreateGeometricClipWithGeometry(&dot)?)?;
        gfx.implicit(&badge.cast()?, &["Opacity"], 180)?;
        art.Children()?.InsertAtTop(&badge)?;

        // The overlay icon, where the dot is but larger.
        let overlay = c.CreateSpriteVisual()?;
        overlay.SetOpacity(0.0)?;
        for (property, expression) in [
            ("Size", "Vector2(c.Size.X * 0.42, c.Size.X * 0.42)"),
            ("Offset", "Vector3(c.Size.X * 0.66, c.Size.X * -0.1, 0)"),
        ] {
            let anim = c.CreateExpressionAnimationWithExpression(&HSTRING::from(expression))?;
            anim.SetReferenceParameter(h!("c"), &container)?;
            overlay.StartAnimation(&HSTRING::from(property), &anim)?;
        }
        gfx.implicit(&overlay.cast()?, &["Opacity"], 180)?;
        art.Children()?.InsertAtTop(&overlay)?;

        // The progress bar: a dark track and a fill whose width follows
        // the slot's `P` (0 to 1), along the icon's bottom.
        let progress = c.CreateContainerVisual()?;
        progress.SetOpacity(0.0)?;
        let bar_h = (4.0 * self.scale).round();
        for (property, expression) in [
            ("Size", format!("Vector2(c.Size.X * 0.8, {bar_h})")),
            ("Offset", format!("Vector3(c.Size.X * 0.1, c.Size.X * 0.9 - {bar_h}, 0)")),
        ] {
            let anim = c.CreateExpressionAnimationWithExpression(&HSTRING::from(expression))?;
            anim.SetReferenceParameter(h!("c"), &container)?;
            progress.StartAnimation(&HSTRING::from(property), &anim)?;
        }
        let track = c.CreateSpriteVisual()?;
        track.SetRelativeSizeAdjustment(v2(1.0, 1.0))?;
        track.SetBrush(&c.CreateColorBrushWithColor(gfx::ui_color(Color::rgba(0, 0, 0, 150)))?)?;
        let progress_brush = c.CreateColorBrushWithColor(gfx::ui_color(Color::rgba(10, 132, 255, 255)))?;
        let progress_fill = c.CreateSpriteVisual()?;
        progress_fill.SetBrush(&progress_brush)?;
        let bar_clip = c.CreateRoundedRectangleGeometry()?;
        bar_clip.SetCornerRadius(v2(bar_h / 2.0, bar_h / 2.0))?;
        gfx.bind(&bar_clip.cast()?, "Size", "frame.Size", &progress.cast()?)?;
        progress.SetClip(&c.CreateGeometricClipWithGeometry(&bar_clip)?)?;
        progress.Children()?.InsertAtTop(&track)?;
        progress.Children()?.InsertAtTop(&progress_fill)?;
        gfx.implicit(&progress.cast()?, &["Opacity"], 180)?;
        art.Children()?.InsertAtTop(&progress)?;

        self.layer.Children()?.InsertAtTop(&container)?;
        // Scaled from its centre when it appears or leaves.
        let centre = c.CreateExpressionAnimationWithExpression(h!(
            "Vector3(this.Target.Size.X * 0.5, this.Target.Size.Y * 0.5, 0)"
        ))?;
        container.StartAnimation(h!("CenterPoint"), &centre)?;
        let slot = c.CreatePropertySet()?;
        slot.InsertScalar(h!("L"), 0.0)?;
        slot.InsertScalar(h!("R"), 0.0)?;
        slot.InsertScalar(h!("P"), 0.0)?;
        let fill = c.CreateExpressionAnimationWithExpression(h!(
            "Vector2(c.Size.X * 0.8 * it.P, 1000)"
        ))?;
        fill.SetReferenceParameter(h!("c"), &container)?;
        fill.SetReferenceParameter(h!("it"), &slot)?;
        progress_fill.StartAnimation(h!("Size"), &fill)?;
        Ok(ItemVisual {
            badge,
            overlay,
            overlay_shown: None,
            progress,
            progress_brush,
            container,
            slot,
            placed: false,
            art,
            indicator,
            indicator_brush,
        })
    }

    /// Computes the rest layout and binds every visual to the warp.
    fn bind_layout(&mut self, gfx: &Gfx) -> Result<()> {
        let widths: Vec<f32> = self
            .items
            .iter()
            .map(|i| {
                if i.is_icon() {
                    self.icon
                } else {
                    self.separator
                }
            })
            .collect();
        let total =
            widths.iter().sum::<f32>() + self.spacing * widths.len().saturating_sub(1) as f32;
        let left = ((self.win_w - total) / 2.0).round();
        let mut x = left;
        self.slots = widths
            .iter()
            .map(|w| {
                let slot = (x, x + w);
                x += w + self.spacing;
                slot
            })
            .collect();
        let end = self.end_padding();
        let (pl, pr) = (left - end, left + total + end);
        self.pill = (pl, pr);
        if let Some(hint) = &self.hint {
            let (l, t, _, _) = dock_layout::hint_rect((pl + pr) / 2.0, self.win_h, self.scale);
            // The shape is drawn one pixel inside its visual, for the outline.
            hint.SetOffset(v3(l - 1.0, t - 1.0))?;
        }

        let r = self.radius;
        let warp = |e: &str| dock_layout::expression_of(e, r);
        let baseline = self.pill_top + self.padding + self.icon;
        // The first layout is set as is; later ones slide (the shelf's ends
        // and every item move to their new rest places).
        let first = !self.laid_out;
        self.laid_out = true;
        self.slide_scalar(gfx, &self.props, "PL", pl, first)?;
        self.slide_scalar(gfx, &self.props, "PR", pr, first)?;
        let pill = self.glass.frame.cast::<CompositionObject>()?;
        self.animate(
            gfx,
            &pill,
            "Offset",
            &format!("Vector3({}, {}, 0)", warp("p.PL"), self.pill_top),
            None,
        )?;
        self.animate(
            gfx,
            &pill,
            "Size",
            &format!("Vector2({} - {}, {})", warp("p.PR"), warp("p.PL"), self.pill_h),
            None,
        )?;
        let width = format!("({} - {})", warp("it.R"), warp("it.L"));
        for (item, &(l, rr)) in self.items.iter().zip(&self.slots) {
            let Some(v) = self.visuals.get_mut(&item.key) else {
                continue;
            };
            let appear = !v.placed && !first;
            let set = !v.placed || first;
            v.placed = true;
            let (slot, container) = (v.slot.clone(), v.container.clone());
            self.slide_scalar(gfx, &slot, "L", l, set)?;
            self.slide_scalar(gfx, &slot, "R", rr, set)?;
            let obj = container.cast::<CompositionObject>()?;
            if item.is_icon() {
                self.animate(
                    gfx,
                    &obj,
                    "Offset",
                    &format!("Vector3({}, {baseline} - {width}, 0)", warp("it.L")),
                    Some(&slot),
                )?;
                self.animate(gfx, &obj, "Size", &format!("Vector2({width}, {width})"), Some(&slot))?;
            } else {
                let top = self.pill_top + self.padding;
                self.animate(
                    gfx,
                    &obj,
                    "Offset",
                    &format!("Vector3({}, {top}, 0)", warp("it.L")),
                    Some(&slot),
                )?;
                self.animate(
                    gfx,
                    &obj,
                    "Size",
                    &format!("Vector2({width}, {})", self.icon),
                    Some(&slot),
                )?;
            }
            if appear {
                self.pop(gfx, &container, true)?;
            }
        }
        self.update_refraction(gfx);
        Ok(())
    }

    /// Extra padding at the rounded ends keeps the corner of a square icon
    /// at least two thirds of the normal padding away from the arc.
    fn end_padding(&self) -> f32 {
        let (r, p) = (self.corner.min(self.pill_h / 2.0), self.padding);
        let reach = ((r - 0.66 * p).powi(2) - (r - p).powi(2)).max(0.0).sqrt();
        (r - reach).max(p).round()
    }

    /// The part of the window the refraction covers: the shelf's rows
    /// across the whole window, so items coming and going only change
    /// the lens's shape, not the copy (which would start over).
    fn refraction_area(&self) -> RECT {
        RECT {
            left: 0,
            top: self.pill_top.floor() as i32,
            right: self.win_w as i32,
            bottom: (self.pill_top + self.pill_h).ceil() as i32,
        }
    }

    /// The shelf's shape for magnification centred at `pointer` with
    /// `amount`, as the compositor will show it once its animation ends.
    fn lens_shape(&self, pointer: f32, amount: f32) -> RECT {
        let end = |e: f32| dock_layout::warp(e, pointer, amount, self.radius).round() as i32;
        RECT {
            left: end(self.pill.0),
            top: self.pill_top.round() as i32,
            right: end(self.pill.1),
            bottom: (self.pill_top + self.pill_h).round() as i32,
        }
    }

    /// Starts the refraction, or follows a new layout.
    fn update_refraction(&mut self, gfx: &Gfx) {
        if !self.refracting || self.pill.1 <= self.pill.0 || self.quick_layout {
            return;
        }
        if self.refraction.is_none() {
            // Started when the dock shows, not while it is out of sight.
            let (fails, last) = self.refraction_failures;
            let recent = last.is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(5));
            if self.out_of_sight() || fails >= 3 || recent {
                return;
            }
        }
        let area = self.refraction_area();
        let amount = if self.hover { self.amount } else { 0.0 };
        let lens = Lens::frosted(self.lens_shape(self.pointer_x, amount), self.corner, self.scale);
        let moved = match &mut self.refraction {
            Some(r) if self.refraction_view.as_ref().is_some_and(|v| v.2 == area) => {
                r.set_shape(lens.shape);
                false
            }
            Some(r) => match r.set_geometry(area, lens) {
                Ok(_) => self.refraction_view.as_ref().is_none_or(|v| v.2 != area),
                Err(e) => {
                    crate::log!("dock refraction: {e}");
                    false
                }
            },
            None => {
                let started = Device::shared(&gfx.compositor)
                    .and_then(|d| Refraction::start(d, self.hwnd, area, lens, self.hdr));
                match started {
                    Ok(r) => {
                        self.refraction = Some(r);
                        self.refraction_failures = (0, None);
                        true
                    }
                    Err(e) => {
                        let fails = self.refraction_failures.0 + 1;
                        crate::log!(
                            "dock refraction: could not start ({e}), frosted glass for now \
                             (failure {fails} of 3)"
                        );
                        self.refraction_failures = (fails, Some(std::time::Instant::now()));
                        false
                    }
                }
            }
        };
        if moved && let Err(e) = self.show_refraction(gfx, area) {
            crate::log!("dock refraction: {e}");
        }
    }

    /// (Re)places the sprite showing the refraction over the frosted glass,
    /// pinned to `area` of the window.
    fn show_refraction(&mut self, gfx: &Gfx, area: RECT) -> Result<()> {
        let Some(r) = &self.refraction else {
            return Ok(());
        };
        let brush = match self.refraction_view.take() {
            Some((brush, sprite, _)) => {
                self.glass.frame.Children()?.Remove(&sprite)?;
                brush
            }
            None => {
                let brush = gfx.compositor.CreateSurfaceBrushWithSurface(&r.surface)?;
                brush.SetStretch(CompositionStretch::Fill)?;
                brush
            }
        };
        let sprite = self.glass.show_through(
            gfx,
            &brush.cast()?,
            (area.left as f32, area.top as f32),
            ((area.right - area.left) as f32, (area.bottom - area.top) as f32),
            Some(&self.stage.cast()?),
        )?;
        self.refraction_view = Some((brush, sprite, area));
        Ok(())
    }

    /// The shelf's ends move as it magnifies: bend the glass there.
    fn follow_shape(&mut self, pointer: f32, amount: f32) {
        self.pointer_x = pointer;
        if let Some(r) = &self.refraction {
            r.set_shape(self.lens_shape(pointer, amount));
        }
    }

    fn pause_refraction(&mut self) {
        if let Some(r) = &mut self.refraction {
            r.pause();
            unsafe {
                SetTimer(Some(self.hwnd), TIMER_RELEASE, RELEASE_AFTER_MS, None);
            }
        }
    }

    /// Out of sight for a while: drop the refraction (and with the last
    /// one, the GPU device); the frosted glass underneath remains.
    fn release_refraction(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_RELEASE);
        }
        if !self.out_of_sight() {
            return;
        }
        if let Some((_, sprite, _)) = self.refraction_view.take()
            && let Ok(children) = self.glass.frame.Children()
        {
            let _ = children.Remove(&sprite);
        }
        if let Some(r) = self.refraction.take() {
            let (d, s, q) = r.counts();
            let p = &mut self.refraction_past;
            *p = (p.0 + d, p.1 + s, p.2 + q);
            crate::log!("dock refraction: released while out of sight");
        }
    }

    /// Captures again as the dock comes back. The last image may be old,
    /// so the refraction fades in over the frosted glass once new frames
    /// had time to arrive.
    fn resume_refraction(&mut self, gfx: &Gfx) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_RELEASE);
        }
        if self.refraction.is_none() {
            // Released while out of sight, or never started: start now (its
            // first frames fade in over the frosted glass).
            self.update_refraction(gfx);
        }
        let Some(r) = &mut self.refraction else {
            return;
        };
        if let Err(e) = r.resume() {
            crate::log!("dock refraction: could not resume ({e})");
            return;
        }
        if let Some((_, sprite, _)) = &self.refraction_view {
            let fade = || -> Result<()> {
                sprite.SetOpacity(0.0)?;
                let anim = gfx.compositor.CreateScalarKeyFrameAnimation()?;
                anim.InsertKeyFrame(0.0, 0.0)?;
                anim.InsertKeyFrame(1.0, 1.0)?;
                anim.SetDelayTime(Motion::Icons.span(80))?;
                anim.SetDuration(Motion::Icons.span(140))?;
                sprite.StartAnimation(h!("Opacity"), &anim)
            };
            let _ = fade();
        }
    }

    /// Frames drawn, skipped, and redrawn once settled (activity log).
    pub fn refraction_counts(&self) -> (u64, u64, u64) {
        let (d, s, q) = self.refraction.as_ref().map(|r| r.counts()).unwrap_or((0, 0, 0));
        let p = self.refraction_past;
        (p.0 + d, p.1 + s, p.2 + q)
    }

    fn animate(
        &self,
        gfx: &Gfx,
        object: &CompositionObject,
        property: &str,
        expression: &str,
        item: Option<&CompositionPropertySet>,
    ) -> Result<()> {
        let anim = gfx
            .compositor
            .CreateExpressionAnimationWithExpression(&HSTRING::from(expression))?;
        anim.SetReferenceParameter(h!("p"), &self.props)?;
        if let Some(item) = item {
            anim.SetReferenceParameter(h!("it"), item)?;
        }
        object.StartAnimation(&HSTRING::from(property), &anim)
    }

    /// Sets a layout value at once, or slides it there.
    fn slide_scalar(
        &self,
        gfx: &Gfx,
        set: &CompositionPropertySet,
        name: &str,
        to: f32,
        at_once: bool,
    ) -> Result<()> {
        let name = HSTRING::from(name);
        if at_once {
            // (Stopping needs the property to exist.)
            set.InsertScalar(&name, to)?;
            set.StopAnimation(&name)?;
            return set.InsertScalar(&name, to);
        }
        let anim = gfx.compositor.CreateScalarKeyFrameAnimation()?;
        anim.InsertKeyFrameWithEasingFunction(1.0, to, &gfx.ease()?)?;
        anim.SetDuration(Motion::Icons.span(LAYOUT_MS))?;
        set.StartAnimation(&name, &anim)
    }

    /// An item appearing (grows from small and fades in) or leaving
    /// (shrinks and fades out), from its centre.
    fn pop(&self, gfx: &Gfx, container: &ContainerVisual, appear: bool) -> Result<()> {
        let c = &gfx.compositor;
        let (from, to) = if appear { (0.0, 1.0) } else { (1.0, 0.0) };
        let small = 0.35;
        let scale = c.CreateVector3KeyFrameAnimation()?;
        let (s0, s1) = if appear { (small, 1.0) } else { (1.0, small) };
        scale.InsertKeyFrame(0.0, v3s(s0))?;
        scale.InsertKeyFrameWithEasingFunction(1.0, v3s(s1), &gfx.ease()?)?;
        scale.SetDuration(Motion::Icons.span(LAYOUT_MS))?;
        let fade = c.CreateScalarKeyFrameAnimation()?;
        fade.InsertKeyFrame(0.0, from)?;
        fade.InsertKeyFrameWithEasingFunction(1.0, to, &gfx.ease()?)?;
        fade.SetDuration(Motion::Icons.span(LAYOUT_MS))?;
        container.StartAnimation(h!("Scale"), &scale)?;
        container.StartAnimation(h!("Opacity"), &fade)
    }

    /// Moves the magnification centre to `x` with a quick, slightly
    /// overshooting ease, so crossing to the next icon feels like a click
    /// into place rather than a glide.
    fn snap_to(&self, gfx: &Gfx, x: f32) -> Result<()> {
        let c = &gfx.compositor;
        let ease = c.CreateCubicBezierEasingFunction(v2(0.25, 1.25), v2(0.45, 1.0))?;
        let anim = c.CreateScalarKeyFrameAnimation()?;
        anim.InsertKeyFrameWithEasingFunction(1.0, x, &ease)?;
        anim.SetDuration(Motion::Icons.span(self.snap_ms.max(1)))?;
        self.props.StartAnimation(h!("PointerX"), &anim)
    }

    fn fade_amount(&self, gfx: &Gfx, to: f32, ms: i64) -> Result<()> {
        let anim = gfx.compositor.CreateScalarKeyFrameAnimation()?;
        anim.InsertKeyFrameWithEasingFunction(1.0, to, &gfx.ease()?)?;
        anim.SetDuration(Motion::Icons.span(ms))?;
        self.props.StartAnimation(h!("Amount"), &anim)
    }

    /// The clickable area: the shelf at rest; the shelf, its growth and the
    /// space above it while hovered.
    fn update_region(&self, hovered: bool) {
        let edge = (2.0 * self.scale).round().max(2.0);
        let hidden = self.out_of_sight();
        let (l, t, r, b) = dock_layout::hit_region(
            self.pill,
            self.pill_top,
            self.win_h,
            self.reach(),
            edge,
            self.halo,
            hidden,
            hovered,
        );
        let rect = |(l, t, r, b): (f32, f32, f32, f32)| RECT {
            left: l as i32,
            top: t as i32,
            right: r.ceil() as i32,
            bottom: b.ceil() as i32,
        };
        let mut rects = vec![rect((l, t, r, b))];
        if !hidden {
            rects.extend_from_slice(&self.exit_regions);
        }
        if hidden && !self.fullscreen && self.hint.is_some() {
            // Pointing at the hint brings the dock back too.
            let center = (self.pill.0 + self.pill.1) / 2.0;
            rects.push(rect(dock_layout::hint_rect(center, self.win_h, self.scale)));
            // The area around it only notices the pointer coming: its first
            // move there brightens the hint and gives the area back to the
            // window below (see `approach`). If the pointer already rests
            // there, that happens now.
            if !self.near.get() {
                let zone = self.approach_zone();
                if self.pointer().is_some_and(|(x, y)| dock_layout::contains(zone, x, y)) {
                    self.enter_near();
                } else {
                    rects.push(rect(zone));
                }
            }
        }
        win::set_hit_regions(self.hwnd, &rects);
    }

    fn approach_zone(&self) -> (f32, f32, f32, f32) {
        let center = (self.pill.0 + self.pill.1) / 2.0;
        dock_layout::approach_rect(center, self.win_h, self.scale)
    }

    /// The pointer in window pixels.
    fn pointer(&self) -> Option<(f32, f32)> {
        let mut p = POINT::default();
        unsafe {
            GetCursorPos(&mut p).ok()?;
            ScreenToClient(self.hwnd, &mut p).ok().ok()?;
        }
        Some((p.x as f32, p.y as f32))
    }

    /// Dim the hidden dock's hint at rest and brighten it as the pointer
    /// approaches.
    fn show_hint(&self) -> Result<()> {
        let Some(hint) = &self.hint else {
            return Ok(());
        };
        // Use full opacity near the pointer or while an app needs
        // attention.
        let level = if !self.hidden || self.fullscreen {
            0.0
        } else if self.near.get() || !self.attention.is_empty() {
            1.0
        } else {
            HINT_REST
        };
        // A notification's pulse gives way. (Its result is ignored: with
        // no animation running it may fail, and then the hint stayed lit
        // under the open dock.)
        let _ = hint.StopAnimation(h!("Opacity"));
        let c = hint.Compositor()?;
        let ease = c.CreateCubicBezierEasingFunction(v2(0.2, 0.8), v2(0.2, 1.0))?;
        let size = hint.Size()?;
        hint.SetCenterPoint(windows_numerics::Vector3 {
            X: size.X / 2.0,
            Y: size.Y / 2.0,
            Z: 0.0,
        })?;
        // Keep the hint visible as it contracts towards its centre, then
        // hide it once the dock is up. Fading too soon obscures the
        // contraction. Reverse the motion when the dock hides.
        let tuck = !self.hidden;
        let changed = tuck != self.hint_tucked.replace(tuck);
        let fade = c.CreateScalarKeyFrameAnimation()?;
        if tuck && changed {
            let in_out = c.CreateCubicBezierEasingFunction(v2(0.65, 0.0), v2(0.35, 1.0))?;
            let scale = c.CreateVector3KeyFrameAnimation()?;
            scale.InsertKeyFrameWithEasingFunction(1.0, v3xy(0.02, 0.6), &in_out)?;
            scale.SetDuration(Motion::Dock.span(HINT_TUCK_MS))?;
            hint.StartAnimation(h!("Scale"), &scale)?;
            fade.InsertExpressionKeyFrame(0.65, h!("this.StartingValue"))?;
            fade.InsertKeyFrameWithEasingFunction(1.0, 0.0, &in_out)?;
            fade.SetDuration(Motion::Dock.span(HINT_TUCK_MS))?;
        } else {
            if changed {
                let scale = c.CreateVector3KeyFrameAnimation()?;
                scale.InsertKeyFrameWithEasingFunction(1.0, v3xy(1.0, 1.0), &ease)?;
                scale.SetDuration(Motion::Dock.span(300))?;
                hint.StartAnimation(h!("Scale"), &scale)?;
            }
            fade.InsertKeyFrameWithEasingFunction(1.0, level, &ease)?;
            fade.SetDuration(Motion::Dock.span(if tuck { 60 } else { 220 }))?;
        }
        hint.StartAnimation(h!("Opacity"), &fade)
    }

    fn register_near_raw_input(&self) {
        let device = RAWINPUTDEVICE {
            usUsagePage: 0x01,
            usUsage: 0x02,
            dwFlags: RIDEV_INPUTSINK,
            hwndTarget: self.hwnd,
        };
        unsafe {
            if let Err(e) = RegisterRawInputDevices(&[device], size_of::<RAWINPUTDEVICE>() as u32) {
                crate::log!("dock: no raw mouse input ({e})");
            }
        }
    }

    /// The pointer came near the hint: brighten it, drop the approach zone
    /// from the region (so clicks there reach the window below) and listen
    /// to raw mouse input, which comes from anywhere, to see it go.
    fn enter_near(&self) {
        if self.near.replace(true) {
            return;
        }
        let (n, inputs) = self.approaches.get();
        self.approaches.set((n + 1, inputs));
        if !DRAG_RAW_INPUT.with(|d| d.get()) {
            self.register_near_raw_input();
        }
        let _ = self.show_hint();
    }

    pub fn is_near(&self) -> bool {
        self.near.get()
    }

    /// Restores hint approach raw mouse input after a dock drag finishes.
    pub fn rebind_near_raw_input(&self) {
        if self.near.get() && !DRAG_RAW_INPUT.with(|d| d.get()) {
            self.register_near_raw_input();
        }
    }

    pub fn approach_counts(&self) -> (u64, u64) {
        self.approaches.get()
    }

    /// The pointer went away from the hint, or the dock came back.
    fn leave_near(&self) {
        if !self.near.replace(false) {
            return;
        }
        if !DRAG_RAW_INPUT.with(|d| d.get()) {
            let device = RAWINPUTDEVICE {
                usUsagePage: 0x01,
                usUsage: 0x02,
                dwFlags: RIDEV_REMOVE,
                hwndTarget: HWND::default(),
            };
            unsafe {
                let _ = RegisterRawInputDevices(&[device], size_of::<RAWINPUTDEVICE>() as u32);
            }
        }
        let _ = self.show_hint();
    }

    /// Raw mouse input while the pointer is near the hint: once it leaves
    /// the approach zone, dim the hint and give the zone back.
    pub fn on_raw_input(&self) {
        if !self.near.get() {
            return;
        }
        let (n, inputs) = self.approaches.get();
        self.approaches.set((n, inputs + 1));
        let away = !self.hidden
            || self
                .pointer()
                .is_none_or(|(x, y)| !dock_layout::contains(self.approach_zone(), x, y));
        if away {
            self.leave_near();
            self.update_region(self.hover);
        }
    }

    /// How far beyond the shelf's ends the dock reacts to the pointer: as far
    /// as magnification pushes the end icons, plus a little.
    fn reach(&self) -> f32 {
        (self.radius * self.amount / 2.0).ceil() + 8.0
    }

    /// Index of the icon under a window-relative pixel position.
    /// The icon under the pointer, if any.
    /// Pixels per DIP on its screen.
    pub fn scale(&self) -> f32 {
        self.scale
    }

    pub fn hovered(&self) -> Option<usize> {
        self.hovered
    }

    /// Hides the name label (window previews show the names).
    pub fn hide_label(&self) -> Result<()> {
        self.label.frame.SetOpacity(0.0)
    }

    pub fn hit(&self, x: i32, y: i32) -> Option<usize> {
        if self.out_of_sight() || (y as f32) < self.pill_top - self.icon * self.amount - 4.0 {
            return None;
        }
        dock_layout::hit(&self.slots, x as f32, self.spacing).filter(|&i| self.items[i].is_icon())
    }

    pub fn on_mouse_move(&mut self, gfx: &Gfx, x: i32, y: i32) -> Result<()> {
        if self.fullscreen && !self.menu_open {
            return Ok(());
        }
        let (xf, yf) = (x as f32, y as f32);
        if !self.fullscreen && self.hidden && !self.hover && self.hint.is_some() && !self.demo {
            // Only the edge strip and the hint bring the dock back; the
            // area around them only brightens the hint.
            let center = (self.pill.0 + self.pill.1) / 2.0;
            let hint = dock_layout::hint_rect(center, self.win_h, self.scale);
            let edge = (2.0 * self.scale).round().max(2.0);
            if dock_layout::contains(self.approach_zone(), xf, yf)
                && !dock_layout::contains(hint, xf, yf)
                && yf < self.win_h - edge
            {
                self.enter_near();
                // While the dock slides out, the region (which clips its
                // drawing too) waits for the slide's end.
                if !self.sliding_out {
                    self.update_region(false);
                }
                return Ok(());
            }
        }
        let reach = self.reach();
        if is_outside_hover(self.pill, self.pill_top, self.icon, self.amount, reach, x, y) {
            return self.on_mouse_leave(gfx);
        }
        let entering = !self.hover;
        if entering {
            self.hover = true;
            if !self.fullscreen && self.hidden {
                // The pointer reached the edge strip: bring the dock back.
                self.peeking = true;
                self.apply_visibility(gfx)?;
            }
            // Grow the region before tracking the pointer, so Windows never
            // sees it outside the window and reports a leave.
            self.update_region(true);
            if !self.demo {
                let mut t = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: self.hwnd,
                    dwHoverTime: 0,
                };
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), TIMER_SHRINK);
                    let _ = KillTimer(Some(self.hwnd), TIMER_AUTOHIDE);
                    let _ = TrackMouseEvent(&mut t);
                }
            }
        }
        let hovered = self.hit(x, y);
        // Where magnification is centred: the hovered icon's centre in snap
        // mode (it jumps there when the pointer crosses to another icon),
        // the pointer itself otherwise.
        let target = match (self.snap, hovered) {
            (true, Some(i)) => Some((self.slots[i].0 + self.slots[i].1) / 2.0),
            (true, None) => entering.then_some(xf),
            (false, _) => Some(xf),
        };
        if let Some(t) = target {
            if self.snap && !entering && hovered != self.hovered {
                self.snap_to(gfx, t)?;
            } else if !self.snap || entering {
                self.props.StopAnimation(h!("PointerX"))?;
                self.props.InsertScalar(h!("PointerX"), t)?;
            }
            self.follow_shape(t, self.amount);
        }
        if entering {
            self.fade_amount(gfx, self.amount, ENTER_MS)?;
        }
        if hovered != self.hovered {
            self.hovered = hovered;
            self.update_label(gfx)?;
        }
        Ok(())
    }

    pub fn on_mouse_leave(&mut self, gfx: &Gfx) -> Result<()> {
        if !self.hover {
            return Ok(());
        }
        self.hover = false;
        self.hovered = None;
        self.label.frame.SetOpacity(0.0)?;
        self.fade_amount(gfx, 0.0, LEAVE_MS)?;
        self.follow_shape(self.pointer_x, 0.0);
        // Shrink the hit region once the icons have settled, so nothing is
        // clipped mid-animation.
        unsafe {
            SetTimer(
                Some(self.hwnd),
                TIMER_SHRINK,
                Motion::Icons.wait(LEAVE_MS as u64) + 40,
                None,
            );
            if self.covered && !self.menu_open {
                SetTimer(Some(self.hwnd), TIMER_AUTOHIDE, AUTOHIDE_DELAY_MS, None);
            }
        }
        Ok(())
    }

    pub fn on_timer(&mut self, gfx: &Gfx, id: usize) {
        if id == TIMER_PUFF {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_PUFF);
            }
            if let Ok(children) = self.layer.Children() {
                for v in self.puffs.drain(..) {
                    let _ = children.Remove(&v);
                }
            }
        }
        if id == TIMER_LEAVING {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_LEAVING);
            }
            if let Ok(children) = self.layer.Children() {
                for v in self.leaving.drain(..) {
                    let _ = children.Remove(&v);
                }
            }
            self.exit_regions.clear();
            self.update_region(self.hover);
        }
        if id == TIMER_RELEASE {
            self.release_refraction();
        }
        if id == TIMER_NUDGE {
            if self.attention.is_empty() {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), TIMER_NUDGE);
                }
            } else if self.hidden && !self.fullscreen && !self.near.get() {
                // While the dock is up or the pointer near, it waits.
                if let Err(e) = self.nudge_hint(gfx) {
                    crate::log!("dock hint: {e}");
                }
            }
        }
        if id == TIMER_FULLSCREEN {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_FULLSCREEN);
                if self.fullscreen && !self.menu_open {
                    let _ = ShowWindow(self.hwnd, SW_HIDE);
                }
            }
        }
        if id == TIMER_AUTOHIDE {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_AUTOHIDE);
            }
            if !self.hover && !self.menu_open && !self.receiving {
                self.peeking = false;
                if let Err(e) = self.apply_visibility(gfx) {
                    crate::log!("dock auto-hide: {e}");
                }
            }
        }
        if id == TIMER_SHRINK {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_SHRINK);
            }
            self.sliding_out = false;
            if !self.hover {
                self.update_region(false);
            }
        }
    }

    /// Keep the dock up with the menu. A dismissal hides both together
    /// unless a menu command explicitly asked for time to show its result.
    pub fn set_menu_open(&mut self, gfx: &Gfx, open: bool) -> Result<()> {
        if open == self.menu_open {
            return Ok(());
        }
        self.menu_open = open;
        if open || self.fullscreen {
            self.linger_until = None;
        }
        // In full screen, reveal the dock with its menu and hide both
        // together. This also covers Start opened with the Windows key.
        if self.fullscreen {
            if open {
                self.label.frame.SetOpacity(0.0)?;
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), TIMER_FULLSCREEN);
                    let _ = KillTimer(Some(self.hwnd), TIMER_AUTOHIDE);
                    let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                    let _ = SetWindowPos(
                        self.hwnd,
                        Some(HWND_TOPMOST),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                }
                self.slide_stage(gfx, false)?;
                self.resume_refraction(gfx);
                self.update_region(self.hover);
            } else {
                if let Some(key) = self.removing.take() {
                    let _ = self.lift(gfx, &key, false);
                }
                self.hover = false;
                self.hovered = None;
                let _ = self.fade_amount(gfx, 0.0, LEAVE_MS);
                self.follow_shape(self.pointer_x, 0.0);
                self.slide_stage(gfx, true)?;
                self.pause_refraction();
                self.label.frame.SetOpacity(0.0)?;
                unsafe {
                    SetTimer(
                        Some(self.hwnd),
                        TIMER_FULLSCREEN,
                        Motion::Dock.wait(SLIDE_OUT_MS as u64) + 40,
                        None,
                    );
                }
            }
            return Ok(());
        }
        if open {
            self.label.frame.SetOpacity(0.0)?;
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_AUTOHIDE);
            }
            return self.apply_visibility(gfx);
        }
        // If the pointer is elsewhere, hide the covered dock as soon as its
        // menu closes.
        if self.covered && !self.hover {
            self.peeking = false;
            return self.apply_visibility(gfx);
        }
        Ok(())
    }

    /// Keeps the dock up for `ms` once its menu closes (see `linger_until`).
    pub fn linger(&mut self, ms: u64) {
        self.linger_until = Some(std::time::Instant::now() + std::time::Duration::from_millis(ms));
    }

    /// Screen point a context menu for an item opens above: the top of the
    /// fully magnified icon, centred on it.
    pub fn menu_anchor(&self, index: usize) -> POINT {
        let mut r = RECT::default();
        unsafe {
            let _ = GetWindowRect(self.hwnd, &mut r);
        }
        let (l, rr) = self.slots.get(index).copied().unwrap_or_default();
        let top = self.pill_top + self.padding - self.icon * self.amount;
        POINT {
            x: r.left + ((l + rr) / 2.0) as i32,
            y: r.top + top.max(0.0) as i32,
        }
    }

    /// In sight now (not slid away, no full-screen app on its screen).
    pub fn is_open(&self) -> bool {
        !self.hidden && !self.fullscreen
    }

    /// A window pours into the dock or out of it: the dock comes up for
    /// it, and may slide away again a moment after it lands.
    pub fn set_receiving(&mut self, gfx: &Gfx, on: bool) -> Result<()> {
        if on == self.receiving {
            return Ok(());
        }
        self.receiving = on;
        if on {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_AUTOHIDE);
            }
            return self.apply_visibility(gfx);
        }
        if self.covered && !self.hover && !self.menu_open {
            unsafe {
                SetTimer(Some(self.hwnd), TIMER_AUTOHIDE, AUTOHIDE_DELAY_MS, None);
            }
        }
        Ok(())
    }

    /// Tells the dock whether a window now covers its place.
    pub fn set_covered(&mut self, gfx: &Gfx, covered: bool) -> Result<()> {
        if covered == self.covered {
            return Ok(());
        }
        self.covered = covered;
        if !covered {
            self.peeking = false;
        }
        self.apply_visibility(gfx)
    }

    fn should_hide(&self) -> bool {
        should_hide(self.covered, self.hover, self.peeking, self.menu_open, self.receiving)
    }

    fn out_of_sight(&self) -> bool {
        out_of_sight(self.hidden, self.fullscreen, self.menu_open)
    }

    /// Slides the dock out of sight or back, as its state requires.
    fn apply_visibility(&mut self, gfx: &Gfx) -> Result<()> {
        let hide = self.should_hide();
        if hide == self.hidden {
            return Ok(());
        }
        // Closing a window may uncover the dock, then expose another
        // maximized window. Respect the same deadline on every hide path.
        if hide && !self.fullscreen && let Some(until) = self.linger_until {
            if let Some(left) = until.checked_duration_since(std::time::Instant::now()) {
                unsafe {
                    SetTimer(Some(self.hwnd), TIMER_AUTOHIDE, left.as_millis() as u32 + 1, None);
                }
                return Ok(());
            }
            self.linger_until = None;
        }
        self.hidden = hide;
        if self.fullscreen {
            // Already out of sight; set_fullscreen(false) shows the right state.
            return Ok(());
        }
        if hide {
            self.pause_refraction();
        }
        self.slide_stage(gfx, hide)?;
        if !hide {
            // After the slide is set going: starting may take a moment.
            self.resume_refraction(gfx);
        }
        if !hide {
            self.leave_near();
        }
        self.show_hint()?;
        if hide {
            self.hovered = None;
            self.label.frame.SetOpacity(0.0)?;
            // The window region clips what is drawn: shrinking it now would
            // cut the dock off mid-slide. Shrink once it is out of sight.
            self.sliding_out = true;
            unsafe {
                SetTimer(
                    Some(self.hwnd),
                    TIMER_SHRINK,
                    Motion::Dock.wait(SLIDE_OUT_MS as u64) + 40,
                    None,
                );
            }
        } else {
            self.sliding_out = false;
            self.update_region(self.hover);
        }
        Ok(())
    }

    /// Screen rectangle of the shelf at rest, to test what covers it.
    pub fn shelf_screen_rect(&self) -> RECT {
        let mut r = RECT::default();
        unsafe {
            let _ = GetWindowRect(self.hwnd, &mut r);
        }
        RECT {
            left: r.left + self.pill.0 as i32,
            top: r.top + self.pill_top as i32,
            right: r.left + self.pill.1 as i32,
            bottom: r.top + (self.pill_top + self.pill_h) as i32,
        }
    }

    fn update_label(&mut self, gfx: &Gfx) -> Result<()> {
        let pulled = self.removing.as_ref().and_then(|k| self.items.iter().find(|i| &i.key == k));
        let Some(item) = pulled.or_else(|| self.hovered.and_then(|i| self.items.get(i))) else {
            return self.label.frame.SetOpacity(0.0);
        };
        let Some(v) = self.visuals.get(&item.key) else {
            return Ok(());
        };
        let text = match item.kind {
            Kind::Recent if pulled.is_some() => self.lang.t("forget").to_string(),
            _ if pulled.is_some() => self.lang.t("unpin").to_string(),
            Kind::Start => self.lang.t("start").to_string(),
            Kind::Trash => self.lang.t("trash").to_string(),
            _ => item
                .app
                .as_ref()
                .map(|a| a.name.clone())
                .unwrap_or_default(),
        };
        let s = self.scale;
        let format = gfx.text_format(&self.font, 12.5, DWRITE_FONT_WEIGHT_MEDIUM)?;
        let block = gfx.layout(&text, &format, LABEL_HEIGHT)?;
        let (w, h) = (
            ((block.width + 20.0) * s).round(),
            (LABEL_HEIGHT * s).round(),
        );
        let surface = gfx.surface(w, h)?;
        let color = self.text;
        gfx.draw(&surface, s, |ctx| {
            gfx::draw_text(ctx, &block, 10.0, 0.0, color)
        })?;
        self.label_text
            .SetBrush(&gfx.compositor.CreateSurfaceBrushWithSurface(&surface)?)?;
        self.label.frame.SetSize(v2(w, h))?;
        // Follow the hovered icon as it grows, on the compositor.
        let anim = gfx.compositor.CreateExpressionAnimationWithExpression(&HSTRING::from(format!(
            "Vector3(Clamp(item.Offset.X + item.Size.X / 2 - {half}, 4, {max}), item.Offset.Y - {gap} - {h}, 0)",
            half = w / 2.0,
            max = self.win_w - w - 4.0,
            gap = (LABEL_GAP * s).round(),
        )))?;
        anim.SetReferenceParameter(h!("item"), &v.container)?;
        self.label.frame.StartAnimation(h!("Offset"), &anim)?;
        self.label.frame.SetOpacity(1.0)
    }

    /// Shows the attention dot on these items (by key), and bounces the
    /// ones that just asked, like the macOS dock.
    pub fn set_attention(&mut self, gfx: &Gfx, keys: &std::collections::HashSet<String>) {
        let fresh: Vec<usize> = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, i)| keys.contains(&i.key) && !self.attention.contains(&i.key))
            .map(|(n, _)| n)
            .collect();
        for item in &self.items {
            if let Some(v) = self.visuals.get(&item.key) {
                let _ = v.badge.SetOpacity(if keys.contains(&item.key) { 1.0 } else { 0.0 });
            }
        }
        self.attention = keys.clone();
        let _ = self.show_hint();
        if !fresh.is_empty() && self.hidden && !self.fullscreen {
            if let Err(e) = self.nudge_hint(gfx) {
                crate::log!("dock hint: {e}");
            }
            // Repeat the pulse while an app still needs attention.
            unsafe {
                SetTimer(Some(self.hwnd), TIMER_NUDGE, NUDGE_EVERY_MS, None);
            }
        }
        for n in fresh {
            let _ = self.bounce(gfx, n);
        }
    }

    /// While the dock is hidden, swell the hint and pulse it twice for a
    /// pending notification. Leave it bright between pulses so the
    /// compositor can idle.
    fn nudge_hint(&self, gfx: &Gfx) -> Result<()> {
        let Some(hint) = &self.hint else {
            return Ok(());
        };
        let c = &gfx.compositor;
        let size = hint.Size()?;
        hint.SetCenterPoint(windows_numerics::Vector3 {
            X: size.X / 2.0,
            Y: size.Y / 2.0,
            Z: 0.0,
        })?;
        let ms = |ms: i64| Motion::Icons.span(ms);
        let ease = gfx.ease()?;
        let jelly = c.CreateVector3KeyFrameAnimation()?;
        // Scale up briefly, then settle back to the original size.
        for (t, x, y) in [
            (0.2, 1.16, 1.35),
            (0.45, 0.95, 0.9),
            (0.7, 1.03, 1.05),
            (1.0, 1.0, 1.0),
        ] {
            jelly.InsertKeyFrameWithEasingFunction(
                t,
                windows_numerics::Vector3 { X: x, Y: y, Z: 1.0 },
                &ease,
            )?;
        }
        jelly.SetDuration(ms(800))?;
        hint.StartAnimation(h!("Scale"), &jelly)?;
        let pulse = c.CreateScalarKeyFrameAnimation()?;
        for (t, o) in [(0.0, 1.0), (0.25, 0.5), (0.5, 1.0), (0.75, 0.5), (1.0, 1.0)] {
            pulse.InsertKeyFrameWithEasingFunction(t, o, &ease)?;
        }
        pulse.SetDuration(ms(1600))?;
        hint.StartAnimation(h!("Opacity"), &pulse)?;
        Ok(())
    }

    /// Shows each item's overlay icon (an unread count) and progress, by
    /// key; items not listed show none.
    pub fn set_badges(
        &mut self,
        gfx: &Gfx,
        overlays: &HashMap<String, (u32, Vec<u8>)>,
        progress: &HashMap<String, (u32, f32)>,
    ) {
        for item in &self.items {
            let Some(v) = self.visuals.get_mut(&item.key) else {
                continue;
            };
            match overlays.get(&item.key) {
                Some((size, pixels)) if *size > 0 => {
                    let mut hasher = std::collections::hash_map::DefaultHasher::new();
                    std::hash::Hash::hash(pixels, &mut hasher);
                    let hash = std::hash::Hasher::finish(&hasher);
                    if v.overlay_shown != Some(hash)
                        && let Ok(brush) = overlay_brush(gfx, *size, pixels)
                    {
                        let _ = v.overlay.SetBrush(&brush);
                        v.overlay_shown = Some(hash);
                    }
                    let _ = v.overlay.SetOpacity(1.0);
                    // The app's own badge says it; no dot under it.
                    let _ = v.badge.SetOpacity(0.0);
                }
                _ => {
                    let _ = v.overlay.SetOpacity(0.0);
                }
            }
            match progress.get(&item.key) {
                Some(&(state, fraction)) => {
                    // TBPF: 1 indeterminate, 4 error, 8 paused.
                    let (color, fraction) = match state {
                        1 => (Color::rgba(10, 132, 255, 255), 1.0),
                        // Softer than Windows' red: an app can leave it
                        // set (a failed download) until it is looked at.
                        4 => (Color::rgba(255, 110, 100, 150), fraction),
                        8 => (Color::rgba(255, 214, 10, 255), fraction),
                        _ => (Color::rgba(10, 132, 255, 255), fraction),
                    };
                    let _ = v.progress_brush.SetColor(gfx::ui_color(color));
                    let _ = v.slot.InsertScalar(h!("P"), fraction.clamp(0.0, 1.0));
                    let _ = v.progress.SetOpacity(1.0);
                }
                None => {
                    let _ = v.progress.SetOpacity(0.0);
                }
            }
        }
    }

    /// The item a flight aims at.
    fn aimed(&self, aim: &Aim) -> Option<usize> {
        match aim {
            Aim::Window(w) => self.items.iter().position(|i| i.windows.contains(w)),
            Aim::Item(key) => self.items.iter().position(|i| &i.key == key),
        }
    }

    /// Where the icon of `window`'s item sits on screen (the minimize
    /// animation of its windows aims there).
    pub fn icon_screen_rect(&self, window: HWND) -> Option<RECT> {
        self.icon_screen_rect_at(&Aim::Window(window))
    }

    /// Where the icon a flight aims at sits on screen.
    pub fn icon_screen_rect_at(&self, aim: &Aim) -> Option<RECT> {
        let n = self.aimed(aim)?;
        let (l, t, r, b) = self.icon_rect(n)?;
        let mut w = RECT::default();
        unsafe {
            GetWindowRect(self.hwnd, &mut w).ok()?;
        }
        Some(RECT {
            left: w.left + l.round() as i32,
            top: w.top + t.round() as i32,
            right: w.left + r.round() as i32,
            bottom: w.top + b.round() as i32,
        })
    }

    /// Item `n`'s icon as shown (window pixels): magnified while the
    /// pointer is on the dock (a dock click, the usual way to open or
    /// minimize: aiming at the resting size made the genie land in a
    /// smaller box than the icon).
    fn icon_rect(&self, n: usize) -> Option<(f32, f32, f32, f32)> {
        let &(l, r) = self.slots.get(n)?;
        let amount = if self.hover && !self.out_of_sight() { self.amount } else { 0.0 };
        let left = dock_layout::warp(l, self.pointer_x, amount, self.radius);
        let right = dock_layout::warp(r, self.pointer_x, amount, self.radius);
        let bottom = self.pill_top + self.padding + self.icon;
        Some((left, bottom - (right - left), right, bottom))
    }

    /// A dock click opens a minimized window: its icon braces itself (the
    /// window comes out of it once captured, 20 to 50 ms later).
    pub fn brace(&self, gfx: &Gfx, aim: &Aim) -> Result<()> {
        let Some(v) = self
            .aimed(aim)
            .and_then(|n| self.visuals.get(&self.items[n].key))
        else {
            return Ok(());
        };
        let c = &gfx.compositor;
        let s = crate::fly::time_scale();
        let squash = c.CreateVector3KeyFrameAnimation()?;
        squash.InsertKeyFrameWithEasingFunction(1.0, v3xy(BRACED.0, BRACED.1), &gfx.ease()?)?;
        squash.SetDuration(flight_span(BRACE_MS * s))?;
        v.art.StartAnimation(h!("Scale"), &squash)
    }

    /// A window's flight meets this dock: it pours into `window`'s icon
    /// (`head`: its head reaches the icon, `end`: the last of it is in) or
    /// comes out of it (`opening`, from now). The icon swells as it
    /// drinks, squashes as the last drop lands and wobbles back like
    /// jelly, and the icons beside it bob in turn. Set going now, delayed
    /// to the flight's moments: the compositor keeps them together.
    pub fn splash(
        &mut self,
        gfx: &Gfx,
        aim: &Aim,
        head: std::time::Duration,
        end: std::time::Duration,
        opening: bool,
    ) -> Result<()> {
        let Some(n) = self.aimed(aim) else {
            return Ok(());
        };
        let Some(v) = self.visuals.get(&self.items[n].key) else {
            return Ok(());
        };
        let c = &gfx.compositor;
        let s = crate::fly::time_scale();
        let ease = gfx.ease()?;
        let head_ms = head.as_secs_f32() * 1000.0;
        let end_ms = end.as_secs_f32() * 1000.0;
        let beats = jelly_beats(head_ms, end_ms, opening, s);
        let (start, total) = (beats[0].0, beats[beats.len() - 1].0 - beats[0].0);
        let jelly = c.CreateVector3KeyFrameAnimation()?;
        jelly.InsertKeyFrame(0.0, v3xy(beats[0].1, beats[0].2))?;
        for &(t, x, y) in &beats[1..] {
            jelly.InsertKeyFrameWithEasingFunction((t - start) / total, v3xy(x, y), &ease)?;
        }
        jelly.SetDuration(flight_span(total))?;
        jelly.SetDelayTime(flight_span(start))?;
        v.art.StartAnimation(h!("Scale"), &jelly)?;

        // Neighbouring icons bob in sequence as the window lands or leaves.
        let impact = bob_impact(end_ms, opening, s);
        let icon = self.icon;
        for (m, item) in self.items.iter().enumerate() {
            let d = m.abs_diff(n);
            if d == 0 || d > BOB_REACH || !item.is_icon() {
                continue;
            }
            let Some(other) = self.visuals.get(&item.key) else {
                continue;
            };
            let lift = bob_lift(icon, d);
            let bob = c.CreateScalarKeyFrameAnimation()?;
            bob.InsertKeyFrameWithEasingFunction(BOB_PEAK, lift, &ease)?;
            bob.InsertKeyFrameWithEasingFunction(1.0, 0.0, &ease)?;
            bob.SetDuration(flight_span(BOB_MS * s))?;
            bob.SetDelayTime(flight_span(impact + BOB_STEP_MS * s * d as f32))?;
            other.art.StartAnimation(h!("Offset.Y"), &bob)?;
        }
        Ok(())
    }

    /// Restarts the launch bounce on an item.
    pub fn bounce(&self, gfx: &Gfx, index: usize) -> Result<()> {
        let Some(v) = self.items.get(index).and_then(|i| self.visuals.get(&i.key)) else {
            return Ok(());
        };
        let c = &gfx.compositor;
        let anim = c.CreateScalarKeyFrameAnimation()?;
        let h = -self.icon * 0.35;
        let ease = gfx.ease()?;
        for (t, y) in [
            (0.18, h),
            (0.36, 0.0),
            (0.54, h * 0.45),
            (0.72, 0.0),
            (0.86, h * 0.15),
            (1.0, 0.0),
        ] {
            anim.InsertKeyFrameWithEasingFunction(t, y, &ease)?;
        }
        anim.SetDuration(Motion::Icons.span(1_100))?;
        v.art.StartAnimation(h!("Offset.Y"), &anim)
    }

    /// Raise and dim the icon for `key` during a drag. Restore it on
    /// release.
    pub fn lift(&self, gfx: &Gfx, key: &str, on: bool) -> Result<()> {
        let Some(v) = self.visuals.get(key) else {
            return Ok(());
        };
        let c = &gfx.compositor;
        let ease = gfx.ease()?;
        let span = Motion::Icons.span(160);
        let rise = c.CreateScalarKeyFrameAnimation()?;
        rise.InsertKeyFrameWithEasingFunction(1.0, if on { -self.icon * 0.28 } else { 0.0 }, &ease)?;
        rise.SetDuration(span)?;
        v.art.StartAnimation(h!("Offset.Y"), &rise)?;
        let fade = c.CreateScalarKeyFrameAnimation()?;
        fade.InsertKeyFrameWithEasingFunction(1.0, if on { 0.7 } else { 1.0 }, &ease)?;
        fade.SetDuration(span)?;
        v.art.StartAnimation(h!("Opacity"), &fade)
    }

    /// A pinned icon held and pulled off the dock (`Some` key) or back
    /// onto it: it fades to a ghost and the label over it says "Remove
    /// from Dock", as on macOS.
    pub fn set_removing(&mut self, gfx: &Gfx, key: Option<&str>) -> Result<()> {
        if self.removing.as_deref() == key {
            return Ok(());
        }
        let was = std::mem::replace(&mut self.removing, key.map(str::to_string));
        let c = &gfx.compositor;
        let ease = gfx.ease()?;
        for (k, to) in [(was, 0.7), (self.removing.clone(), 0.3)] {
            if let Some(v) = k.and_then(|k| self.visuals.get(&k)) {
                let fade = c.CreateScalarKeyFrameAnimation()?;
                fade.InsertKeyFrameWithEasingFunction(1.0, to, &ease)?;
                fade.SetDuration(Motion::Icons.span(160))?;
                v.art.StartAnimation(h!("Opacity"), &fade)?;
            }
        }
        self.update_label(gfx)
    }

    /// Animate an icon dropped outside the dock. Its ghost rises and
    /// shrinks while a ring expands and fades. Call before removing the
    /// item.
    pub fn puff(&mut self, gfx: &Gfx, key: &str) -> Result<()> {
        let Some(i) = self.items.iter().position(|it| it.key == key) else {
            return Ok(());
        };
        let Some(&(l, r)) = self.slots.get(i) else {
            return Ok(());
        };
        self.departure = Some((key.to_string(), Departure::Unpin));
        // Where the held icon is: magnified under the pointer, raised.
        let size = self.icon * (1.0 + self.amount);
        let (cx, cy) = (
            (l + r) / 2.0,
            self.pill_top + self.pill_h - self.padding - size / 2.0 - self.icon * 0.28,
        );
        let c = &gfx.compositor;
        let d = (size * 1.25).round();
        let stroke = (1.5 * self.scale).max(1.0);
        let ring = gfx.surface(d, d)?;
        gfx.draw(&ring, 1.0, |ctx| unsafe {
            let brush = ctx.CreateSolidColorBrush(&gfx::d2d_color(Color::rgba(255, 255, 255, 150)), None)?;
            let r = d / 2.0 - stroke;
            ctx.DrawEllipse(
                &D2D1_ELLIPSE {
                    point: v2(d / 2.0, d / 2.0),
                    radiusX: r,
                    radiusY: r,
                },
                &brush,
                stroke,
                None,
            );
            Ok(())
        })?;
        let v = gfx.sprite(&ring)?;
        v.SetOffset(v3(cx - d / 2.0, cy - d / 2.0))?;
        v.SetCenterPoint(v3(d / 2.0, d / 2.0))?;
        let ease = c.CreateCubicBezierEasingFunction(v2(0.2, 0.7), v2(0.3, 1.0))?;
        let span = Motion::Icons.span(PUFF_MS);
        let grow = c.CreateVector3KeyFrameAnimation()?;
        grow.InsertKeyFrame(0.0, v3s(0.55))?;
        grow.InsertKeyFrameWithEasingFunction(1.0, v3s(1.0), &ease)?;
        grow.SetDuration(span)?;
        v.StartAnimation(h!("Scale"), &grow)?;
        let fade = c.CreateScalarKeyFrameAnimation()?;
        fade.InsertKeyFrame(0.0, 0.0)?;
        fade.InsertKeyFrame(0.15, 0.6)?;
        fade.InsertKeyFrameWithEasingFunction(1.0, 0.0, &ease)?;
        fade.SetDuration(span)?;
        v.StartAnimation(h!("Opacity"), &fade)?;
        let cloud = c.CreateContainerVisual()?;
        cloud.Children()?.InsertAtTop(&v)?;
        self.layer.Children()?.InsertAtTop(&cloud)?;
        self.puffs.push(cloud);
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_PUFF, Motion::Icons.wait(PUFF_MS as u64 + 80), None);
        }
        Ok(())
    }

    pub fn forget_recent(&mut self, key: &str, dragged: bool) {
        self.departure = Some((key.to_owned(), Departure::Forget { dragged }));
        if dragged {
            self.linger(u64::from(Motion::Icons.wait(FORGET_MS as u64)) + 80);
        }
    }

    /// Lift a menu removal just clear of its neighbours before folding it
    /// away. A pulled icon already has a head start. In both cases begin
    /// at the animated size, height and opacity, even on a quick release.
    fn leave_recent(&mut self, gfx: &Gfx, v: &ItemVisual, key: &str, dragged: bool) -> Result<()> {
        let c = &gfx.compositor;
        let lift = c.CreateCubicBezierEasingFunction(v2(0.18, 0.65), v2(0.32, 1.0))?;
        let exit = c.CreateCubicBezierEasingFunction(v2(0.38, 0.0), v2(0.62, 1.0))?;
        let span = Motion::Icons.span(FORGET_MS);
        // Keep the rise independent of the shrink. The slot itself still
        // follows the live magnification and retains its exact X position.
        let centre = c.CreateExpressionAnimationWithExpression(h!(
            "Vector3(this.Target.Size.X * 0.5, this.Target.Size.Y * 0.5, 0)"
        ))?;
        v.art.StartAnimation(h!("CenterPoint"), &centre)?;
        let rise = c.CreateScalarKeyFrameAnimation()?;
        let scale = c.CreateVector3KeyFrameAnimation()?;
        let fade = c.CreateScalarKeyFrameAnimation()?;
        if !dragged {
            scale.InsertKeyFrameWithEasingFunction(0.23, v3s(1.055), &lift)?;
        }
        scale.InsertKeyFrameWithEasingFunction(0.64, v3s(0.63), &exit)?;
        scale.InsertKeyFrameWithEasingFunction(1.0, v3s(0.06), &exit)?;
        rise.InsertKeyFrameWithEasingFunction(1.0, -self.icon * if dragged { 1.08 } else { 0.86 }, &lift)?;
        fade.InsertExpressionKeyFrame(0.30, h!("this.StartingValue"))?;
        fade.InsertKeyFrameWithEasingFunction(1.0, 0.0, &exit)?;
        rise.SetDuration(span)?;
        scale.SetDuration(span)?;
        fade.SetDuration(span)?;
        let layer = self.layer.Children()?;
        layer.Remove(&v.container)?;
        layer.InsertAtTop(&v.container)?;
        v.art.StartAnimation(h!("Offset.Y"), &rise)?;
        v.art.StartAnimation(h!("Scale"), &scale)?;
        v.art.StartAnimation(h!("Opacity"), &fade)?;

        if let Some(i) = self.items.iter().position(|it| it.key == key)
            && let Some(&(l, r)) = self.slots.get(i)
        {
            // The removal label fades out over 120 ms after a drag. Its
            // translated text can be considerably wider than the icon.
            let label = if dragged { self.label.frame.Size()?.X } else { 0.0 };
            let margin = self.reach() + self.halo + ((label - (r - l)) / 2.0).max(0.0);
            self.exit_regions.push(RECT {
                left: (self.pill.0 - self.halo).floor() as i32,
                top: (self.pill_top - self.halo).floor() as i32,
                right: (self.pill.1 + self.halo).ceil() as i32,
                bottom: self.win_h as i32,
            });
            self.exit_regions.push(RECT {
                left: (l - margin).floor() as i32,
                top: 0,
                right: (r + margin).ceil() as i32,
                bottom: self.win_h as i32,
            });
        }
        Ok(())
    }

    /// The pulled-off item leaving: its ghost shrinks away as it fades,
    /// rising a little more.
    fn vanish(&self, gfx: &Gfx, v: &ItemVisual) -> Result<()> {
        let c = &gfx.compositor;
        let ease = c.CreateCubicBezierEasingFunction(v2(0.4, 0.0), v2(0.6, 1.0))?;
        let span = Motion::Icons.span(VANISH_MS);
        let scale = c.CreateVector3KeyFrameAnimation()?;
        scale.InsertKeyFrameWithEasingFunction(1.0, v3s(0.3), &ease)?;
        scale.SetDuration(span)?;
        v.container.StartAnimation(h!("Scale"), &scale)?;
        let fade = c.CreateScalarKeyFrameAnimation()?;
        fade.InsertKeyFrameWithEasingFunction(1.0, 0.0, &ease)?;
        fade.SetDuration(span)?;
        v.container.StartAnimation(h!("Opacity"), &fade)?;
        let rise = c.CreateScalarKeyFrameAnimation()?;
        rise.InsertKeyFrameWithEasingFunction(1.0, -self.icon * 0.5, &ease)?;
        rise.SetDuration(span)?;
        v.art.StartAnimation(h!("Offset.Y"), &rise)
    }

    /// The pulled-off icon was let go: the label goes, the icon keeps its
    /// ghost's look as it leaves (or comes back if it stays, by `lift`).
    pub fn clear_removing(&mut self) -> Result<()> {
        self.removing = None;
        self.label.frame.SetOpacity(0.0)
    }

    /// Y threshold (window pixels) above which a dragged pin or recent app is
    /// marked for removal on drop.
    pub fn drag_off_line(&self) -> f32 {
        drag_off_threshold(self.pill_top, self.icon)
    }

    /// Whether a client-space pointer position lies outside the dock's hover
    /// region (used when a drag ends or cancels while the pointer is away).
    pub fn is_outside_hover(&self, x: i32, y: i32) -> bool {
        is_outside_hover(self.pill, self.pill_top, self.icon, self.amount, self.reach(), x, y)
    }

    /// Clamps drag coordinates into the shelf so pulling diagonally above or
    /// past the dock's ends keeps magnification and the removal label intact.
    pub fn drag_hover_point(&self, x: i32, y: i32) -> (i32, i32) {
        drag_hover_point(self.pill, self.pill_top, x, y)
    }

    /// Horizontal centre of `key`'s rest slot in window pixels.
    pub fn item_center_x(&self, key: &str) -> Option<i32> {
        let i = self.items.iter().position(|it| it.key == key)?;
        let &(l, r) = self.slots.get(i)?;
        Some(((l + r) / 2.0).round() as i32)
    }

    /// Debug builds: shows the hover state with the pointer over an item,
    /// without touching the real cursor (TASKLESS_DEMO_HOVER=<index>[,<x offset>]).
    #[cfg(debug_assertions)]
    pub fn demo_hover(&mut self, gfx: &Gfx, index: usize, offset: f32) -> Result<()> {
        let Some(&(l, r)) = self.slots.get(index) else {
            return Ok(());
        };
        self.demo = true;
        let y = (self.pill_top + self.pill_h / 2.0) as i32;
        // Enter over the previous item first, so the move to the target
        // goes through the same path as a real pointer crossing icons.
        if let Some(&(pl, pr)) = index.checked_sub(1).and_then(|p| self.slots.get(p)) {
            self.on_mouse_move(gfx, ((pl + pr) / 2.0) as i32, y)?;
        }
        let x = ((l + r) / 2.0 + offset * self.icon) as i32;
        self.on_mouse_move(gfx, x, y)
    }
}

/// A brush showing an overlay icon's pixels (premultiplied BGRA).
fn overlay_brush(gfx: &Gfx, size: u32, pixels: &[u8]) -> Result<CompositionSurfaceBrush> {
    let bitmap = gfx.bitmap_bgra(pixels, size, size)?;
    let surface = gfx.surface(size as f32, size as f32)?;
    gfx.draw(&surface, 1.0, |ctx| {
        unsafe {
            ctx.DrawBitmap(
                &bitmap,
                None,
                1.0,
                D2D1_INTERPOLATION_MODE_LINEAR,
                None,
                None,
            )
        };
        Ok(())
    })?;
    let brush = gfx.compositor.CreateSurfaceBrushWithSurface(&surface)?;
    brush.SetStretch(CompositionStretch::Fill)?;
    Ok(brush)
}

/// An icon about to let a window out: its scale, and how long it takes to
/// squash so.
pub(crate) const BRACED: (f32, f32) = (1.16, 0.8);
pub(crate) const BRACE_MS: f32 = 90.0;

/// An icon's scale as a window pours into it (`head`: its head reaches the
/// icon, `end`: the last of it is in) or leaves it: (ms from the flight's
/// start, x, y). `s` stretches the time. Also played by the first run's
/// picture, as the bob below.
pub(crate) fn jelly_beats(head: f32, end: f32, opening: bool, s: f32) -> Vec<(f32, f32, f32)> {
    if opening {
        // Braced at the click; recoils as the window leaves it.
        vec![
            (0.0, BRACED.0, BRACED.1),
            (70.0 * s, 0.86, 1.16),
            (190.0 * s, 1.06, 0.95),
            (310.0 * s, 0.98, 1.02),
            (430.0 * s, 1.0, 1.0),
        ]
    } else {
        vec![
            (head, 1.0, 1.0),
            (end, 1.14, 1.14),
            (end + 70.0 * s, 1.26, 0.78),
            (end + 190.0 * s, 0.9, 1.12),
            (end + 320.0 * s, 1.05, 0.96),
            (end + 450.0 * s, 0.98, 1.02),
            (end + 600.0 * s, 1.0, 1.0),
        ]
    }
}

/// The icons beside it bob, up to this many items away, each this much
/// after the one before, over BOB_MS, highest at BOB_PEAK of it.
pub(crate) const BOB_REACH: usize = 3;
pub(crate) const BOB_STEP_MS: f32 = 55.0;
pub(crate) const BOB_MS: f32 = 300.0;
pub(crate) const BOB_PEAK: f32 = 0.35;

/// When the bob starts (ms from the flight's start).
pub(crate) fn bob_impact(end: f32, opening: bool, s: f32) -> f32 {
    if opening { 30.0 * s } else { end }
}

/// How high the icon `d` items away goes.
pub(crate) fn bob_lift(icon: f32, d: usize) -> f32 {
    -icon * 0.09 * (1.0 - d as f32 / 4.0)
}

/// A scale vector.
fn v3xy(x: f32, y: f32) -> windows_numerics::Vector3 {
    windows_numerics::Vector3 { X: x, Y: y, Z: 1.0 }
}

/// A length or a delay (ms) that goes with a window's flight.
fn flight_span(ms: f32) -> windows::Foundation::TimeSpan {
    Motion::Windows.length(std::time::Duration::from_secs_f32(ms.max(0.0) / 1000.0))
}

fn v3s(s: f32) -> windows_numerics::Vector3 {
    windows_numerics::Vector3 { X: s, Y: s, Z: 1.0 }
}

/// The hint's opacity while the pointer is away (1 when it comes near).
const HINT_REST: f32 = 0.35;
/// How long the hint takes to draw itself away as the dock comes up (the
/// dock slides in over SLIDE_IN_MS).
const HINT_TUCK_MS: i64 = 300;

/// The hidden dock's hint: a thin white bar with a faint dark outline, so it
/// reads on light and dark windows alike without drawing attention.
fn make_hint(gfx: &Gfx, scale: f32) -> Result<ShapeVisual> {
    let c = &gfx.compositor;
    let (l, t, r, b) = dock_layout::hint_rect(0.0, 0.0, scale);
    let (w, h) = (r - l, b - t);
    let geometry = c.CreateRoundedRectangleGeometry()?;
    geometry.SetSize(v2(w, h))?;
    geometry.SetCornerRadius(v2(h / 2.0, h / 2.0))?;
    geometry.SetOffset(v2(1.0, 1.0))?;
    let shape = c.CreateSpriteShapeWithGeometry(&geometry)?;
    shape.SetFillBrush(
        &c.CreateColorBrushWithColor(gfx::ui_color(Color::rgba(255, 255, 255, 120)))?,
    )?;
    shape.SetStrokeBrush(&c.CreateColorBrushWithColor(gfx::ui_color(Color::rgba(0, 0, 0, 55)))?)?;
    shape.SetStrokeThickness(1.0)?;
    let visual = c.CreateShapeVisual()?;
    visual.SetSize(v2(w + 2.0, h + 2.0))?;
    visual.Shapes()?.Append(&shape)?;
    visual.SetOpacity(0.0)?;
    Ok(visual)
}

/// The Start button glyph: four soft squares in the accent blue.
pub(crate) fn draw_start_logo(ctx: &ID2D1DeviceContext, px: f32) -> Result<()> {
    // About the visual size of an app icon, which fills most of its square.
    let pad = px * 0.1;
    let gap = px * 0.035;
    let cell = (px - pad * 2.0 - gap) / 2.0;
    for (cx, cy) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
        let r = gfx::rect(pad + cx * (cell + gap), pad + cy * (cell + gap), cell, cell);
        let shade = if cy == 0.0 {
            Color::rgba(64, 170, 255, 255)
        } else {
            Color::rgba(20, 120, 230, 255)
        };
        gfx::fill_rounded(ctx, r, px * 0.03, shade)?;
    }
    Ok(())
}

fn should_hide(
    covered: bool,
    hover: bool,
    peeking: bool,
    menu_open: bool,
    receiving: bool,
) -> bool {
    covered && !hover && !peeking && !menu_open && !receiving
}

fn out_of_sight(hidden: bool, fullscreen: bool, menu_open: bool) -> bool {
    if fullscreen { !menu_open } else { hidden }
}

fn drag_off_threshold(pill_top: f32, icon: f32) -> f32 {
    pill_top - icon * 0.9
}

fn is_outside_hover(
    pill: (f32, f32),
    pill_top: f32,
    icon: f32,
    amount: f32,
    reach: f32,
    x: i32,
    y: i32,
) -> bool {
    let (xf, yf) = (x as f32, y as f32);
    yf < pill_top - icon * amount - 4.0 || xf < pill.0 - reach || xf > pill.1 + reach
}

fn drag_hover_point(pill: (f32, f32), pill_top: f32, x: i32, y: i32) -> (i32, i32) {
    let hx = if pill.1 > pill.0 {
        x.clamp(pill.0.ceil() as i32, pill.1.floor() as i32)
    } else {
        x
    };
    (hx, y.max(pill_top as i32))
}

fn reconcile_removing_on_items(removing: &mut Option<String>, items: &[Item]) -> bool {
    if removing
        .as_ref()
        .is_some_and(|k| !items.iter().any(|i| &i.key == k))
    {
        *removing = None;
        true
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fullscreen_visibility_tracks_menu_without_corrupting_desktop_state() {
        // Uncovered desktop dock: visible at rest, hidden during full screen,
        // shown again while Start/menu holds it open, then back to visible
        // when full screen ends.
        let hidden = should_hide(false, false, false, false, false);
        assert!(!hidden);
        assert!(!out_of_sight(hidden, false, false));
        assert!(out_of_sight(hidden, true, false));
        assert!(!out_of_sight(hidden, true, true));
        assert!(out_of_sight(hidden, true, false));
        assert!(!out_of_sight(hidden, false, false));
    }

    #[test]
    fn covered_dock_stays_hidden_after_fullscreen_ends() {
        let hidden = should_hide(true, false, false, false, false);
        assert!(hidden);
        assert!(!out_of_sight(hidden, true, true));
        assert!(out_of_sight(hidden, true, false));
        assert!(out_of_sight(hidden, false, false));
    }

    #[test]
    fn drag_hover_point_clamps_diagonals_into_shelf_bounds() {
        let pill = (400.0, 900.0);
        let pill_top = 82.0;
        // Pulled straight above the dock window (y < 0).
        assert_eq!(drag_hover_point(pill, pill_top, 650, -140), (650, 82));
        // Pulled diagonally past the right and left ends.
        assert_eq!(drag_hover_point(pill, pill_top, 1200, -60), (900, 82));
        assert_eq!(drag_hover_point(pill, pill_top, 100, 10), (400, 82));
        // Inside the shelf remains untouched.
        assert_eq!(drag_hover_point(pill, pill_top, 520, 110), (520, 110));
    }

    #[test]
    fn outside_hover_detects_pointer_pulled_above_dock_or_past_ends() {
        let (pill, pill_top, icon, amount, reach) = ((400.0, 900.0), 82.0, 60.0, 0.45, 48.0);
        // Inside the shelf.
        assert!(!is_outside_hover(pill, pill_top, icon, amount, reach, 650, 100));
        // Pulled past the remove threshold (and above the dock window).
        let off_y = (drag_off_threshold(pill_top, icon) - 1.0) as i32;
        assert!(is_outside_hover(pill, pill_top, icon, amount, reach, 650, off_y));
        assert!(is_outside_hover(pill, pill_top, icon, amount, reach, 650, -120));
        // Past horizontal reach.
        assert!(is_outside_hover(pill, pill_top, icon, amount, reach, 340, 100));
        assert!(is_outside_hover(pill, pill_top, icon, amount, reach, 960, 100));
    }

    #[test]
    fn reconcile_removing_clears_only_when_item_disappears() {
        let item = |kind, key: &str| Item {
            kind,
            pin: None,
            key: key.into(),
            app: None,
            windows: Vec::new(),
            active: false,
        };
        let items = vec![
            item(Kind::Start, "start"),
            item(Kind::Recent, "recent:app-a"),
        ];
        let mut removing = Some("recent:app-a".to_string());
        assert!(!reconcile_removing_on_items(&mut removing, &items));
        assert_eq!(removing.as_deref(), Some("recent:app-a"));

        let reduced = vec![item(Kind::Start, "start")];
        assert!(reconcile_removing_on_items(&mut removing, &reduced));
        assert!(removing.is_none());
    }
}
