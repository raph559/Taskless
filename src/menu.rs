//! Context menus drawn in the dock's glass style, replacing the native Win32
//! menus.
//!
//! A menu is a small top-level window. It takes the focus while open, like
//! a native menu, so clicking anywhere else deactivates and closes it, and
//! the keyboard works (arrows, Enter, Escape). The panel is the dock's
//! glass, darker, with the dock's and the bar capsules' rim of light and a
//! soft shadow; each row has an icon; the highlight is the bar's: a pill
//! of the text's color that grows in, glides between rows and shrinks as
//! it goes.

use crate::config::{Color, Config};
use crate::motion::Motion;
use crate::gfx::{self, Edge, Gfx, Glass, TextBlock, v2, v3};
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT_NORMAL;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

/// A menu entry. `id` 0 is a separator.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: u32,
    pub label: String,
    /// Optional keyboard shortcut drawn muted and right-aligned.
    pub shortcut: Option<String>,
    /// A Segoe Fluent Icons glyph shown before the label.
    pub icon: Option<char>,
    /// Or an image there instead: side, premultiplied BGRA pixels.
    pub image: Option<(u32, Vec<u8>)>,
}

impl Item {
    pub fn new(id: u32, label: &str) -> Self {
        Self {
            id,
            label: label.into(),
            shortcut: None,
            icon: None,
            image: None,
        }
    }

    pub fn with_shortcut(mut self, shortcut: &str) -> Self {
        self.shortcut = Some(shortcut.into());
        self
    }

    pub fn with_icon(mut self, glyph: char) -> Self {
        self.icon = Some(glyph);
        self
    }

    pub fn with_image(mut self, size: u32, pixels: Vec<u8>) -> Self {
        self.image = Some((size, pixels));
        self
    }

    pub fn separator() -> Self {
        Self {
            id: 0,
            label: String::new(),
            shortcut: None,
            icon: None,
            image: None,
        }
    }
}

/// Where the menu opens relative to its anchor point.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    /// Centred above the point (dock icons).
    Above,
    /// Left-aligned below the point (top bar).
    Below,
    /// Centred below the point (the tray arrow).
    BelowCentre,
}

/// How the entries are laid out.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Style {
    /// One row per entry: icon and label.
    List,
    /// A small grid of images without labels, like the hidden tray icons
    /// on Windows.
    Grid,
}

/// Side of a grid cell, and of its image (the bar's tray icon size), in
/// DIPs.
const CELL: f32 = 36.0;
const CELL_IMAGE: f32 = 16.0;
/// Padding around the grid.
const GRID_PAD: f32 = 8.0;
/// A dark neutral tint keeps white menu text legible over the frosted
/// backdrop regardless of the window underneath.
pub(crate) const TINT: Color = Color::rgba(14, 15, 20, 215);
/// A list row's highlight corner radius (a grid cell's is round).
const ROW_ROUND: f32 = 10.0;

/// Columns for a grid of `n` entries: near square, at least 3 wide (when
/// there are that many), at most 6.
pub fn grid_columns(n: usize) -> usize {
    let root = (n as f32).sqrt().ceil() as usize;
    root.clamp(3, 6).min(n.max(1))
}

/// What a key press did.
pub enum Key {
    Handled,
    Choose(u32),
    Close,
}

const ROW_H: f32 = 32.0;
const SEPARATOR_H: f32 = 11.0;
const PAD_Y: f32 = 6.0;
const INSET: f32 = 6.0;
const ICON_X: f32 = 14.0;
const TEXT_X: f32 = 42.0;
const SHORTCUT_GAP: f32 = 24.0;
const PAD_RIGHT: f32 = 20.0;
const MIN_W: f32 = 200.0;
const RADIUS: f32 = 14.0;
const GAP: f32 = 10.0;
/// Room around the panel for its shadow.
const SHADOW: f32 = 22.0;
/// Length of the closing fade, in ms.
pub const CLOSE_MS: i64 = 170;

pub struct Menu {
    pub hwnd: HWND,
    items: Vec<Item>,
    style: Style,
    /// Each entry's cell (left, top, width, height), in window pixels.
    cells: Vec<(f32, f32, f32, f32)>,
    columns: usize,
    hovered: Option<usize>,
    highlight: SpriteVisual,
    root: ContainerVisual,
    /// Panel bounds in window pixels (left, right).
    panel_x: (f32, f32),
    tracking: bool,
    /// The window that had the focus before the menu took it.
    pub previous: HWND,
    _target: DesktopWindowTarget,
    _panel: Glass,
}

/// Rows laid out top to bottom: (top, height) in DIPs from the panel top.
pub fn layout(items: &[Item]) -> Vec<(f32, f32)> {
    let mut y = PAD_Y;
    items
        .iter()
        .map(|i| {
            let h = if i.id == 0 { SEPARATOR_H } else { ROW_H };
            let row = (y, h);
            y += h;
            row
        })
        .collect()
}

/// The next selectable row from `from` in direction `step` (±1), wrapping.
pub fn next_row(items: &[Item], from: Option<usize>, step: isize) -> Option<usize> {
    let n = items.len() as isize;
    if n == 0 || items.iter().all(|i| i.id == 0) {
        return None;
    }
    let mut i = match from {
        Some(f) => f as isize,
        None if step > 0 => -1,
        None => n,
    };
    loop {
        i = (i + step).rem_euclid(n);
        if items[i as usize].id != 0 {
            return Some(i as usize);
        }
    }
}

/// The menus' panel, which the dock's window previews share: a soft shadow
/// around it, then the dock's glass, dark, with its rim of light. `size`:
/// the panel in pixels; `m`: the room around it for the shadow.
pub(crate) fn panel(
    gfx: &Gfx,
    root: &ContainerVisual,
    config: &Config,
    s: f32,
    size: (f32, f32),
    m: f32,
) -> Result<Glass> {
    let (pw, ph) = size;
    let (ww, wh) = (pw + 2.0 * m, ph + 2.0 * m);
    // A soft shadow, drawn once: stacked rounded rects fading outwards, a
    // little lower than the panel, as if lit from above.
    let shadow = gfx.surface(ww, wh)?;
    gfx.draw(&shadow, 1.0, |ctx| {
        let steps = 14;
        for i in 0..steps {
            let t = i as f32 / steps as f32;
            let grow = m * (1.0 - t);
            let a = (6.0 + 10.0 * t) as u8;
            let r = gfx::rect(m - grow, m - grow + 5.0 * s, pw + 2.0 * grow, ph + 2.0 * grow);
            gfx::fill_rounded(ctx, r, RADIUS * s + grow, Color::rgba(0, 0, 0, a))?;
        }
        Ok(())
    })?;
    root.Children()?.InsertAtTop(&gfx.sprite(&shadow)?)?;
    // The dock's glass, darker so white text reads on any window, with its
    // rim of light (the bar's capsules have the same).
    let highlight = config.theme.glass_highlight;
    let glass = Glass::new(gfx, RADIUS * s, TINT, highlight, Edge::None)?;
    glass.edge_light(gfx, RADIUS * s, s, highlight)?;
    glass.set_bounds(m, m, pw, ph)?;
    root.Children()?.InsertAtTop(&glass.frame)?;
    Ok(glass)
}

impl Menu {
    /// `focus`: takes the focus like a native menu (off for a preview).
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        gfx: &Gfx,
        class: PCWSTR,
        config: &Config,
        items: Vec<Item>,
        anchor: POINT,
        placement: Placement,
        style: Style,
        focus: bool,
    ) -> Result<Self> {
        let previous = unsafe { GetForegroundWindow() };
        let monitor = unsafe { MonitorFromPoint(anchor, MONITOR_DEFAULTTONEAREST) };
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

        // Measure the labels and optional shortcuts to size the panel.
        let format = gfx.text_format(&config.theme.font, 13.5, DWRITE_FONT_WEIGHT_NORMAL)?;
        let shortcut_format =
            gfx.text_format(&config.theme.font, 11.5, DWRITE_FONT_WEIGHT_NORMAL)?;
        let icon_format =
            gfx.text_format(&config.theme.icon_font, 14.0, DWRITE_FONT_WEIGHT_NORMAL)?;
        struct RowBlocks {
            label: TextBlock,
            icon: Option<TextBlock>,
            shortcut: Option<TextBlock>,
        }
        let blocks: Vec<Option<RowBlocks>> = items
            .iter()
            .map(|i| {
                if i.id == 0 {
                    return Ok(None);
                }
                let label = gfx.layout(&i.label, &format, ROW_H)?;
                let icon = match i.icon {
                    Some(g) => Some(gfx.layout(&g.to_string(), &icon_format, ROW_H)?),
                    None => None,
                };
                let shortcut = match &i.shortcut {
                    Some(sc) => Some(gfx.layout(sc, &shortcut_format, ROW_H)?),
                    None => None,
                };
                Ok(Some(RowBlocks { label, icon, shortcut }))
            })
            .collect::<Result<_>>()?;
        let row_widths: Vec<(f32, f32)> = blocks
            .iter()
            .flatten()
            .map(|b| (b.label.width, b.shortcut.as_ref().map_or(0.0, |s| s.width)))
            .collect();
        let rows_dip = layout(&items);
        let columns = grid_columns(items.len());
        let (w_dip, h_dip) = match style {
            Style::List => (
                list_width(&row_widths),
                rows_dip.last().map(|(t, h)| t + h).unwrap_or(0.0) + PAD_Y,
            ),
            Style::Grid => {
                let rows = items.len().div_ceil(columns);
                (
                    2.0 * GRID_PAD + columns as f32 * CELL,
                    2.0 * GRID_PAD + rows as f32 * CELL,
                )
            }
        };
        // Each entry's cell in DIPs from the panel's corner.
        let cells_dip: Vec<(f32, f32, f32, f32)> = match style {
            Style::List => rows_dip
                .iter()
                .map(|(t, h)| (INSET, *t, w_dip - 2.0 * INSET, *h))
                .collect(),
            Style::Grid => (0..items.len())
                .map(|i| {
                    let (c, r) = ((i % columns) as f32, (i / columns) as f32);
                    (GRID_PAD + c * CELL, GRID_PAD + r * CELL, CELL, CELL)
                })
                .collect(),
        };
        let (pw, ph, m) = (
            (w_dip * s).round(),
            (h_dip * s).round(),
            (SHADOW * s).round(),
        );

        // Panel position on screen, then the window around it with room for
        // the shadow.
        let (mut x, mut y) = match placement {
            Placement::Above => (
                anchor.x - (pw / 2.0) as i32,
                anchor.y - (GAP * s) as i32 - ph as i32,
            ),
            Placement::Below => (anchor.x, anchor.y + (6.0 * s) as i32),
            Placement::BelowCentre => (
                anchor.x - (pw / 2.0) as i32,
                anchor.y + (6.0 * s) as i32,
            ),
        };
        x = x.clamp(work.left + 6, (work.right - pw as i32 - 6).max(work.left));
        y = y.clamp(work.top + 6, (work.bottom - ph as i32 - 6).max(work.top));
        let window = RECT {
            left: x - m as i32,
            top: y - m as i32,
            right: x + (pw + m) as i32,
            bottom: y + (ph + m) as i32,
        };
        let hwnd = crate::win::create_menu_window(class, window)?;
        let (target, root) = gfx.target(hwnd)?;
        let c = &gfx.compositor;

        let panel = panel(gfx, &root, config, s, (pw, ph), m)?;

        // The bar's hover highlight: the text's color, faint.
        let highlight = c.CreateSpriteVisual()?;
        highlight.SetBrush(
            &c.CreateColorBrushWithColor(gfx::ui_color(config.theme.text.with_alpha(0.16)))?,
        )?;
        let (_, _, hw, hh) = cells_dip.first().copied().unwrap_or((0.0, 0.0, 0.0, 0.0));
        let round = match style {
            Style::Grid => hh / 2.0,
            Style::List => ROW_ROUND,
        };
        let geometry = c.CreateRoundedRectangleGeometry()?;
        geometry.SetCornerRadius(v2(round * s, round * s))?;
        gfx.bind(&geometry.cast()?, "Size", "frame.Size", &highlight.cast()?)?;
        highlight.SetClip(&c.CreateGeometricClipWithGeometry(&geometry)?)?;
        highlight.SetSize(v2(hw * s, hh * s))?;
        highlight.SetCenterPoint(v3(hw * s / 2.0, hh * s / 2.0))?;
        highlight.SetOpacity(0.0)?;
        highlight.SetScale(windows_numerics::Vector3 {
            X: crate::topbar::HOVER_FROM,
            Y: crate::topbar::HOVER_FROM,
            Z: 1.0,
        })?;
        gfx.implicit(
            &highlight.cast()?,
            &["Offset", "Opacity", "Scale"],
            Motion::Panels.ms(crate::topbar::HOVER_MS),
        )?;
        root.Children()?.InsertAtTop(&highlight)?;

        let images = items
            .iter()
            .map(|i| match &i.image {
                Some((size, px)) => gfx.bitmap_bgra(px, *size, *size).map(Some),
                None => Ok(None),
            })
            .collect::<Result<Vec<_>>>()?;
        let surface = gfx.surface(pw, ph)?;
        let text = config.theme.text;
        let soft = text.with_alpha(0.75);
        let muted = text.with_alpha(0.5);
        let separator = Color::rgba(255, 255, 255, 26);
        gfx.draw(&surface, s, |ctx| {
            if style == Style::Grid {
                for ((x, y, w, h), image) in cells_dip.iter().zip(&images) {
                    if let Some(image) = image {
                        let r = gfx::rect(
                            x + (w - CELL_IMAGE) / 2.0,
                            y + (h - CELL_IMAGE) / 2.0,
                            CELL_IMAGE,
                            CELL_IMAGE,
                        );
                        unsafe {
                            ctx.DrawBitmap(
                                image,
                                Some(&r),
                                1.0,
                                windows::Win32::Graphics::Direct2D::D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                                None,
                                None,
                            );
                        }
                    }
                }
                return Ok(());
            }
            for ((block, (top, height)), image) in blocks.iter().zip(&rows_dip).zip(&images) {
                match block {
                    Some(RowBlocks { label, icon, shortcut }) => {
                        if let Some(image) = image {
                            let size = 16.0;
                            unsafe {
                                ctx.DrawBitmap(
                                    image,
                                    Some(&gfx::rect(
                                        ICON_X - 1.0,
                                        top + (ROW_H - size) / 2.0,
                                        size,
                                        size,
                                    )),
                                    1.0,
                                    windows::Win32::Graphics::Direct2D::D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                                    None,
                                    None,
                                );
                            }
                        } else if let Some(icon) = icon {
                            gfx::draw_text(ctx, icon, ICON_X, *top, soft)?;
                        }
                        gfx::draw_text(ctx, label, TEXT_X, *top, text)?;
                        if let Some(sc) = shortcut {
                            let x = w_dip - PAD_RIGHT - sc.width;
                            gfx::draw_text(ctx, sc, x, *top, muted)?;
                        }
                    }
                    None => {
                        let y = top + height / 2.0;
                        gfx::fill_rounded(
                            ctx,
                            gfx::rect(INSET + 8.0, y - 0.5, w_dip - (INSET + 8.0) * 2.0, 1.0),
                            0.5,
                            separator,
                        )?;
                    }
                }
            }
            Ok(())
        })?;
        let content = gfx.sprite(&surface)?;
        content.SetOffset(v3(m, m))?;
        root.Children()?.InsertAtTop(&content)?;

        // Appear: fade in while growing slightly from the anchor side.
        let origin_y = if placement == Placement::Above {
            m + ph
        } else {
            m
        };
        root.SetCenterPoint(windows_numerics::Vector3 {
            X: m + pw / 2.0,
            Y: origin_y,
            Z: 0.0,
        })?;
        // Keep the scale and fade visible even at higher animation speeds.
        root.SetOpacity(0.0)?;
        root.SetScale(windows_numerics::Vector3 {
            X: 0.92,
            Y: 0.92,
            Z: 1.0,
        })?;
        let ease = gfx.ease()?;
        let fade = c.CreateScalarKeyFrameAnimation()?;
        fade.InsertKeyFrameWithEasingFunction(1.0, 1.0, &ease)?;
        fade.SetDuration(Motion::Panels.span(190))?;
        root.StartAnimation(h!("Opacity"), &fade)?;
        let grow = c.CreateVector3KeyFrameAnimation()?;
        grow.InsertKeyFrameWithEasingFunction(
            1.0,
            windows_numerics::Vector3 {
                X: 1.0,
                Y: 1.0,
                Z: 1.0,
            },
            &ease,
        )?;
        grow.SetDuration(Motion::Panels.span(250))?;
        root.StartAnimation(h!("Scale"), &grow)?;

        unsafe {
            if focus {
                let _ = ShowWindow(hwnd, SW_SHOW);
                // The right click was ours, so Windows lets the menu take
                // the focus.
                let _ = SetForegroundWindow(hwnd);
            } else {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
        }
        Ok(Self {
            hwnd,
            cells: cells_dip
                .iter()
                .map(|(x, y, w, h)| (m + x * s, m + y * s, w * s, h * s))
                .collect(),
            columns,
            style,
            items,
            hovered: None,
            highlight,
            root: root.clone(),
            panel_x: (m, m + pw),
            tracking: false,
            previous,
            _target: target,
            _panel: panel,
        })
    }

    fn row_at(&self, x: i32, y: i32) -> Option<usize> {
        let (x, y) = (x as f32, y as f32);
        if x < self.panel_x.0 || x >= self.panel_x.1 {
            return None;
        }
        // A list row spans the panel's width; its cell is inset for the
        // highlight, so only the height decides there.
        self.cells
            .iter()
            .position(|(l, t, w, h)| {
                y >= *t && y < t + h && (self.style == Style::List || (x >= *l && x < l + w))
            })
            .filter(|&i| self.items[i].id != 0)
    }

    fn set_hovered(&mut self, row: Option<usize>) -> Result<()> {
        if row == self.hovered {
            return Ok(());
        }
        let was_shown = self.hovered.is_some();
        self.hovered = row;
        let scale = |v: f32| windows_numerics::Vector3 { X: v, Y: v, Z: 1.0 };
        match row {
            Some(i) => {
                let target = v3(self.cells[i].0, self.cells[i].1);
                if was_shown {
                    self.highlight.SetOffset(target)?;
                } else {
                    // Appears in place, small, rather than gliding in from
                    // the last row; then grows and fades in.
                    let implicit = self.highlight.ImplicitAnimations()?;
                    self.highlight.SetImplicitAnimations(None)?;
                    self.highlight.SetOffset(target)?;
                    self.highlight.SetScale(scale(crate::topbar::HOVER_FROM))?;
                    self.highlight.SetImplicitAnimations(&implicit)?;
                }
                self.highlight.SetScale(scale(1.0))?;
                self.highlight.SetOpacity(1.0)
            }
            None => {
                // Fades and shrinks a little as it goes.
                self.highlight.SetScale(scale(crate::topbar::HOVER_TO))?;
                self.highlight.SetOpacity(0.0)
            }
        }
    }

    pub fn on_mouse_move(&mut self, x: i32, y: i32) -> Result<()> {
        if !self.tracking {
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
        // Over a separator or the padding, keep the last row lit, so moving
        // to a row in the next group glides instead of reappearing.
        match self.row_at(x, y) {
            Some(row) => self.set_hovered(Some(row)),
            None => Ok(()),
        }
    }

    pub fn on_mouse_leave(&mut self) -> Result<()> {
        self.tracking = false;
        self.set_hovered(None)
    }

    /// Screen anchor for a replacement `Placement::Below` menu, such as
    /// Explorer's "Show more options". Compensate for the window shadow
    /// and menu gap so both panels start at the same position.
    pub fn anchor_here(&self) -> POINT {
        let mut wr = RECT::default();
        let dpi = unsafe {
            let _ = GetWindowRect(self.hwnd, &mut wr);
            windows::Win32::UI::HiDpi::GetDpiForWindow(self.hwnd)
        };
        let s = dpi.max(96) as f32 / 96.0;
        let m = self.panel_x.0 as i32;
        POINT {
            x: wr.left + m,
            y: wr.top + m - (6.0 * s) as i32,
        }
    }

    pub fn panel_bottom(&self) -> i32 {
        let mut wr = RECT::default();
        unsafe {
            let _ = GetWindowRect(self.hwnd, &mut wr);
        }
        wr.bottom - self.panel_x.0 as i32
    }

    pub fn item_screen_rect(&self, id: u32) -> Option<RECT> {
        let i = self.items.iter().position(|it| it.id == id)?;
        let (x, y, w, h) = self.cells[i];
        let mut wr = RECT::default();
        unsafe {
            let _ = GetWindowRect(self.hwnd, &mut wr);
        }
        Some(RECT {
            left: wr.left + x as i32,
            top: wr.top + y as i32,
            right: wr.left + (x + w) as i32,
            bottom: wr.top + (y + h) as i32,
        })
    }

    /// The command under a click, if any.
    pub fn item_at(&self, x: i32, y: i32) -> Option<u32> {
        self.row_at(x, y).map(|i| self.items[i].id)
    }

    pub fn on_key(&mut self, vk: VIRTUAL_KEY) -> Result<Key> {
        Ok(match vk {
            VK_ESCAPE => Key::Close,
            VK_DOWN if self.style == Style::Grid => {
                let next = self.hovered.map_or(0, |i| (i + self.columns).min(self.items.len() - 1));
                self.set_hovered(Some(next))?;
                Key::Handled
            }
            VK_UP if self.style == Style::Grid => {
                let next = self.hovered.map_or(0, |i| i.saturating_sub(self.columns));
                self.set_hovered(Some(next))?;
                Key::Handled
            }
            VK_DOWN | VK_TAB | VK_RIGHT => {
                self.set_hovered(next_row(&self.items, self.hovered, 1))?;
                Key::Handled
            }
            VK_UP | VK_LEFT => {
                self.set_hovered(next_row(&self.items, self.hovered, -1))?;
                Key::Handled
            }
            VK_RETURN | VK_SPACE => match self.hovered {
                Some(i) => Key::Choose(self.items[i].id),
                None => Key::Handled,
            },
            _ => Key::Handled,
        })
    }

    /// Shows a row as hovered, for screenshots of the highlight (debug
    /// demo, `--menu-preview`).
    pub fn show_hover(&mut self, row: usize) -> Result<()> {
        self.set_hovered(Some(row))
    }

    /// Starts the closing animation (fade and shrink, the reverse of the
    /// entrance) and stops taking input; destroy the window once it ends.
    pub fn begin_close(&self, gfx: &Gfx) -> Result<()> {
        unsafe {
            let _ = windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(self.hwnd, false);
        }
        let c = &gfx.compositor;
        let ease = gfx.ease()?;
        let fade = c.CreateScalarKeyFrameAnimation()?;
        fade.InsertKeyFrameWithEasingFunction(1.0, 0.0, &ease)?;
        fade.SetDuration(Motion::Panels.span(CLOSE_MS))?;
        self.root.StartAnimation(h!("Opacity"), &fade)?;
        let shrink = c.CreateVector3KeyFrameAnimation()?;
        shrink.InsertKeyFrameWithEasingFunction(
            1.0,
            windows_numerics::Vector3 {
                X: 0.94,
                Y: 0.94,
                Z: 1.0,
            },
            &ease,
        )?;
        shrink.SetDuration(Motion::Panels.span(CLOSE_MS))?;
        self.root.StartAnimation(h!("Scale"), &shrink)
    }

    pub fn destroy(&self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

/// Panel width (DIPs) for list items given each row's `(label_w, shortcut_w)`.
fn list_width(rows: &[(f32, f32)]) -> f32 {
    let content = rows
        .iter()
        .map(|&(label, sc)| if sc > 0.0 { label + SHORTCUT_GAP + sc } else { label })
        .fold(0.0, f32::max);
    (TEXT_X + content + PAD_RIGHT).max(MIN_W).ceil()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_width_leaves_gap_for_shortcuts() {
        assert_eq!(list_width(&[(80.0, 0.0)]), MIN_W);
        assert_eq!(
            list_width(&[(100.0, 110.0), (160.0, 0.0)]),
            (TEXT_X + 100.0 + SHORTCUT_GAP + 110.0 + PAD_RIGHT).ceil()
        );
    }

    #[test]
    fn grids_stay_near_square() {
        assert_eq!(grid_columns(1), 1);
        assert_eq!(grid_columns(2), 2);
        assert_eq!(grid_columns(6), 3);
        assert_eq!(grid_columns(7), 3);
        assert_eq!(grid_columns(12), 4);
        assert_eq!(grid_columns(50), 6);
    }

    fn items() -> Vec<Item> {
        vec![
            Item::new(1, "Open"),
            Item::separator(),
            Item::new(2, "Keep"),
            Item::new(3, "Quit"),
        ]
    }

    #[test]
    fn rows_stack_with_thin_separators() {
        let rows = layout(&items());
        assert_eq!(rows[0], (PAD_Y, ROW_H));
        assert_eq!(rows[1], (PAD_Y + ROW_H, SEPARATOR_H));
        assert_eq!(rows[2].0, PAD_Y + ROW_H + SEPARATOR_H);
    }

    #[test]
    fn keyboard_skips_separators_and_wraps() {
        let items = items();
        assert_eq!(next_row(&items, None, 1), Some(0));
        assert_eq!(next_row(&items, Some(0), 1), Some(2));
        assert_eq!(next_row(&items, Some(3), 1), Some(0));
        assert_eq!(next_row(&items, None, -1), Some(3));
        assert_eq!(next_row(&items, Some(2), -1), Some(0));
        assert_eq!(next_row(&[Item::separator()], None, 1), None);
    }
}
