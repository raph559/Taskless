//! The Control Center opens from the top bar without taking focus.
//! Pressing outside it closes it. The `general.control_center_look`
//! setting selects separate glass tiles or a single panel.
//!
//! The speaker inside the volume slider toggles mute. The output chip
//! expands the device list and per-app mixer. The bar's sound icon opens
//! this expanded view directly. When a media session is available, a
//! player below the mixer shows track details, a seek bar and playback
//! controls over blurred artwork.
//!
//! Surfaces redraw only when their content changes. The compositor
//! animates the sliders, mixer expansion and hover highlights.

use crate::config::{Color, Config};
use crate::motion::Motion;
use crate::format::Lang;
use crate::gfx::{self, Edge, Gfx, Glass, TextBlock, v2, v3};
use crate::icon::IconImage;
use crate::shell::media::{Button, NowPlaying};
use crate::shell::mixer::{AppVolume, Device, DeviceKind};
use crate::shell::brightness::Screen;
use crate::shell::radios::{Kind, Links};
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, GetCapture, ReleaseCapture};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

/// How the blocks are held: glass tiles of their own, or one panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Tiles,
    Panel,
}

impl Look {
    pub fn parse(s: &str) -> Self {
        if s.trim().eq_ignore_ascii_case("panel") { Look::Panel } else { Look::Tiles }
    }
}

/// Sizes in DIPs. A block: its width, corners, the gap between tiles, the
/// panel's padding round them (its corners are the blocks' plus that, so
/// they nest), and a block's own padding.
const W: f32 = 300.0;
const TILE_R: f32 = 18.0;
const TILE_GAP: f32 = 8.0;
const PANEL_PAD: f32 = 9.0;
const PX: f32 = 14.0;
const PY: f32 = 12.0;
/// The sound block: the header ("Son" and the output chip), the thick
/// slider (its top, height) and the speaker's zone in it (a click there
/// mutes).
const HEADER_H: f32 = 22.0;
const SLIDER_TOP: f32 = PY + HEADER_H + 10.0;
const SLIDER_H: f32 = 26.0;
const SPEAKER_ZONE: f32 = 32.0;
const SOUND_H: f32 = SLIDER_TOP + SLIDER_H + PY;
/// Open: a list title, an output's row, an app's row, its icon, its
/// slider (height, knob, name's width).
const LABEL_H: f32 = 16.0;
const DEVICE_H: f32 = 36.0;
const APP_H: f32 = 32.0;
const APP_ICON: f32 = 22.0;
const MINI_H: f32 = 4.0;
const MINI_KNOB: f32 = 14.0;
const APP_NAME_W: f32 = 88.0;
/// What is playing: the block, the cover, the progress bar (its top,
/// height), the buttons, play's disc, the buttons row's middle and how far
/// previous and next are from it.
const MEDIA_H: f32 = 168.0;
const COVER: f32 = 60.0;
const PROGRESS_TOP: f32 = PY + 2.0 + COVER + 14.0;
const PROGRESS_H: f32 = 4.0;
const BUTTON: f32 = 34.0;
const PLAY: f32 = 40.0;
const BUTTONS_Y: f32 = 134.0;
const BUTTON_SPREAD: f32 = 63.0;
/// Below the bar, the room for the shadow, the opening and closing.
const GAP: f32 = 8.0;
const SHADOW: f32 = 22.0;
const OPEN_MS: i64 = 200;
pub const CLOSE_MS: i64 = 120;
/// The sound block opening or closing, and its lists fading.
const EXPAND_MS: i64 = 300;
const LIST_IN_MS: i64 = 220;
const LIST_OUT_MS: i64 = 120;
/// Buttons: a face switching grows from (or shrinks to) `FACE_OUT`;
/// pressed, a button shrinks to `PRESSED`, and let go springs back; under
/// the pointer it grows to `HOVERED`.
const FACE_OUT: f32 = 0.5;
const FACE_MS: i64 = 220;
const PRESSED: f32 = 0.8;
const PRESS_MS: i64 = 90;
const SPRING_MS: i64 = 320;
const HOVERED: f32 = 1.07;
const HOVER_GROW_MS: i64 = 150;
/// Under the pointer (or held), the progress bar thickens by this, and
/// its knob shows.
const PROGRESS_HOT: f32 = 1.75;
const KNOB: f32 = 12.0;
/// On a track change the old cover and text shrink to `TRACK_ZOOM`
/// as they fade. The next pair grows from that scale after a short
/// delay. Late artwork for the same track only crossfades.
const TRACK_ZOOM: f32 = 0.92;
const TRACK_OUT_MS: i64 = 200;
const TRACK_IN_MS: i64 = 320;
const TRACK_IN_DELAY_MS: i64 = 70;
const FADE_MS: i64 = 180;
/// A wheel notch moves a volume by this much.
const WHEEL_STEP: f32 = 0.02;
/// Muting drains the slider. Unmuting refills it after a short delay.
/// A muted app also dims its name, greys its icon and adds a speaker badge.
const MUTE_FADE_MS: i64 = 260;
const DRAIN_MS: i64 = 340;
const REFILL_DELAY_MS: i64 = 60;
const BADGE: f32 = 14.0;
const BADGE_IN_MS: i64 = 420;
const BADGE_IN_DELAY_MS: i64 = 80;
const BADGE_OUT_MS: i64 = 160;
/// An app's icon pressed in; muted, its grey copy's opacity, its name's
/// and its knob's.
const ICON_PRESSED: f32 = 0.84;
const MUTED_ICON: f32 = 0.6;
const MUTED_NAME: f32 = 0.45;
const MUTED_KNOB: f32 = 0.55;
/// Another app moved its own volume: its slider glides there.
const LEVEL_GLIDE_MS: i64 = 150;
/// A brighter peak meter overlays the filled part of each slider.
/// While open, the panel samples every `METER_MS` and animates between peaks.
const FILLED: Color = Color::rgba(255, 255, 255, 120);
const METER: Color = Color::rgba(255, 255, 255, 238);
pub const METER_MS: u32 = 33;
/// Meter range below full scale in decibels. A linear amplitude scale
/// leaves even loud music near the bottom of the meter.
const METER_DB: f32 = 48.0;

/// A peak (amplitude, 0 to 1) as a meter's share, in decibels.
pub fn meter_share(peak: f32) -> f32 {
    if peak <= 0.0 {
        return 0.0;
    }
    ((20.0 * peak.log10() + METER_DB) / METER_DB).clamp(0.0, 1.0)
}
/// Height of the Wi-Fi and Bluetooth tile above the sound controls.
const LINKS_H: f32 = 64.0;
/// Diameter of a radio button.
const ROUND: f32 = 36.0;
/// The brightness tile: a screen's row (its name over its slider).
const SCREEN_ROW: f32 = 16.0 + 4.0 + SLIDER_H;
const SCREEN_GAP: f32 = 8.0;
/// A wheel notch on a screen's slider.
const BRIGHT_STEP: f32 = 0.05;

/// The brightness tile's height for `n` screens.
fn bright_h(n: usize) -> f32 {
    PY + HEADER_H + 6.0 + n as f32 * SCREEN_ROW + n.saturating_sub(1) as f32 * SCREEN_GAP + PY
}

/// An empty list leaves neither a title nor a gap above the sound block.
fn brightness_room(count: usize, gap: f32) -> f32 {
    if count == 0 { 0.0 } else { bright_h(count) + gap }
}

/// Screen `i`'s slider in the brightness tile.
fn screen_slider(i: usize) -> Rect {
    let y = PY + HEADER_H + 6.0 + i as f32 * (SCREEN_ROW + SCREEN_GAP) + 20.0;
    (PX, y, W - 2.0 * PX, SLIDER_H)
}

/// A radio on: its button's colour (the chosen output's blue).
const RADIO_ON: Color = Color::rgba(59, 130, 246, 255);
/// The window shrinks to a closed sound block once its closing is done.
const TIMER_SHRINK: usize = 1;
/// Reveal a row's details after the pointer rests on it for `TIP_MS`.
const TIMER_TIP: usize = 2;
const TIP_MS: u32 = 550;
/// Glass: the tiles', the panel's and the blocks' inside it.
/// Lighter than the menus' (215) but dark enough for white text over a
/// white page.
const TILE_TINT: Color = Color::rgba(24, 26, 34, 190);
const PANEL_TINT: Color = Color::rgba(30, 32, 42, 185);
const MODULE_FILL: Color = Color::rgba(255, 255, 255, 19);

/// A rectangle (x, y, w, h) in DIPs.
type Rect = (f32, f32, f32, f32);

fn inside(r: Rect, x: f32, y: f32) -> bool {
    x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3
}

/// Where things are, in DIPs from the blocks' top left (the sound block's
/// own top left: the sound block starts there).
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub sound_h: f32,
    pub media_y: f32,
    pub media_h: f32,
    pub height: f32,
    pub sep1: f32,
    pub outputs_label: f32,
    pub devices_y: f32,
    pub sep2: f32,
    pub apps_label: f32,
    pub apps_y: f32,
}

/// The layout for the sound block open or not, with `devices` outputs and
/// `apps` apps (an empty list keeps a row for its sentence), and
/// an optional media session (paused sessions keep their controls).
pub fn layout(open: bool, devices: usize, apps: usize, gap: f32, has_media: bool) -> Layout {
    let sep1 = SLIDER_TOP + SLIDER_H + 12.0;
    let outputs_label = sep1 + 11.0;
    let devices_y = outputs_label + LABEL_H + 4.0;
    let sep2 = devices_y + devices.max(1) as f32 * DEVICE_H + 6.0;
    let apps_label = sep2 + 11.0;
    let apps_y = apps_label + LABEL_H + 2.0;
    let sound_h = if open { apps_y + apps.max(1) as f32 * APP_H + 8.0 } else { SOUND_H };
    let media_y = sound_h + if has_media { gap } else { 0.0 };
    let media_h = if has_media { MEDIA_H } else { 0.0 };
    Layout {
        sound_h,
        media_y,
        media_h,
        height: media_y + media_h,
        sep1,
        outputs_label,
        devices_y,
        sep2,
        apps_label,
        apps_y,
    }
}

/// The thick slider, in the sound block.
fn slider_rect() -> Rect {
    (PX, SLIDER_TOP, W - 2.0 * PX, SLIDER_H)
}

/// An output's row and an app's row, in the sound block.
fn device_rect(l: &Layout, i: usize) -> Rect {
    (6.0, l.devices_y + i as f32 * DEVICE_H, W - 12.0, DEVICE_H - 2.0)
}

fn app_row(l: &Layout, i: usize) -> Rect {
    (PX, l.apps_y + i as f32 * APP_H, W - 2.0 * PX, APP_H)
}

fn app_icon_rect(l: &Layout, i: usize) -> Rect {
    let r = app_row(l, i);
    (r.0, r.1 + (APP_H - APP_ICON) / 2.0, APP_ICON, APP_ICON)
}

/// An app's slider's track.
fn app_track(l: &Layout, i: usize) -> Rect {
    let r = app_row(l, i);
    let x = r.0 + APP_ICON + 10.0 + APP_NAME_W + 10.0;
    (x, r.1 + (APP_H - MINI_H) / 2.0, W - PX - MINI_KNOB / 2.0 - x, MINI_H)
}

fn app_grab(l: &Layout, i: usize) -> Rect {
    let t = app_track(l, i);
    (t.0 - MINI_KNOB / 2.0, t.1 - 10.0, t.2 + MINI_KNOB, t.3 + 20.0)
}

/// In the media block.
fn button_rect(b: Button) -> Rect {
    let cx = W / 2.0;
    match b {
        Button::Previous => (cx - BUTTON_SPREAD - BUTTON / 2.0, BUTTONS_Y - BUTTON / 2.0, BUTTON, BUTTON),
        Button::PlayPause => (cx - PLAY / 2.0, BUTTONS_Y - PLAY / 2.0, PLAY, PLAY),
        Button::Next => (cx + BUTTON_SPREAD - BUTTON / 2.0, BUTTONS_Y - BUTTON / 2.0, BUTTON, BUTTON),
    }
}

/// The cover and the words beside it, framed under the pointer.
fn source_rect() -> Rect {
    (PX - 6.0, PY - 4.0, W - 2.0 * PX + 12.0, COVER + 10.0)
}

fn cover_rect() -> Rect {
    (PX, PY + 2.0, COVER, COVER)
}

fn progress_track() -> Rect {
    (PX, PROGRESS_TOP, W - 2.0 * PX, PROGRESS_H)
}

fn progress_grab() -> Rect {
    let t = progress_track();
    (t.0 - 4.0, t.1 - 8.0, t.2 + 8.0, t.3 + 16.0)
}

/// The share of a track (x, w) at a point's x.
fn share(track: Rect, x: f32) -> f32 {
    ((x - track.0) / track.2).clamp(0.0, 1.0)
}

/// The volume at a point's x on the thick slider: its fill starts after
/// the speaker's zone.
fn volume_at(x: f32) -> f32 {
    let t = slider_rect();
    share((t.0 + SPEAKER_ZONE, t.1, t.2 - SPEAKER_ZONE, t.3), x)
}

/// Extract the model from an output label such as "Headphones (2- Studio Headset)".
pub fn short_name(name: &str) -> String {
    let inner = match (name.find('('), name.rfind(')')) {
        (Some(a), Some(b)) if b > a + 1 => &name[a + 1..b],
        _ => name,
    };
    // Windows prefixes duplicate device names with a number and a dash.
    let inner = match inner.split_once("- ") {
        Some((n, rest)) if n.trim().chars().all(|c| c.is_ascii_digit()) => rest,
        _ => inner,
    };
    inner.trim().to_string()
}

/// What a point of the panel is over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    /// A radio's round button: on or off.
    Radio(Kind),
    /// A radio's name and state: its list (networks, devices).
    RadioList(Kind),
    /// A row of the radio's list folded into the tile.
    LinkRow(usize),
    /// A screen's brightness slider.
    Screen(usize),
    Chip,
    Slider,
    Device(usize),
    AppIcon(usize),
    AppSlider(usize),
    Media(Button),
    /// The cover and the words: the app playing.
    Source,
    Progress,
}

/// What the app should do.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    None,
    SetLevel(f32),
    /// The slider already shows the pointer's position. Only write the endpoint.
    DragLevel { level: f32, unmute: bool },
    /// Read the actual endpoint once the pointer no longer controls the slider.
    SyncLevel,
    ToggleMute,
    Press(Button),
    /// Go to this share of what is playing.
    Seek(f32),
    SetOutput(String),
    SetAppLevel(String, f32),
    ToggleAppMute(String),
    ToggleRadio(Kind),
    /// Fold a radio's list into the tile, or away.
    RadioList(Kind),
    /// A row of the list shown.
    LinkRow(usize),
    /// A row's menu, at this point on screen (a right click).
    LinkRowMenu(usize, POINT),
    /// Screen `i`'s brightness (0 to 1).
    SetBrightness(usize, f32),
    /// Bring the app providing the media session to the front.
    OpenSource,
}

/// What is held: the volume (taken on the speaker, a click there mutes),
/// an app's volume, the progress bar.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Held {
    Volume { on_speaker: bool, x: i32, moved: bool },
    /// A screen's brightness slider.
    Screen(usize),
    App(usize),
    Progress(f32),
}

/// Only a press on the speaker needs click slop. The track follows the first pixel.
fn volume_moved(on_speaker: bool, start: i32, x: i32) -> bool {
    x.abs_diff(start) > if on_speaker { 3 } else { 0 }
}

fn volume_drag(level: f32, muted: bool, target: f32) -> Action {
    let unmute = muted && target > 0.0;
    if target == level && !unmute {
        Action::None
    } else {
        Action::DragLevel { level: target, unmute }
    }
}

fn volume_release(on_speaker: bool, moved: bool, level: f32, target: f32) -> Action {
    if !moved {
        return if on_speaker { Action::ToggleMute } else { Action::None };
    }
    // Button-up can be the first message carrying the final coordinate.
    if target != level { Action::SetLevel(target) } else { Action::SyncLevel }
}

/// A round glyph button made of visuals: its faces (one, or two it
/// switches between), pressed in and springing back on the compositor.
struct GlyphButton {
    body: ContainerVisual,
    faces: Vec<SpriteVisual>,
    shown: usize,
    hovered: std::cell::Cell<bool>,
    /// A filled button's darker shade, shown under the pointer.
    shade: Option<SpriteVisual>,
}

impl GlyphButton {
    #[allow(clippy::too_many_arguments)]
    fn new(
        gfx: &Gfx,
        parent: &ContainerVisual,
        glyphs: &[(&str, &IDWriteTextFormat)],
        r: Rect,
        s: f32,
        text: Color,
        filled: bool,
    ) -> Result<Self> {
        let c = &gfx.compositor;
        let (w, h) = ((r.2 * s).round(), (r.3 * s).round());
        let body = c.CreateContainerVisual()?;
        body.SetOffset(v3((r.0 * s).round(), (r.1 * s).round()))?;
        body.SetSize(v2(w, h))?;
        body.SetCenterPoint(v3(w / 2.0, h / 2.0))?;
        gfx.implicit(&body.cast()?, &["Opacity"], Motion::Panels.ms(160))?;
        let mut faces = Vec::new();
        for (k, (glyph, format)) in glyphs.iter().enumerate() {
            let block = gfx.layout(glyph, format, r.3)?;
            let surface = gfx.surface(w, h)?;
            gfx.draw(&surface, s, |ctx| {
                let ink = if filled {
                    gfx::fill_rounded(ctx, gfx::rect(0.0, 0.0, r.2, r.3), r.2 / 2.0, Color::rgba(255, 255, 255, 242))?;
                    Color::rgba(18, 18, 22, 255)
                } else {
                    text
                };
                gfx::draw_text(ctx, &block, (r.2 - block.width) / 2.0, 0.0, ink)
            })?;
            let face = gfx.sprite(&surface)?;
            face.SetSize(v2(w, h))?;
            face.SetCenterPoint(v3(w / 2.0, h / 2.0))?;
            face.SetOpacity(if k == 0 { 1.0 } else { 0.0 })?;
            let small = if k == 0 { 1.0 } else { FACE_OUT };
            face.SetScale(windows_numerics::Vector3 { X: small, Y: small, Z: 1.0 })?;
            gfx.implicit(&face.cast()?, &["Opacity", "Scale"], Motion::Panels.ms(FACE_MS))?;
            body.Children()?.InsertAtTop(&face)?;
            faces.push(face);
        }
        let shade = if filled {
            let v = c.CreateSpriteVisual()?;
            v.SetBrush(&c.CreateColorBrushWithColor(gfx::ui_color(Color::rgba(0, 0, 0, 40)))?)?;
            v.SetSize(v2(w, h))?;
            let round = c.CreateEllipseGeometry()?;
            round.SetRadius(v2(w / 2.0, h / 2.0))?;
            round.SetCenter(v2(w / 2.0, h / 2.0))?;
            v.SetClip(&c.CreateGeometricClipWithGeometry(&round)?)?;
            v.SetOpacity(0.0)?;
            gfx.implicit(&v.cast()?, &["Opacity"], Motion::Panels.ms(HOVER_GROW_MS))?;
            body.Children()?.InsertAtTop(&v)?;
            Some(v)
        } else {
            None
        };
        parent.Children()?.InsertAtTop(&body)?;
        Ok(Self {
            body,
            faces,
            shown: 0,
            hovered: std::cell::Cell::new(false),
            shade,
        })
    }

    /// Shows face `k`: it grows in as the other shrinks away.
    fn show(&mut self, k: usize) -> Result<()> {
        if k == self.shown || k >= self.faces.len() {
            return Ok(());
        }
        self.shown = k;
        for (i, f) in self.faces.iter().enumerate() {
            let (o, sc) = if i == k { (1.0, 1.0) } else { (0.0, FACE_OUT) };
            f.SetOpacity(o)?;
            f.SetScale(windows_numerics::Vector3 { X: sc, Y: sc, Z: 1.0 })?;
        }
        Ok(())
    }

    fn rest(&self) -> f32 {
        if self.hovered.get() { HOVERED } else { 1.0 }
    }

    /// The pointer came over it or left: it grows a little, or back.
    fn hover(&self, gfx: &Gfx, on: bool) -> Result<()> {
        if self.hovered.replace(on) == on {
            return Ok(());
        }
        if let Some(shade) = &self.shade {
            shade.SetOpacity(if on { 1.0 } else { 0.0 })?;
        }
        self.body.StartAnimation(h!("Scale"), &grow_to(gfx, self.rest())?)
    }

    /// Pressed in, or let go: it springs back a little past its size.
    fn press(&self, gfx: &Gfx, down: bool) -> Result<()> {
        self.body.StartAnimation(h!("Scale"), &press_to(gfx, self.rest(), PRESSED, down)?)
    }

    fn set_opacity(&self, o: f32) -> Result<()> {
        self.body.SetOpacity(o)
    }
}

/// A track's artwork and metadata move together over a separate backdrop.
/// Setup uses these same transitions with its illustrated albums.
pub(crate) struct TrackLayers {
    pub back: Visual,
    pub body: Visual,
}

impl TrackLayers {
    pub(crate) fn transition_from(
        &self, gfx: &Gfx, old: Self, same: bool, parent: &ContainerVisual, leaving: &mut Vec<Visual>,
    ) -> Result<()> {
        // Let exiting visuals start from their current presentation values
        // so a second skip mid-fade cannot flash the previous title back on.
        let c = &gfx.compositor;
        let ease = gfx.ease()?;
        let anim = |v: &Visual, zoom: Option<(f32, f32)>, entering: bool, ms: i64, delay: i64| -> Result<()> {
            if let Some((from, to)) = zoom {
                let k = |z: f32| windows_numerics::Vector3 { X: z, Y: z, Z: 1.0 };
                let a = c.CreateVector3KeyFrameAnimation()?;
                if entering {
                    a.InsertKeyFrame(0.0, k(from))?;
                }
                a.InsertKeyFrameWithEasingFunction(1.0, k(to), &ease)?;
                a.SetDuration(span(ms))?;
                a.SetDelayTime(span(delay))?;
                a.SetDelayBehavior(AnimationDelayBehavior::SetInitialValueBeforeDelay)?;
                v.StartAnimation(h!("Scale"), &a)?;
            }
            let o = c.CreateScalarKeyFrameAnimation()?;
            if entering {
                o.InsertKeyFrame(0.0, 0.0)?;
            }
            o.InsertKeyFrameWithEasingFunction(1.0, if entering { 1.0 } else { 0.0 }, &ease)?;
            o.SetDuration(span(ms))?;
            o.SetDelayTime(span(delay))?;
            o.SetDelayBehavior(AnimationDelayBehavior::SetInitialValueBeforeDelay)?;
            v.StartAnimation(h!("Opacity"), &o)
        };
        if same {
            anim(&self.body, None, true, FADE_MS, 0)?;
            anim(&old.body, None, false, FADE_MS, 0)?;
        } else {
            anim(&self.body, Some((TRACK_ZOOM, 1.0)), true, TRACK_IN_MS, TRACK_IN_DELAY_MS)?;
            anim(&old.body, Some((1.0, TRACK_ZOOM)), false, TRACK_OUT_MS, 0)?;
        }
        anim(&self.back, None, true, TRACK_IN_MS, 0)?;
        anim(&old.back, None, false, TRACK_IN_MS, 0)?;
        leaving.extend([old.body, old.back]);
        while leaving.len() > 6 {
            let _ = parent.Children()?.Remove(&leaving.remove(0));
        }
        Ok(())
    }
}

struct Track {
    layers: TrackLayers,
    key: (String, String, String),
    cover: Option<Vec<u8>>,
}

/// An app's row, visuals of its own so that muting it moves: its icon (in
/// color and in grey, crossfading; pressed in and springing back; grown
/// under the pointer), the muted badge on the icon's corner, its name,
/// and its slider (the part filled, and the knob, which follows its end).
struct AppRow {
    icon: ContainerVisual,
    color: SpriteVisual,
    grey: SpriteVisual,
    badge: SpriteVisual,
    name: SpriteVisual,
    fill: SpriteVisual,
    /// How loud it plays now, over the filled part.
    meter: SpriteVisual,
    knob: SpriteVisual,
    hovered: std::cell::Cell<bool>,
}

impl AppRow {
    fn rest(&self) -> f32 {
        if self.hovered.get() { HOVERED } else { 1.0 }
    }

    /// The pointer came over its icon or left: the icon grows a little,
    /// or back (a click there mutes).
    fn hover(&self, gfx: &Gfx, on: bool) -> Result<()> {
        if self.hovered.replace(on) == on {
            return Ok(());
        }
        self.icon.StartAnimation(h!("Scale"), &grow_to(gfx, self.rest())?)
    }

    fn press(&self, gfx: &Gfx, down: bool) -> Result<()> {
        self.icon.StartAnimation(h!("Scale"), &press_to(gfx, self.rest(), ICON_PRESSED, down)?)
    }

    /// Muted or heard again: at once (a new row), or moving: the icon
    /// greys and the name dims (their fades are implicit), and the badge
    /// springs on, or shrinks away.
    fn set_muted(&self, gfx: &Gfx, muted: bool, animate: bool) -> Result<()> {
        let v = |k: f32| windows_numerics::Vector3 { X: k, Y: k, Z: 1.0 };
        self.color.SetOpacity(if muted { 0.0 } else { 1.0 })?;
        self.grey.SetOpacity(if muted { MUTED_ICON } else { 0.0 })?;
        self.name.SetOpacity(if muted { MUTED_NAME } else { 1.0 })?;
        self.knob.SetOpacity(if muted { MUTED_KNOB } else { 1.0 })?;
        self.knob.SetScale(v(if muted { 0.8 } else { 1.0 }))?;
        if !animate {
            self.badge.SetOpacity(if muted { 1.0 } else { 0.0 })?;
            return self.badge.SetScale(v(if muted { 1.0 } else { 0.4 }));
        }
        let c = &gfx.compositor;
        let ease = gfx.ease()?;
        let scale = c.CreateVector3KeyFrameAnimation()?;
        let fade = c.CreateScalarKeyFrameAnimation()?;
        if muted {
            // On: from small, a little past its size, then back, once
            // the icon has started to grey.
            let out = c.CreateCubicBezierEasingFunction(v2(0.3, 0.0), v2(0.4, 1.0))?;
            scale.InsertKeyFrame(0.0, v(0.4))?;
            scale.InsertKeyFrameWithEasingFunction(0.55, v(1.18), &out)?;
            scale.InsertKeyFrameWithEasingFunction(1.0, v(1.0), &ease)?;
            scale.SetDuration(span(BADGE_IN_MS))?;
            scale.SetDelayTime(span(BADGE_IN_DELAY_MS))?;
            scale.SetDelayBehavior(AnimationDelayBehavior::SetInitialValueBeforeDelay)?;
            fade.InsertKeyFrameWithEasingFunction(1.0, 1.0, &ease)?;
            fade.SetDuration(span(BADGE_IN_MS / 3))?;
            fade.SetDelayTime(span(BADGE_IN_DELAY_MS))?;
        } else {
            let into = c.CreateCubicBezierEasingFunction(v2(0.5, 0.0), v2(0.9, 0.5))?;
            scale.InsertKeyFrameWithEasingFunction(1.0, v(0.5), &into)?;
            scale.SetDuration(span(BADGE_OUT_MS))?;
            fade.InsertKeyFrameWithEasingFunction(1.0, 0.0, &into)?;
            fade.SetDuration(span(BADGE_OUT_MS))?;
        }
        self.badge.StartAnimation(h!("Scale"), &scale)?;
        self.badge.StartAnimation(h!("Opacity"), &fade)
    }
}

/// A radio's round button: blue with a white glyph when on, frosted when
/// off, crossfading; pressed in and springing back, grown under the
/// pointer.
struct RoundButton {
    body: ContainerVisual,
    on: SpriteVisual,
    off: SpriteVisual,
    hovered: std::cell::Cell<bool>,
}

impl RoundButton {
    fn new(gfx: &Gfx, parent: &ContainerVisual, glyph: &str, format: &IDWriteTextFormat, at: (f32, f32), s: f32, text: Color) -> Result<Self> {
        let c = &gfx.compositor;
        let side = (ROUND * s).round();
        let body = c.CreateContainerVisual()?;
        body.SetOffset(v3((at.0 * s).round(), (at.1 * s).round()))?;
        body.SetSize(v2(side, side))?;
        body.SetCenterPoint(v3(side / 2.0, side / 2.0))?;
        let block = gfx.layout(glyph, format, ROUND)?;
        let face = |disc: Color, ink: Color| -> Result<SpriteVisual> {
            let surface = gfx.surface(side, side)?;
            gfx.draw(&surface, s, |ctx| {
                gfx::fill_rounded(ctx, gfx::rect(0.0, 0.0, ROUND, ROUND), ROUND / 2.0, disc)?;
                let (left, w) = block.ink();
                gfx::draw_text(ctx, &block, (ROUND - w) / 2.0 - left, 0.0, ink)
            })?;
            let v = gfx.sprite(&surface)?;
            body.Children()?.InsertAtTop(&v)?;
            Ok(v)
        };
        let off = face(Color::rgba(255, 255, 255, 34), text)?;
        let on = face(RADIO_ON, Color::rgba(255, 255, 255, 255))?;
        // Off until the radio says otherwise, without a fade: set before
        // the crossfade is attached, or the blue face showed as the panel
        // opened and faded away.
        on.SetOpacity(0.0)?;
        for v in [&on, &off] {
            gfx.implicit(&v.cast()?, &["Opacity"], Motion::Panels.ms(MUTE_FADE_MS))?;
        }
        parent.Children()?.InsertAtTop(&body)?;
        Ok(Self { body, on, off, hovered: std::cell::Cell::new(false) })
    }

    /// On, off, or missing (dimmed).
    fn show(&self, state: Option<bool>) -> Result<()> {
        let on = state == Some(true);
        self.on.SetOpacity(if on { 1.0 } else { 0.0 })?;
        self.off.SetOpacity(if on { 0.0 } else { 1.0 })?;
        self.body.SetOpacity(if state.is_some() { 1.0 } else { 0.4 })
    }

    fn rest(&self) -> f32 {
        if self.hovered.get() { HOVERED } else { 1.0 }
    }

    fn hover(&self, gfx: &Gfx, on: bool) -> Result<()> {
        if self.hovered.replace(on) == on {
            return Ok(());
        }
        self.body.StartAnimation(h!("Scale"), &grow_to(gfx, self.rest())?)
    }

    fn press(&self, gfx: &Gfx, down: bool) -> Result<()> {
        self.body.StartAnimation(h!("Scale"), &press_to(gfx, self.rest(), PRESSED, down)?)
    }
}

/// The entire brightness tile, including the shadow, comes and goes
/// together as the screens answer.
struct BrightUi {
    container: ContainerVisual,
    fills: Vec<ContainerVisual>,
    screens: Vec<Screen>,
}

/// A level-only refresh leaves the slider under the pointer alone. Check
/// every row first: even two screens of the same model can trade places.
fn refresh_screen_levels(shown: &mut [Screen], screens: &[Screen], held: Option<usize>) -> bool {
    if shown.len() != screens.len()
        || shown.iter().zip(screens).any(|(a, b)| a.id != b.id || a.name != b.name || a.primary != b.primary)
    {
        return false;
    }
    for (i, (old, new)) in shown.iter_mut().zip(screens).enumerate() {
        if held != Some(i) {
            old.level = new.level;
        }
    }
    true
}

/// The caller supplies the rows in group order. Headings and rules are
/// purely visual, so a row keeps its index in the caller's choices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkGroup {
    Active,
    Known,
    New,
    Other,
    Settings,
}

impl LinkGroup {
    fn heading(self, kind: Kind) -> Option<&'static str> {
        match (self, kind) {
            (Self::Known, Kind::Wifi) => Some("known_networks"),
            (Self::New, Kind::Wifi) => Some("available_networks"),
            (Self::Known, Kind::Bluetooth) => Some("paired_devices"),
            (Self::New, Kind::Bluetooth) => Some("other_devices"),
            _ => None,
        }
    }
}

/// A row of a radio's list in the tile: a network, a device, a setting.
#[derive(Clone, Debug, PartialEq)]
pub struct LinkRow {
    pub group: LinkGroup,
    pub glyph: char,
    pub label: String,
    /// Joined, connected.
    pub on: bool,
    /// Password-protected networks show a lock in a dedicated column.
    pub secured: bool,
    /// Faint full-strength signal glyph behind the current signal bars.
    pub ghost: Option<char>,
    /// Shown when the row is held under the pointer: signal, security...
    pub detail: String,
    /// Connection progress or failure message in place of the check mark.
    pub note: String,
    /// Waiting for Windows: an arc turns around the disc.
    pub busy: bool,
    /// A failed connection turns the note and the disc red.
    pub alert: bool,
}

/// One set of coordinates for drawing, hit-testing, the hover, the
/// connecting arc and the detail label. All positions are in tile DIPs.
#[derive(Default, PartialEq)]
struct LinkLayout {
    rows: Vec<Rect>,
    headings: Vec<(&'static str, f32)>,
    rule: Option<f32>,
    height: f32,
}

impl LinkLayout {
    fn new(kind: Kind, rows: &[LinkRow], room: f32) -> Self {
        let arrange = |step: f32, pad: f32, heading: f32, gap: f32| {
            let mut layout = Self::default();
            let mut y = LINKS_H + pad;
            let mut previous = None;
            for row in rows {
                if previous != Some(row.group) {
                    if let Some(key) = row.group.heading(kind) {
                        layout.headings.push((key, y + (heading - LABEL_H) / 2.0));
                        y += heading;
                    } else if row.group == LinkGroup::Settings && previous.is_some() {
                        layout.rule = Some(y + gap / 2.0 - 1.0);
                        y += gap;
                    }
                    previous = Some(row.group);
                }
                layout.rows.push((6.0, y, W - 12.0, step - 2.0));
                y += step;
            }
            if !rows.is_empty() {
                layout.height = y + pad - LINKS_H;
            }
            layout
        };
        let normal = arrange(DEVICE_H, 6.0, 18.0, 8.0);
        if normal.height > room {
            // Tighten the gaps first on short screens and over an
            // expanded mixer. Even here the 26-DIP discs fit their rows.
            arrange(30.0, 4.0, LABEL_H, 6.0)
        } else {
            normal
        }
    }

    fn hit(&self, x: f32, y: f32) -> Option<usize> {
        self.rows.iter().position(|&r| inside(r, x, y))
    }
}

struct LinksUi {
    holder: Holder,
    /// The tile's content, clipped to it as it unfolds.
    container: ContainerVisual,
    /// The list unfolded, and its rows' picture.
    list: Option<(Kind, Vec<LinkRow>)>,
    layout: LinkLayout,
    rows: SpriteVisual,
    words: CompositionDrawingSurface,
    rounds: [RoundButton; 2],
    /// Under the pointer over a radio's words (they open its list).
    highlight: SpriteVisual,
    /// Each chevron rotates down while its list is open.
    chevrons: [SpriteVisual; 2],
    /// The halves' names, a size under the media's titles to fit beside
    /// the chevrons.
    name_format: IDWriteTextFormat,
    /// A row's details, in a small dark label over the next row.
    tip: SpriteVisual,
    /// The compositor spins an arc around a device only while it connects.
    spinner: SpriteVisual,
    /// The busy row it turns around.
    spinning: Option<usize>,
}

/// A chevron's side, and its middle's distance from its half's end.
const CHEVRON: f32 = 16.0;
/// A failure's red: the note's, and the disc's, faint.
const ALERT: Color = Color::rgba(248, 113, 113, 255);
/// The connecting arc's box (around a 26-DIP disc) and one turn's time.
const SPINNER: f32 = 32.0;
const SPIN_MS: i64 = 900;
const CHEVRON_IN: f32 = 22.0;
/// How long a chevron takes to turn.
const CHEVRON_TURN_MS: i64 = 220;

/// The connections tile's two halves, Wi-Fi then Bluetooth: where each
/// starts (DIPs from the tile's left).
fn half_x(kind: Kind) -> f32 {
    match kind {
        Kind::Wifi => 0.0,
        Kind::Bluetooth => W / 2.0,
    }
}

/// A block's holder: a tile of glass of its own, or a fill in the panel.
enum Holder {
    Tile(Glass),
    Module(SpriteVisual),
}

impl Holder {
    fn new(
        gfx: &Gfx,
        parent: &ContainerVisual,
        look: Look,
        highlight: f32,
        s: f32,
        (hx, hy): (f32, f32),
        h: f32,
    ) -> Result<Self> {
        let c = &gfx.compositor;
        let px = |v: f32| (v * s).round();
        match look {
            Look::Tiles => {
                let r = TILE_R * s;
                let g = Glass::new(gfx, r, TILE_TINT, highlight, Edge::None)?;
                g.edge_light(gfx, r, s, highlight)?;
                g.set_bounds(hx, hy, px(W), px(h))?;
                let shadow = g.shadow(gfx, r, (16.0 * s).round(), s, true)?;
                parent.Children()?.InsertAtTop(&shadow)?;
                parent.Children()?.InsertAtTop(&g.frame)?;
                gfx.implicit(&g.frame.cast()?, &["Offset", "Size"], Motion::Panels.ms(EXPAND_MS))?;
                Ok(Holder::Tile(g))
            }
            Look::Panel => {
                let v = c.CreateSpriteVisual()?;
                v.SetBrush(&c.CreateColorBrushWithColor(gfx::ui_color(MODULE_FILL))?)?;
                v.SetOffset(v3(hx, hy))?;
                v.SetSize(v2(px(W), px(h)))?;
                rounded(gfx, &v, TILE_R * s)?;
                parent.Children()?.InsertAtTop(&v)?;
                gfx.implicit(&v.cast()?, &["Offset", "Size"], Motion::Panels.ms(EXPAND_MS))?;
                Ok(Holder::Module(v))
            }
        }
    }
}

pub struct ControlCenter {
    pub hwnd: HWND,
    lang: Lang,
    text: Color,
    s: f32,
    look: Look,
    /// The blocks' top left in the window (pixels), and the window's top
    /// left on screen.
    origin: (f32, f32),
    /// The first block's top in the window (pixels): the sound block's
    /// is below the connections tile.
    top: f32,
    /// The blocks' height as last laid out (DIPs).
    total_h: f32,
    /// Space below the anchor, excluding the panel rim and shadow.
    available_h: f32,
    window_at: (i32, i32),
    open: bool,
    /// The connections tile alone (the bar's network icon).
    only_links: bool,
    layout: Layout,
    devices: Vec<Device>,
    apps: Vec<AppVolume>,
    app_icons: Vec<Option<IconImage>>,
    level: f32,
    muted: bool,
    playing: Option<NowPlaying>,
    root: ContainerVisual,
    panel: Option<Glass>,
    sound_holder: Holder,
    /// The connections tile above the sound: its holder, its words (drawn
    /// again when the radios change) and its two buttons.
    /// Absent when opened from the bar's sound icon.
    links_ui: Option<LinksUi>,
    bright_ui: Option<BrightUi>,
    links: Links,
    /// Includes the separate glass shadow as well as the player itself.
    media_layer: ContainerVisual,
    /// The sound block's content, clipped to it as it opens.
    sound_box: ContainerVisual,
    _header: SpriteVisual,
    chip: SpriteVisual,
    chip_w: f32,
    chevron: SpriteVisual,
    /// The thick slider: its filled part (a box clipping the white fill
    /// and the dark speaker), the light speaker under it.
    volume_box: ContainerVisual,
    /// How loud the output plays now, in the filled part.
    volume_meter: SpriteVisual,
    /// The light speaker over the track, and the muted one, crossfading.
    speaker_on: SpriteVisual,
    speaker_off: SpriteVisual,
    /// Open: the lists (fading in), drawn on one surface, the chosen
    /// output's mark, the apps' sliders.
    lists: ContainerVisual,
    lists_surface: Option<(CompositionDrawingSurface, SpriteVisual)>,
    rows: Vec<AppRow>,
    /// Makes the apps' grey icons (one factory for every row).
    grey_icons: CompositionEffectFactory,
    sound_highlight: SpriteVisual,
    sound_highlight_shape: CompositionRoundedRectangleGeometry,
    /// What is playing: its block's content (it moves down as the sound
    /// block opens), the tracks, the progress bar and the buttons.
    media_box: ContainerVisual,
    track: Option<Track>,
    leaving: Vec<Visual>,
    progress: SpriteVisual,
    progress_box: ContainerVisual,
    knob: SpriteVisual,
    times: SpriteVisual,
    times_surface: CompositionDrawingSurface,
    previous: GlyphButton,
    play: GlyphButton,
    next: GlyphButton,
    media_highlight: SpriteVisual,
    hovered: Option<Hit>,
    held: Option<Held>,
    pressed: Option<Hit>,
    /// Last client point while tracking the pointer. A scan can move
    /// an entire row or a heading underneath a stationary pointer.
    pointer: Option<(i32, i32)>,
    title_format: IDWriteTextFormat,
    small_format: IDWriteTextFormat,
    caption_format: IDWriteTextFormat,
    glyph_format: IDWriteTextFormat,
    big_glyph_format: IDWriteTextFormat,
    badge_format: IDWriteTextFormat,
    /// The icon font at the captions' size (a network's lock).
    caption_format_icon: IDWriteTextFormat,
    _target: DesktopWindowTarget,
}

impl ControlCenter {
    /// Opens below `anchor` (a bar icon's bottom middle, on screen),
    /// coming out of it, without taking the focus; `open`: the sound
    /// block open (the bar's sound icon).
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        gfx: &Gfx,
        class: PCWSTR,
        config: &Config,
        lang: Lang,
        anchor: POINT,
        right: Option<i32>,
        look: Look,
        open: bool,
        only_links: bool,
        level: f32,
        muted: bool,
        devices: Vec<Device>,
        apps: Vec<AppVolume>,
        app_icons: Vec<Option<IconImage>>,
        playing: Option<NowPlaying>,
        links: Links,
        screens: Vec<Screen>,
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
        let gap = if look == Look::Tiles { TILE_GAP } else { PANEL_PAD };
        let has_media = !only_links && playing.is_some();
        let lay = layout(open, devices.len(), apps.len(), gap, has_media);
        let inset = if look == Look::Panel { PANEL_PAD } else { 0.0 };
        // The network icon opens connections alone. The full Control Center
        // places them above sound. Opening the mixer directly omits them.
        let with_links = only_links || !open;
        let bright_room = if !only_links && with_links { brightness_room(screens.len(), gap) } else { 0.0 };
        let room = if with_links { LINKS_H + gap } else { 0.0 } + bright_room;
        let m = (SHADOW * s).round();
        let pw = ((W + 2.0 * inset) * s).round();
        // Its right edge on the bar's last capsule's (as the volume
        // indicator), else centred under the icon.
        let x = match right {
            Some(r) => r - pw as i32,
            None => anchor.x - (pw / 2.0) as i32,
        }
        .clamp(screen.left + 8, (screen.right - pw as i32 - 8).max(screen.left));
        let y = anchor.y + (GAP * s) as i32;
        let window = RECT {
            left: x - m as i32,
            top: y - m as i32,
            right: x + (pw + m) as i32,
            bottom: y + (((if only_links { LINKS_H } else { room + lay.height } + 2.0 * inset) * s).round() + m) as i32,
        };
        let hwnd = crate::win::create_menu_window(class, window)?;
        let (target, root) = gfx.target(hwnd)?;
        let c = &gfx.compositor;
        let px = |v: f32| (v * s).round();
        // The sound block's top left: what is below it is placed from it.
        let origin = (m + px(inset), m + px(inset) + px(room));
        let highlight = config.theme.glass_highlight;
        let text = config.theme.text;

        // The holders: the panel round the blocks, the blocks' glass or fill.
        let panel = if look == Look::Panel {
            let r = (TILE_R + PANEL_PAD) * s;
            let g = Glass::new(gfx, r, PANEL_TINT, highlight, Edge::None)?;
            g.edge_light(gfx, r, s, highlight)?;
            g.set_bounds(m, m, pw, px(if only_links { LINKS_H } else { room + lay.height } + 2.0 * PANEL_PAD))?;
            let shadow = g.shadow(gfx, r, m, s, true)?;
            root.Children()?.InsertAtTop(&shadow)?;
            root.Children()?.InsertAtTop(&g.frame)?;
            gfx.implicit(&g.frame.cast()?, &["Size"], Motion::Panels.ms(EXPAND_MS))?;
            Some(g)
        } else {
            None
        };
        let holder = |y: f32, h: f32| {
            Holder::new(gfx, &root, look, highlight, s, (origin.0, origin.1 + px(y)), h)
        };
        // Alone, the tile has no other block: theirs are kept out of sight.
        let unseen = || -> Result<Holder> { Ok(Holder::Module(c.CreateSpriteVisual()?)) };
        let sound_holder = if only_links { unseen()? } else { holder(0.0, lay.sound_h)? };
        let links_holder = if with_links { Some(holder(-room, LINKS_H)?) } else { None };
        // Keep the glass, shadow and clipped content together. Shrinking just
        // the glass would leave its nine-grid shadow below the sound block.
        let media_layer = c.CreateContainerVisual()?;
        media_layer.SetOffset(v3(origin.0, origin.1 + px(lay.media_y)))?;
        media_layer.SetSize(v2(px(W), px(MEDIA_H)))?;
        media_layer.SetIsVisible(has_media)?;
        gfx.implicit(&media_layer.cast()?, &["Offset"], Motion::Panels.ms(EXPAND_MS))?;
        if !only_links {
            Holder::new(gfx, &media_layer, look, highlight, s, (0.0, 0.0), MEDIA_H)?;
            root.Children()?.InsertAtTop(&media_layer)?;
        }

        // The sound block's content, clipped to it.
        let sound_box = c.CreateContainerVisual()?;
        sound_box.SetOffset(v3(origin.0, origin.1))?;
        sound_box.SetSize(v2(px(W), px(lay.sound_h)))?;
        sound_box.SetClip(&c.CreateInsetClip()?)?;
        gfx.implicit(&sound_box.cast()?, &["Offset", "Size"], Motion::Panels.ms(EXPAND_MS))?;
        root.Children()?.InsertAtTop(&sound_box)?;
        sound_box.SetIsVisible(!only_links)?;
        let sound_highlight = c.CreateSpriteVisual()?;
        sound_highlight.SetBrush(&c.CreateColorBrushWithColor(gfx::ui_color(text.with_alpha(0.12)))?)?;
        let sound_highlight_shape = c.CreateRoundedRectangleGeometry()?;
        gfx.bind(&sound_highlight_shape.cast()?, "Size", "frame.Size", &sound_highlight.cast()?)?;
        sound_highlight.SetClip(&c.CreateGeometricClipWithGeometry(&sound_highlight_shape)?)?;
        sound_highlight.SetOpacity(0.0)?;
        sound_box.Children()?.InsertAtTop(&sound_highlight)?;

        let font = &config.theme.font;
        let label_format = gfx.text_format(font, 13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        let title_format = gfx.text_format(font, 14.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        let small_format = gfx.text_format(font, 12.5, DWRITE_FONT_WEIGHT_NORMAL)?;
        let caption_format = gfx.text_format(font, 11.0, DWRITE_FONT_WEIGHT_NORMAL)?;
        let glyph_format = gfx.text_format(&config.theme.icon_font, 16.0, DWRITE_FONT_WEIGHT_NORMAL)?;
        let big_glyph_format = gfx.text_format(&config.theme.icon_font, 18.0, DWRITE_FONT_WEIGHT_NORMAL)?;
        let badge_format = gfx.text_format(&config.theme.icon_font, 7.5, DWRITE_FONT_WEIGHT_NORMAL)?;
        let caption_format_icon = gfx.text_format(&config.theme.icon_font, 12.0, DWRITE_FONT_WEIGHT_NORMAL)?;

        // The connections tile's content: words on one surface, the round
        // buttons over it.
        let links_ui = match links_holder {
            Some(holder) => {
                let links_box = c.CreateContainerVisual()?;
                links_box.SetOffset(v3(origin.0, origin.1 - px(room)))?;
                links_box.SetSize(v2(px(W), px(LINKS_H)))?;
                links_box.SetClip(&c.CreateInsetClip()?)?;
                gfx.implicit(&links_box.cast()?, &["Size"], Motion::Panels.ms(EXPAND_MS))?;
                root.Children()?.InsertAtTop(&links_box)?;
                let rows = c.CreateSpriteVisual()?;
                rows.SetOffset(v3(0.0, px(LINKS_H)))?;
                rows.SetOpacity(0.0)?;
                gfx.implicit(&rows.cast()?, &["Opacity"], Motion::Panels.ms(LIST_IN_MS))?;
                links_box.Children()?.InsertAtTop(&rows)?;
                let spinner = {
                    let side = px(SPINNER);
                    let surface = gfx.surface(side, side)?;
                    gfx.draw(&surface, s, |ctx| unsafe {
                        let factory = ctx.GetFactory()?;
                        let arc = factory.CreatePathGeometry()?;
                        let sink = arc.Open()?;
                        // A third of the ring, from its top, 2 DIPs thick.
                        let (mid, r) = (SPINNER / 2.0, SPINNER / 2.0 - 1.5);
                        let a = 120f32.to_radians();
                        sink.BeginFigure(v2(mid, mid - r), Common::D2D1_FIGURE_BEGIN_HOLLOW);
                        sink.AddArc(&D2D1_ARC_SEGMENT {
                            point: v2(mid + r * a.sin(), mid - r * a.cos()),
                            size: Common::D2D_SIZE_F { width: r, height: r },
                            rotationAngle: 0.0,
                            sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                            arcSize: D2D1_ARC_SIZE_SMALL,
                        });
                        sink.EndFigure(Common::D2D1_FIGURE_END_OPEN);
                        sink.Close()?;
                        let brush = ctx.CreateSolidColorBrush(&gfx::d2d_color(RADIO_ON), None)?;
                        let style = factory.CreateStrokeStyle(
                            &D2D1_STROKE_STYLE_PROPERTIES {
                                startCap: D2D1_CAP_STYLE_ROUND,
                                endCap: D2D1_CAP_STYLE_ROUND,
                                lineJoin: D2D1_LINE_JOIN_ROUND,
                                miterLimit: 10.0,
                                ..Default::default()
                            },
                            None,
                        )?;
                        ctx.DrawGeometry(&arc, &brush, 2.0, &style);
                        Ok(())
                    })?;
                    let v = gfx.sprite(&surface)?;
                    v.SetCenterPoint(v3(side / 2.0, side / 2.0))?;
                    v.SetIsVisible(false)?;
                    rows.Children()?.InsertAtTop(&v)?;
                    v
                };
                let highlight = c.CreateSpriteVisual()?;
                highlight.SetBrush(&c.CreateColorBrushWithColor(gfx::ui_color(text.with_alpha(0.12)))?)?;
                rounded(gfx, &highlight, (TILE_R - 6.0) * s)?;
                highlight.SetOpacity(0.0)?;
                links_box.Children()?.InsertAtTop(&highlight)?;
                gfx.implicit(&highlight.cast()?, &["Offset", "Size", "Opacity"], Motion::Panels.ms(crate::topbar::HOVER_MS))?;
                let words = gfx.surface(px(W), px(LINKS_H))?;
                links_box.Children()?.InsertAtTop(&gfx.sprite(&words)?)?;
                let round_at = |kind| (half_x(kind) + PX, (LINKS_H - ROUND) / 2.0);
                let rounds = [
                    RoundButton::new(gfx, &links_box, "\u{E701}", &glyph_format, round_at(Kind::Wifi), s, text)?,
                    RoundButton::new(gfx, &links_box, "\u{E702}", &glyph_format, round_at(Kind::Bluetooth), s, text)?,
                ];
                let chevron = |kind: Kind| -> Result<SpriteVisual> {
                    let side = px(CHEVRON);
                    let surface = gfx.surface(side, side)?;
                    let block = gfx.layout("\u{E76C}", &glyph_format, CHEVRON)?;
                    let (left, w) = block.ink();
                    gfx.draw(&surface, s, |ctx| {
                        gfx::draw_text(ctx, &block, (CHEVRON - w) / 2.0 - left, 0.0, text.with_alpha(0.6))
                    })?;
                    let v = gfx.sprite(&surface)?;
                    v.SetCenterPoint(v3(side / 2.0, side / 2.0))?;
                    let x = half_x(kind) + W / 2.0 - CHEVRON_IN - CHEVRON / 2.0;
                    v.SetOffset(v3(px(x), px((LINKS_H - CHEVRON) / 2.0)))?;
                    gfx.implicit(&v.cast()?, &["RotationAngleInDegrees"], Motion::Panels.ms(CHEVRON_TURN_MS))?;
                    links_box.Children()?.InsertAtTop(&v)?;
                    Ok(v)
                };
                let chevrons = [chevron(Kind::Wifi)?, chevron(Kind::Bluetooth)?];
                let tip = c.CreateSpriteVisual()?;
                tip.SetOpacity(0.0)?;
                gfx.implicit(&tip.cast()?, &["Opacity"], Motion::Panels.ms(140))?;
                links_box.Children()?.InsertAtTop(&tip)?;
                Some(LinksUi {
                    holder,
                    container: links_box,
                    list: None,
                    layout: LinkLayout::default(),
                    rows,
                    words,
                    rounds,
                    highlight,
                    chevrons,
                    name_format: label_format.clone(),
                    tip,
                    spinner,
                    spinning: None,
                })
            }
            None => None,
        };

        let header_surface = gfx.surface(px(W), px(PY + HEADER_H))?;
        let title = gfx.layout(lang.t("sound"), &label_format, HEADER_H)?;
        gfx.draw(&header_surface, s, |ctx| gfx::draw_text(ctx, &title, PX, PY, text))?;
        let header = gfx.sprite(&header_surface)?;
        sound_box.Children()?.InsertAtTop(&header)?;
        let chip = c.CreateSpriteVisual()?;
        sound_box.Children()?.InsertAtTop(&chip)?;
        let chevron = c.CreateSpriteVisual()?;
        gfx.implicit(&chevron.cast()?, &["RotationAngleInDegrees"], Motion::Panels.ms(EXPAND_MS))?;
        sound_box.Children()?.InsertAtTop(&chevron)?;

        // The thick slider.
        let t = slider_rect();
        let track_v = c.CreateSpriteVisual()?;
        track_v.SetBrush(&c.CreateColorBrushWithColor(gfx::ui_color(Color::rgba(255, 255, 255, 40)))?)?;
        track_v.SetOffset(v3(px(t.0), px(t.1)))?;
        track_v.SetSize(v2(px(t.2), px(t.3)))?;
        rounded(gfx, &track_v, px(t.3) / 2.0)?;
        sound_box.Children()?.InsertAtTop(&track_v)?;
        let zone = (px(SPEAKER_ZONE), px(t.3));
        // The speaker: light over the track (and the muted one, which
        // crossfades with it), dark over the white fill, whose box shows
        // it only where it is: draining, the fill wipes the muted one in.
        let speaker = |glyph: &str, color: Color| -> Result<SpriteVisual> {
            let surface = gfx.surface(zone.0, zone.1)?;
            let block = gfx.layout(glyph, &glyph_format, SLIDER_H)?;
            gfx.draw(&surface, s, |ctx| {
                gfx::draw_text(ctx, &block, (SPEAKER_ZONE - block.width) / 2.0 + 1.0, 0.0, color)
            })?;
            gfx.sprite(&surface)
        };
        let speaker_on = speaker("\u{E767}", text.with_alpha(0.85))?;
        let speaker_off = speaker("\u{E74F}", text.with_alpha(0.85))?;
        for (v, shown) in [(&speaker_on, !muted), (&speaker_off, muted)] {
            v.SetOffset(v3(px(t.0), px(t.1)))?;
            v.SetOpacity(if shown { 1.0 } else { 0.0 })?;
            gfx.implicit(&v.cast()?, &["Opacity"], Motion::Panels.ms(MUTE_FADE_MS))?;
            sound_box.Children()?.InsertAtTop(v)?;
        }
        let volume_box = c.CreateContainerVisual()?;
        volume_box.SetOffset(v3(px(t.0), px(t.1)))?;
        volume_box.SetSize(v2(0.0, px(t.3)))?;
        let box_shape = c.CreateRoundedRectangleGeometry()?;
        box_shape.SetCornerRadius(v2(px(t.3) / 2.0, px(t.3) / 2.0))?;
        gfx.bind(&box_shape.cast()?, "Size", "frame.Size", &volume_box.cast()?)?;
        volume_box.SetClip(&c.CreateGeometricClipWithGeometry(&box_shape)?)?;
        // Only non-drag changes animate Size (see set_level). An implicit
        // animation here would restart on every position sent by the mouse.
        let fill = c.CreateSpriteVisual()?;
        fill.SetBrush(&c.CreateColorBrushWithColor(gfx::ui_color(FILLED))?)?;
        fill.SetRelativeSizeAdjustment(v2(1.0, 1.0))?;
        volume_box.Children()?.InsertAtTop(&fill)?;
        // How loud it plays now: from the left, a share of the filled part
        // (whose box clips it).
        let volume_meter = c.CreateSpriteVisual()?;
        volume_meter.SetBrush(&c.CreateColorBrushWithColor(gfx::ui_color(METER))?)?;
        volume_meter.SetSize(v2(0.0, px(t.3)))?;
        gfx.implicit(&volume_meter.cast()?, &["Size"], Motion::Panels.ms(70))?;
        volume_box.Children()?.InsertAtTop(&volume_meter)?;
        volume_box.Children()?.InsertAtTop(&speaker("\u{E767}", Color::rgba(28, 30, 38, 255))?)?;
        sound_box.Children()?.InsertAtTop(&volume_box)?;

        // Open: the lists, under the slider.
        let lists = c.CreateContainerVisual()?;
        lists.SetSize(v2(px(W), px(lay.height)))?;
        lists.SetOpacity(if open { 1.0 } else { 0.0 })?;
        sound_box.Children()?.InsertAtTop(&lists)?;

        // What is playing.
        let media_box = c.CreateContainerVisual()?;
        media_box.SetSize(v2(px(W), px(MEDIA_H)))?;
        let media_shape = c.CreateRoundedRectangleGeometry()?;
        media_shape.SetCornerRadius(v2(TILE_R * s, TILE_R * s))?;
        gfx.bind(&media_shape.cast()?, "Size", "frame.Size", &media_box.cast()?)?;
        media_box.SetClip(&c.CreateGeometricClipWithGeometry(&media_shape)?)?;
        media_layer.Children()?.InsertAtTop(&media_box)?;
        let media_highlight = c.CreateSpriteVisual()?;
        media_highlight.SetBrush(&c.CreateColorBrushWithColor(gfx::ui_color(text.with_alpha(0.14)))?)?;
        let round = c.CreateRoundedRectangleGeometry()?;
        round.SetCornerRadius(v2(BUTTON / 2.0 * s, BUTTON / 2.0 * s))?;
        gfx.bind(&round.cast()?, "Size", "frame.Size", &media_highlight.cast()?)?;
        media_highlight.SetClip(&c.CreateGeometricClipWithGeometry(&round)?)?;
        media_highlight.SetOpacity(0.0)?;
        media_box.Children()?.InsertAtTop(&media_highlight)?;

        let pt = progress_track();
        let progress_box = c.CreateContainerVisual()?;
        progress_box.SetOffset(v3(px(pt.0), px(pt.1)))?;
        progress_box.SetSize(v2(px(pt.2), px(pt.3)))?;
        progress_box.SetCenterPoint(v3(0.0, px(pt.3) / 2.0))?;
        gfx.implicit(&progress_box.cast()?, &["Scale"], Motion::Panels.ms(HOVER_GROW_MS))?;
        let track_p = c.CreateSpriteVisual()?;
        track_p.SetBrush(&c.CreateColorBrushWithColor(gfx::ui_color(Color::rgba(255, 255, 255, 56)))?)?;
        track_p.SetSize(v2(px(pt.2), px(pt.3)))?;
        rounded(gfx, &track_p, px(pt.3) / 2.0)?;
        progress_box.Children()?.InsertAtTop(&track_p)?;
        let progress = c.CreateSpriteVisual()?;
        progress.SetBrush(&c.CreateColorBrushWithColor(gfx::ui_color(Color::rgba(255, 255, 255, 235)))?)?;
        progress.SetSize(v2(0.0, px(pt.3)))?;
        rounded(gfx, &progress, px(pt.3) / 2.0)?;
        progress_box.Children()?.InsertAtTop(&progress)?;
        let kd = px(KNOB);
        let knob_surface = gfx.surface(kd + 4.0, kd + 4.0)?;
        gfx.draw(&knob_surface, 1.0, |ctx| knob_disc(ctx, kd))?;
        let knob = gfx.sprite(&knob_surface)?;
        knob.SetSize(v2(kd + 4.0, kd + 4.0))?;
        knob.SetCenterPoint(v3((kd + 4.0) / 2.0, (kd + 4.0) / 2.0))?;
        let follow = c.CreateExpressionAnimationWithExpression(&HSTRING::from(format!(
            "Vector3(bar.Offset.X + part.Size.X - {r}, bar.Offset.Y + {mid} - {r}, 0)",
            r = (kd + 4.0) / 2.0,
            mid = px(pt.3) / 2.0,
        )))?;
        follow.SetReferenceParameter(h!("bar"), &progress_box)?;
        follow.SetReferenceParameter(h!("part"), &progress)?;
        knob.StartAnimation(h!("Offset"), &follow)?;
        knob.SetOpacity(0.0)?;
        knob.SetScale(windows_numerics::Vector3 { X: 0.4, Y: 0.4, Z: 1.0 })?;
        gfx.implicit(&knob.cast()?, &["Opacity", "Scale"], Motion::Panels.ms(HOVER_GROW_MS))?;
        let times_surface = gfx.surface(px(pt.2), px(16.0))?;
        let times = gfx.sprite(&times_surface)?;
        times.SetOffset(v3(px(pt.0), px(pt.1 + pt.3 + 5.0)))?;

        let previous = GlyphButton::new(gfx, &media_box, &[("\u{E892}", &big_glyph_format)], button_rect(Button::Previous), s, text, false)?;
        let play = GlyphButton::new(
            gfx,
            &media_box,
            &[("\u{E768}", &big_glyph_format), ("\u{E769}", &big_glyph_format)],
            button_rect(Button::PlayPause),
            s,
            text,
            true,
        )?;
        let next = GlyphButton::new(gfx, &media_box, &[("\u{E893}", &big_glyph_format)], button_rect(Button::Next), s, text, false)?;
        media_box.Children()?.InsertAtTop(&progress_box)?;
        media_box.Children()?.InsertAtTop(&knob)?;
        media_box.Children()?.InsertAtTop(&times)?;
        // The tile's rim of light, over the blurred cover (which covers
        // the glass's own), following the tile's size.
        let rim = c.CreateShapeVisual()?;
        rim.SetRelativeSizeAdjustment(v2(1.0, 1.0))?;
        let rim_shape = c.CreateRoundedRectangleGeometry()?;
        rim_shape.SetCornerRadius(v2(TILE_R * s - 0.5, TILE_R * s - 0.5))?;
        rim_shape.SetOffset(v2(0.5, 0.5))?;
        gfx.bind(&rim_shape.cast()?, "Size", "frame.Size - Vector2(1, 1)", &media_box.cast()?)?;
        let rim_sprite = c.CreateSpriteShapeWithGeometry(&rim_shape)?;
        rim_sprite.SetStrokeBrush(&c.CreateColorBrushWithColor(gfx::ui_color(Color::rgba(
            255,
            255,
            255,
            (70.0 * highlight).round() as u8,
        )))?)?;
        rim_sprite.SetStrokeThickness(1.0)?;
        rim.Shapes()?.Append(&rim_sprite)?;
        media_box.Children()?.InsertAtTop(&rim)?;

        let mut this = Self {
            hwnd,
            lang,
            text,
            s,
            look,
            origin,
            top: m + px(inset),
            total_h: if only_links { LINKS_H } else { room + lay.height },
            available_h: ((info.rcWork.bottom - y) as f32 - m) / s - 2.0 * inset,
            only_links,
            window_at: (window.left, window.top),
            open,
            layout: lay,
            devices,
            apps,
            app_icons,
            level,
            muted,
            playing: None,
            root: root.clone(),
            panel,
            sound_holder,
            links_ui,
            bright_ui: None,
            links,
            media_layer,
            sound_box,
            _header: header,
            chip,
            chip_w: 0.0,
            chevron,
            volume_box,
            volume_meter,
            speaker_on,
            speaker_off,
            lists,
            lists_surface: None,
            rows: Vec::new(),
            grey_icons: crate::effects::saturation(c, 0.0)?,
            sound_highlight,
            sound_highlight_shape,
            media_box,
            track: None,
            leaving: Vec::new(),
            progress,
            progress_box,
            knob,
            times,
            times_surface,
            previous,
            play,
            next,
            media_highlight,
            hovered: None,
            held: None,
            pressed: None,
            pointer: None,
            title_format,
            small_format,
            caption_format,
            glyph_format,
            big_glyph_format,
            badge_format,
            caption_format_icon,
            _target: target,
        };
        this.draw_chip(gfx)?;
        this.draw_links(gfx)?;
        this.set_screens(gfx, config, &screens)?;
        this.place_volume()?;
        this.build_lists(gfx)?;
        this.set_playing(gfx, playing)?;
        gfx.implicit(&this.sound_highlight.cast()?, &["Offset", "Size", "Opacity"], Motion::Panels.ms(crate::topbar::HOVER_MS))?;
        gfx.implicit(&this.media_highlight.cast()?, &["Offset", "Size", "Opacity"], Motion::Panels.ms(crate::topbar::HOVER_MS))?;
        gfx.implicit(&this.lists.cast()?, &["Opacity"], Motion::Panels.ms(LIST_IN_MS))?;

        // Comes out of the bar icon: grows from it as it fades in.
        root.SetCenterPoint(windows_numerics::Vector3 {
            X: (anchor.x - window.left) as f32,
            Y: (anchor.y - window.top) as f32,
            Z: 0.0,
        })?;
        root.SetOpacity(0.0)?;
        root.SetScale(windows_numerics::Vector3 { X: 0.6, Y: 0.6, Z: 1.0 })?;
        let ease = gfx.ease()?;
        let fade = c.CreateScalarKeyFrameAnimation()?;
        fade.InsertKeyFrameWithEasingFunction(1.0, 1.0, &ease)?;
        fade.SetDuration(span(OPEN_MS * 2 / 3))?;
        root.StartAnimation(h!("Opacity"), &fade)?;
        let grow = c.CreateVector3KeyFrameAnimation()?;
        grow.InsertKeyFrameWithEasingFunction(1.0, windows_numerics::Vector3 { X: 1.0, Y: 1.0, Z: 1.0 }, &ease)?;
        grow.SetDuration(span(OPEN_MS))?;
        root.StartAnimation(h!("Scale"), &grow)?;
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        Ok(this)
    }

    fn px(&self, v: f32) -> f32 {
        (v * self.s).round()
    }

    /// The radios changed: the buttons turn, the words follow.
    pub fn set_links(&mut self, gfx: &Gfx, links: Links) -> Result<()> {
        if links == self.links {
            return Ok(());
        }
        self.links = links;
        self.draw_links(gfx)
    }

    /// The connections tile's words (each radio's name, and the network
    /// joined or the devices connected) and its buttons' state.
    fn draw_links(&self, gfx: &Gfx) -> Result<()> {
        let Some(ui) = &self.links_ui else {
            return Ok(());
        };
        let l = &self.links;
        ui.rounds[0].show(l.wifi)?;
        ui.rounds[1].show(l.bluetooth)?;
        let lang = self.lang;
        let status = |state: Option<bool>, detail: Option<String>, none: &str| -> String {
            match state {
                None => lang.t("unavailable").to_string(),
                Some(false) => lang.t("radio_off").to_string(),
                Some(true) => detail.unwrap_or_else(|| lang.t(none).to_string()),
            }
        };
        let devices = match l.devices.as_slice() {
            [] => None,
            [one] => Some(one.clone()),
            [one, rest @ ..] => Some(format!("{one} +{}", rest.len())),
        };
        let halves = [
            (Kind::Wifi, "Wi-Fi", status(l.wifi, l.network.clone(), "not_connected")),
            (Kind::Bluetooth, "Bluetooth", status(l.bluetooth, devices, "radio_on")),
        ];
        // The chevron marks the label as a list opener. The round button
        // toggles the radio independently.
        let shown = ui.list.as_ref().map(|(k, _)| *k);
        for (i, kind) in [Kind::Wifi, Kind::Bluetooth].into_iter().enumerate() {
            ui.chevrons[i].SetRotationAngleInDegrees(if shown == Some(kind) { 90.0 } else { 0.0 })?;
        }
        let words_x = PX + ROUND + 8.0;
        let words_w = W / 2.0 - words_x - CHEVRON_IN - CHEVRON / 2.0 - 2.0;
        let mut blocks = Vec::new();
        for (kind, name, detail) in halves {
            blocks.push((
                half_x(kind),
                trimmed(gfx, name, &ui.name_format, words_w, 18.0)?,
                trimmed(gfx, &detail, &self.caption_format, words_w, 15.0)?,
            ));
        }
        let text = self.text;
        let top = LINKS_H / 2.0 - 17.0;
        gfx.draw(&ui.words, self.s, |ctx| {
            for (x, name, detail) in &blocks {
                gfx::draw_text(ctx, name, x + words_x, top, text)?;
                gfx::draw_text(ctx, detail, x + words_x, top + 18.0, text.with_alpha(0.6))?;
            }
            Ok(())
        })
    }

    /// The blocks' height (DIPs): the connections tile alone, or all.
    fn total(&self) -> f32 {
        if self.only_links { self.links_h() } else { self.links_room() + self.layout.height }
    }

    /// The room the tiles above the sound take (connections, brightness).
    fn links_room(&self) -> f32 {
        let links = if self.links_ui.is_some() { self.links_h() + self.gap() } else { 0.0 };
        links + self.bright_room()
    }

    fn bright_room(&self) -> f32 {
        brightness_room(self.bright_ui.as_ref().map_or(0, |b| b.screens.len()), self.gap())
    }

    /// Build off the visual tree, so changing the screens never leaves a
    /// previous row or tile shadow behind.
    fn brightness_tile(
        &self,
        gfx: &Gfx,
        config: &Config,
        label_format: &IDWriteTextFormat,
        screens: &[Screen],
    ) -> Result<BrightUi> {
        let c = &gfx.compositor;
        let (s, text) = (self.s, self.text);
        let px = |v: f32| (v * s).round();
        let h = bright_h(screens.len());
        let container = c.CreateContainerVisual()?;
        container.SetOffset(v3(self.origin.0, self.top + px(self.links_h() + self.gap())))?;
        container.SetSize(v2(px(W), px(h)))?;
        gfx.implicit(&container.cast()?, &["Offset"], Motion::Panels.ms(EXPAND_MS))?;
        Holder::new(gfx, &container, self.look, config.theme.glass_highlight, s, (0.0, 0.0), h)?;
        let words = gfx.surface(px(W), px(h))?;
        let title = gfx.layout(self.lang.t("brightness"), label_format, HEADER_H)?;
        let mut names = Vec::new();
        for (i, sc) in screens.iter().enumerate() {
            names.push((screen_slider(i).1 - 20.0, trimmed(gfx, &sc.name, &self.caption_format, W - 2.0 * PX, 16.0)?));
        }
        gfx.draw(&words, s, |ctx| {
            gfx::draw_text(ctx, &title, PX, PY, text)?;
            for (y, name) in &names {
                gfx::draw_text(ctx, name, PX, *y, text.with_alpha(0.6))?;
            }
            Ok(())
        })?;
        container.Children()?.InsertAtTop(&gfx.sprite(&words)?)?;
        let zone = (px(SPEAKER_ZONE), px(SLIDER_H));
        let sun = |color: Color| -> Result<SpriteVisual> {
            let surface = gfx.surface(zone.0, zone.1)?;
            let block = gfx.layout("\u{E706}", &self.glyph_format, SLIDER_H)?;
            gfx.draw(&surface, s, |ctx| {
                gfx::draw_text(ctx, &block, (SPEAKER_ZONE - block.width) / 2.0 + 1.0, 0.0, color)
            })?;
            gfx.sprite(&surface)
        };
        let mut fills = Vec::new();
        for i in 0..screens.len() {
            let t = screen_slider(i);
            let track = c.CreateSpriteVisual()?;
            track.SetBrush(&c.CreateColorBrushWithColor(gfx::ui_color(Color::rgba(255, 255, 255, 40)))?)?;
            track.SetOffset(v3(px(t.0), px(t.1)))?;
            track.SetSize(v2(px(t.2), px(t.3)))?;
            rounded(gfx, &track, px(t.3) / 2.0)?;
            container.Children()?.InsertAtTop(&track)?;
            let light = sun(text.with_alpha(0.85))?;
            light.SetOffset(v3(px(t.0), px(t.1)))?;
            container.Children()?.InsertAtTop(&light)?;
            let fill_box = c.CreateContainerVisual()?;
            fill_box.SetOffset(v3(px(t.0), px(t.1)))?;
            fill_box.SetSize(v2(0.0, px(t.3)))?;
            let shape = c.CreateRoundedRectangleGeometry()?;
            shape.SetCornerRadius(v2(px(t.3) / 2.0, px(t.3) / 2.0))?;
            gfx.bind(&shape.cast()?, "Size", "frame.Size", &fill_box.cast()?)?;
            fill_box.SetClip(&c.CreateGeometricClipWithGeometry(&shape)?)?;
            gfx.implicit(&fill_box.cast()?, &["Size"], Motion::Panels.ms(90))?;
            let fill = c.CreateSpriteVisual()?;
            fill.SetBrush(&c.CreateColorBrushWithColor(gfx::ui_color(Color::rgba(255, 255, 255, 238)))?)?;
            fill.SetRelativeSizeAdjustment(v2(1.0, 1.0))?;
            fill_box.Children()?.InsertAtTop(&fill)?;
            fill_box.Children()?.InsertAtTop(&sun(Color::rgba(28, 30, 38, 255))?)?;
            container.Children()?.InsertAtTop(&fill_box)?;
            fills.push(fill_box);
        }
        Ok(BrightUi { container, fills, screens: screens.to_vec() })
    }

    /// The screens' sliders at their levels: from the sun's zone to the
    /// end, as the volume's.
    fn place_brightness(&self) -> Result<()> {
        let Some(b) = &self.bright_ui else {
            return Ok(());
        };
        for (i, (fill, screen)) in b.fills.iter().zip(&b.screens).enumerate() {
            let t = screen_slider(i);
            let zone = self.px(SPEAKER_ZONE);
            let w = zone + ((self.px(t.2) - zone) * screen.level.clamp(0.0, 1.0)).round();
            fill.SetSize(v2(w, self.px(t.3)))?;
        }
        Ok(())
    }

    /// The worker can report a partial list before the other screens
    /// answer. Only the full Control Center has a brightness tile, even
    /// when its sound block has since been unfolded.
    pub fn set_screens(&mut self, gfx: &Gfx, config: &Config, screens: &[Screen]) -> Result<()> {
        let Some(links) = &self.links_ui else {
            return Ok(());
        };
        if self.only_links {
            return Ok(());
        }
        let held = match self.held {
            Some(Held::Screen(i)) => Some(i),
            _ => None,
        };
        if let Some(b) = &mut self.bright_ui
            && refresh_screen_levels(&mut b.screens, screens, held)
        {
            return self.place_brightness();
        }

        // An index no longer identifies the screen that was pressed.
        // Invalidate it before releasing capture or doing fallible work.
        if held.is_some() {
            self.held = None;
            unsafe {
                if GetCapture() == self.hwnd {
                    let _ = ReleaseCapture();
                }
            }
        }
        if matches!(self.hovered, Some(Hit::Screen(_))) {
            self.hovered = None;
        }
        if let Some(old) = self.bright_ui.take() {
            self.root.Children()?.Remove(&old.container)?;
        }
        if !screens.is_empty() {
            let b = self.brightness_tile(gfx, config, &links.name_format, screens)?;
            self.root.Children()?.InsertAtTop(&b.container)?;
            self.bright_ui = Some(b);
            self.place_brightness()?;
        }
        if self.total_h != self.total() {
            self.position_blocks(gfx, false)?;
        }
        Ok(())
    }

    /// The level at a point's x on screen `i`'s slider.
    fn screen_level(i: usize, sx: f32) -> f32 {
        let t = screen_slider(i);
        share((t.0 + SPEAKER_ZONE, t.1, t.2 - SPEAKER_ZONE, t.3), sx)
    }

    /// Screen `i` taken to `level`: its slider at once, the screen as the
    /// thread gets to it.
    fn drag_screen(&mut self, i: usize, level: f32) -> Action {
        let Some(screen) = self.bright_ui.as_mut().and_then(|b| b.screens.get_mut(i)) else {
            return Action::None;
        };
        screen.level = level;
        let _ = self.place_brightness();
        Action::SetBrightness(i, level)
    }

    /// The connections tile's height, with its list.
    fn links_h(&self) -> f32 {
        LINKS_H + self.links_ui.as_ref().map_or(0.0, |u| u.layout.height)
    }

    /// Row `i`'s details in a dark label just under it (above it for the
    /// last rows, which the tile's end would cut).
    fn show_tip(&self, gfx: &Gfx, i: usize) -> Result<()> {
        let Some(ui) = &self.links_ui else {
            return Ok(());
        };
        let Some((_, rows)) = &ui.list else {
            return Ok(());
        };
        let Some(row) = rows.get(i).filter(|r| !r.detail.is_empty()) else {
            return Ok(());
        };
        let s = self.s;
        let block = trimmed(gfx, &row.detail, &self.caption_format, W - 32.0, 22.0)?;
        let (w, h) = (block.width + 20.0, 22.0);
        let surface = gfx.surface((w * s).round(), (h * s).round())?;
        let text = self.text;
        gfx.draw(&surface, s, |ctx| {
            gfx::fill_rounded(ctx, gfx::rect(0.0, 0.0, w, h), h / 2.0, Color::rgba(14, 15, 20, 235))?;
            gfx::draw_text(ctx, &block, 10.0, 0.0, text.with_alpha(0.9))
        })?;
        ui.tip.SetBrush(&gfx.compositor.CreateSurfaceBrushWithSurface(&surface)?)?;
        ui.tip.SetSize(v2((w * s).round(), (h * s).round()))?;
        let Some(&r) = ui.layout.rows.get(i) else {
            return Ok(());
        };
        let below = r.1 + r.3 + 2.0;
        let y = if below + h <= self.links_h() - 4.0 { below } else { r.1 - h - 2.0 };
        let x = (r.0 + 44.0).min(W - w - 6.0);
        ui.tip.SetOffset(v3((x * s).round(), (y * s).round()))?;
        ui.tip.SetOpacity(1.0)
    }

    fn hide_tip(&self) -> Result<()> {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_TIP);
        }
        match &self.links_ui {
            Some(ui) => ui.tip.SetOpacity(0.0),
            None => Ok(()),
        }
    }

    /// The radio whose list is folded into the tile.
    pub fn list_kind(&self) -> Option<Kind> {
        self.links_ui.as_ref()?.list.as_ref().map(|(k, _)| *k)
    }

    /// Folds a radio's list into the tile (or refreshes it), or away; the
    /// blocks below move to make room.
    pub fn show_list(&mut self, gfx: &Gfx, list: Option<(Kind, Vec<LinkRow>)>) -> Result<()> {
        let list = list.filter(|(_, rows)| !rows.is_empty());
        let Some(ui) = self.links_ui.as_mut() else {
            return Ok(());
        };
        if ui.list == list {
            return Ok(());
        }
        let opening = ui.list.is_none() && list.is_some();
        ui.list = list;
        if opening || ui.list.is_none() {
            ui.rows.SetOpacity(if ui.list.is_some() { 1.0 } else { 0.0 })?;
        }
        self.draw_links(gfx)?;
        self.position_blocks(gfx, true)
    }

    /// The rows can also need a tighter layout when the lower tiles grow.
    fn place_link_rows(&mut self, gfx: &Gfx, changed: bool) -> Result<()> {
        let below = if self.only_links { 0.0 } else { self.gap() + self.bright_room() + self.layout.height };
        let room = self.available_h - LINKS_H - below;
        let Some(ui) = &mut self.links_ui else {
            return Ok(());
        };
        let layout = ui.list.as_ref().map(|(kind, rows)| LinkLayout::new(*kind, rows, room)).unwrap_or_default();
        if !changed && layout == ui.layout {
            return Ok(());
        }
        // A refresh between press and release can put a different network
        // or device under the very same index.
        if matches!(self.pressed, Some(Hit::LinkRow(_))) {
            self.pressed = None;
            unsafe {
                if GetCapture() == self.hwnd {
                    let _ = ReleaseCapture();
                }
            }
        }
        if matches!(self.hovered, Some(Hit::LinkRow(_))) {
            self.hovered = None;
            ui.highlight.SetOpacity(0.0)?;
        }
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_TIP);
        }
        ui.tip.SetOpacity(0.0)?;
        ui.layout = layout;
        let s = self.s;
        let text = self.text;
        if let Some((_, rows)) = &ui.list {
            let h = ui.layout.height;
            let surface = gfx.surface((W * s).round(), (h * s).round())?;
            let mut headings = Vec::new();
            for &(key, y) in &ui.layout.headings {
                headings.push((gfx.layout(self.lang.t(key), &self.caption_format, LABEL_H)?, y - LINKS_H));
            }
            let mut blocks = Vec::new();
            for (i, r) in rows.iter().enumerate() {
                let rect = ui.layout.rows[i];
                let note = (!r.note.is_empty())
                    .then(|| gfx.layout(&r.note, &self.caption_format, rect.3))
                    .transpose()?;
                // The lock's and the check's columns kept free, or the note's.
                let right = note.as_ref().map_or(52.0, |n| (n.width + 12.0).max(52.0));
                blocks.push((
                    rect,
                    gfx.layout(&r.glyph.to_string(), &self.glyph_format, 26.0)?,
                    r.ghost.map(|g| gfx.layout(&g.to_string(), &self.glyph_format, 26.0)).transpose()?,
                    trimmed(gfx, &r.label, &self.small_format, rect.2 - 8.0 - 26.0 - 10.0 - right, rect.3)?,
                    (r.on, r.secured, r.busy, r.alert),
                    note,
                ));
            }
            let check = gfx.layout("\u{E73E}", &self.glyph_format, DEVICE_H)?;
            let lock = gfx.layout("\u{E72E}", &self.caption_format_icon, DEVICE_H)?;
            gfx.draw(&surface, s, |ctx| {
                // A single physical pixel, even at 125 or 150 percent.
                let rule = |y: f32, alpha| {
                    let x = (PX * s).round() / s;
                    let line = gfx::rect(x, (y * s).round() / s, W - 2.0 * x, 1.0 / s);
                    gfx::fill_rounded(ctx, line, 0.0, Color::rgba(255, 255, 255, alpha))
                };
                rule(0.0, 28)?;
                if let Some(y) = ui.layout.rule {
                    rule(y - LINKS_H, 42)?;
                }
                for (heading, y) in &headings {
                    gfx::draw_text(ctx, heading, PX, *y, text.with_alpha(0.63))?;
                }
                for (r, glyph, ghost, label, (on, secured, busy, alert), note) in &blocks {
                    let y = r.1 - LINKS_H;
                    if *on {
                        gfx::fill_rounded(ctx, gfx::rect(r.0, y, r.2, r.3), 10.0, Color::rgba(255, 255, 255, 24))?;
                    }
                    let (cx, cy) = (r.0 + 8.0, y + (r.3 - 26.0) / 2.0);
                    // Busy, grey as when off: the arc around it says it.
                    let disc = match (*on, *busy, *alert) {
                        (_, _, true) => ALERT.with_alpha(0.3),
                        (true, false, false) => RADIO_ON,
                        _ => Color::rgba(255, 255, 255, 30),
                    };
                    gfx::fill_rounded(ctx, gfx::rect(cx, cy, 26.0, 26.0), 13.0, disc)?;
                    // The signal's bars line up with the full glyph's: both
                    // placed by the full one's ink.
                    let (left, w) = ghost.as_ref().unwrap_or(glyph).ink();
                    let gx = cx + (26.0 - w) / 2.0 - left;
                    if let Some(g) = ghost {
                        gfx::draw_text(ctx, g, gx, cy, text.with_alpha(0.28))?;
                    }
                    gfx::draw_text(ctx, glyph, gx, cy, text)?;
                    gfx::draw_text(ctx, label, cx + 26.0 + 10.0, y, text.with_alpha(0.92))?;
                    let right = r.0 + r.2 - 8.0;
                    if let Some(n) = note {
                        let color = if *alert { ALERT } else { text.with_alpha(0.6) };
                        gfx::draw_text(ctx, n, right - n.width, y, color)?;
                        continue;
                    }
                    let icon_y = y + (r.3 - DEVICE_H) / 2.0;
                    if *on {
                        gfx::draw_text(ctx, &check, right - check.width, icon_y, text)?;
                    }
                    if *secured {
                        let (ll, lw) = lock.ink();
                        gfx::draw_text(ctx, &lock, right - 26.0 - lw - ll, icon_y, text.with_alpha(0.5))?;
                    }
                }
                Ok(())
            })?;
            ui.rows.SetBrush(&gfx.compositor.CreateSurfaceBrushWithSurface(&surface)?)?;
            ui.rows.SetSize(v2((W * s).round(), (h * s).round()))?;
        }
        let busy = ui.list.as_ref().and_then(|(_, rows)| rows.iter().position(|r| r.busy));
        // The index can stay the same while a heading above it changes.
        if busy.is_some() || ui.spinning.is_some() {
            match busy {
                Some(i) => {
                    let rect = ui.layout.rows[i];
                    let inset = (SPINNER - 26.0) / 2.0;
                    let (x, y) = (rect.0 + 8.0 - inset, rect.1 - LINKS_H + (rect.3 - 26.0) / 2.0 - inset);
                    ui.spinner.SetOffset(v3((x * s).round(), (y * s).round()))?;
                    ui.spinner.SetIsVisible(true)?;
                    if ui.spinning.is_none() {
                        let c = &gfx.compositor;
                        let turn = c.CreateScalarKeyFrameAnimation()?;
                        turn.InsertKeyFrame(0.0, 0.0)?;
                        turn.InsertKeyFrameWithEasingFunction(1.0, 360.0, &c.CreateLinearEasingFunction()?)?;
                        turn.SetDuration(span(SPIN_MS))?;
                        turn.SetIterationBehavior(AnimationIterationBehavior::Forever)?;
                        ui.spinner.StartAnimation(h!("RotationAngleInDegrees"), &turn)?;
                    }
                }
                None => {
                    ui.spinner.StopAnimation(h!("RotationAngleInDegrees"))?;
                    ui.spinner.SetIsVisible(false)?;
                }
            }
            ui.spinning = busy;
        }
        Ok(())
    }

    fn gap(&self) -> f32 {
        if self.look == Look::Tiles { TILE_GAP } else { PANEL_PAD }
    }

    /// The output chip, right in the header: the default output's short
    /// name and a chevron (turned while the block is open).
    fn draw_chip(&mut self, gfx: &Gfx) -> Result<()> {
        let s = self.s;
        let name = self
            .devices
            .iter()
            .find(|d| d.default)
            .map(|d| short_name(&d.name))
            .unwrap_or_default();
        let words = trimmed(gfx, &name, &self.small_format, 150.0, HEADER_H)?;
        let w = 9.0 + words.width + 6.0 + 10.0 + 8.0;
        self.chip_w = w;
        let surface = gfx.surface(self.px(w), self.px(HEADER_H))?;
        let text = self.text;
        gfx.draw(&surface, s, |ctx| {
            gfx::fill_rounded(ctx, gfx::rect(0.0, 0.0, w, HEADER_H), HEADER_H / 2.0, Color::rgba(255, 255, 255, 30))?;
            gfx::draw_text(ctx, &words, 9.0, 0.0, text.with_alpha(0.88))
        })?;
        self.chip.SetBrush(&gfx.compositor.CreateSurfaceBrushWithSurface(&surface)?)?;
        self.chip.SetSize(v2(self.px(w), self.px(HEADER_H)))?;
        self.chip.SetOffset(v3(self.px(W - PX - w), self.px(PY)))?;
        let side = self.px(10.0);
        let chevron = gfx.surface(side, side)?;
        gfx.draw(&chevron, s, |ctx| unsafe {
            let brush = ctx.CreateSolidColorBrush(&gfx::d2d_color(text.with_alpha(0.88)), None)?;
            let style = ctx.GetFactory()?.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    miterLimit: 10.0,
                    ..Default::default()
                },
                None,
            )?;
            ctx.DrawLine(v2(2.0, 3.5), v2(5.0, 6.5), &brush, 1.4, &style);
            ctx.DrawLine(v2(5.0, 6.5), v2(8.0, 3.5), &brush, 1.4, &style);
            Ok(())
        })?;
        self.chevron.SetBrush(&gfx.compositor.CreateSurfaceBrushWithSurface(&chevron)?)?;
        self.chevron.SetSize(v2(side, side))?;
        self.chevron.SetCenterPoint(v3(side / 2.0, side / 2.0))?;
        self.chevron.SetOffset(v3(
            self.px(W - PX - 8.0 - 10.0),
            self.px(PY + (HEADER_H - 10.0) / 2.0),
        ))?;
        self.chevron.SetRotationAngleInDegrees(if self.open { 180.0 } else { 0.0 })
    }

    fn chip_rect(&self) -> Rect {
        (W - PX - self.chip_w, PY, self.chip_w, HEADER_H)
    }

    /// At any positive volume the fill covers the whole speaker glyph
    /// for contrast. Muting or setting zero volume clears the fill.
    fn volume_size(&self) -> windows_numerics::Vector2 {
        let t = slider_rect();
        let w = if self.muted || self.level <= 0.0 {
            0.0
        } else {
            self.px(SPEAKER_ZONE) + ((self.px(t.2) - self.px(SPEAKER_ZONE)) * self.level).round()
        };
        v2(w, self.px(t.3))
    }

    /// How loud the output and each app play now (0 to 1), as read: the
    /// bright part of their sliders' filled part.
    pub fn set_peaks(&self, output: f32, apps: &[(String, f32)]) -> Result<()> {
        // Scale the entire fill so silence also clears the speaker zone.
        let t = slider_rect();
        let w = (self.volume_size().X * meter_share(output)).round();
        self.volume_meter.SetSize(v2(w, self.px(t.3)))?;
        for (i, (a, row)) in self.apps.iter().zip(&self.rows).enumerate() {
            let peak = apps.iter().find(|(k, _)| *k == a.key).map(|(_, p)| *p).unwrap_or(0.0);
            let t = app_track(&self.layout, i);
            let shown = if a.muted { 0.0 } else { a.level };
            let w = (self.px(t.2) * shown * meter_share(peak)).round();
            row.meter.SetSize(v2(w, self.px(t.3)))?;
        }
        Ok(())
    }

    fn place_volume(&self) -> Result<()> {
        self.volume_box.SetSize(self.volume_size())
    }

    /// The volume and mute changed (here or elsewhere). Muted, the slider
    /// drains as the speaker turns to the muted one; heard again, it fills
    /// back a moment later.
    pub fn set_level(&mut self, gfx: &Gfx, level: f32, muted: bool) -> Result<()> {
        // Hardware may report a stepped value while dragging. Let the
        // pointer own the fill until we reconcile on release or capture loss.
        if matches!(self.held, Some(Held::Volume { moved: true, .. })) {
            return Ok(());
        }
        let toggled = muted != self.muted;
        if !toggled && self.level == level {
            return Ok(());
        }
        self.level = level;
        self.muted = muted;
        let anim = gfx.compositor.CreateVector2KeyFrameAnimation()?;
        if !toggled {
            anim.InsertKeyFrameWithEasingFunction(1.0, self.volume_size(), &gfx.ease()?)?;
            anim.SetDuration(span(90))?;
            return self.volume_box.StartAnimation(h!("Size"), &anim);
        }
        self.speaker_on.SetOpacity(if muted { 0.0 } else { 1.0 })?;
        self.speaker_off.SetOpacity(if muted { 1.0 } else { 0.0 })?;
        anim.InsertKeyFrameWithEasingFunction(1.0, self.volume_size(), &mute_ease(gfx, muted)?)?;
        anim.SetDuration(span(DRAIN_MS))?;
        if !muted {
            anim.SetDelayTime(span(REFILL_DELAY_MS))?;
        }
        self.volume_box.StartAnimation(h!("Size"), &anim)
    }

    /// The outputs changed (another default, one plugged in or out).
    pub fn set_devices(&mut self, gfx: &Gfx, devices: Vec<Device>) -> Result<()> {
        if devices == self.devices {
            return Ok(());
        }
        let count = devices.len() != self.devices.len();
        self.devices = devices;
        self.draw_chip(gfx)?;
        if count {
            self.relayout(gfx)
        } else {
            self.build_lists(gfx)
        }
    }

    /// The apps' sound changed: their sliders follow, the lists are drawn
    /// again if apps came or went.
    pub fn set_apps(&mut self, gfx: &Gfx, apps: Vec<AppVolume>, icons: Vec<Option<IconImage>>) -> Result<()> {
        let same = apps.len() == self.apps.len() && apps.iter().zip(&self.apps).all(|(a, b)| a.key == b.key);
        let was_muted: Vec<bool> = self.apps.iter().map(|a| a.muted).collect();
        self.apps = apps;
        self.app_icons = icons;
        if !same {
            return self.relayout(gfx);
        }
        // Muted elsewhere (the app itself, Windows's mixer): the same
        // motion as here.
        for i in 0..self.apps.len() {
            if matches!(self.held, Some(Held::App(k)) if k == i) {
                continue;
            }
            if was_muted.get(i) != Some(&self.apps[i].muted) {
                self.mute_row(gfx, i)?;
            } else {
                self.fill_app(gfx, i, LEVEL_GLIDE_MS, 0)?;
            }
        }
        Ok(())
    }

    /// The sound block's size changed (opened, closed, rows came or
    /// went): everything glides to the new layout; a taller window first,
    /// a shorter one once the motion is done.
    fn relayout(&mut self, gfx: &Gfx) -> Result<()> {
        self.layout_blocks(gfx)?;
        self.build_lists(gfx)
    }

    fn layout_blocks(&mut self, gfx: &Gfx) -> Result<()> {
        self.layout = layout(self.open, self.devices.len(), self.apps.len(), self.gap(), self.playing.is_some());
        self.position_blocks(gfx, false)
    }

    /// A change above the sound block can move it without rebuilding its
    /// rows or interrupting the apps' meters and mute animations.
    fn position_blocks(&mut self, gfx: &Gfx, links_changed: bool) -> Result<()> {
        self.place_link_rows(gfx, links_changed)?;
        let old = self.total_h;
        let l = &self.layout;
        self.total_h = self.total();
        if self.total_h > old {
            self.size_window();
        } else if self.total_h < old {
            unsafe {
                SetTimer(Some(self.hwnd), TIMER_SHRINK, Motion::Panels.wait(EXPAND_MS as u64) + 40, None);
            }
        }
        // The sound block's top: under the connections tile, which grows
        // with its list.
        self.origin.1 = self.top + (self.links_room() * self.s).round();
        let (s, origin) = (self.s, self.origin);
        let px = |v: f32| (v * s).round();
        if let Some(ui) = &self.links_ui {
            let h = px(self.links_h());
            match &ui.holder {
                Holder::Tile(g) => g.frame.SetSize(v2(px(W), h))?,
                Holder::Module(v) => v.SetSize(v2(px(W), h))?,
            }
            ui.container.SetSize(v2(px(W), h))?;
        }
        if let Some(b) = &self.bright_ui {
            b.container.SetOffset(v3(origin.0, self.top + px(self.links_h() + self.gap())))?;
        }
        match &self.sound_holder {
            Holder::Tile(g) => {
                g.frame.SetOffset(v3(origin.0, origin.1))?;
                g.frame.SetSize(v2(px(W), px(l.sound_h)))?;
            }
            Holder::Module(v) => {
                v.SetOffset(v3(origin.0, origin.1))?;
                v.SetSize(v2(px(W), px(l.sound_h)))?;
            }
        }
        self.sound_box.SetOffset(v3(origin.0, origin.1))?;
        self.media_layer.SetOffset(v3(origin.0, origin.1 + px(l.media_y)))?;
        if let Some(p) = &self.panel {
            p.frame.SetSize(v2(px(W + 2.0 * PANEL_PAD), px(self.total() + 2.0 * PANEL_PAD)))?;
        }
        self.sound_box.SetSize(v2(px(W), px(l.sound_h)))?;
        self.lists.SetSize(v2(px(W), px(l.height)))?;
        if let Some((x, y)) = self.pointer
            && !self.holding()
        {
            self.set_hovered(gfx, self.hit(x, y))?;
        }
        Ok(())
    }

    /// The window's height for the current layout.
    fn size_window(&self) {
        let inset = if self.look == Look::Panel { PANEL_PAD } else { 0.0 };
        let m = (SHADOW * self.s).round();
        let h = ((self.total() + 2.0 * inset) * self.s).round() + 2.0 * m;
        let w = ((W + 2.0 * inset) * self.s).round() + 2.0 * m;
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                None,
                self.window_at.0,
                self.window_at.1,
                w as i32,
                h as i32,
                SWP_NOACTIVATE | SWP_NOZORDER,
            );
        }
    }

    pub fn on_timer(&mut self, gfx: &Gfx, id: usize) {
        if id == TIMER_TIP {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_TIP);
            }
            if let Some(Hit::LinkRow(i)) = self.hovered {
                let _ = self.show_tip(gfx, i);
            }
        }
        if id == TIMER_SHRINK {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_SHRINK);
            }
            self.size_window();
        }
    }

    /// Opens or closes the sound block.
    pub fn set_open(&mut self, gfx: &Gfx, open: bool) -> Result<()> {
        if open == self.open {
            return Ok(());
        }
        self.open = open;
        self.chevron.SetRotationAngleInDegrees(if open { 180.0 } else { 0.0 })?;
        // Opening, the lists fade in once the block has started to grow;
        // closing, they go first.
        let c = &gfx.compositor;
        let fade = c.CreateScalarKeyFrameAnimation()?;
        fade.InsertKeyFrameWithEasingFunction(1.0, if open { 1.0 } else { 0.0 }, &gfx.ease()?)?;
        fade.SetDuration(span(if open { LIST_IN_MS } else { LIST_OUT_MS }))?;
        if open {
            fade.SetDelayTime(span(60))?;
        }
        self.lists.StartAnimation(h!("Opacity"), &fade)?;
        self.relayout(gfx)
    }

    /// Draws the lists (outputs, apps) and places the apps' sliders.
    fn build_lists(&mut self, gfx: &Gfx) -> Result<()> {
        let s = self.s;
        let l = self.layout.clone();
        let c = &gfx.compositor;
        let (w, h) = (self.px(W), self.px(l.apps_y + self.apps.len().max(1) as f32 * APP_H + 8.0));
        let surface = gfx.surface(w, h)?;
        let text = self.text;
        let lang = self.lang;
        let outputs = gfx.layout(lang.t("outputs"), &self.caption_format, LABEL_H)?;
        let apps_title = gfx.layout(lang.t("apps_sound"), &self.caption_format, LABEL_H)?;
        let mut devices = Vec::new();
        for (i, d) in self.devices.iter().enumerate() {
            let r = device_rect(&l, i);
            let glyph = match d.kind {
                DeviceKind::Headphones => "\u{E7F6}",
                DeviceKind::Speakers => "\u{E7F5}",
                DeviceKind::Display => "\u{E7F4}",
                DeviceKind::Other => "\u{E767}",
            };
            devices.push((
                r,
                gfx.layout(glyph, &self.glyph_format, 26.0)?,
                trimmed(gfx, &d.name, &self.small_format, r.2 - 8.0 - 26.0 - 10.0 - 26.0, r.3)?,
                d.default,
            ));
        }
        let check = gfx.layout("\u{E73E}", &self.glyph_format, DEVICE_H)?;
        let tracks: Vec<Rect> = (0..self.apps.len()).map(|i| app_track(&l, i)).collect();
        let nothing = gfx.layout(lang.t("no_app_sound"), &self.small_format, APP_H)?;
        let none_out = gfx.layout(lang.t("no_output"), &self.small_format, DEVICE_H)?;
        gfx.draw(&surface, s, |ctx| {
            let line = Color::rgba(255, 255, 255, 22);
            gfx::fill_rounded(ctx, gfx::rect(0.0, l.sep1, W, 1.0), 0.0, line)?;
            gfx::fill_rounded(ctx, gfx::rect(0.0, l.sep2, W, 1.0), 0.0, line)?;
            gfx::draw_text(ctx, &outputs, PX, l.outputs_label, text.with_alpha(0.5))?;
            gfx::draw_text(ctx, &apps_title, PX, l.apps_label, text.with_alpha(0.5))?;
            if devices.is_empty() {
                gfx::draw_text(ctx, &none_out, PX, l.devices_y, text.with_alpha(0.5))?;
            }
            for (r, glyph, name, chosen) in &devices {
                if *chosen {
                    gfx::fill_rounded(ctx, gfx::rect(r.0, r.1, r.2, r.3), 10.0, Color::rgba(255, 255, 255, 24))?;
                }
                let (cx, cy) = (r.0 + 8.0, r.1 + (r.3 - 26.0) / 2.0);
                let disc = if *chosen { Color::rgba(59, 130, 246, 255) } else { Color::rgba(255, 255, 255, 30) };
                gfx::fill_rounded(ctx, gfx::rect(cx, cy, 26.0, 26.0), 13.0, disc)?;
                // Use the glyph's ink bounds to centre it in the disc.
                let (left, gw) = glyph.ink();
                gfx::draw_text(ctx, glyph, cx + (26.0 - gw) / 2.0 - left, cy, text)?;
                gfx::draw_text(ctx, name, cx + 26.0 + 10.0, r.1, text.with_alpha(0.92))?;
                if *chosen {
                    gfx::draw_text(ctx, &check, r.0 + r.2 - 8.0 - check.width, r.1 - 1.0, text)?;
                }
            }
            if tracks.is_empty() {
                gfx::draw_text(ctx, &nothing, PX, l.apps_y, text.with_alpha(0.5))?;
            }
            for t in &tracks {
                gfx::fill_rounded(ctx, gfx::rect(t.0, t.1, t.2, t.3), t.3 / 2.0, Color::rgba(255, 255, 255, 46))?;
            }
            Ok(())
        })?;
        match &self.lists_surface {
            Some((_, v)) => v.SetBrush(&c.CreateSurfaceBrushWithSurface(&surface)?)?,
            None => {
                let v = gfx.sprite(&surface)?;
                self.lists.Children()?.InsertAtTop(&v)?;
                self.lists_surface = Some((surface.clone(), v));
            }
        }
        if let Some((_, v)) = &self.lists_surface {
            v.SetSize(v2(w, h))?;
        }
        if let Some((slot, _)) = self.lists_surface.as_mut() {
            *slot = surface;
        }
        // The apps' rows: visuals of their own, which move.
        for r in self.rows.drain(..) {
            for v in [r.icon.cast::<Visual>()?, r.name.cast()?, r.fill.cast()?, r.meter.cast()?, r.knob.cast()?] {
                let _ = self.lists.Children()?.Remove(&v);
            }
        }
        let kd = self.px(MINI_KNOB);
        let knob_surface = gfx.surface(kd + 4.0, kd + 4.0)?;
        gfx.draw(&knob_surface, 1.0, |ctx| knob_disc(ctx, kd))?;
        // The muted badge: a red disc with a muted speaker, ringed with the
        // glass's dark so that it stands off the icon.
        let badge_px = self.px(BADGE);
        let badge_surface = gfx.surface(badge_px, badge_px)?;
        let muted_glyph = gfx.layout("\u{E74F}", &self.badge_format, BADGE)?;
        gfx.draw(&badge_surface, s, |ctx| {
            gfx::fill_rounded(ctx, gfx::rect(0.0, 0.0, BADGE, BADGE), BADGE / 2.0, Color::rgba(26, 28, 36, 255))?;
            let r = BADGE - 3.0;
            gfx::fill_rounded(ctx, gfx::rect(1.5, 1.5, r, r), r / 2.0, Color::rgba(255, 69, 58, 255))?;
            gfx::draw_text(ctx, &muted_glyph, (BADGE - muted_glyph.width) / 2.0, 0.0, Color::rgba(255, 255, 255, 255))
        })?;
        // The system sounds have no program: a speaker instead.
        let speaker = gfx.layout("\u{E7F5}", &self.glyph_format, APP_ICON)?;
        let icon_px = self.px(APP_ICON);
        for i in 0..self.apps.len() {
            let ir = app_icon_rect(&l, i);
            let icon = c.CreateContainerVisual()?;
            icon.SetOffset(v3(self.px(ir.0), self.px(ir.1)))?;
            icon.SetSize(v2(icon_px, icon_px))?;
            icon.SetCenterPoint(v3(icon_px / 2.0, icon_px / 2.0))?;
            let art = gfx.surface(icon_px, icon_px)?;
            let image = self.app_icons.get(i).and_then(|x| x.clone());
            gfx.draw(&art, s, |ctx| {
                match &image {
                    Some(image) => unsafe {
                        ctx.DrawBitmap(
                            &image.bitmap,
                            Some(&gfx::rect(0.0, 0.0, APP_ICON, APP_ICON)),
                            1.0,
                            D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                            Some(&image.src),
                            None,
                        );
                    },
                    None => {
                        gfx::fill_rounded(ctx, gfx::rect(0.0, 0.0, APP_ICON, APP_ICON), 6.0, Color::rgba(255, 255, 255, 34))?;
                        gfx::draw_text(ctx, &speaker, (APP_ICON - speaker.width) / 2.0, 0.0, text.with_alpha(0.85))?;
                    }
                }
                Ok(())
            })?;
            let color = gfx.sprite(&art)?;
            // Its grey copy: the same drawing, without its colors.
            let grey = c.CreateSpriteVisual()?;
            let grey_brush = self.grey_icons.CreateBrush()?;
            grey_brush.SetSourceParameter(h!("input"), &c.CreateSurfaceBrushWithSurface(&art)?)?;
            grey.SetBrush(&grey_brush)?;
            grey.SetSize(v2(icon_px, icon_px))?;
            let badge = gfx.sprite(&badge_surface)?;
            badge.SetCenterPoint(v3(badge_px / 2.0, badge_px / 2.0))?;
            let corner = icon_px - badge_px + self.px(4.0);
            badge.SetOffset(v3(corner, corner))?;
            for v in [&color, &grey, &badge] {
                icon.Children()?.InsertAtTop(v)?;
            }
            let r = app_row(&l, i);
            let words = trimmed(gfx, &self.apps[i].name, &self.small_format, APP_NAME_W, APP_H)?;
            let name_surface = gfx.surface(self.px(APP_NAME_W), self.px(APP_H))?;
            gfx.draw(&name_surface, s, |ctx| gfx::draw_text(ctx, &words, 0.0, 0.0, text.with_alpha(0.9)))?;
            let name = gfx.sprite(&name_surface)?;
            name.SetOffset(v3(self.px(r.0 + APP_ICON + 10.0), self.px(r.1)))?;
            let t = app_track(&l, i);
            let fill = c.CreateSpriteVisual()?;
            fill.SetBrush(&c.CreateColorBrushWithColor(gfx::ui_color(FILLED))?)?;
            fill.SetOffset(v3(self.px(t.0), self.px(t.1)))?;
            rounded(gfx, &fill, self.px(t.3) / 2.0)?;
            let meter = c.CreateSpriteVisual()?;
            meter.SetBrush(&c.CreateColorBrushWithColor(gfx::ui_color(METER))?)?;
            meter.SetOffset(v3(self.px(t.0), self.px(t.1)))?;
            meter.SetSize(v2(0.0, self.px(t.3)))?;
            rounded(gfx, &meter, self.px(t.3) / 2.0)?;
            gfx.implicit(&meter.cast()?, &["Size"], Motion::Panels.ms(70))?;
            let knob = gfx.sprite(&knob_surface)?;
            let side = kd + 4.0;
            knob.SetCenterPoint(v3(side / 2.0, side / 2.0))?;
            // The knob rides the end of the part filled, on the compositor.
            let follow = c.CreateExpressionAnimationWithExpression(&HSTRING::from(format!(
                "Vector3(fill.Offset.X + fill.Size.X - {r}, fill.Offset.Y + {mid} - {r}, 0)",
                r = side / 2.0,
                mid = self.px(t.3) / 2.0,
            )))?;
            follow.SetReferenceParameter(h!("fill"), &fill)?;
            knob.StartAnimation(h!("Offset"), &follow)?;
            for v in [icon.cast::<Visual>()?, name.cast()?, fill.cast()?, meter.cast()?, knob.cast()?] {
                self.lists.Children()?.InsertAtTop(&v)?;
            }
            let row = AppRow {
                icon,
                color,
                grey,
                badge,
                name,
                fill,
                meter,
                knob,
                hovered: std::cell::Cell::new(false),
            };
            // Its state at once, then the fades for what comes.
            row.set_muted(gfx, self.apps[i].muted, false)?;
            for v in [&row.color, &row.grey, &row.name] {
                gfx.implicit(&v.cast()?, &["Opacity"], Motion::Panels.ms(MUTE_FADE_MS))?;
            }
            gfx.implicit(&row.knob.cast()?, &["Opacity", "Scale"], Motion::Panels.ms(MUTE_FADE_MS))?;
            self.rows.push(row);
            self.fill_app(gfx, i, 0, 0)?;
        }
        Ok(())
    }

    /// App `i`'s slider at its volume (empty while muted): at once with
    /// `ms` 0 (dragged, a new row), else gliding there after `delay`.
    fn fill_app(&self, gfx: &Gfx, i: usize, ms: i64, delay: i64) -> Result<()> {
        let (Some(a), Some(row)) = (self.apps.get(i), self.rows.get(i)) else {
            return Ok(());
        };
        let t = app_track(&self.layout, i);
        let shown = if a.muted { 0.0 } else { a.level };
        let size = v2((self.px(t.2) * shown).round(), self.px(t.3));
        if ms == 0 {
            let _ = row.fill.StopAnimation(h!("Size"));
            return row.fill.SetSize(size);
        }
        let anim = gfx.compositor.CreateVector2KeyFrameAnimation()?;
        anim.InsertKeyFrameWithEasingFunction(1.0, size, &mute_ease(gfx, a.muted)?)?;
        anim.SetDuration(span(ms))?;
        if delay > 0 {
            anim.SetDelayTime(span(delay))?;
        }
        row.fill.StartAnimation(h!("Size"), &anim)
    }

    /// App `i` muted or heard again, as `apps[i]` now says: its row turns
    /// grey or back, its badge springs on or off, its slider drains or
    /// fills again.
    fn mute_row(&self, gfx: &Gfx, i: usize) -> Result<()> {
        let (Some(a), Some(row)) = (self.apps.get(i), self.rows.get(i)) else {
            return Ok(());
        };
        row.set_muted(gfx, a.muted, true)?;
        let delay = if a.muted { 0 } else { REFILL_DELAY_MS };
        self.fill_app(gfx, i, DRAIN_MS, delay)
    }

    pub fn set_playing(&mut self, gfx: &Gfx, playing: Option<NowPlaying>) -> Result<()> {
        if self.only_links || (playing.is_none() && self.playing.is_none()) {
            return Ok(());
        }
        if let Some(p) = &playing {
            self.show_track(gfx, p)?;
            self.play.show(p.playing as usize)?;
            self.previous.set_opacity(if p.can_previous { 1.0 } else { 0.3 })?;
            self.next.set_opacity(if p.can_next { 1.0 } else { 0.3 })?;
        } else {
            self.clear_track(gfx)?;
        }
        self.playing = playing;
        if self.playing.is_some() != (self.layout.media_h > 0.0) {
            self.media_layer.SetIsVisible(self.playing.is_some())?;
            self.layout_blocks(gfx)?;
        }
        self.place_progress(gfx)?;
        self.tick(gfx)
    }

    /// A player can close mid-seek or during a cover transition. Discard
    /// only its interaction and artwork, leaving any mixer drag untouched.
    fn clear_track(&mut self, gfx: &Gfx) -> Result<()> {
        if matches!(self.held, Some(Held::Progress(_))) || matches!(self.pressed, Some(Hit::Media(_) | Hit::Source)) {
            self.release(gfx);
            unsafe {
                if GetCapture() == self.hwnd {
                    let _ = ReleaseCapture();
                }
            }
        }
        if matches!(self.hovered, Some(Hit::Media(_) | Hit::Source | Hit::Progress)) {
            self.set_hovered(gfx, None)?;
        }
        let children = self.media_box.Children()?;
        if let Some(track) = self.track.take() {
            children.Remove(&track.layers.body)?;
            children.Remove(&track.layers.back)?;
        }
        for layer in self.leaving.drain(..) {
            children.Remove(&layer)?;
        }
        Ok(())
    }

    /// Shows what is playing: the last track shrinks a little as it fades,
    /// the new one grows into place, their blurred covers crossfading; a
    /// cover arriving late for the same track only crossfades.
    fn show_track(&mut self, gfx: &Gfx, p: &NowPlaying) -> Result<()> {
        let key = (p.title.clone(), p.artist.clone(), p.source.clone());
        let cover = p.cover.as_ref().map(|(_, px)| px.clone());
        let same = self.track.as_ref().is_some_and(|t| t.key == key);
        if same && self.track.as_ref().is_some_and(|t| t.cover == cover) {
            return Ok(());
        }
        let new = self.build_track(gfx, p, key, cover)?;
        if let Some(old) = self.track.take() {
            new.layers.transition_from(gfx, old.layers, same, &self.media_box, &mut self.leaving)?;
        }
        self.track = Some(new);
        Ok(())
    }

    /// The visuals of a track: its blurred cover (under everything in the
    /// block), cover and words.
    fn build_track(&self, gfx: &Gfx, p: &NowPlaying, key: (String, String, String), cover: Option<Vec<u8>>) -> Result<Track> {
        let c = &gfx.compositor;
        let s = self.s;
        let px = |v: f32| (v * s).round();
        let text = self.text;
        let image = p.cover
            .as_ref()
            .and_then(|(n, pixels)| gfx.bitmap_bgra(pixels, *n, *n).ok().map(|b| (b, *n)));

        // Behind: the cover, blurred and more vivid, filling the block,
        // under a veil darker at the bottom (the words and buttons read on
        // any cover).
        let back_surface = gfx.surface(px(W), px(MEDIA_H))?;
        let (bw, bh) = (px(W), px(MEDIA_H));
        gfx.draw(&back_surface, 1.0, |ctx| {
            if let Some((bitmap, n)) = &image {
                blurred_cover(ctx, bitmap, *n as f32, bw, bh)?;
            }
            vertical_veil(ctx, bw, bh, image.is_some())
        })?;
        let back = gfx.sprite(&back_surface)?;
        back.SetSize(v2(bw, bh))?;
        self.media_box.Children()?.InsertAtBottom(&back)?;

        let body = c.CreateContainerVisual()?;
        body.SetSize(v2(px(W), px(MEDIA_H)))?;
        // It zooms about the cover's middle.
        let cr = cover_rect();
        body.SetCenterPoint(v3(px(cr.0 + COVER / 2.0), px(cr.1 + COVER / 2.0)))?;
        let side = px(COVER);
        let cover_surface = gfx.surface(side, side)?;
        let note = gfx.layout("\u{E8D6}", &self.big_glyph_format, COVER)?;
        gfx.draw(&cover_surface, 1.0, |ctx| {
            match &image {
                Some((bitmap, n)) => unsafe {
                    ctx.DrawBitmap(
                        bitmap,
                        Some(&gfx::rect(0.0, 0.0, side, side)),
                        1.0,
                        D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                        Some(&gfx::rect(0.0, 0.0, *n as f32, *n as f32)),
                        None,
                    );
                },
                None => {
                    gfx::fill_rounded(ctx, gfx::rect(0.0, 0.0, side, side), 0.0, Color::rgba(255, 255, 255, 26))?;
                    let base = gfx::push_transform(ctx, s, 0.0, 0.0);
                    let r = gfx::draw_text(ctx, &note, (COVER - note.width) / 2.0, 0.0, text.with_alpha(0.55));
                    unsafe { ctx.SetTransform(&base) };
                    r?;
                }
            }
            Ok(())
        })?;
        let cover_v = gfx.sprite(&cover_surface)?;
        cover_v.SetSize(v2(side, side))?;
        let geometry = c.CreateRoundedRectangleGeometry()?;
        geometry.SetCornerRadius(v2(11.0 * s, 11.0 * s))?;
        geometry.SetSize(v2(side, side))?;
        cover_v.SetClip(&c.CreateGeometricClipWithGeometry(&geometry)?)?;
        let cr = cover_rect();
        cover_v.SetOffset(v3(px(cr.0), px(cr.1)))?;
        // A soft shadow under the cover.
        let shade_surface = gfx.surface(side + px(16.0), side + px(16.0))?;
        gfx.draw(&shade_surface, 1.0, |ctx| {
            let pad = (8.0 * s).round();
            for k in 0..8 {
                let t = k as f32 / 8.0;
                let grow = pad * (1.0 - t);
                let a = (4.0 + 6.0 * t) as u8;
                gfx::fill_rounded(
                    ctx,
                    gfx::rect(pad - grow, pad - grow + 3.0 * s, side + 2.0 * grow, side + 2.0 * grow),
                    11.0 * s + grow,
                    Color::rgba(0, 0, 0, a),
                )?;
            }
            Ok(())
        })?;
        let shade = gfx.sprite(&shade_surface)?;
        shade.SetOffset(v3(px(cr.0) - px(8.0), px(cr.1) - px(8.0)))?;
        body.Children()?.InsertAtTop(&shade)?;
        body.Children()?.InsertAtTop(&cover_v)?;
        let text_left = cr.0 + COVER + 12.0;
        let text_w = W - PX - text_left;
        let words = gfx.surface(px(text_w), px(COVER))?;
        let (title, source) = if p.title.trim().is_empty() { (p.source.as_str(), "") } else { (p.title.as_str(), p.source.as_str()) };
        let title = trimmed(gfx, title, &self.title_format, text_w, 19.0)?;
        let artist = trimmed(gfx, &p.artist, &self.small_format, text_w, 17.0)?;
        let source = trimmed(gfx, source, &self.caption_format, text_w, 15.0)?;
        gfx.draw(&words, s, |ctx| {
            gfx::draw_text(ctx, &title, 0.0, 4.0, text)?;
            gfx::draw_text(ctx, &artist, 0.0, 24.0, text.with_alpha(0.78))?;
            gfx::draw_text(ctx, &source, 0.0, 43.0, text.with_alpha(0.55))
        })?;
        let words_v = gfx.sprite(&words)?;
        words_v.SetOffset(v3(px(text_left), px(cr.1)))?;
        body.Children()?.InsertAtTop(&words_v)?;
        // Above the blurred covers, under the controls.
        self.media_box.Children()?.InsertAbove(&body, &self.media_highlight)?;
        let layers = TrackLayers { back: back.cast()?, body: body.cast()? };
        Ok(Track { layers, key, cover })
    }

    /// The part played: set where it is now, then, while playing, glides
    /// to the end over what is left, on the compositor (in real time
    /// whatever the animation speed).
    fn place_progress(&self, gfx: &Gfx) -> Result<()> {
        let t = progress_track();
        let (w, h) = (self.px(t.2), self.px(t.3));
        let _ = self.progress.StopAnimation(h!("Size"));
        let Some(p) = self.playing.as_ref().filter(|p| p.duration > 0) else {
            self.progress.SetSize(v2(0.0, h))?;
            self.progress_box.SetOpacity(0.0)?;
            return self.times.SetOpacity(0.0);
        };
        self.progress_box.SetOpacity(1.0)?;
        self.times.SetOpacity(1.0)?;
        let now = p.position_now();
        self.progress.SetSize(v2((w * now as f32 / p.duration as f32).round(), h))?;
        let left = p.duration - now;
        if p.playing && left > 0 {
            let c = &gfx.compositor;
            let glide = c.CreateVector2KeyFrameAnimation()?;
            glide.InsertKeyFrameWithEasingFunction(1.0, v2(w, h), &c.CreateLinearEasingFunction()?)?;
            let real = gfx::unscaled(std::time::Duration::from_millis(left as u64));
            glide.SetDuration(windows::Foundation::TimeSpan { Duration: real.as_millis() as i64 * 10_000 })?;
            self.progress.StartAnimation(h!("Size"), &glide)?;
        }
        Ok(())
    }

    /// Draws the times under the progress bar (each second while open
    /// and playing).
    pub fn tick(&self, gfx: &Gfx) -> Result<()> {
        if matches!(self.held, Some(Held::Progress(_))) {
            return Ok(());
        }
        let Some(now) = self.playing.as_ref().map(|p| p.position_now()) else {
            return Ok(());
        };
        self.draw_times(gfx, now)
    }

    fn draw_times(&self, gfx: &Gfx, now: i64) -> Result<()> {
        let Some(p) = self.playing.as_ref().filter(|p| p.duration > 0) else {
            return Ok(());
        };
        let played = gfx.layout(&crate::shell::media::clock(now), &self.caption_format, 16.0)?;
        let left = gfx.layout(&format!("-{}", crate::shell::media::clock(p.duration - now)), &self.caption_format, 16.0)?;
        let width = progress_track().2;
        let color = self.text.with_alpha(0.65);
        gfx.draw(&self.times_surface, self.s, |ctx| {
            gfx::draw_text(ctx, &played, 0.0, 0.0, color)?;
            gfx::draw_text(ctx, &left, width - left.width, 0.0, color)
        })
    }

    /// Whether the times move (the panel asks for a tick each second).
    pub fn ticking(&self) -> bool {
        self.playing.as_ref().is_some_and(|p| p.playing && p.duration > 0)
    }

    /// A window point (pixels) in the sound block's and the media block's
    /// DIPs.
    fn in_sound(&self, x: i32, y: i32) -> (f32, f32) {
        ((x as f32 - self.origin.0) / self.s, (y as f32 - self.origin.1) / self.s)
    }

    fn in_media(&self, x: i32, y: i32) -> (f32, f32) {
        let (sx, sy) = self.in_sound(x, y);
        (sx, sy - self.layout.media_y)
    }

    pub fn hit(&self, x: i32, y: i32) -> Option<Hit> {
        let found = self.hit_any(x, y);
        // Alone, only the tile answers.
        if self.only_links && !matches!(found, Some(Hit::Radio(_) | Hit::RadioList(_) | Hit::LinkRow(_))) {
            return None;
        }
        found
    }

    fn hit_any(&self, x: i32, y: i32) -> Option<Hit> {
        let (sx, sy) = self.in_sound(x, y);
        // The connections tile: a round button turns its radio on or off,
        // the words beside it open its list.
        let ly = (y as f32 - self.top) / self.s;
        if self.links_ui.is_some() && (0.0..W).contains(&sx) && (0.0..LINKS_H).contains(&ly) {
            let kind = if sx < W / 2.0 { Kind::Wifi } else { Kind::Bluetooth };
            let present = match kind {
                Kind::Wifi => self.links.wifi.is_some(),
                Kind::Bluetooth => self.links.bluetooth.is_some(),
            };
            let on_round = sx < half_x(kind) + PX + ROUND + 4.0;
            return present.then_some(if on_round { Hit::Radio(kind) } else { Hit::RadioList(kind) });
        }
        if let Some(i) = self.links_ui.as_ref().and_then(|ui| ui.layout.hit(sx, ly)) {
            return Some(Hit::LinkRow(i));
        }
        if let Some(b) = &self.bright_ui {
            let by = sy + self.bright_room();
            for i in 0..b.fills.len() {
                let t = screen_slider(i);
                if inside((t.0, t.1 - 4.0, t.2, t.3 + 8.0), sx, by) {
                    return Some(Hit::Screen(i));
                }
            }
        }
        if (0.0..W).contains(&sx) && (0.0..self.layout.sound_h).contains(&sy) {
            if inside(self.chip_rect(), sx, sy) {
                return Some(Hit::Chip);
            }
            let t = slider_rect();
            if inside((t.0, t.1 - 4.0, t.2, t.3 + 8.0), sx, sy) {
                return Some(Hit::Slider);
            }
            if self.open {
                let l = &self.layout;
                if let Some(i) = (0..self.devices.len()).find(|&i| inside(device_rect(l, i), sx, sy)) {
                    return Some(Hit::Device(i));
                }
                for i in 0..self.apps.len() {
                    if inside(app_icon_rect(l, i), sx, sy) {
                        return Some(Hit::AppIcon(i));
                    }
                    if inside(app_grab(l, i), sx, sy) {
                        return Some(Hit::AppSlider(i));
                    }
                }
            }
            return None;
        }
        let (mx, my) = self.in_media(x, y);
        if self.playing.is_some() && (0.0..W).contains(&mx) && (0.0..self.layout.media_h).contains(&my) {
            for b in [Button::Previous, Button::PlayPause, Button::Next] {
                if inside(button_rect(b), mx, my) {
                    return Some(Hit::Media(b));
                }
            }
            if self.playing.as_ref().is_some_and(|p| p.duration > 0) && inside(progress_grab(), mx, my) {
                return Some(Hit::Progress);
            }
            if inside(source_rect(), mx, my) {
                return Some(Hit::Source);
            }
        }
        None
    }

    /// The round button of the radio `hit` is.
    fn round(&self, hit: Hit) -> Option<&RoundButton> {
        match hit {
            Hit::Radio(Kind::Wifi) => self.links_ui.as_ref().map(|u| &u.rounds[0]),
            Hit::Radio(Kind::Bluetooth) => self.links_ui.as_ref().map(|u| &u.rounds[1]),
            _ => None,
        }
    }

    /// The app row whose icon `hit` is.
    fn row_icon(&self, hit: Hit) -> Option<&AppRow> {
        match hit {
            Hit::AppIcon(i) => self.rows.get(i),
            _ => None,
        }
    }

    fn button(&self, hit: Hit) -> Option<&GlyphButton> {
        match hit {
            Hit::Media(Button::Previous) => Some(&self.previous),
            Hit::Media(Button::PlayPause) => Some(&self.play),
            Hit::Media(Button::Next) => Some(&self.next),
            _ => None,
        }
    }

    pub fn on_mouse_move(&mut self, gfx: &Gfx, x: i32, y: i32) -> Result<Action> {
        if self.pointer.replace((x, y)).is_none() {
            let mut t = windows::Win32::UI::Input::KeyboardAndMouse::TRACKMOUSEEVENT {
                cbSize: size_of::<windows::Win32::UI::Input::KeyboardAndMouse::TRACKMOUSEEVENT>() as u32,
                dwFlags: windows::Win32::UI::Input::KeyboardAndMouse::TME_LEAVE,
                hwndTrack: self.hwnd,
                dwHoverTime: 0,
            };
            unsafe {
                let _ = windows::Win32::UI::Input::KeyboardAndMouse::TrackMouseEvent(&mut t);
            }
        }
        match self.held {
            Some(Held::Volume { on_speaker, x: x0, moved }) => {
                if !moved {
                    if !volume_moved(on_speaker, x0, x) {
                        return Ok(Action::None);
                    }
                    self.held = Some(Held::Volume { on_speaker, x: x0, moved: true });
                    let _ = self.volume_box.StopAnimation(h!("Size"));
                }
                let (sx, _) = self.in_sound(x, y);
                let target = volume_at(sx);
                let action = volume_drag(self.level, self.muted, target);
                if !moved || action != Action::None {
                    self.level = target;
                    if self.muted && target > 0.0 {
                        self.muted = false;
                        let _ = self.speaker_on.SetOpacity(1.0);
                        let _ = self.speaker_off.SetOpacity(0.0);
                    }
                    let _ = self.place_volume();
                }
                return Ok(action);
            }
            Some(Held::Screen(i)) => {
                let (sx, _) = self.in_sound(x, y);
                return Ok(self.drag_screen(i, Self::screen_level(i, sx)));
            }
            Some(Held::App(i)) => {
                let (sx, _) = self.in_sound(x, y);
                let level = share(app_track(&self.layout, i), sx);
                if let Some(a) = self.apps.get_mut(i) {
                    a.level = level;
                    a.muted = false;
                }
                self.fill_app(gfx, i, 0, 0)?;
                return Ok(self.apps.get(i).map(|a| Action::SetAppLevel(a.key.clone(), level)).unwrap_or(Action::None));
            }
            Some(Held::Progress(_)) => {
                let (mx, _) = self.in_media(x, y);
                self.set_scrub(gfx, share(progress_track(), mx))?;
                return Ok(Action::None);
            }
            None => {}
        }
        let hit = self.hit(x, y);
        self.set_hovered(gfx, hit)?;
        Ok(Action::None)
    }

    pub fn on_mouse_leave(&mut self, gfx: &Gfx) -> Result<()> {
        self.pointer = None;
        if !self.holding() {
            self.set_hovered(gfx, None)?;
        }
        Ok(())
    }

    /// What is under the pointer changed: buttons grow or go back, the
    /// highlights move, the progress bar thickens or thins.
    fn set_hovered(&mut self, gfx: &Gfx, hit: Option<Hit>) -> Result<()> {
        if hit == self.hovered {
            return Ok(());
        }
        if let Some(b) = self.hovered.and_then(|h| self.button(h)) {
            b.hover(gfx, false)?;
        }
        if let Some(b) = hit.and_then(|h| self.button(h)) {
            b.hover(gfx, true)?;
        }
        if let Some(r) = self.hovered.and_then(|h| self.row_icon(h)) {
            r.hover(gfx, false)?;
        }
        if let Some(r) = self.hovered.and_then(|h| self.round(h)) {
            r.hover(gfx, false)?;
        }
        if let Some(r) = hit.and_then(|h| self.round(h)) {
            r.hover(gfx, true)?;
        }
        if let Some(r) = hit.and_then(|h| self.row_icon(h)) {
            r.hover(gfx, true)?;
        }
        self.hovered = hit;
        self.hide_tip()?;
        if let Some(Hit::LinkRow(_)) = hit {
            unsafe {
                SetTimer(Some(self.hwnd), TIMER_TIP, gfx::anim_ms(TIP_MS as u64), None);
            }
        }
        self.place_highlights()?;
        self.place_progress_hover()
    }

    fn place_highlights(&self) -> Result<()> {
        let s = self.s;
        let px = |v: f32| (v * s).round();
        if let Some(ui) = &self.links_ui {
            match self.hovered {
                // Highlight the button and label together.
                Some(Hit::RadioList(kind) | Hit::Radio(kind)) => {
                    let x = half_x(kind) + 6.0;
                    ui.highlight.SetOffset(v3(px(x), px(6.0)))?;
                    ui.highlight.SetSize(v2(px(W / 2.0 - 12.0), px(LINKS_H - 12.0)))?;
                    ui.highlight.SetOpacity(1.0)?;
                }
                Some(Hit::LinkRow(i)) if i < ui.layout.rows.len() => {
                    let r = ui.layout.rows[i];
                    ui.highlight.SetOffset(v3(px(r.0), px(r.1)))?;
                    ui.highlight.SetSize(v2(px(r.2), px(r.3)))?;
                    ui.highlight.SetOpacity(1.0)?;
                }
                _ => ui.highlight.SetOpacity(0.0)?,
            }
        }
        let sound = match self.hovered {
            Some(Hit::Chip) => Some((self.chip_rect(), HEADER_H / 2.0)),

            Some(Hit::Device(i)) => Some((device_rect(&self.layout, i), 10.0)),
            _ => None,
        };
        match sound {
            Some((r, radius)) => {
                self.sound_highlight_shape.SetCornerRadius(v2(radius * s, radius * s))?;
                self.sound_highlight.SetOffset(v3(px(r.0), px(r.1)))?;
                self.sound_highlight.SetSize(v2(px(r.2), px(r.3)))?;
                self.sound_highlight.SetOpacity(1.0)?;
            }
            None => self.sound_highlight.SetOpacity(0.0)?,
        }
        match self.hovered {
            Some(Hit::Source) => {
                let r = source_rect();
                self.media_highlight.SetOffset(v3(px(r.0), px(r.1)))?;
                self.media_highlight.SetSize(v2(px(r.2), px(r.3)))?;
                self.media_highlight.SetOpacity(1.0)
            }
            Some(Hit::Media(b)) if b != Button::PlayPause => {
                let r = button_rect(b);
                self.media_highlight.SetOffset(v3(px(r.0), px(r.1)))?;
                self.media_highlight.SetSize(v2(px(r.2), px(r.3)))?;
                self.media_highlight.SetOpacity(1.0)
            }
            _ => self.media_highlight.SetOpacity(0.0),
        }
    }

    fn place_progress_hover(&self) -> Result<()> {
        let hot = self.hovered == Some(Hit::Progress) || matches!(self.held, Some(Held::Progress(_)));
        let (k, o) = if hot { (PROGRESS_HOT, 1.0) } else { (1.0, 0.0) };
        self.progress_box.SetScale(windows_numerics::Vector3 { X: 1.0, Y: k, Z: 1.0 })?;
        let ks = if hot { 1.0 } else { 0.4 };
        self.knob.SetScale(windows_numerics::Vector3 { X: ks, Y: ks, Z: 1.0 })?;
        self.knob.SetOpacity(o)
    }

    /// The progress bar held at `share`: the part played and the times
    /// follow the pointer (it goes there when let go).
    fn set_scrub(&mut self, gfx: &Gfx, at: f32) -> Result<()> {
        self.held = Some(Held::Progress(at));
        let t = progress_track();
        let _ = self.progress.StopAnimation(h!("Size"));
        self.progress.SetSize(v2((self.px(t.2) * at).round(), self.px(t.3)))?;
        if let Some(d) = self.playing.as_ref().map(|p| p.duration) {
            self.draw_times(gfx, (d as f32 * at) as i64)?;
        }
        Ok(())
    }

    /// A press: a slider or the progress bar is taken, or a button pressed
    /// in (the caller captures the pointer while `holding`).
    pub fn on_press(&mut self, gfx: &Gfx, x: i32, y: i32) -> Action {
        match self.hit(x, y) {
            Some(Hit::Screen(i)) => {
                self.held = Some(Held::Screen(i));
                let (sx, _) = self.in_sound(x, y);
                self.drag_screen(i, Self::screen_level(i, sx))
            }
            Some(Hit::Slider) => {
                let (sx, _) = self.in_sound(x, y);
                let on_speaker = sx < slider_rect().0 + SPEAKER_ZONE;
                self.held = Some(Held::Volume { on_speaker, x, moved: false });
                if on_speaker {
                    Action::None
                } else {
                    Action::SetLevel(volume_at(sx))
                }
            }
            Some(Hit::AppSlider(i)) => {
                self.held = Some(Held::App(i));
                let (sx, _) = self.in_sound(x, y);
                let level = share(app_track(&self.layout, i), sx);
                let was_muted = self.apps.get(i).is_some_and(|a| a.muted);
                if let Some(a) = self.apps.get_mut(i) {
                    a.level = level;
                    a.muted = false;
                }
                // Heard again: its icon and name back, the badge off; the
                // slider goes where it was taken.
                if was_muted && let Some(r) = self.rows.get(i) {
                    let _ = r.set_muted(gfx, false, true);
                }
                let _ = self.fill_app(gfx, i, 0, 0);
                self.apps.get(i).map(|a| Action::SetAppLevel(a.key.clone(), level)).unwrap_or(Action::None)
            }
            Some(Hit::Progress) => {
                let (mx, _) = self.in_media(x, y);
                let _ = self.set_scrub(gfx, share(progress_track(), mx));
                let _ = self.place_progress_hover();
                Action::None
            }
            Some(hit) => {
                self.pressed = Some(hit);
                if let Some(b) = self.button(hit) {
                    let _ = b.press(gfx, true);
                }
                if let Some(r) = self.row_icon(hit) {
                    let _ = r.press(gfx, true);
                }
                if let Some(r) = self.round(hit) {
                    let _ = r.press(gfx, true);
                }
                Action::None
            }
            None => Action::None,
        }
    }

    pub fn holding(&self) -> bool {
        self.held.is_some() || self.pressed.is_some()
    }

    /// A release: what was held let go, or a click on what was pressed.
    pub fn on_release(&mut self, gfx: &Gfx, x: i32, y: i32) -> Action {
        match self.held.take() {
            Some(Held::Volume { on_speaker, moved, x: x0 }) => {
                let (sx, _) = self.in_sound(x, y);
                return volume_release(on_speaker, moved || volume_moved(on_speaker, x0, x), self.level, volume_at(sx));
            }
            Some(Held::App(_)) | Some(Held::Screen(_)) => return Action::None,
            Some(Held::Progress(at)) => {
                if let Some(p) = self.playing.as_mut() {
                    p.position = (p.duration as f32 * at) as i64;
                    p.at = std::time::Instant::now();
                }
                let _ = self.place_progress(gfx);
                let _ = self.tick(gfx);
                let hit = self.hit(x, y);
                let _ = self.set_hovered(gfx, hit);
                let _ = self.place_progress_hover();
                return Action::Seek(at);
            }
            None => {}
        }
        let Some(pressed) = self.pressed.take() else {
            return Action::None;
        };
        if let Some(b) = self.button(pressed) {
            let _ = b.press(gfx, false);
        }
        if let Some(r) = self.row_icon(pressed) {
            let _ = r.press(gfx, false);
        }
        if let Some(r) = self.round(pressed) {
            let _ = r.press(gfx, false);
        }
        if self.hit(x, y) != Some(pressed) {
            return Action::None;
        }
        match pressed {
            Hit::Chip => {
                let open = !self.open;
                let _ = self.set_open(gfx, open);
                let hit = self.hit(x, y);
                let _ = self.set_hovered(gfx, hit);
                Action::None
            }
            Hit::Device(i) => match self.devices.get(i) {
                Some(d) if !d.default => {
                    // Shown at once; Windows's news follows.
                    let id = d.id.clone();
                    for (k, d) in self.devices.iter_mut().enumerate() {
                        d.default = k == i;
                    }
                    let _ = self.draw_chip(gfx);
                    let _ = self.build_lists(gfx);
                    Action::SetOutput(id)
                }
                _ => Action::None,
            },
            Hit::AppIcon(i) => match self.apps.get_mut(i) {
                Some(a) => {
                    a.muted = !a.muted;
                    let key = a.key.clone();
                    let _ = self.mute_row(gfx, i);
                    Action::ToggleAppMute(key)
                }
                None => Action::None,
            },
            Hit::Media(b) => {
                if b == Button::PlayPause {
                    let k = 1 - self.play.shown;
                    let _ = self.play.show(k);
                }
                Action::Press(b)
            }
            Hit::Radio(kind) => Action::ToggleRadio(kind),
            Hit::Source => Action::OpenSource,
            Hit::RadioList(kind) => Action::RadioList(kind),
            Hit::LinkRow(i) => Action::LinkRow(i),
            Hit::Slider | Hit::AppSlider(_) | Hit::Progress | Hit::Screen(_) => Action::None,
        }
    }

    /// The capture lost: nothing held any more.
    pub fn release(&mut self, gfx: &Gfx) -> Action {
        let held = self.held.take();
        if matches!(held, Some(Held::Progress(_))) {
            let _ = self.place_progress(gfx);
            let _ = self.tick(gfx);
            let _ = self.place_progress_hover();
        }
        if let Some(p) = self.pressed.take() {
            if let Some(b) = self.button(p) {
                let _ = b.press(gfx, false);
            }
            if let Some(r) = self.row_icon(p) {
                let _ = r.press(gfx, false);
            }
            if let Some(r) = self.round(p) {
                let _ = r.press(gfx, false);
            }
        }
        if matches!(held, Some(Held::Volume { moved: true, .. })) { Action::SyncLevel } else { Action::None }
    }

    /// A right click: a list row's menu.
    pub fn on_right_click(&self, x: i32, y: i32) -> Action {
        match self.hit(x, y) {
            Some(Hit::LinkRow(i)) => {
                let mut at = POINT { x, y };
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::ClientToScreen(self.hwnd, &mut at);
                }
                Action::LinkRowMenu(i, at)
            }
            _ => Action::None,
        }
    }

    /// The wheel: over an app's row, its volume; elsewhere, the output's.
    pub fn on_wheel(&mut self, gfx: &Gfx, x: i32, y: i32, delta: i16) -> Action {
        let steps = delta as f32 / 120.0 * WHEEL_STEP;
        // Over a screen's row: its brightness.
        if let Some(b) = &self.bright_ui {
            let (sx, sy) = self.in_sound(x, y);
            let by = sy + self.bright_room();
            if let Some(i) = (0..b.fills.len()).find(|&i| {
                let t = screen_slider(i);
                inside((0.0, t.1 - 22.0, W, t.3 + 26.0), sx, by)
            }) {
                let level = (b.screens[i].level + delta as f32 / 120.0 * BRIGHT_STEP).clamp(0.0, 1.0);
                return self.drag_screen(i, level);
            }
        }
        if self.open {
            let (sx, sy) = self.in_sound(x, y);
            if let Some(i) = (0..self.apps.len()).find(|&i| inside(app_row(&self.layout, i), sx, sy)) {
                let level = (self.apps[i].level + steps).clamp(0.0, 1.0);
                let was_muted = self.apps[i].muted;
                self.apps[i].level = level;
                self.apps[i].muted = false;
                let _ = if was_muted {
                    self.mute_row(gfx, i)
                } else {
                    self.fill_app(gfx, i, 90, 0)
                };
                return Action::SetAppLevel(self.apps[i].key.clone(), level);
            }
        }
        if self.only_links {
            return Action::None;
        }
        // Scrolling a connection list must leave the output volume alone.
        let (sx, sy) = self.in_sound(x, y);
        if (0.0..W).contains(&sx) && (0.0..self.layout.sound_h).contains(&sy) {
            Action::SetLevel((self.level + steps).clamp(0.0, 1.0))
        } else {
            Action::None
        }
    }

    pub fn begin_close(&self, gfx: &Gfx) -> Result<()> {
        unsafe {
            let _ = EnableWindow(self.hwnd, false);
        }
        let c = &gfx.compositor;
        let ease = gfx.ease()?;
        let fade = c.CreateScalarKeyFrameAnimation()?;
        fade.InsertKeyFrameWithEasingFunction(1.0, 0.0, &ease)?;
        fade.SetDuration(span(CLOSE_MS))?;
        self.root.StartAnimation(h!("Opacity"), &fade)?;
        let shrink = c.CreateVector3KeyFrameAnimation()?;
        shrink.InsertKeyFrameWithEasingFunction(1.0, windows_numerics::Vector3 { X: 0.92, Y: 0.92, Z: 1.0 }, &ease)?;
        shrink.SetDuration(span(CLOSE_MS))?;
        self.root.StartAnimation(h!("Scale"), &shrink)
    }

    pub fn destroy(&self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

/// A visual growing to `k` (under the pointer), or back to 1.
fn grow_to(gfx: &Gfx, k: f32) -> Result<Vector3KeyFrameAnimation> {
    let anim = gfx.compositor.CreateVector3KeyFrameAnimation()?;
    anim.InsertKeyFrameWithEasingFunction(1.0, windows_numerics::Vector3 { X: k, Y: k, Z: 1.0 }, &gfx.ease()?)?;
    anim.SetDuration(span(HOVER_GROW_MS))?;
    Ok(anim)
}

/// Pressed in to `pressed`, or let go: springing back a little past
/// `rest`, then to it.
fn press_to(gfx: &Gfx, rest: f32, pressed: f32, down: bool) -> Result<Vector3KeyFrameAnimation> {
    let c = &gfx.compositor;
    let v = |k: f32| windows_numerics::Vector3 { X: k, Y: k, Z: 1.0 };
    let anim = c.CreateVector3KeyFrameAnimation()?;
    if down {
        anim.InsertKeyFrameWithEasingFunction(1.0, v(pressed), &gfx.ease()?)?;
        anim.SetDuration(span(PRESS_MS))?;
    } else {
        let out = c.CreateCubicBezierEasingFunction(v2(0.3, 0.0), v2(0.4, 1.0))?;
        anim.InsertKeyFrameWithEasingFunction(0.4, v(rest * 1.1), &out)?;
        anim.InsertKeyFrameWithEasingFunction(1.0, v(rest), &gfx.ease()?)?;
        anim.SetDuration(span(SPRING_MS))?;
    }
    Ok(anim)
}

/// A slider draining (muted: slow to start, as a sound fading out) or
/// filling again (quick to start).
fn mute_ease(gfx: &Gfx, draining: bool) -> Result<CompositionEasingFunction> {
    if draining {
        gfx.compositor.CreateCubicBezierEasingFunction(v2(0.6, 0.0), v2(0.3, 1.0))?.cast()
    } else {
        gfx.ease()?.cast()
    }
}

/// A rounded clip that follows the visual's size.
fn rounded(gfx: &Gfx, v: &SpriteVisual, radius: f32) -> Result<()> {
    let c = &gfx.compositor;
    let geometry = c.CreateRoundedRectangleGeometry()?;
    geometry.SetCornerRadius(v2(radius, radius))?;
    gfx.bind(&geometry.cast()?, "Size", "frame.Size", &v.cast()?)?;
    v.SetClip(&c.CreateGeometricClipWithGeometry(&geometry)?)
}

/// A white knob with a soft shadow, `d` pixels across (in a `d + 4`
/// square).
fn knob_disc(ctx: &ID2D1DeviceContext, d: f32) -> Result<()> {
    gfx::fill_rounded(ctx, gfx::rect(1.0, 2.5, d + 2.0, d + 1.0), (d + 2.0) / 2.0, Color::rgba(0, 0, 0, 60))?;
    gfx::fill_rounded(ctx, gfx::rect(2.0, 2.0, d, d), d / 2.0, Color::rgba(255, 255, 255, 255))
}

/// The cover (`n` pixels square), blurred, more vivid and scaled to fill
/// `w` x `h` pixels with room to spare (its blurred edges stay out).
fn blurred_cover(ctx: &ID2D1DeviceContext, bitmap: &ID2D1Bitmap1, n: f32, w: f32, h: f32) -> Result<()> {
    use windows::Win32::Graphics::Direct2D::Common::{D2D1_BORDER_MODE_HARD, D2D1_COMPOSITE_MODE_SOURCE_OVER};
    unsafe {
        let border = ctx.CreateEffect(&CLSID_D2D1Border)?;
        border.SetInput(0, &bitmap.cast::<ID2D1Image>()?, true);
        let blur = ctx.CreateEffect(&CLSID_D2D1GaussianBlur)?;
        blur.SetInput(0, &border.GetOutput()?, true);
        blur.SetValue(
            D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32,
            D2D1_PROPERTY_TYPE_FLOAT,
            &6.0f32.to_le_bytes(),
        )?;
        blur.SetValue(
            D2D1_GAUSSIANBLUR_PROP_BORDER_MODE.0 as u32,
            D2D1_PROPERTY_TYPE_ENUM,
            &(D2D1_BORDER_MODE_HARD.0 as u32).to_le_bytes(),
        )?;
        let vivid = ctx.CreateEffect(&CLSID_D2D1Saturation)?;
        vivid.SetInput(0, &blur.GetOutput()?, true);
        vivid.SetValue(
            D2D1_SATURATION_PROP_SATURATION.0 as u32,
            D2D1_PROPERTY_TYPE_FLOAT,
            &1.5f32.to_le_bytes(),
        )?;
        let scale = (w.max(h) / n) * 1.25;
        let (dx, dy) = ((w - n * scale) / 2.0, (h - n * scale) / 2.0);
        let base = gfx::push_transform(ctx, scale, dx, dy);
        ctx.DrawImage(
            &vivid.GetOutput()?,
            None,
            None,
            D2D1_INTERPOLATION_MODE_LINEAR,
            D2D1_COMPOSITE_MODE_SOURCE_OVER,
        );
        ctx.SetTransform(&base);
    }
    Ok(())
}

/// The veil over the blurred cover: darker at the bottom, where the
/// buttons are; without a cover, a soft dark wash.
fn vertical_veil(ctx: &ID2D1DeviceContext, w: f32, h: f32, cover: bool) -> Result<()> {
    use windows::Win32::Graphics::Direct2D::Common::D2D1_GRADIENT_STOP;
    let (top, bottom) = if cover {
        (Color::rgba(10, 10, 16, 80), Color::rgba(10, 10, 16, 160))
    } else {
        (Color::rgba(255, 255, 255, 0), Color::rgba(0, 0, 0, 40))
    };
    unsafe {
        let rt: &ID2D1RenderTarget = ctx;
        let stops = rt.CreateGradientStopCollection(
            &[
                D2D1_GRADIENT_STOP { position: 0.0, color: gfx::d2d_color(top) },
                D2D1_GRADIENT_STOP { position: 1.0, color: gfx::d2d_color(bottom) },
            ],
            D2D1_GAMMA_2_2,
            D2D1_EXTEND_MODE_CLAMP,
        )?;
        let brush = ctx.CreateLinearGradientBrush(
            &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: v2(0.0, 0.0),
                endPoint: v2(0.0, h),
            },
            None,
            &stops,
        )?;
        ctx.FillRectangle(&gfx::rect(0.0, 0.0, w, h), &brush);
    }
    Ok(())
}

fn span(ms: i64) -> windows::Foundation::TimeSpan {
    Motion::Panels.span(ms)
}

/// One line of `text`, cut with an ellipsis to `max_w` DIPs.
fn trimmed(gfx: &Gfx, text: &str, format: &IDWriteTextFormat, max_w: f32, h: f32) -> Result<TextBlock> {
    unsafe {
        let layout = gfx.dwrite.CreateTextLayout(&gfx::wide(text), format, max_w.max(1.0), h)?;
        let sign = gfx.dwrite.CreateEllipsisTrimmingSign(format)?;
        let trimming = DWRITE_TRIMMING {
            granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
            delimiter: 0,
            delimiterCount: 0,
        };
        layout.SetTrimming(&trimming, &sign)?;
        layout.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        layout.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        let mut metrics = DWRITE_TEXT_METRICS::default();
        layout.GetMetrics(&mut metrics)?;
        Ok(TextBlock {
            layout,
            width: metrics.widthIncludingTrailingWhitespace.min(max_w),
        })
    }
}

/// Fictional tracks shared by the standalone and first-run previews.
/// Each entry contains the title, artist and duration in seconds.
pub(crate) const DEMO_TRACKS: [(&str, &str, u32); 3] = [
    ("Solstice", "June Bay", 180),
    ("Night Ferry", "Olivine", 203),
    ("North Shore", "June Bay", 227),
];

/// `taskless --control-preview [seconds]`: two Control Centers with
/// made-up sound and music, beside a running Taskless without touching
/// it: the panel look over a white page (the sound block open, three
/// outputs, the volume low, a muted app, nothing playing) and the tiles
/// over a dark page (closed, a track playing).
///
/// With `TASKLESS_PREVIEW_MUTE=1`, the tiles' sound block is open on
/// three apps (Windows's own programs, for their icons), and the first
/// app and the output are muted and heard again in turn, through the
/// same presses and releases as clicks: to watch (or record) the motion.
/// Nothing reaches the real sound.
pub fn preview(seconds: u64) -> Result<()> {
    const PAGE: PCWSTR = w!("TasklessControlPreviewPage");
    const PANEL: PCWSTR = w!("TasklessControlPreview");
    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
    }
    let gfx = Gfx::new(false)?;
    crate::win::register_class(PAGE, Some(crate::menu_preview::page_proc))?;
    crate::win::register_class(PANEL, Some(proc))?;
    let monitor = crate::win::monitors()
        .into_iter()
        .find(|m| m.primary)
        .ok_or_else(|| Error::from(E_FAIL))?;
    let s = monitor.scale;
    let config = Config::default();
    let device = |name: &str, kind: DeviceKind, default: bool| Device {
        id: name.to_string(),
        name: name.to_string(),
        kind,
        default,
    };
    let app = |name: &str, level: f32, muted: bool| AppVolume {
        key: name.to_lowercase(),
        exe: String::new(),
        name: name.to_string(),
        level,
        muted,
        active: !muted,
    };
    let demo = std::env::var("TASKLESS_PREVIEW_MUTE").is_ok();
    // In a debug preview, simulate screens answering late, being replaced
    // and going away, without opening a monitor handle.
    let hotplug = cfg!(debug_assertions) && std::env::var("TASKLESS_PREVIEW_SCREENS").is_ok();
    let screens = [
        Screen { id: "preview-1".into(), name: "Studio Display".into(), level: 0.8, primary: true },
        Screen { id: "preview-2".into(), name: "UltraWide".into(), level: 0.45, primary: false },
    ];
    // `TASKLESS_PREVIEW_LANG=en`: in English (for screenshots).
    let en = std::env::var("TASKLESS_PREVIEW_LANG").is_ok_and(|l| l.eq_ignore_ascii_case("en"));
    // `TASKLESS_PREVIEW_SKIP=1`: the tiles' track changes every 1.2 s.
    let skip = std::env::var("TASKLESS_PREVIEW_SKIP").is_ok();
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into());
    let program = |name: &str, exe: String, level: f32| AppVolume {
        exe,
        ..app(name, level, false)
    };
    // A made-up cover: pink to blue with a pale disc.
    let n = 96u32;
    let mut px = Vec::with_capacity((n * n * 4) as usize);
    for y in 0..n {
        for x in 0..n {
            let t = (x + y) as f32 / (2 * n) as f32;
            let (dx, dy) = (x as f32 - 34.0, y as f32 - 40.0);
            let disc = if dx * dx + dy * dy < 400.0 { 0.6 } else { 0.0 };
            let mix = |a: f32, b: f32| ((a + (b - a) * t) * (1.0 - disc) + 245.0 * disc) as u8;
            px.extend_from_slice(&[mix(200.0, 250.0), mix(90.0, 160.0), mix(240.0, 60.0), 255]);
        }
    }
    let music = if en { "Music" } else { "Musique" };
    let browser = if en { "Browser" } else { "Navigateur" };
    let headset = if en { "Headphones (Studio Headset)" } else { "Casque (Studio Headset)" };
    let speaker = if en { "Speakers (Mini Speaker)" } else { "Haut-parleurs (Mini Speaker)" };
    let (title, artist, duration) = DEMO_TRACKS[0];
    let playing = NowPlaying {
        title: title.into(),
        artist: artist.into(),
        source: music.into(),
        source_id: "music.exe".into(),
        playing: true,
        position: 61_000,
        duration: i64::from(duration) * 1000,
        at: std::time::Instant::now(),
        tint: None,
        can_previous: true,
        can_next: true,
        cover: Some((n, px)),
    };
    let scenes = [
        (
            true,
            Look::Panel,
            true,
            0.08,
            vec![
                device(headset, DeviceKind::Headphones, true),
                device(speaker, DeviceKind::Speakers, false),
                device("Studio Display (HDMI)", DeviceKind::Display, false),
            ],
            vec![app(music, 0.8, false), app(browser, 0.55, true), app(if en { "System sounds" } else { "Sons système" }, 1.0, false)],
            None,
        ),
        (
            false,
            Look::Tiles,
            false,
            0.62,
            vec![device(headset, DeviceKind::Headphones, true)],
            if demo {
                vec![
                    program("Explorateur", format!(r"{windir}\explorer.exe"), 0.8),
                    program("Gestionnaire des tâches", format!(r"{windir}\System32\Taskmgr.exe"), 0.55),
                    app(if en { "System sounds" } else { "Sons système" }, 1.0, false),
                ]
            } else {
                vec![app(music, 1.0, false)]
            },
            Some(playing),
        ),
    ];
    let (pw, ph) = ((440.0 * s) as i32, (900.0 * s) as i32);
    let mut keep = Vec::new();
    // "both" compares the network menu on a light page and the full
    // Control Center on a dark one. "wifi" or "bt" uses only the latter.
    let list = std::env::var("TASKLESS_PREVIEW_LIST").ok();
    let both = list.as_deref() == Some("both");
    let tip = std::env::var("TASKLESS_PREVIEW_TIP").is_ok();
    for (k, (light, look, open, level, devices, apps, playing)) in scenes.into_iter().enumerate() {
        let open = (open || demo) && !both;
        let left = monitor.rect.left + ((60.0 + k as f32 * 480.0) * s) as i32;
        let top = monitor.rect.top + (100.0 * s) as i32;
        let page = unsafe {
            let p = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                PAGE,
                w!("Taskless control preview page"),
                WS_POPUP,
                left,
                top,
                pw,
                ph,
                None,
                None,
                Some(windows::Win32::System::LibraryLoader::GetModuleHandleW(None)?.into()),
                None,
            )?;
            SetWindowLongPtrW(p, GWLP_USERDATA, light as isize);
            let _ = ShowWindow(p, SW_SHOWNOACTIVATE);
            let _ = windows::Win32::Graphics::Gdi::UpdateWindow(p);
            p
        };
        let icons = apps
            .iter()
            .map(|a| (!a.exe.is_empty()).then(|| crate::icon::load(&gfx, &a.exe)).flatten())
            .collect();
        let cc = ControlCenter::open(
            &gfx,
            PANEL,
            &config,
            if en { Lang::En } else { Lang::Fr },
            POINT { x: left + pw / 2, y: top },
            Some(left + pw - (20.0 * s) as i32),
            look,
            open,
            both && k == 0,
            level,
            false,
            devices,
            apps,
            icons,
            playing,
            Links {
                wifi: Some(k == 1 || both),
                network: (k == 1 || both).then(|| "Studio 5G".to_string()),
                bluetooth: Some(true),
                devices: vec!["Studio Headset".into()],
                paired: Vec::new(),
            },
            if hotplug { Vec::new() } else { screens.to_vec() },
        )?;
        let mut cc = cc;
        if k == 1 && (both || list.as_deref() == Some("bt")) {
            let row = |group, label: &str, busy, note: &str| LinkRow {
                group,
                glyph: match group {
                    LinkGroup::Settings => '\u{E713}',
                    LinkGroup::Active => '\u{E7F5}',
                    LinkGroup::Known if busy => '\u{E7F5}',
                    _ => '\u{E702}',
                },
                label: label.into(),
                on: group == LinkGroup::Active,
                secured: false,
                detail: if en { "Is the device on and in range?" } else { "L’appareil est-il allumé et à portée ?" }.into(),
                ghost: None,
                note: note.into(),
                busy,
                alert: !busy && !note.is_empty(),
            };
            cc.show_list(
                &gfx,
                Some((
                    Kind::Bluetooth,
                    vec![
                        row(LinkGroup::Active, "Studio Headset", false, ""),
                        row(LinkGroup::Known, "Mini Speaker", true, if en { "Connecting…" } else { "Connexion…" }),
                        row(LinkGroup::Known, "Gamepad", false, if en { "Failed" } else { "Échec" }),
                        row(LinkGroup::New, "Travel Speaker", false, ""),
                        row(LinkGroup::New, "Buds", false, ""),
                        row(LinkGroup::Settings, if en { "Bluetooth settings" } else { "Paramètres Bluetooth" }, false, ""),
                    ],
                )),
            )?;
            if tip {
                cc.show_tip(&gfx, 2)?;
            }
        } else if both || (k == 1 && list.is_some()) {
            let row = |group, glyph, label: &str, secured| LinkRow {
                group,
                glyph,
                label: label.into(),
                on: group == LinkGroup::Active,
                secured,
                detail: if en { "72% signal · Secured · Saved" } else { "Signal 72 % · Sécurisé · Déjà rejoint" }.into(),
                ghost: matches!(group, LinkGroup::Known | LinkGroup::New).then_some('\u{E701}'),
                note: String::new(),
                busy: false,
                alert: false,
            };
            cc.show_list(
                &gfx,
                Some((
                    Kind::Wifi,
                    vec![
                        row(LinkGroup::Active, '\u{E701}', "Studio 5G", true),
                        row(LinkGroup::Known, '\u{E874}', if en { "Home" } else { "Maison" }, true),
                        row(LinkGroup::Known, '\u{E873}', "Studio", true),
                        row(LinkGroup::New, '\u{E874}', "Café", true),
                        row(LinkGroup::New, '\u{E872}', "Free WiFi", false),
                        row(LinkGroup::Other, '\u{E712}', cc.lang.t("other_networks"), false),
                        row(LinkGroup::Settings, '\u{E713}', if en { "Wi-Fi settings" } else { "Paramètres Wi-Fi" }, false),
                    ],
                )),
            )?;
            if tip {
                cc.show_tip(&gfx, 1)?;
            }
        }
        keep.push((page, cc));
    }
    unsafe {
        let end = SetTimer(None, 0, (seconds * 1000) as u32, None);
        let tick = if demo || skip { SetTimer(None, 0, 100, None) } else { 0 };
        let change = if hotplug { SetTimer(None, 0, 1000, None) } else { 0 };
        let mut scene = 0;
        let mut step = 0u32;
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.message == WM_TIMER && msg.hwnd.is_invalid() {
                if msg.wParam.0 == change {
                    let rows = match scene % 7 {
                        0 | 5 => &screens[..],
                        1 | 4 => &screens[..1],
                        2 => &screens[1..],
                        _ => &[],
                    };
                    for (_, cc) in &mut keep {
                        cc.set_screens(&gfx, &config, rows)?;
                    }
                    scene += 1;
                    continue;
                }
                if msg.wParam.0 == tick {
                    if let Some((_, cc)) = keep.last_mut() {
                        if demo {
                            demo_mute(&gfx, cc, step);
                        }
                        if skip && step % 12 == 6 {
                            demo_skip(&gfx, cc, step / 12);
                        }
                    }
                    step += 1;
                    continue;
                }
                if msg.wParam.0 == end {
                    break;
                }
            }
            if msg.message == WM_TIMER
                && let Some((_, cc)) = keep.iter_mut().find(|(_, cc)| cc.hwnd == msg.hwnd)
            {
                cc.on_timer(&gfx, msg.wParam.0);
                continue;
            }
            DispatchMessageW(&msg);
        }
    }
    for (page, cc) in keep {
        cc.destroy();
        unsafe {
            let _ = DestroyWindow(page);
        }
    }
    Ok(())
}

/// The preview's skip demo: another track, its cover's colours turned.
fn demo_skip(gfx: &Gfx, cc: &mut ControlCenter, n: u32) {
    let Some(mut p) = cc.playing.clone() else {
        return;
    };
    let (title, artist, duration) = DEMO_TRACKS[(n as usize + 1) % DEMO_TRACKS.len()];
    p.title = title.into();
    p.artist = artist.into();
    p.duration = i64::from(duration) * 1000;
    if let Some((_, px)) = p.cover.as_mut() {
        for c in px.chunks_mut(4) {
            c.rotate_left(1);
            c[..3].rotate_left(1);
            c[3] = 255;
        }
    }
    let _ = cc.set_playing(gfx, Some(p));
}

/// The preview's mute demo, one step every 100 ms: the first app's icon
/// pressed and let go, then the output's speaker, in turn.
fn demo_mute(gfx: &Gfx, cc: &mut ControlCenter, step: u32) {
    let point = |r: Rect| {
        (
            (cc.origin.0 + (r.0 + r.2 / 2.0) * cc.s) as i32,
            (cc.origin.1 + (r.1 + r.3 / 2.0) * cc.s) as i32,
        )
    };
    let icon = point(app_icon_rect(&cc.layout, 0));
    let t = slider_rect();
    let speaker = point((t.0, t.1, SPEAKER_ZONE, t.3));
    match step % 24 {
        4 => {
            let _ = cc.on_press(gfx, icon.0, icon.1);
        }
        5 => {
            let _ = cc.on_release(gfx, icon.0, icon.1);
        }
        16 => {
            let _ = cc.on_press(gfx, speaker.0, speaker.1);
        }
        17 if cc.on_release(gfx, speaker.0, speaker.1) == Action::ToggleMute => {
            let (level, muted) = (cc.level, cc.muted);
            let _ = cc.set_level(gfx, level, !muted);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link_row(group: LinkGroup) -> LinkRow {
        LinkRow {
            group,
            glyph: '\u{E701}',
            label: String::new(),
            on: group == LinkGroup::Active,
            secured: false,
            detail: String::new(),
            ghost: None,
            note: String::new(),
            busy: false,
            alert: false,
        }
    }

    #[test]
    fn radio_sections_do_not_change_choice_indices_or_capture_clicks() {
        use LinkGroup::*;
        let rows = [Active, Known, Known, New, New, Other, Settings].map(link_row);
        for room in [f32::INFINITY, 230.0] {
            for (kind, keys) in [
                (Kind::Wifi, ["known_networks", "available_networks"]),
                (Kind::Bluetooth, ["paired_devices", "other_devices"]),
            ] {
                let l = LinkLayout::new(kind, &rows, room);
                assert_eq!(l.headings.iter().map(|(key, _)| *key).collect::<Vec<_>>(), keys);
                assert_eq!(l.rows.len(), rows.len());
                assert!(l.rows[0].1 < l.headings[0].1);
                for (i, &(_, y, _, h)) in l.rows.iter().enumerate() {
                    assert_eq!(l.hit(PX, y + h / 2.0), Some(i));
                    assert_eq!(l.hit(PX, y + h), None);
                    assert!(y + h < LINKS_H + l.height);
                }
                for &(_, y) in &l.headings {
                    assert_eq!(l.hit(PX, y), None);
                    assert_eq!(l.hit(PX, y + LABEL_H - 0.1), None);
                }
                let rule = l.rule.unwrap();
                assert!(rule > l.rows[5].1 + l.rows[5].3 && rule < l.rows[6].1);
                assert_eq!(l.hit(W / 2.0, rule), None);
            }
        }
    }

    #[test]
    fn empty_radio_groups_leave_no_titles_or_rules() {
        use LinkGroup::*;
        let layout = |rows: &[LinkRow]| LinkLayout::new(Kind::Wifi, rows, f32::INFINITY);
        assert_eq!(layout(&[]).height, 0.0);
        let settings = layout(&[link_row(Settings)]);
        assert!(settings.headings.is_empty() && settings.rule.is_none());
        let only_active = layout(&[Active, Other, Settings].map(link_row));
        assert!(only_active.headings.is_empty() && only_active.rule.is_some());
        let only_new = layout(&[New, New].map(link_row));
        assert_eq!(only_new.headings.len(), 1);
        assert_eq!(only_new.headings[0].0, "available_networks");
        assert!(only_new.rule.is_none());
    }

    #[test]
    fn long_radio_lists_can_fit_in_the_old_space() {
        use LinkGroup::*;
        let rows = [Active, Known, Known, Known, New, New, New, New, Other, Settings].map(link_row);
        let room = 12.0 + rows.len() as f32 * DEVICE_H;
        let l = LinkLayout::new(Kind::Bluetooth, &rows, room);
        assert!(l.height <= room);
        assert_eq!(l.rows.len(), rows.len());
        assert!(l.rows.iter().all(|r| r.3 >= 26.0));
    }

    #[test]
    fn late_screens_leave_room_for_every_slider_and_no_gap_when_gone() {
        for gap in [TILE_GAP, PANEL_PAD] {
            assert_eq!(brightness_room(0, gap), 0.0);
            for count in 1..=4 {
                let (_, y, _, h) = screen_slider(count - 1);
                assert_eq!(brightness_room(count, gap), y + h + PY + gap);
            }
        }
    }

    #[test]
    fn brightness_updates_keep_the_held_level_only_for_the_same_rows() {
        let screen = |id: &str, level| Screen {
            id: id.into(),
            name: "Same model".into(),
            level,
            primary: false,
        };
        let mut shown = [screen("left", 0.4), screen("right", 0.6)];
        let incoming = [screen("left", 0.7), screen("right", 0.2)];
        assert!(refresh_screen_levels(&mut shown, &incoming, Some(1)));
        assert_eq!([shown[0].level, shown[1].level], [0.7, 0.6]);
        assert!(refresh_screen_levels(&mut shown, &incoming, None));
        assert_eq!(shown, incoming);

        // A replaced display can have the same name at the same index.
        let replaced = [screen("left", 0.1), screen("new", 0.8)];
        assert!(!refresh_screen_levels(&mut shown, &replaced, Some(1)));
        let mut reordered = incoming.clone();
        reordered.swap(0, 1);
        assert!(!refresh_screen_levels(&mut shown, &reordered, Some(1)));
        assert!(!refresh_screen_levels(&mut shown, &incoming[..1], Some(1)));
        assert!(!refresh_screen_levels(&mut shown[..1], &incoming, Some(0)));
        assert!(!refresh_screen_levels(&mut shown, &[], None));
        assert_eq!(shown, incoming);
    }

    #[test]
    fn layout_opens_below_the_slider() {
        let closed = layout(false, 1, 3, TILE_GAP, true);
        assert_eq!(closed.sound_h, SOUND_H);
        assert_eq!(closed.media_y, SOUND_H + TILE_GAP);
        let open = layout(true, 2, 3, TILE_GAP, true);
        assert!(open.sep1 >= SLIDER_TOP + SLIDER_H);
        assert!(open.devices_y > open.outputs_label);
        assert!(open.apps_y > open.sep2);
        assert_eq!(open.sound_h, open.apps_y + 3.0 * APP_H + 8.0);
        assert_eq!(open.height, open.media_y + MEDIA_H);
        // An empty list keeps a row for its sentence.
        assert_eq!(layout(true, 0, 0, 0.0, true).sound_h, layout(true, 1, 1, 0.0, true).sound_h);
    }

    #[test]
    fn without_a_media_session_sound_is_the_last_block() {
        for gap in [TILE_GAP, PANEL_PAD] {
            for open in [true, false] {
                let idle = layout(open, 2, 3, gap, false);
                let active = layout(open, 2, 3, gap, true);
                assert_eq!(idle.media_h, 0.0);
                assert_eq!(idle.height, idle.sound_h);
                assert_eq!(active.sound_h, idle.sound_h);
                assert_eq!(active.height - idle.height, gap + MEDIA_H);
            }
        }
    }

    #[test]
    fn volume_starts_at_the_first_pixel_except_for_speaker_clicks() {
        assert!(!volume_moved(false, 10, 10));
        assert!(volume_moved(false, 10, 11));
        assert!(volume_moved(false, 10, 9));
        assert!(!volume_moved(true, 10, 13));
        assert!(volume_moved(true, 10, 14));
        assert_eq!(volume_release(true, false, 0.6, 0.0), Action::ToggleMute);
        assert_eq!(volume_release(false, false, 0.6, 0.6), Action::None);
    }

    #[test]
    fn volume_drag_skips_duplicate_writes_and_only_unmutes_above_zero() {
        assert_eq!(volume_drag(0.6, false, 0.6), Action::None);
        assert_eq!(volume_drag(0.0, true, 0.0), Action::None);
        assert_eq!(volume_drag(0.6, true, 0.0), Action::DragLevel { level: 0.0, unmute: false });
        assert_eq!(volume_drag(0.6, true, 0.6), Action::DragLevel { level: 0.6, unmute: true });
        assert_eq!(volume_drag(0.6, false, 0.7), Action::DragLevel { level: 0.7, unmute: false });
    }

    #[test]
    fn volume_release_syncs_or_applies_the_last_pointer_position() {
        assert_eq!(volume_release(false, true, 0.6, 0.6), Action::SyncLevel);
        assert_eq!(volume_release(false, true, 0.6, 0.8), Action::SetLevel(0.8));
        assert_eq!(volume_release(true, true, 0.6, 0.0), Action::SetLevel(0.0));
    }

    #[test]
    fn meters_read_in_decibels() {
        assert_eq!(meter_share(0.0), 0.0);
        assert_eq!(meter_share(1.0), 1.0);
        // Loud music peaks about 0.2: some 70 %.
        assert!((0.65..0.75).contains(&meter_share(0.2)));
        // Under the range: nothing.
        assert_eq!(meter_share(0.001), 0.0);
    }

    #[test]
    fn short_output_names() {
        assert_eq!(short_name("Headphones (2- Studio Headset)"), "Studio Headset");
        assert_eq!(short_name("Haut-parleurs (Studio (USB) Audio)"), "Studio (USB) Audio");
        assert_eq!(short_name("Studio Display"), "Studio Display");
    }

    #[test]
    fn rows_stay_in_the_block() {
        let l = layout(true, 2, 2, TILE_GAP, true);
        let t = app_track(&l, 1);
        assert!(t.0 + t.2 + MINI_KNOB / 2.0 <= W - PX + 0.01);
        assert!(device_rect(&l, 1).1 + DEVICE_H <= l.sep2 + 0.01);
        let b = button_rect(Button::Next);
        assert!(b.0 + b.2 <= W);
        const { assert!(BUTTONS_Y + PLAY / 2.0 <= MEDIA_H) };
        // The volume's fill starts past the speaker.
        let t = slider_rect();
        assert_eq!(volume_at(t.0 + SPEAKER_ZONE), 0.0);
        assert_eq!(volume_at(t.0 + t.2), 1.0);
    }
}
