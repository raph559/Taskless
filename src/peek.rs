//! Dock previews for apps with at least two windows. Capture each window
//! when the pointer rests on its icon. After a short delay, the cards rise
//! in sequence. Hovering lifts a card and reveals its close button.
//! Clicking the card activates its window. Closing a card shrinks it away
//! and slides its neighbours into place.
//!
//! Stills from src/snapshot.rs let the compositor animate the cards with
//! rounded corners, shadows and a title capsule. The previews refresh when
//! opened.

use crate::config::{Color, Config};
use crate::gfx::{self, Edge, Gfx, Glass, TextBlock, v2, v3};
use crate::icon::IconImage;
use crate::snapshot::Snapshot;
use std::sync::atomic::{AtomicUsize, Ordering};
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

/// The box a window's still fits in (DIPs).
const MAX_W: f32 = 240.0;
const MAX_H: f32 = 150.0;
/// Between cards side by side, and between rows.
const GAP: f32 = 18.0;
const ROW_GAP: f32 = 16.0;
/// The title capsule under a card: its height, its distance from the
/// card, the room inside its ends, its least width.
const CAPSULE_H: f32 = 24.0;
const CAPSULE_GAP: f32 = 8.0;
const CAPSULE_PAD: f32 = 12.0;
const CAPSULE_MIN: f32 = 60.0;
/// Size and inset of the red close button in the card's top right corner.
const CLOSE: f32 = 14.0;
const CLOSE_INSET: f32 = 8.0;
/// A card's corner radius.
const RADIUS: f32 = 12.0;
/// Room around the cards for their shadows and their lift (DIPs).
const MARGIN: f32 = 26.0;
/// How far above the icon the cards' window ends (DIPs).
const ABOVE: f32 = 4.0;
/// A hovered card grows this much.
const LIFT: f32 = 1.04;
/// Animation durations in ms for the rise, stagger, dismissal and hover
/// lift.
const RISE_MS: i64 = 220;
const STAGGER_MS: i64 = 30;
pub const FADE_MS: i64 = 170;
const LIFT_MS: i64 = 160;
/// How long a card waits for its still before it shows without one.
pub const STILL_WAIT_MS: u32 = 350;

/// A rectangle: left, top, width, height.
pub type Box4 = (f32, f32, f32, f32);

/// Where one window's card goes, from the cards' window corner (DIPs).
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub thumb: Box4,
    pub capsule: Box4,
    pub close: Box4,
}

/// The cards' window size and the cards (DIPs).
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub w: f32,
    pub h: f32,
    pub cards: Vec<Place>,
}

/// A window's still size: its shape fitted in the box (the whole box for
/// an unknown shape).
pub fn fitted(source: (f32, f32)) -> (f32, f32) {
    let (sw, sh) = source;
    if sw <= 0.0 || sh <= 0.0 {
        return (MAX_W, MAX_H);
    }
    let scale = (MAX_W / sw).min(MAX_H / sh);
    (sw * scale, sh * scale)
}

/// Lays the cards out, `sources` being the windows' sizes (any unit) and
/// `titles` their titles' widths, in rows no wider than `max_w`, centred,
/// the capsules of a row on one line.
pub fn layout(sources: &[(f32, f32)], titles: &[f32], max_w: f32) -> Layout {
    let stills: Vec<(f32, f32)> = sources.iter().map(|&s| fitted(s)).collect();
    let capsules: Vec<f32> = stills
        .iter()
        .zip(titles.iter().chain(std::iter::repeat(&0.0)))
        .map(|(&(tw, _), &t)| (t + 2.0 * CAPSULE_PAD).clamp(CAPSULE_MIN, tw.max(CAPSULE_MIN)))
        .collect();
    let widths: Vec<f32> = stills
        .iter()
        .zip(&capsules)
        .map(|(&(tw, _), &c)| tw.max(c))
        .collect();
    // Rows: as many cards as fit.
    let room = (max_w - 2.0 * MARGIN).max(MAX_W);
    let mut rows: Vec<Vec<usize>> = vec![Vec::new()];
    let mut used = 0.0;
    for (i, &w) in widths.iter().enumerate() {
        let row = rows.last_mut().expect("a row");
        let need = if row.is_empty() { w } else { used + GAP + w };
        if !row.is_empty() && need > room {
            rows.push(vec![i]);
            used = w;
        } else {
            row.push(i);
            used = need;
        }
    }
    let row_w = |row: &Vec<usize>| {
        row.iter().map(|&i| widths[i]).sum::<f32>() + GAP * (row.len().max(1) - 1) as f32
    };
    let inner_w = rows.iter().map(row_w).fold(0.0, f32::max);
    let empty = Place {
        thumb: (0.0, 0.0, 0.0, 0.0),
        capsule: (0.0, 0.0, 0.0, 0.0),
        close: (0.0, 0.0, 0.0, 0.0),
    };
    let mut cards = vec![empty; stills.len()];
    let mut y = MARGIN;
    for row in &rows {
        let tallest = row.iter().map(|&i| stills[i].1).fold(0.0, f32::max);
        let mut x = MARGIN + (inner_w - row_w(row)) / 2.0;
        let base = y + tallest;
        for &i in row {
            let (tw, th) = stills[i];
            let centre = x + widths[i] / 2.0;
            let thumb = (centre - tw / 2.0, base - th, tw, th);
            let capsule = (
                centre - capsules[i] / 2.0,
                base + CAPSULE_GAP,
                capsules[i],
                CAPSULE_H,
            );
            let close = (
                thumb.0 + tw - CLOSE_INSET - CLOSE,
                thumb.1 + CLOSE_INSET,
                CLOSE,
                CLOSE,
            );
            cards[i] = Place {
                thumb,
                capsule,
                close,
            };
            x += widths[i] + GAP;
        }
        y = base + CAPSULE_GAP + CAPSULE_H + ROW_GAP;
    }
    Layout {
        w: 2.0 * MARGIN + inner_w,
        h: y - ROW_GAP + MARGIN,
        cards,
    }
}

fn inside(b: Box4, x: f32, y: f32) -> bool {
    x >= b.0 && x < b.0 + b.2 && y >= b.1 && y < b.1 + b.3
}

/// Keep the cards open while `p` is inside the triangle between the last
/// point on the icon (`from`) and the cards' bottom edge (`left` to
/// `right`). This allows diagonal movement across neighbouring icons.
pub fn on_the_way(from: (f32, f32), left: (f32, f32), right: (f32, f32), p: (f32, f32)) -> bool {
    let side = |a: (f32, f32), b: (f32, f32)| (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0);
    let (d1, d2, d3) = (side(from, left), side(left, right), side(right, from));
    let negative = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
    let positive = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
    !(negative && positive)
}

fn scaled(b: Box4, s: f32) -> Box4 {
    (b.0 * s, b.1 * s, b.2 * s, b.3 * s)
}

/// What a click on the cards is for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit {
    Window(HWND),
    Close(HWND),
}

struct Card {
    window: HWND,
    /// Its place in window pixels.
    place: Place,
    /// The card (shadow, still, rim) and its capsule, moving together.
    body: ContainerVisual,
    still: SpriteVisual,
    /// The close button, shown while the card is hovered, and the shade
    /// that darkens it while the pointer is on it.
    badge: ContainerVisual,
    close_shade: SpriteVisual,
    snapshot: Option<Snapshot>,
    /// Its still has come.
    ready: bool,
    shown: bool,
    closing: bool,
    _capsule: Glass,
}

pub struct Peek {
    pub hwnd: HWND,
    /// The dock, and the item, it previews.
    pub dock: usize,
    pub key: String,
    /// Its stills' messages carry this, to tell them from an earlier
    /// opening's.
    generation: usize,
    cards: Vec<Card>,
    hovered: Option<usize>,
    close_hovered: Option<usize>,
    root: ContainerVisual,
    scale: f32,
    /// The app's icon, for a card whose still did not come.
    icon: Option<IconImage>,
    tracking: bool,
    /// Shown (the pause is over).
    pub revealed: bool,
    /// When it was made, to log how long its stills took.
    made: std::time::Instant,
    _target: DesktopWindowTarget,
}

static GENERATION: AtomicUsize = AtomicUsize::new(1);

/// A title on one line, cut with an ellipsis at `max_w`.
fn title(gfx: &Gfx, text: &str, format: &IDWriteTextFormat, max_w: f32) -> Result<TextBlock> {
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
        Ok(TextBlock {
            layout,
            width: max_w,
        })
    }
}

/// The windows' shapes: their visible frame, or a minimized one's
/// restored place.
fn shapes(windows: &[HWND]) -> Vec<(f32, f32)> {
    windows
        .iter()
        .map(|w| {
            let r = if unsafe { IsIconic(*w) }.as_bool() {
                crate::fly::place_before_minimize(*w)
            } else {
                let mut r = RECT::default();
                unsafe {
                    DwmGetWindowAttribute(
                        *w,
                        DWMWA_EXTENDED_FRAME_BOUNDS,
                        (&mut r as *mut RECT).cast(),
                        size_of::<RECT>() as u32,
                    )
                }
                .ok()
                .map(|_| r)
            };
            r.map_or((0.0, 0.0), |r| {
                ((r.right - r.left) as f32, (r.bottom - r.top) as f32)
            })
        })
        .collect()
}

impl Peek {
    /// Opens the cards of `windows` (each with its title) above `anchor`,
    /// the icon's top centre on screen. Their stills come as `message`
    /// posts to `notify` (see `on_still`). `icon`: the app's icon.
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        gfx: &Gfx,
        class: PCWSTR,
        config: &Config,
        dock: usize,
        key: String,
        windows: Vec<(HWND, String)>,
        icon: Option<IconImage>,
        anchor: POINT,
        notify: HWND,
        message: u32,
    ) -> Result<Self> {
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
        let screen = info.rcMonitor;

        let format = gfx.text_format(&config.theme.font, 12.0, DWRITE_FONT_WEIGHT_MEDIUM)?;
        let measured: Vec<f32> = windows
            .iter()
            .map(|(_, t)| gfx.layout(t, &format, CAPSULE_H).map(|b| b.width))
            .collect::<Result<_>>()?;
        let hwnds: Vec<HWND> = windows.iter().map(|(w, _)| *w).collect();
        let lay = layout(
            &shapes(&hwnds),
            &measured,
            (screen.right - screen.left) as f32 / s,
        );
        let (ww, wh) = ((lay.w * s).round(), (lay.h * s).round());
        let x = (anchor.x - (ww / 2.0) as i32)
            .clamp(screen.left, (screen.right - ww as i32).max(screen.left));
        let y = (anchor.y - (ABOVE * s) as i32 - wh as i32).max(screen.top);
        let rect = RECT {
            left: x,
            top: y,
            right: x + ww as i32,
            bottom: y + wh as i32,
        };
        let hwnd = crate::win::create_peek_window(class, rect)?;
        let (target, root) = gfx.target(hwnd)?;
        let c = &gfx.compositor;
        let text = config.theme.text;
        let highlight = config.theme.glass_highlight;
        let generation = GENERATION.fetch_add(1, Ordering::Relaxed);

        let mut cards = Vec::new();
        for (i, ((window, name), place)) in windows.iter().zip(&lay.cards).enumerate() {
            let place = Place {
                thumb: scaled(place.thumb, s),
                capsule: scaled(place.capsule, s),
                close: scaled(place.close, s),
            };
            let (tx, ty, tw, th) = place.thumb;
            let body = c.CreateContainerVisual()?;
            body.SetSize(v2(ww, wh))?;
            // Grows and lifts from the middle of its bottom edge.
            body.SetCenterPoint(v3(tx + tw / 2.0, ty + th))?;
            body.SetOpacity(0.0)?;
            root.Children()?.InsertAtTop(&body)?;

            // A soft shadow, a little lower, as if lit from above.
            let spread = (14.0 * s).round();
            let radius = RADIUS * s;
            let shadow = gfx.surface(tw + 2.0 * spread, th + 2.0 * spread)?;
            gfx.draw(&shadow, 1.0, |ctx| {
                let steps = 12;
                for k in 0..steps {
                    let t = k as f32 / steps as f32;
                    let grow = spread * (1.0 - t);
                    let a = (5.0 + 9.0 * t) as u8;
                    let r = gfx::rect(
                        spread - grow,
                        spread - grow,
                        tw + 2.0 * grow,
                        th + 2.0 * grow,
                    );
                    gfx::fill_rounded(ctx, r, radius + grow, Color::rgba(0, 0, 0, a))?;
                }
                Ok(())
            })?;
            let shadow_v = gfx.sprite(&shadow)?;
            shadow_v.SetOffset(v3(tx - spread, ty - spread + 4.0 * s))?;
            body.Children()?.InsertAtTop(&shadow_v)?;

            // The still, rounded by a mask (a clip's edge is not smoothed);
            // a dark card until it comes.
            let still = c.CreateSpriteVisual()?;
            still.SetOffset(v3(tx, ty))?;
            still.SetSize(v2(tw, th))?;
            body.Children()?.InsertAtTop(&still)?;
            // A fine rim of light around it.
            let rim = c.CreateShapeVisual()?;
            rim.SetOffset(v3(tx, ty))?;
            rim.SetSize(v2(tw, th))?;
            let geometry = c.CreateRoundedRectangleGeometry()?;
            geometry.SetSize(v2(tw - 1.0, th - 1.0))?;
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
            rim.Shapes()?.Append(&shape)?;
            body.Children()?.InsertAtTop(&rim)?;

            // The title capsule: the menus' glass, a pill.
            let (cx, cy, cw, ch) = place.capsule;
            let capsule = Glass::new(gfx, ch / 2.0, crate::menu::TINT, highlight, Edge::None)?;
            capsule.edge_light(gfx, ch / 2.0, s, highlight)?;
            capsule.set_bounds(cx, cy, cw, ch)?;
            body.Children()?.InsertAtTop(&capsule.frame)?;
            let label = title(gfx, name, &format, cw / s - 2.0 * CAPSULE_PAD)?;
            let words = gfx.surface(cw, ch)?;
            gfx.draw(&words, s, |ctx| gfx::draw_text(ctx, &label, CAPSULE_PAD, 0.0, text))?;
            let words_v = gfx.sprite(&words)?;
            words_v.SetOffset(v3(cx, cy))?;
            body.Children()?.InsertAtTop(&words_v)?;

            // Show the close button while the card is hovered. Darken it
            // when the pointer is directly over the button.
            let (bx, by, bw, bh) = place.close;
            let badge = c.CreateContainerVisual()?;
            badge.SetOpacity(0.0)?;
            gfx.implicit(&badge.cast()?, &["Opacity"], crate::topbar::HOVER_MS)?;
            body.Children()?.InsertAtTop(&badge)?;
            let pad = (2.0 * s).ceil();
            let disc = gfx.surface(bw + 2.0 * pad, bh + 2.0 * pad)?;
            gfx.draw(&disc, 1.0, |ctx| close_button(ctx, pad, bw, s))?;
            let disc_v = gfx.sprite(&disc)?;
            disc_v.SetOffset(v3(bx - pad, by - pad))?;
            badge.Children()?.InsertAtTop(&disc_v)?;
            let close_shade = c.CreateSpriteVisual()?;
            close_shade
                .SetBrush(&c.CreateColorBrushWithColor(gfx::ui_color(Color::rgba(0, 0, 0, 46)))?)?;
            let round = c.CreateRoundedRectangleGeometry()?;
            round.SetCornerRadius(v2(bw / 2.0, bh / 2.0))?;
            round.SetSize(v2(bw, bh))?;
            close_shade.SetClip(&c.CreateGeometricClipWithGeometry(&round)?)?;
            close_shade.SetOffset(v3(bx, by))?;
            close_shade.SetSize(v2(bw, bh))?;
            close_shade.SetOpacity(0.0)?;
            gfx.implicit(&close_shade.cast()?, &["Opacity"], crate::topbar::HOVER_MS)?;
            badge.Children()?.InsertAtTop(&close_shade)?;

            // Its still, taken now at the size shown.
            let size = SIZE {
                cx: tw.round().max(1.0) as i32,
                cy: th.round().max(1.0) as i32,
            };
            let snapshot =
                Snapshot::start(gfx, *window, size, notify, message, generation * 64 + i)
                    .map_err(|e| crate::log!("peek: no still of 0x{:x} ({e})", window.0 as usize))
                    .ok();
            cards.push(Card {
                window: *window,
                place,
                body,
                still,
                badge,
                close_shade,
                snapshot,
                ready: false,
                shown: false,
                closing: false,
                _capsule: capsule,
            });
        }
        // Shown by `reveal`, after the pause: made now, its stills come
        // meanwhile.
        Ok(Self {
            hwnd,
            dock,
            key,
            generation,
            cards,
            hovered: None,
            close_hovered: None,
            root,
            scale: s,
            icon,
            tracking: false,
            revealed: false,
            made: std::time::Instant::now(),
            _target: target,
        })
    }

    /// The pause is over: the window shows, and the cards whose still has
    /// come rise; the others rise as theirs comes.
    pub fn reveal(&mut self, gfx: &Gfx) {
        if self.revealed {
            return;
        }
        self.revealed = true;
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
        let ready = self.cards.iter().filter(|c| c.ready).count();
        crate::log!(
            "peek: shown {} ms after it was made, {ready} of {} stills there",
            self.made.elapsed().as_millis(),
            self.cards.len()
        );
        for (order, card) in self
            .cards
            .iter_mut()
            .filter(|c| c.ready && !c.closing)
            .enumerate()
        {
            let _ = rise(gfx, card, order);
        }
    }

    /// Every window with a card, going or not.
    pub fn all_windows(&self) -> Vec<HWND> {
        self.cards.iter().map(|c| c.window).collect()
    }

    /// The windows shown, but those whose card is going.
    pub fn windows(&self) -> Vec<HWND> {
        self.cards
            .iter()
            .filter(|c| !c.closing)
            .map(|c| c.window)
            .collect()
    }

    /// A still arrived (`id` as posted): its card shows with it, rising.
    pub fn on_still(&mut self, gfx: &Gfx, id: usize) {
        if id / 64 != self.generation {
            return;
        }
        let s = self.scale;
        let i = id % 64;
        let Some(card) = self.cards.get_mut(i) else {
            return;
        };
        let Some(snapshot) = card.snapshot.as_ref() else {
            return;
        };
        match snapshot.surface(gfx, 0.0, 0.0) {
            Ok(Some(surface)) => {
                card.snapshot = None;
                card.ready = true;
                if let Err(e) = set_still(gfx, card, &surface, s) {
                    crate::log!("peek: {e}");
                }
                if self.revealed
                    && let Err(e) = rise(gfx, card, 0)
                {
                    crate::log!("peek: {e}");
                }
            }
            Ok(None) => {}
            Err(e) => crate::log!("peek: {e}"),
        }
    }

    /// The cards whose still has not come show now, with the app's icon.
    pub fn show_waiting(&mut self, gfx: &Gfx) {
        let s = self.scale;
        for (i, card) in self.cards.iter_mut().enumerate() {
            if card.shown || card.closing || card.ready {
                continue;
            }
            card.snapshot = None;
            let (_, _, tw, th) = card.place.thumb;
            let side = (40.0 * s).round();
            let icon = self.icon.as_ref();
            let painted = gfx.surface(tw, th).and_then(|surface| {
                gfx.draw(&surface, 1.0, |ctx| {
                    gfx::fill_rounded(
                        ctx,
                        gfx::rect(0.0, 0.0, tw, th),
                        RADIUS * s,
                        Color::rgba(28, 30, 38, 255),
                    )?;
                    if let Some(icon) = icon {
                        unsafe {
                            ctx.DrawBitmap(
                                &icon.bitmap,
                                Some(&gfx::rect((tw - side) / 2.0, (th - side) / 2.0, side, side)),
                                1.0,
                                D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                                Some(&icon.src),
                                None,
                            );
                        }
                    }
                    Ok(())
                })?;
                Ok(surface)
            });
            if let Ok(surface) = painted {
                let _ = set_still(gfx, card, &surface, s);
            }
            let _ = rise(gfx, card, i);
        }
    }

    pub fn hit(&self, x: i32, y: i32) -> Option<Hit> {
        let (x, y) = (x as f32, y as f32);
        let i = self.card_at(x, y)?;
        let card = &self.cards[i];
        Some(if inside(self.lifted(i, card.place.close), x, y) {
            Hit::Close(card.window)
        } else {
            Hit::Window(card.window)
        })
    }

    /// `b`, a part of card `i`, as shown: grown about the card's bottom
    /// middle while the card is lifted (its cross moves by some pixels).
    fn lifted(&self, i: usize, b: Box4) -> Box4 {
        if self.hovered != Some(i) {
            return b;
        }
        let t = self.cards[i].place.thumb;
        let (cx, cy) = (t.0 + t.2 / 2.0, t.1 + t.3);
        (cx + (b.0 - cx) * LIFT, cy + (b.1 - cy) * LIFT, b.2 * LIFT, b.3 * LIFT)
    }

    /// The card under a point, as shown.
    fn card_at(&self, x: f32, y: f32) -> Option<usize> {
        (0..self.cards.len()).find(|&i| {
            let c = &self.cards[i];
            c.shown
                && !c.closing
                && (inside(self.lifted(i, c.place.thumb), x, y)
                    || inside(self.lifted(i, c.place.close), x, y)
                    || inside(self.lifted(i, c.place.capsule), x, y))
        })
    }

    pub fn on_mouse_move(&mut self, gfx: &Gfx, x: i32, y: i32) -> Result<()> {
        use windows::Win32::UI::Input::KeyboardAndMouse::*;
        // Debug builds with TASKLESS_DEMO_HOVER: posted moves, the pointer
        // elsewhere; leave is not tracked (as for the dock).
        let demo = cfg!(debug_assertions) && std::env::var("TASKLESS_DEMO_HOVER").is_ok();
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
        let (xf, yf) = (x as f32, y as f32);
        let hovered = self.card_at(xf, yf);
        let close = hovered.filter(|&i| {
            // Where the cross will be once that card is lifted.
            let t = self.cards[i].place.thumb;
            let b = self.cards[i].place.close;
            let (cx, cy) = (t.0 + t.2 / 2.0, t.1 + t.3);
            let lifted = (cx + (b.0 - cx) * LIFT, cy + (b.1 - cy) * LIFT, b.2 * LIFT, b.3 * LIFT);
            inside(lifted, xf, yf)
        });
        if hovered != self.hovered {
            if let Some(card) = self.hovered.and_then(|i| self.cards.get(i)) {
                lift(gfx, card, 1.0)?;
                card.badge.SetOpacity(0.0)?;
            }
            if let Some(card) = hovered.and_then(|i| self.cards.get(i)) {
                lift(gfx, card, LIFT)?;
                card.badge.SetOpacity(1.0)?;
            }
            self.hovered = hovered;
        }
        if close != self.close_hovered {
            if let Some(card) = self.close_hovered.and_then(|i| self.cards.get(i)) {
                card.close_shade.SetOpacity(0.0)?;
            }
            if let Some(card) = close.and_then(|i| self.cards.get(i)) {
                card.close_shade.SetOpacity(1.0)?;
            }
            self.close_hovered = close;
        }
        Ok(())
    }

    pub fn on_mouse_leave(&mut self, gfx: &Gfx) -> Result<()> {
        self.tracking = false;
        if let Some(card) = self.hovered.take().and_then(|i| self.cards.get(i)) {
            lift(gfx, card, 1.0)?;
            card.badge.SetOpacity(0.0)?;
        }
        if let Some(card) = self.close_hovered.take().and_then(|i| self.cards.get(i)) {
            card.close_shade.SetOpacity(0.0)?;
        }
        Ok(())
    }

    /// `window` is being closed: its card shrinks away, and the others
    /// slide together at once.
    pub fn close_card(&mut self, gfx: &Gfx, window: HWND) -> Result<()> {
        let Some(card) = self.cards.iter_mut().find(|c| c.window == window) else {
            return Ok(());
        };
        card.closing = true;
        self.hovered = None;
        self.close_hovered = None;
        animate(gfx, &card.body, "Opacity", Value::Scalar(0.0), 0, FADE_MS)?;
        animate(gfx, &card.body, "Scale", Value::Uniform(0.86), 0, FADE_MS)?;
        let left = self.windows();
        self.keep_only(gfx, &left)
    }

    /// Only `windows` are left: the others' cards go, and the rest slide
    /// into the places they would have had alone, centred where they are.
    pub fn keep_only(&mut self, gfx: &Gfx, windows: &[HWND]) -> Result<()> {
        for card in self.cards.iter_mut().filter(|c| !windows.contains(&c.window)) {
            if !card.closing {
                card.closing = true;
                animate(gfx, &card.body, "Opacity", Value::Scalar(0.0), 0, FADE_MS)?;
            }
        }
        let s = self.scale;
        let left: Vec<usize> = (0..self.cards.len())
            .filter(|&i| windows.contains(&self.cards[i].window))
            .collect();
        let shapes: Vec<(f32, f32)> = left
            .iter()
            .map(|&i| (self.cards[i].place.thumb.2, self.cards[i].place.thumb.3))
            .collect();
        let titles: Vec<f32> = left
            .iter()
            .map(|&i| self.cards[i].place.capsule.2 / s - 2.0 * CAPSULE_PAD)
            .collect();
        let mut w = RECT::default();
        unsafe {
            let _ = GetWindowRect(self.hwnd, &mut w);
        }
        let (ww, wh) = ((w.right - w.left) as f32, (w.bottom - w.top) as f32);
        let now = layout(&shapes, &titles, ww / s);
        let dx = (ww - now.w * s) / 2.0;
        let dy = (wh - now.h * s).max(0.0);
        for (&i, place) in left.iter().zip(&now.cards) {
            let card = &mut self.cards[i];
            let to = (place.thumb.0 * s + dx, place.thumb.1 * s + dy);
            let by = (to.0 - card.place.thumb.0, to.1 - card.place.thumb.1);
            if by.0.abs() > 0.5 || by.1.abs() > 0.5 {
                let offset = card.body.Offset()?;
                animate(
                    gfx,
                    &card.body,
                    "Offset",
                    Value::Offset(offset.X + by.0, offset.Y + by.1),
                    0,
                    RISE_MS,
                )?;
                for b in [
                    &mut card.place.thumb,
                    &mut card.place.capsule,
                    &mut card.place.close,
                ] {
                    b.0 += by.0;
                    b.1 += by.1;
                }
            }
        }
        Ok(())
    }

    /// Goes: the cards sink and fade. Destroy the window once it ends.
    pub fn begin_close(&mut self, gfx: &Gfx) -> Result<()> {
        unsafe {
            let _ = windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(self.hwnd, false);
        }
        for card in &mut self.cards {
            card.snapshot = None;
        }
        animate(gfx, &self.root, "Opacity", Value::Scalar(0.0), 0, FADE_MS)?;
        animate(
            gfx,
            &self.root,
            "Offset",
            Value::Offset(0.0, 10.0 * self.scale),
            0,
            FADE_MS,
        )
    }

    pub fn destroy(&mut self) {
        for card in &mut self.cards {
            card.snapshot = None;
        }
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

/// A target value for `animate`.
enum Value {
    Scalar(f32),
    Uniform(f32),
    Offset(f32, f32),
}

fn animate(
    gfx: &Gfx,
    v: &ContainerVisual,
    property: &str,
    to: Value,
    delay: i64,
    ms: i64,
) -> Result<()> {
    let c = &gfx.compositor;
    let ease = gfx.ease()?;
    let anim: KeyFrameAnimation = match to {
        Value::Scalar(x) => {
            let a = c.CreateScalarKeyFrameAnimation()?;
            a.InsertKeyFrameWithEasingFunction(1.0, x, &ease)?;
            a.cast()?
        }
        Value::Uniform(k) => {
            let a = c.CreateVector3KeyFrameAnimation()?;
            a.InsertKeyFrameWithEasingFunction(
                1.0,
                windows_numerics::Vector3 { X: k, Y: k, Z: 1.0 },
                &ease,
            )?;
            a.cast()?
        }
        Value::Offset(x, y) => {
            let a = c.CreateVector3KeyFrameAnimation()?;
            a.InsertKeyFrameWithEasingFunction(1.0, v3(x, y), &ease)?;
            a.cast()?
        }
    };
    anim.SetDuration(windows::Foundation::TimeSpan {
        Duration: ms * 10_000,
    })?;
    anim.SetDelayTime(windows::Foundation::TimeSpan {
        Duration: delay * 10_000,
    })?;
    v.StartAnimation(&HSTRING::from(property), &anim)
}

/// Shows `surface` as the card's still, its corners rounded.
fn set_still(gfx: &Gfx, card: &Card, surface: &CompositionDrawingSurface, s: f32) -> Result<()> {
    let c = &gfx.compositor;
    let (_, _, tw, th) = card.place.thumb;
    let source = c.CreateSurfaceBrushWithSurface(surface)?;
    source.SetStretch(CompositionStretch::Fill)?;
    let mask_surface = gfx.surface(tw, th)?;
    gfx.draw(&mask_surface, 1.0, |ctx| {
        gfx::fill_rounded(
            ctx,
            gfx::rect(0.0, 0.0, tw, th),
            RADIUS * s,
            Color::rgba(255, 255, 255, 255),
        )
    })?;
    let mask = c.CreateMaskBrush()?;
    mask.SetSource(&source)?;
    mask.SetMask(&c.CreateSurfaceBrushWithSurface(&mask_surface)?)?;
    card.still.SetBrush(&mask)
}

/// The card rises into place: it fades in, growing, from a little lower,
/// after the cards before it.
fn rise(gfx: &Gfx, card: &mut Card, i: usize) -> Result<()> {
    if card.shown {
        return Ok(());
    }
    card.shown = true;
    let delay = i as i64 * STAGGER_MS;
    let from = 18.0 * (card.place.thumb.3 / MAX_H).max(0.5);
    card.body.SetOffset(v3(0.0, from))?;
    card.body.SetScale(windows_numerics::Vector3 {
        X: 0.9,
        Y: 0.9,
        Z: 1.0,
    })?;
    animate(gfx, &card.body, "Opacity", Value::Scalar(1.0), delay, RISE_MS)?;
    animate(gfx, &card.body, "Offset", Value::Offset(0.0, 0.0), delay, RISE_MS)?;
    animate(gfx, &card.body, "Scale", Value::Uniform(1.0), delay, RISE_MS)
}

/// A hovered card grows a little; back to its size when left.
fn lift(gfx: &Gfx, card: &Card, to: f32) -> Result<()> {
    if !card.shown || card.closing {
        return Ok(());
    }
    animate(gfx, &card.body, "Scale", Value::Uniform(to), 0, LIFT_MS)
}

/// Draw a red disc with a dark cross and a fine rim for contrast over red
/// or orange content. `side` and `pad` are in pixels, and `s` is the number
/// of pixels per DIP.
fn close_button(ctx: &ID2D1DeviceContext, pad: f32, side: f32, s: f32) -> Result<()> {
    let r = side / 2.0;
    let rim = s.max(1.0);
    gfx::fill_rounded(
        ctx,
        gfx::rect(pad - rim, pad - rim, side + 2.0 * rim, side + 2.0 * rim),
        r + rim,
        Color::rgba(0, 0, 0, 80),
    )?;
    gfx::fill_rounded(ctx, gfx::rect(pad, pad, side, side), r, Color::rgba(255, 95, 87, 255))?;
    let (c, arm) = (pad + r, (side * 0.2).max(2.0));
    unsafe {
        let brush = ctx.CreateSolidColorBrush(&gfx::d2d_color(Color::rgba(100, 10, 6, 255)), None)?;
        let style = ctx.GetFactory()?.CreateStrokeStyle(
            &D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                miterLimit: 10.0,
                ..Default::default()
            },
            None,
        )?;
        let width = 1.2 * s;
        ctx.DrawLine(v2(c - arm, c - arm), v2(c + arm, c + arm), &brush, width, &style);
        ctx.DrawLine(v2(c - arm, c + arm), v2(c + arm, c - arm), &brush, width, &style);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_cards_side_by_side() {
        let l = layout(&[(1920.0, 1080.0), (800.0, 600.0)], &[80.0, 60.0], 2000.0);
        let (a, b) = (&l.cards[0], &l.cards[1]);
        assert!(b.thumb.0 > a.thumb.0 + a.thumb.2, "side by side");
        // Fitted in the box, keeping the window's shape.
        assert!((a.thumb.2 - MAX_W).abs() < 0.01);
        assert!((a.thumb.2 / a.thumb.3 - 1920.0 / 1080.0).abs() < 0.01);
        assert!((b.thumb.3 - MAX_H).abs() < 0.01);
        // Capsules on one line, under their card, centred on it; the cross
        // at the card's top right, inside it.
        assert_eq!(a.capsule.1, b.capsule.1);
        assert!(a.capsule.1 > a.thumb.1 + a.thumb.3);
        let centre = |r: Box4| r.0 + r.2 / 2.0;
        assert!((centre(a.capsule) - centre(a.thumb)).abs() < 0.01);
        assert!(inside(a.thumb, a.close.0, a.close.1));
        assert!(inside(a.thumb, a.close.0 + a.close.2 - 0.1, a.close.1 + a.close.3));
        assert!(a.close.0 > centre(a.thumb) && a.close.1 < a.thumb.1 + a.thumb.3 / 2.0);
        // Room all around.
        assert!(l.w >= b.thumb.0 + b.thumb.2 + MARGIN - 0.01);
        assert!(l.h >= a.capsule.1 + a.capsule.3 + MARGIN - 0.01);
    }

    #[test]
    fn many_cards_wrap_into_rows() {
        let sizes = vec![(1000.0, 700.0); 7];
        let l = layout(&sizes, &[50.0; 7], 900.0);
        assert!(l.w <= 900.0);
        assert!(l.cards[6].thumb.1 > l.cards[0].thumb.1, "a second row");
    }

    #[test]
    fn a_long_title_stays_within_its_card() {
        let l = layout(&[(800.0, 600.0)], &[900.0], 2000.0);
        let c = &l.cards[0];
        assert!(c.capsule.2 <= c.thumb.2.max(CAPSULE_MIN) + 0.01);
    }

    #[test]
    fn the_way_up_to_the_cards_may_cross_other_icons() {
        // Left the icon at (1000, 1400); the cards' window ends at y 1370,
        // from x 700 to 1300.
        let (from, left, right) = ((1000.0, 1400.0), (700.0, 1370.0), (1300.0, 1370.0));
        // Up and to the side, over a neighbour icon: on the way.
        assert!(on_the_way(from, left, right, (950.0, 1390.0)));
        assert!(on_the_way(from, left, right, (1080.0, 1385.0)));
        // Along the dock, or back down: not.
        assert!(!on_the_way(from, left, right, (940.0, 1400.0)));
        assert!(!on_the_way(from, left, right, (1060.0, 1405.0)));
        // Wider than the cards: not.
        assert!(!on_the_way(from, left, right, (600.0, 1380.0)));
    }

    #[test]
    fn an_unknown_shape_gets_the_whole_box() {
        assert_eq!(fitted((0.0, 0.0)), (MAX_W, MAX_H));
    }
}
