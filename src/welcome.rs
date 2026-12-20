//! First launch, before the shell starts. A saved config is the only marker.
use crate::config::{self, Color};
use crate::format::Lang;
use crate::gfx::{self, Gfx, rect};
use crate::settings_model::{ALT_TAB, Val, inside};
use crate::{switch_mockup, win};
use std::path::Path;
use windows::Win32::Foundation::*;
use crate::icon::IconImage;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

mod center;
mod search;
mod sound;
mod topics;

pub const CLASS: PCWSTR = w!("TasklessWelcome");
/// The picture's dock, when no app is pinned to the taskbar.
const EXPLORER: &str = r"C:\Windows\explorer.exe";
const SETTINGS: &str =
    r"shell:AppsFolder\windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel";
/// The Recycle Bin, as the dock shows it.
const RECYCLE_BIN: &str = "::{645FF040-5081-101B-9F08-00AA002F954E}";
/// The most pins shown in the picture's dock.
const MAX_PINS: usize = 10;
const CANCEL: u32 = WM_APP + 1;
const RESCALE: u32 = WM_APP + 2;
const LOST_CAPTURE: u32 = WM_APP + 3;
/// The bar's clock, redrawn at each minute.
const CLOCK: usize = 1;
/// The same delay as the real volume overlay, armed only on selection.
const HIDE_VOLUME: usize = 2;
/// WM_MOUSELEAVE.
const MOUSE_LEFT: u32 = 0x02A3;
const W: f32 = 704.;
const HERO: f32 = 292.;
/// Keep the clock and Stage title readable on a miniaturised desktop.
pub(crate) const MIN_PREVIEW_FONT: f32 = 8.5;
const BAR_DETAIL_SCALE: f32 = 0.8;
const H: f32 = HERO + 310.;
const EDGE: f32 = 34.;
const FOOT: f32 = H - 68.;
type Bounds = (f32, f32, f32, f32);

// WM_NCHITTEST is synchronous, while the dialog owns the live demos in
// its message loop. Publish just the demo and two bar shortcuts in client DIPs.
thread_local! {
    static INTERACTIVE: std::cell::Cell<[Bounds; 3]> =
        const { std::cell::Cell::new([(0., 0., 0., 0.); 3]) };
}

/// Fit the monitor's work area into the setup picture, in DIPs on both
/// sides. The drawing surface already accounts for the window's DPI.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct PreviewDesktop {
    pub screen: (f32, f32),
    pub scale: f32,
}

impl PreviewDesktop {
    pub(crate) fn fit(w: f32, h: f32) -> Self {
        let scale = (W / w).min(HERO / h);
        Self { screen: (w * scale, h * scale), scale }
    }

    /// Scale the whole row together. A literal fit on a 1440p monitor
    /// would shrink the time and stats to a 3.4 DIP font.
    fn bar_scale(self, font_size: f32) -> f32 {
        self.scale.max(MIN_PREVIEW_FONT / font_size).min(BAR_DETAIL_SCALE)
    }

    fn for_window(hwnd: HWND) -> Self {
        use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
        let here = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        if let Some(m) = win::monitors().into_iter().find(|m| m.handle == here) {
            let (w, h) = win::rect_wh(&m.work);
            if w > 0 && h > 0 {
                return Self::fit(w as f32 / m.scale, h as f32 / m.scale);
            }
        }
        Self::fit(1920., 1080.)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Step {
    Desktop,
    /// Dock visibility and magnification.
    Dock,
    Bar,
    /// Choose which Start menu opens with the Windows key.
    StartMenu,
    Search,
    AltTab,
    Control,
    Sound,
    Animations,
    Review,
}

/// These pages are peers. The desktop can go straight to review.
const TOPICS: [Step; 8] = [
    Step::Dock,
    Step::Bar,
    Step::StartMenu,
    Step::Search,
    Step::AltTab,
    Step::Control,
    Step::Sound,
    Step::Animations,
];

// Keep the full label for Control Center in both languages.
const TAB_WIDTHS: [f32; TOPICS.len()] = [46., 93., 68., 74., 60., 122., 51., 80.];

fn tab_bounds(i: usize) -> Bounds {
    let (x, y, _, h) = Topics.bounds();
    (x + TAB_WIDTHS[..i].iter().sum::<f32>(), y, TAB_WIDTHS[i], h)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Row {
    Topics,
    Language,
    Taskbar,
    Start,
    Shortcut,
    Examples,
    Screens,
    Switcher,
    DockShow,
    Magnify,
    Stats,
    Tray,
    Center,
    CenterLook,
    Volume,
    Effect,
    Speed,
    Login,
    Customize,
    Back,
    Next,
    Close,
}
use Row::*;

// In tab order. Each group is one keyboard stop. Use the same bounds
// for painting and input.
impl Step {
    fn rows(self, search_enabled: bool) -> &'static [Row] {
        match self {
            Self::Desktop => &[Language, Taskbar, Screens, Customize, Next, Close],
            Self::Dock => &[Topics, DockShow, Magnify, Language, Back, Next, Close],
            Self::Bar => &[Topics, Stats, Tray, Language, Back, Next, Close],
            Self::StartMenu => &[Topics, Start, Language, Back, Next, Close],
            Self::Search if search_enabled => &[Topics, Shortcut, Examples, Language, Back, Next, Close],
            Self::Search => &[Topics, Shortcut, Language, Back, Next, Close],
            Self::AltTab => &[Topics, Switcher, Language, Back, Next, Close],
            Self::Control => &[Topics, CenterLook, Language, Back, Next, Close],
            Self::Sound => &[Topics, Center, Volume, Language, Back, Next, Close],
            Self::Animations => &[Topics, Effect, Speed, Language, Back, Next, Close],
            Self::Review => &[Language, Login, Back, Next, Close],
        }
    }

    fn topic(self) -> Option<usize> {
        TOPICS.iter().position(|&s| s == self)
    }
}

struct Navigation {
    step: Step,
    last_topic: Step,
    reviewed_from: Step,
    read_only: bool,
    volume_preview: bool,
    sound: sound::Demo,
    center: center::Demo,
    search: search::Demo,
}

impl Navigation {
    fn new(read_only: bool) -> Self {
        Self {
            step: Step::Desktop,
            last_topic: Step::Dock,
            reviewed_from: Step::Desktop,
            read_only,
            volume_preview: false,
            sound: sound::Demo::default(),
            center: center::Demo::default(),
            search: search::Demo::default(),
        }
    }

    /// Only a second, explicit confirmation can write the profile.
    fn navigate(&mut self, row: Row, i: usize) {
        self.step = match row {
            Customize => self.last_topic,
            Topics => {
                self.last_topic = TOPICS[i];
                self.last_topic
            }
            Back if self.step == Step::Review => self.reviewed_from,
            Back => Step::Desktop,
            Next => {
                self.reviewed_from = self.step;
                Step::Review
            }
            _ => unreachable!(),
        };
    }
}

impl Row {
    fn bounds(self) -> Bounds {
        match self {
            Topics => (EDGE, HERO + 17., 594., 38.),
            Language => (EDGE, FOOT + 4., 90., 34.),
            Taskbar | DockShow | Stats | Center | Effect | Shortcut => (274., HERO + 102., 396., 42.),
            Screens | Magnify | Tray | Volume | Speed | Examples => (274., HERO + 160., 396., 42.),
            Start | Switcher | CenterLook => (230., HERO + 126., 440., 44.),
            Login => (EDGE, HERO + 181., W - EDGE * 2., 34.),
            Back | Customize => (330., FOOT, 144., 42.),
            Next => (486., FOOT, 184., 42.),
            Close => (638., HERO + 20., 32., 32.),
        }
    }

    fn count(self) -> usize {
        match self {
            Topics => TOPICS.len(),
            Language | Taskbar | Start | Shortcut | Screens | Magnify | Center | Volume => 2,
            DockShow | Stats | Tray | Effect | Speed | CenterLook | Examples => 3,
            Switcher => ALT_TAB.len(),
            _ => 1,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Choices {
    lang: Lang,
    hide: bool,
    start: bool,
    search: bool,
    // The sample selection belongs to setup and is never saved.
    example: usize,
    all: bool,
    style: usize,
    login: bool,
    /// `dock.auto_hide`: moves away, hidden, always shown.
    dock_show: usize,
    magnify: bool,
    /// The bar's stats: all, the essentials, none.
    stats: usize,
    /// `topbar.tray`: like Windows, all, none.
    tray: usize,
    center: bool,
    panel: bool,
    volume: bool,
    /// Genie, scale, no flight.
    effect: usize,
    /// `general.animation_speed`: 1, 1.5, 2.
    speed: usize,
}

/// The speeds offered, and the bar's stats for each choice.
const SPEED_VALUES: [f64; 3] = [1.0, 1.5, 2.0];
const STATS_FULL: &[&str] = &["cpu", "gpu", "gpu_temp", "ram", "vram", "net"];
const STATS_ESSENTIAL: &[&str] = &["cpu", "ram"];

impl Choices {
    fn new(lang: Lang) -> Self {
        Self {
            lang,
            hide: true,
            start: true,
            search: true,
            example: 0,
            all: true,
            style: 0,
            login: false,
            dock_show: 0,
            magnify: true,
            stats: 0,
            tray: 0,
            center: true,
            panel: false,
            volume: true,
            effect: 0,
            speed: 0,
        }
    }

    fn selected(&self, step: Step, row: Row) -> usize {
        match row {
            Topics => step.topic().expect("only a customization page has tabs"),
            Language => (self.lang == Lang::En) as usize,
            Taskbar => !self.hide as usize,
            Start => !self.start as usize,
            Shortcut => !self.search as usize,
            Examples => self.example,
            Screens => !self.all as usize,
            Switcher => self.style,
            DockShow => self.dock_show,
            Magnify => !self.magnify as usize,
            Stats => self.stats,
            Tray => self.tray,
            Center => !self.center as usize,
            CenterLook => if self.center { self.panel as usize } else { 2 },
            Volume => !self.volume as usize,
            Effect => self.effect,
            Speed => self.speed,
            Login => self.login as usize,
            _ => 0,
        }
    }

    fn choose(&mut self, row: Row, i: usize) {
        match row {
            Language => self.lang = if i == 0 { Lang::Fr } else { Lang::En },
            Taskbar => self.hide = i == 0,
            Start => self.start = i == 0,
            Shortcut => self.search = i == 0,
            Examples => self.example = i,
            Screens => self.all = i == 0,
            Switcher => self.style = i,
            DockShow => self.dock_show = i,
            Magnify => self.magnify = i == 0,
            Stats => self.stats = i,
            Tray => self.tray = i,
            Center => self.center = i == 0,
            CenterLook => {
                self.center = i != 2;
                if self.center {
                    self.panel = i == 1;
                }
            }
            Volume => self.volume = i == 0,
            Effect => self.effect = i,
            Speed => self.speed = i,
            Login => self.login = !self.login,
            _ => {}
        }
    }

    fn modules(&self) -> &'static [&'static str] {
        [STATS_FULL, STATS_ESSENTIAL, &[]][self.stats]
    }

    fn layout(&self) -> &'static str {
        let Val::S(style) = ALT_TAB[self.style].value else {
            unreachable!()
        };
        style
    }

    fn save(&self, path: &Path) -> std::io::Result<()> {
        let screens = if self.all { "all" } else { "primary" };
        let locale = if self.lang == Lang::Fr { "fr-FR" } else { "en-US" };
        config::create(
            path,
            &[
                ("general", "locale", locale.into()),
                ("general", "hide_native_taskbar", self.hide.into()),
                ("general", "own_start_menu", self.start.into()),
                ("general", "search_shortcut", self.search.into()),
                ("general", "start_at_login", self.login.into()),
                ("topbar", "monitors", screens.into()),
                ("dock", "monitors", screens.into()),
                ("alt_tab", "style", self.layout().into()),
                ("dock", "auto_hide", ["dodge", "always", "never"][self.dock_show].into()),
                ("dock", "magnification", (if self.magnify { 1.5 } else { 1.0 }).into()),
                ("topbar", "modules", toml_edit::Value::Array(self.modules().iter().copied().collect())),
                ("topbar", "tray", ["windows", "all", "off"][self.tray].into()),
                ("general", "own_control_center", self.center.into()),
                ("general", "control_center_look", (if self.panel { "panel" } else { "tiles" }).into()),
                ("general", "own_volume_osd", self.volume.into()),
                ("dock", "minimize_into_dock", (self.effect != 2).into()),
                ("dock", "minimize_effect", ["genie", "scale", "genie"][self.effect].into()),
                ("general", "animation_speed", SPEED_VALUES[self.speed].into()),
            ],
        )
    }
}

/// The dock's entries in the picture: the taskbar's pins, the first that
/// fit, or File Explorer and Settings when there are none.
fn dock_entries(pins: Vec<String>) -> Vec<String> {
    if pins.is_empty() {
        return vec![EXPLORER.to_string(), SETTINGS.to_string()];
    }
    pins.into_iter().take(MAX_PINS).collect()
}

/// A pinned app in the preview dock. Open apps have a dot below the icon.
struct Pin {
    icon: crate::icon::IconImage,
    open: bool,
    name: String,
}

/// The pins the dock will start with, as they are now. One that cannot be
/// found or has no icon is left out, so the dock has no gap.
fn load_pins(gfx: &Gfx, windows: &[HWND]) -> Vec<Pin> {
    use crate::shell::{apps, tracker};
    // Debug builds, TASKLESS_WELCOME_NO_PINS=1: as on an account with none.
    let pins = if cfg!(debug_assertions) && std::env::var_os("TASKLESS_WELCOME_NO_PINS").is_some() {
        Vec::new()
    } else {
        apps::taskbar_pins()
    };
    let open: Vec<apps::Identity> = windows.iter().copied()
        .filter(|&w| tracker::is_app_window(w, std::process::id()))
        .map(apps::window_identity)
        .collect();
    dock_entries(pins)
        .iter()
        .filter_map(|entry| {
            let app = apps::resolve_entry(entry)?;
            let icon = crate::icon::load(gfx, &app.icon)?;
            let open = open.iter().any(|w| w.same_app(&app.identity));
            Some(Pin { icon, open, name: app.name })
        })
        .collect()
}

fn top_level_windows() -> Vec<HWND> {
    unsafe extern "system" fn each(hwnd: HWND, data: LPARAM) -> BOOL {
        unsafe { (*(data.0 as *mut Vec<HWND>)).push(hwnd) };
        TRUE
    }
    let mut all: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut all as *mut _ as isize));
    }
    all
}

fn load_bin(gfx: &Gfx) -> Option<crate::icon::IconImage> {
    crate::icon::load(gfx, RECYCLE_BIN)
}

#[derive(Default)]
struct TrayPreview {
    icons: Vec<IconImage>,
    promoted: usize,
    chevron: Option<Bounds>,
    speaker: Bounds,
    controls: Bounds,
    expanded: bool,
}

impl TrayPreview {
    fn refresh(&mut self, gfx: &Gfx, windows: Vec<HWND>) {
        let Some(snapshots) = crate::shell::notifysettings::preview::icons(windows) else { return };
        let mut promoted = 0;
        let icons = snapshots.into_iter().filter_map(|s| {
            let bitmap = decode_picture(gfx, &s.png, 256).ok()?;
            let size = unsafe { bitmap.GetSize() };
            promoted += usize::from(s.promoted);
            Some(IconImage { bitmap, src: rect(0., 0., size.width, size.height) })
        }).collect();
        self.icons = icons;
        self.promoted = promoted;
    }

    // The sky doubles as a caption. Keep the chevron clickable even
    // where Windows would normally begin a window drag.
    fn on_chevron(&self, msg: &MSG, scale: f32) -> bool {
        let Some((x, _, w, h)) = self.chevron else { return false };
        // The picture can shrink to fit a full tray. Keep a usable target
        // without moving the panel away from the little arrow.
        let width = w.max(24.);
        let bounds = (x + (w - width) / 2., 0., width, h.max(24.));
        let mut origin = RECT::default();
        if msg.message == WM_NCLBUTTONDOWN {
            unsafe { let _ = GetWindowRect(msg.hwnd, &mut origin); }
        }
        inside(
            bounds,
            (win::x_lparam(msg.lParam) - origin.left) as f32 / scale,
            (win::y_lparam(msg.lParam) - origin.top) as f32 / scale,
        )
    }

    fn draw_hidden(&self, ctx: &ID2D1DeviceContext, image: &ID2D1Bitmap1) -> Result<()> {
        let Some((x, y, w, h)) = self.chevron else { return Ok(()) };
        let hidden = &self.icons[self.promoted..];
        let columns = hidden.len().div_ceil(2).clamp(4, 10).min(hidden.len());
        let rows = hidden.len().div_ceil(columns);
        let cell = (72. / rows as f32).min(30.);
        let width = columns as f32 * cell + 12.;
        let left = (x + (w - width) / 2.).clamp(8., W - width - 8.);
        let top = y + h + 5.;
        let panel = rect(left, top, width, rows as f32 * cell + 12.);
        frosted(ctx, image, panel, 12., Color::rgba(6, 16, 36, 185), white(0.35))?;
        for (i, icon) in hidden.iter().enumerate() {
            let x = left + 6. + ((i % columns) as f32 + 0.2) * cell;
            let y = top + 6. + ((i / columns) as f32 + 0.2) * cell;
            at(ctx, x, y, || {
                crate::icon::paint(ctx, icon, cell * 0.6);
                Ok(())
            })?;
        }
        Ok(())
    }
}

/// Number of visible app icons and whether the rest need a chevron.
fn tray_layout(mode: usize, promoted: usize, total: usize) -> (usize, bool) {
    match mode {
        0 => (promoted, promoted < total),
        1 => (total, false),
        _ => (0, false),
    }
}

fn hit(rows: &[Row], lp: LPARAM, scale: f32) -> Option<(Row, usize)> {
    let x = win::x_lparam(lp) as f32 / scale;
    let y = win::y_lparam(lp) as f32 / scale;
    rows.iter().find_map(|&row| {
        if row == Topics {
            return (0..TOPICS.len()).find(|&i| inside(tab_bounds(i), x, y)).map(|i| (row, i));
        }
        let r = row.bounds();
        let count = row.count();
        inside(r, x, y).then(|| (row, (((x - r.0) / r.2 * count as f32) as usize).min(count - 1)))
    })
}

fn hand_cursor() {
    unsafe {
        if let Ok(cursor) = LoadCursorW(None, IDC_HAND) {
            SetCursor(Some(cursor));
        }
    }
}

/// Consume only the wheel over the miniature desktop and left/right when
/// the setup form has no keyboard focus. Alt+Tab itself stays with Windows.
fn switch_input(
    gfx: &Gfx, model: &mut switch_mockup::Preview, msg: &MSG, scale: f32, wheel: &mut i32, focused: bool,
) -> Result<bool> {
    let mut origin = RECT::default();
    if matches!(msg.message, WM_MOUSEWHEEL | WM_MOUSEHWHEEL) {
        unsafe { GetWindowRect(msg.hwnd, &mut origin)? };
    }
    let x = (win::x_lparam(msg.lParam) - origin.left) as f32 / scale;
    let y = (win::y_lparam(msg.lParam) - origin.top) as f32 / scale;
    match msg.message {
        WM_MOUSEMOVE | WM_LBUTTONDOWN => {
            let Some(index) = model.hit(x, y) else { return Ok(false) };
            if msg.message == WM_MOUSEMOVE {
                model.pause(gfx)?;
                hand_cursor();
                return Ok(false);
            }
            model.select(gfx, index)?;
        }
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL if inside((0., 0., W, HERO), x, y) => {
            let delta = (msg.wParam.0 >> 16) as i16 as i32;
            *wheel += if msg.message == WM_MOUSEWHEEL { -delta } else { delta };
            let steps = *wheel / WHEEL_DELTA as i32;
            *wheel %= WHEEL_DELTA as i32;
            if steps != 0 {
                model.step(gfx, steps)?;
            }
        }
        WM_KEYDOWN if !focused => match VIRTUAL_KEY(msg.wParam.0 as u16) {
            VK_LEFT => model.step(gfx, -1)?,
            VK_RIGHT => model.step(gfx, 1)?,
            _ => return Ok(false),
        },
        _ => return Ok(false),
    }
    Ok(true)
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_NCCALCSIZE => LRESULT(0),
            WM_NCHITTEST => {
                let mut r = RECT::default();
                let _ = GetWindowRect(hwnd, &mut r);
                let scale = (r.right - r.left) as f32 / W;
                let x = (win::x_lparam(lp) - r.left) as f32 / scale;
                let y = (win::y_lparam(lp) - r.top) as f32 / scale;
                // The dock's band takes the pointer (it swells under it).
                if y < HERO - 100. && !INTERACTIVE.get().iter().any(|&r| inside(r, x, y)) {
                    LRESULT(HTCAPTION as isize)
                } else {
                    LRESULT(HTCLIENT as isize)
                }
            }
            WM_CANCELMODE | WM_CAPTURECHANGED => {
                let _ = PostMessageW(Some(hwnd), LOST_CAPTURE, WPARAM(0), LPARAM(0));
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_DPICHANGED => {
                let r = &*(lp.0 as *const RECT);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                let _ = PostMessageW(Some(hwnd), RESCALE, WPARAM(0), LPARAM(0));
                LRESULT(0)
            }
            WM_CLOSE => {
                let _ = PostMessageW(Some(hwnd), CANCEL, WPARAM(0), LPARAM(0));
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

/// A missing file starts setup. Preserve every existing config, including
/// hand-edited and currently invalid files.
pub fn first_run(path: &Path, activate: bool) -> Result<bool> {
    if path.try_exists()? {
        return Ok(true);
    }
    show(Some(path), activate)
}

/// Revisit the setup without writing a profile or starting the shell.
pub fn preview() -> Result<bool> {
    show(None, false)
}

/// Follow the Windows display language even when the regional formats
/// use another language. Unsupported languages fall back to English.
fn setup_language(ui_language: u16) -> Lang {
    let mut name = [0u16; 85];
    let len = unsafe {
        windows::Win32::Globalization::LCIDToLocaleName(ui_language.into(), Some(&mut name), 0)
    };
    if len <= 1 {
        return Lang::En;
    }
    Lang::from_locale(&String::from_utf16_lossy(&name[..len as usize - 1]))
}

fn show(path: Option<&Path>, activate: bool) -> Result<bool> {
    let gfx = Gfx::new(false)?;
    win::register_class(CLASS, Some(proc))?;
    let screens = win::monitors();
    // Debug builds, TASKLESS_WELCOME_SCREEN=<index>: on that screen (to
    // see it at another scale).
    let index = std::env::var("TASKLESS_WELCOME_SCREEN")
        .ok()
        .filter(|_| cfg!(debug_assertions))
        .and_then(|v| v.parse().ok())
        .unwrap_or(usize::from(!activate && path.is_some()));
    let m = screens.get(index).or(screens.first()).ok_or(E_FAIL)?;
    let (mw, mh) = win::rect_wh(&m.work);
    let scale = m.scale.min((mw - 12) as f32 / W).min((mh - 12) as f32 / H);
    let (w, h) = ((W * scale).round() as i32, (H * scale).round() as i32);
    let left = m.work.left + (mw - w) / 2;
    let top = m.work.top + (mh - h) / 2;
    let hwnd = win::create_settings_window(
        CLASS,
        if path.is_some() { "Taskless" } else { "Taskless Preview" },
        RECT {
            left,
            top,
            right: left + w,
            bottom: top + h,
        },
    )?;
    let result = dialog(&gfx, hwnd, path, activate, scale);
    INTERACTIVE.set(Default::default());
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
    result
}

fn dialog(gfx: &Gfx, hwnd: HWND, path: Option<&Path>, activate: bool, mut scale: f32) -> Result<bool> {
    let (_target, root) = gfx.target(hwnd)?;
    let ui_language = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() };
    let mut choices = Choices::new(setup_language(ui_language));
    let image = decode_picture(gfx, include_bytes!("../assets/coast.jpg"), 8192)?;
    let windows = top_level_windows();
    let pins = load_pins(gfx, &windows);
    let mut tray = TrayPreview::default();
    tray.refresh(gfx, windows);
    let bin = load_bin(gfx);
    let bar_formats = config::Config::default().topbar;
    let mut desktop = PreviewDesktop::for_window(hwnd);
    // The bar's clock moves on at each minute while the window is open.
    let minute = |hwnd: HWND| unsafe {
        let now = windows::Win32::System::SystemInformation::GetLocalTime();
        let left = 60_000 - (u32::from(now.wSecond) * 1000 + u32::from(now.wMilliseconds));
        SetTimer(Some(hwnd), CLOCK, left.max(500), None);
    };
    minute(hwnd);
    let mut nav = Navigation::new(path.is_none());
    nav.search.load(&pins, choices.lang);
    let mut review_shown = None;
    let mut focus = None;
    let mut pressed = None;
    let mut preview = None;
    let mut wheel = 0;
    let mut background: Option<Layers> = None;
    let mut shown = false;
    let mut drawn: Option<(Step, Choices, String, bool, bool)> = None;
    let mut hover: Option<(Row, usize)> = None;
    let mut tracking = false;
    loop {
        if background.is_none() {
            root.Children()?.RemoveAll()?;
            background = Some(Layers::new(gfx, &root, &image, scale, &pins, bin.as_ref())?);
            preview = None;
            drawn = None;
        }
        let step = nav.step;
        let layers = background.as_mut().unwrap();
        let rows = step.rows(choices.search);
        let focused = focus.map(|i: usize| rows[i]);
        let locale = if choices.lang == Lang::Fr { "fr-FR" } else { "en-US" };
        let clock = crate::app::clock_text(locale, &bar_formats.date_format, &bar_formats.time_format);
        draw(gfx, &layers.page_surface, scale, &nav, &choices, focused, hover)?;
        // Hover and keyboard focus only affect the controls. Keep the
        // glass, snapshots and composition animations intact above them.
        let scene = (step, choices, clock, tray.expanded, nav.volume_preview);
        if drawn.as_ref() != Some(&scene) {
            if step == Step::Bar && drawn.as_ref().is_some_and(|(prev, ..)| *prev != step) {
                tray.refresh(gfx, top_level_windows());
            }
            gfx.draw(&layers.bar, scale, |ctx| {
                draw_bar_preview(gfx, ctx, &mut tray, &choices, &scene.2, (step != Step::Bar).then_some(desktop))
            })?;
            draw_picture_top(gfx, layers, &image, scale, &nav, &choices, &pins, &tray)?;
            layers.place(gfx, scale, &nav, &choices)?;
            if let Some((before, ..)) = drawn && before != step {
                layers.slide_in(gfx, before, step, scale)?;
                if step == Step::Review {
                    review_shown = Some(std::time::Instant::now());
                }
            }
            drawn = Some(scene);
        }
        let style = (step == Step::AltTab).then_some((choices.style, choices.lang));
        if preview.as_ref().map(|(i, _, _)| *i) != style {
            wheel = 0;
            if let Some((_, old, _)) = preview.take() {
                layers.preview.Children()?.Remove(&old)?;
            }
            if let Some(i) = style {
                let view = gfx.compositor.CreateContainerVisual()?;
                view.SetSize(gfx::v2(W * scale, HERO * scale))?;
                view.SetClip(&gfx.compositor.CreateInsetClip()?)?;
                let model = switch_mockup::overlay(gfx, &view, choices.layout(), (W, HERO), scale, choices.lang, desktop)?;
                layers.preview.Children()?.InsertAtTop(&view)?;
                preview = Some((i, view, model));
            }
        }
        let compact = step == Step::Control && choices.center;
        let audio = matches!(step, Step::Sound | Step::Control);
        let searching = step == Step::Search && choices.search;
        let demo = if preview.is_some() {
            (0., 22., W, HERO - 22.)
        } else if searching {
            nav.search.bounds()
        } else if compact {
            center::Layout::new(&choices).bounds
        } else if audio {
            sound::bounds(&choices, nav.volume_preview)
        } else {
            Bounds::default()
        };
        let shortcuts = if step == Step::Review {
            [Bounds::default(); 2]
        } else {
            [tray.speaker, tray.controls]
        };
        INTERACTIVE.set([demo, shortcuts[0], shortcuts[1]]);
        if !shown {
            unsafe {
                let _ = ShowWindow(hwnd, if activate { SW_SHOW } else { SW_SHOWNOACTIVATE });
                if activate {
                    let _ = SetForegroundWindow(hwnd);
                }
            }
            shown = true;
        }

        // Dispatch composition messages as usual. Redraw only on input.
        let action = loop {
            let mut msg = MSG::default();
            let status = unsafe { GetMessageW(&mut msg, None, 0, 0) }.0;
            if status < 0 {
                return Err(Error::from_win32());
            }
            if status == 0 {
                return Ok(false);
            }
            if msg.hwnd == hwnd {
                if msg.message == LOST_CAPTURE {
                    if unsafe { GetCapture() } == hwnd {
                        continue;
                    }
                    pressed = None;
                    let before = nav.sound;
                    nav.sound.cancel_pointer();
                    nav.center.cancel_pointer();
                    if nav.sound != before {
                        drawn = None;
                        break None;
                    }
                    continue;
                }
                if msg.message == WM_MOUSEMOVE && !tracking {
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    tracking = unsafe { TrackMouseEvent(&mut track) }.is_ok();
                }
                if msg.message == MOUSE_LEFT {
                    tracking = false;
                }
                let x = win::x_lparam(msg.lParam) as f32 / scale;
                let y = win::y_lparam(msg.lParam) as f32 / scale;
                if matches!(msg.message, WM_MOUSEMOVE | WM_LBUTTONDOWN)
                    && let Some(i) = shortcuts.iter().position(|&r| inside(r, x, y))
                {
                    if msg.message == WM_LBUTTONDOWN {
                        focus = None;
                        let page = [Step::Sound, Step::Control][i];
                        break Some((Topics, page.topic().unwrap()));
                    }
                    hand_cursor();
                }
                if let Some((_, _, model)) = &mut preview
                    && switch_input(gfx, model, &msg, scale, &mut wheel, focus.is_some())?
                {
                    if msg.message == WM_LBUTTONDOWN && focus.take().is_some() {
                        break None;
                    }
                    continue;
                }
                if searching && nav.search.handle(&msg, scale, choices.lang, focus.is_none()) {
                    if msg.message == WM_LBUTTONDOWN {
                        pressed = None;
                        hover = None;
                        focus = None;
                    }
                    drawn = None;
                    break None;
                }
                if audio {
                    let before = nav.sound;
                    let consumed = if compact {
                        let layout = center::Layout::new(&choices);
                        if msg.message == WM_LBUTTONDOWN && layout.opens_mixer(x, y) {
                            focus = None;
                            break Some((Topics, Step::Sound.topic().unwrap()));
                        }
                        if msg.message == WM_MOUSEMOVE && (layout.opens_mixer(x, y) || nav.center.hit(&layout, x, y)
                            || nav.sound.hit_compact(layout.master, layout.player, x, y))
                        {
                            hand_cursor();
                        }
                        ((!nav.center.dragging() || msg.message == WM_TIMER)
                            && nav.sound.handle_compact(&msg, scale, layout.master, layout.player))
                            || nav.center.handle(&msg, scale, &layout)
                    } else {
                        if msg.message == WM_MOUSEMOVE && nav.sound.hit(&choices, nav.volume_preview, x, y) {
                            hand_cursor();
                        }
                        nav.sound.handle(&msg, scale, &choices, nav.volume_preview)
                    };
                    if consumed || nav.sound != before {
                        draw_picture_top(gfx, background.as_mut().unwrap(), &image, scale, &nav, &choices,
                            &pins, &tray)?;
                    }
                    if consumed {
                        if msg.message == WM_LBUTTONDOWN && (focus.is_some() || hover.is_some()) {
                            focus = None;
                            hover = None;
                            break None;
                        }
                        continue;
                    }
                }
                if matches!(msg.message, WM_NCLBUTTONDOWN | WM_LBUTTONDOWN) {
                    if tray.on_chevron(&msg, scale) {
                        tray.expanded = !tray.expanded;
                        break None;
                    }
                    if tray.expanded {
                        tray.expanded = false;
                        if msg.message == WM_NCLBUTTONDOWN || hit(rows, msg.lParam, scale).is_none() {
                            break None;
                        }
                    }
                }
                match msg.message {
                    CANCEL => return Ok(false),
                    WM_TIMER if msg.wParam.0 == CLOCK => {
                        minute(hwnd);
                        break None;
                    }
                    WM_TIMER if msg.wParam.0 == HIDE_VOLUME => {
                        let _ = unsafe { KillTimer(Some(hwnd), HIDE_VOLUME) };
                        nav.volume_preview = false;
                        break None;
                    }
                    RESCALE => {
                        nav.sound.cancel_pointer();
                        nav.center.cancel_pointer();
                        unsafe { let _ = ReleaseCapture(); }
                        let mut r = RECT::default();
                        unsafe {
                            GetClientRect(hwnd, &mut r)?;
                        }
                        scale = r.right as f32 / W;
                        desktop = PreviewDesktop::for_window(hwnd);
                        background = None;
                        break None;
                    }
                    WM_EXITSIZEMOVE | WM_DISPLAYCHANGE => {
                        let moved = PreviewDesktop::for_window(hwnd);
                        if moved != desktop {
                            desktop = moved;
                            background = None;
                            break None;
                        }
                    }
                    WM_MOUSEMOVE => {
                        if let Some(l) = background.as_mut() {
                            l.dock_pointer(gfx, x, y)?;
                        }
                        let now = hit(rows, msg.lParam, scale);
                        if now != hover {
                            hover = now;
                            break None;
                        }
                        continue;
                    }
                    MOUSE_LEFT => {
                        if let Some(l) = background.as_mut() {
                            l.dock_pointer(gfx, -1., -1.)?;
                        }
                        if hover.take().is_some() {
                            break None;
                        }
                        continue;
                    }
                    WM_LBUTTONDOWN => {
                        pressed = hit(rows, msg.lParam, scale);
                        // Review and Start share a position. A double-click
                        // on Review must not confirm an unread page.
                        if pressed == Some((Next, 0)) && step == Step::Review
                            && review_shown.is_some_and(|t| t.elapsed().as_millis() < PAGE_MS as u128)
                        {
                            pressed = None;
                        }
                        if pressed.is_some() {
                            unsafe {
                                let _ = SetCapture(hwnd);
                            }
                        }
                        continue;
                    }
                    WM_LBUTTONUP => {
                        unsafe {
                            let _ = ReleaseCapture();
                        }
                        let target = hit(rows, msg.lParam, scale);
                        if pressed.take() == target && target.is_some() {
                            focus = None;
                            break target;
                        }
                        continue;
                    }
                    WM_KEYDOWN => {
                        let key = VIRTUAL_KEY(msg.wParam.0 as u16);
                        let n = rows.len();
                        let row = focus.map_or(Next, |i| rows[i]);
                        let count = row.count();
                        if msg.lParam.0 & (1 << 30) != 0 && matches!(key, VK_RETURN | VK_SPACE) {
                            continue;
                        }
                        match key {
                            VK_ESCAPE if tray.expanded => {
                                tray.expanded = false;
                                break None;
                            }
                            VK_ESCAPE => return Ok(false),
                            VK_TAB | VK_UP | VK_DOWN => {
                                if searching && nav.search.blur() {
                                    drawn = None;
                                }
                                let back = key == VK_UP
                                    || (key == VK_TAB && unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0);
                                focus = Some(if back {
                                    (focus.unwrap_or(0) + n - 1) % n
                                } else {
                                    (focus.unwrap_or(n - 1) + 1) % n
                                });
                                break None;
                            }
                            VK_LEFT | VK_RIGHT if count > 1 => {
                                let delta = if key == VK_LEFT { count - 1 } else { 1 };
                                break Some((row, (choices.selected(step, row) + delta) % count));
                            }
                            VK_RETURN if count > 1 => break Some((Next, 0)),
                            VK_SPACE | VK_RETURN if focus.is_some() || key == VK_RETURN => {
                                break Some((row, (choices.selected(step, row) + 1) % count));
                            }
                            _ => continue,
                        }
                    }
                    _ => {}
                }
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        };
        if let Some((row, index)) = action {
            if searching {
                nav.search.blur();
            }
            if audio {
                let player_visible = choices.center && match row {
                    Topics => matches!(TOPICS[index], Step::Control | Step::Sound),
                    Language => true,
                    CenterLook => index != 2,
                    Center => index == 0,
                    _ => false,
                };
                if player_visible {
                    nav.sound.dismiss(hwnd);
                } else {
                    nav.sound.cancel(hwnd);
                }
                nav.center.cancel_pointer();
            }
            tray.expanded = false;
            // Opening the real mixer hides the overlay. Preview them one
            // at a time, even when reselecting the current volume style.
            if row == Volume {
                nav.volume_preview = unsafe {
                    SetTimer(Some(hwnd), HIDE_VOLUME, crate::osd::HIDE_AFTER_MS, None) != 0
                };
            } else if nav.volume_preview {
                let _ = unsafe { KillTimer(Some(hwnd), HIDE_VOLUME) };
                nav.volume_preview = false;
            }
        }
        match action {
            Some((Close, _)) => return Ok(false),
            Some((Next, _)) if step == Step::Review => {
                let Some(path) = path else { return Ok(false) };
                if let Err(e) = choices.save(path) {
                    let reason = if choices.lang == Lang::Fr {
                        "Impossible d’enregistrer les réglages."
                    } else {
                        "Could not save your settings."
                    };
                    let text = HSTRING::from(format!("{reason}\n{}\n{e}", path.display()));
                    unsafe {
                        MessageBoxW(Some(hwnd), &text, w!("Taskless"), MB_ICONERROR | MB_OK);
                    }
                } else {
                    return Ok(true);
                }
            }
            Some((row @ (Customize | Topics | Back | Next), i)) => {
                nav.navigate(row, i);
                // The tab strip is the first keyboard stop on every
                // customization page. Keep focus there for the next arrow.
                if row != Topics {
                    focus = None;
                }
                hover = None;
                pressed = None;
            }
            Some((row, i)) => {
                choices.choose(row, i);
                if row == Examples {
                    nav.search.example(i, choices.lang);
                    drawn = None;
                } else if row == Language {
                    nav.search.refresh(choices.lang);
                }
            }
            None => {}
        }
    }
}

// The wallpaper and Explorer's icon snapshots use the same WIC decoder.
fn decode_picture(gfx: &Gfx, bytes: &[u8], max_side: u32) -> Result<ID2D1Bitmap1> {
    use windows::Win32::Graphics::Imaging::*;
    use windows::Win32::System::Com::*;
    use windows::Win32::UI::Shell::SHCreateMemStream;
    unsafe {
        let stream = SHCreateMemStream(Some(bytes)).ok_or(E_FAIL)?;
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let decoder =
            factory.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnLoad)?;
        let frame = decoder.GetFrame(0)?;
        let (mut width, mut height) = (0, 0);
        frame.GetSize(&mut width, &mut height)?;
        if width == 0 || height == 0 || width.max(height) > max_side {
            return Err(E_FAIL.into());
        }
        let converter = factory.CreateFormatConverter()?;
        converter.Initialize(
            &frame,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.,
            WICBitmapPaletteTypeCustom,
        )?;
        let mut pixels = vec![0u8; (width * height * 4) as usize];
        converter.CopyPixels(std::ptr::null(), width * 4, &mut pixels)?;
        gfx.bitmap_bgra(&pixels, width, height)
    }
}

/// Window layers from back to front
/// - Blurred, darkened wallpaper drawn once per scale.
/// - Sharp desktop preview with title, top bar, optional Windows taskbar
///   and the selected demo.
/// - Dock with icons that magnify as the pointer sweeps across them.
/// - Sliding setup page with animated selection highlights and toggles.
struct Layers {
    bar: windows::UI::Composition::CompositionDrawingSurface,
    /// The demo changes with the tab. The wallpaper and clock stay put.
    preview: windows::UI::Composition::ContainerVisual,
    top: windows::UI::Composition::CompositionDrawingSurface,
    player: sound::Player,
    dock: windows::UI::Composition::ContainerVisual,
    /// Inside the dock's place: what slides away and back.
    dock_slide: windows::UI::Composition::ContainerVisual,
    /// The picture's band, clipped, holding a window and the dock that make
    /// a page's motion (the dock moving away, a window flying into it), and
    /// what that motion was made for.
    scene: windows::UI::Composition::ContainerVisual,
    scene_for: Option<(Step, usize, usize, usize)>,
    window: windows::UI::Composition::CompositionDrawingSurface,
    /// The flight played on the Animations page.
    round: Option<crate::fly::Round>,
    dock_width: f32,
    /// The dock's pointer and swell: held here, or the compositor drops it
    /// and the dock stops moving.
    sweep: windows::UI::Composition::CompositionPropertySet,
    /// The icons' rest centres, from the dock's left end (DIPs).
    stops: Vec<f32>,
    icons: Vec<(usize, windows::UI::Composition::ContainerVisual)>,
    /// Where the dock is now (DIPs), and whether it shows.
    dock_top_now: f32,
    dock_shown: bool,
    /// Hidden docks in the desktop previews reveal on pointing, just
    /// above the Windows taskbar if it is kept.
    hint: windows::UI::Composition::SpriteVisual,
    auto_hidden: bool,
    /// The icon under the user's pointer.
    dock_hovered: Option<usize>,
    /// The pointer's round over the icons, and whether it plays: the user's
    /// own pointer stops it, another page or magnification choice plays it
    /// again.
    demo: windows::UI::Composition::ScalarKeyFrameAnimation,
    demo_on: bool,
    demo_for: Option<(Step, bool)>,
    /// Whether the dock swells on this page.
    swell_on: bool,
    page: windows::UI::Composition::ContainerVisual,
    page_surface: windows::UI::Composition::CompositionDrawingSurface,
    topics: topics::Strip,
    /// One highlight per row with choices, for the step they were made for.
    pills: Vec<(Row, windows::UI::Composition::SpriteVisual)>,
    pills_for: Option<Step>,
    knob: windows::UI::Composition::SpriteVisual,
}

/// How long a highlight or the knob takes to slide, and a page to come in.
const SLIDE_MS: i64 = 220;
const PAGE_MS: i64 = 260;
const TAB_MS: i64 = 240;
const BAR_SHADE_HEIGHT: f32 = 2.6;
/// The dock: its icons, gaps, padding and height (DIPs), and its swell:
/// how much bigger under the pointer, how far it reaches, and one sweep's
/// time with its pause.
const ICON: f32 = 32.;
// Scale the dock defaults (icons 40, spacing 6, padding 6, corners 22)
// by 0.8 for the desktop preview.
const GAP: f32 = 4.8;
const PAD: f32 = 4.8;
const DOCK_H: f32 = ICON + 2. * PAD;
const DOCK_RADIUS: f32 = 17.6;
/// The real dock's separator slot (7) and shelf end padding (14, from its
/// corner and padding), at the same scale.
const SEPARATOR: f32 = 5.6;
const END_PAD: f32 = 11.2;
const SWELL: f32 = 0.5;
/// The dock's snap from icon to icon (`dock.magnification_snap_ms`).
const SNAP_MS: i64 = 300;
/// Match the dock's default magnification radius of 1.6 icons on each side.
const REACH: f32 = ICON * 1.6;

/// The app window the Dock and Animations pages move about (DIPs).
pub(crate) const WIN_W: f32 = 236.;
pub(crate) const WIN_H: f32 = 132.;

/// A miniature Explorer window. Shapes stay readable down to the last
/// few strips of a flight and reveal no real folders or file names.
pub(crate) fn draw_app_window(ctx: &ID2D1DeviceContext) -> Result<()> {
    let ink = Color::rgba(22, 38, 60, 190);
    let muted = Color::rgba(22, 38, 60, 53);
    let blue = Color::rgba(15, 113, 207, 255);
    let folder = |x: f32, y: f32, w: f32| -> Result<()> {
        let seam = Color::rgba(220, 148, 14, 255);
        gfx::fill_rounded(ctx, rect(x, y, w * 0.48, w * 0.3), w * 0.08, seam)?;
        gfx::fill_rounded(ctx, rect(x, y + w * 0.12, w, w * 0.66), w * 0.08, seam)?;
        gfx::fill_rounded(ctx, rect(x, y + w * 0.22, w, w * 0.56), w * 0.08, Color::rgba(255, 202, 66, 255))
    };
    gfx::fill_rounded(ctx, rect(0., 0., WIN_W, WIN_H), 8., Color::rgba(230, 238, 248, 255))?;
    gfx::fill_rounded(ctx, rect(5., 4., 98., 25.), 5., white(1.))?;
    folder(12., 10., 11.)?;
    gfx::fill_rounded(ctx, rect(28., 12., 44., 4.), 2., ink.with_alpha(0.5))?;
    gfx::fill_rounded(ctx, rect(WIN_W - 61., 12., 7., 1.), 0., ink)?;
    gfx::stroke_rounded(ctx, rect(WIN_W - 38.5, 9.5, 6., 6.), 1., 1., ink)?;
    unsafe {
        let brush = ctx.CreateSolidColorBrush(&gfx::d2d_color(ink), None)?;
        for (start, end) in [(9.5, 15.5), (15.5, 9.5)] {
            ctx.DrawLine(gfx::v2(WIN_W - 17.5, start), gfx::v2(WIN_W - 11.5, end), &brush, 1., None);
        }
    }
    gfx::fill_rounded(ctx, rect(0., 23., WIN_W, WIN_H - 23.), 8., white(1.))?;
    gfx::fill_rounded(ctx, rect(67., 28., 1., WIN_H - 34.), 0., ink.with_alpha(0.10))?;
    gfx::fill_rounded(ctx, rect(5., 30., 57., 15.), 3., blue.with_alpha(0.12))?;
    gfx::fill_rounded(ctx, rect(5., 33., 2., 9.), 1., blue)?;
    for (i, w) in [33., 24., 31., 28., 21.].into_iter().enumerate() {
        let y = 34. + 17. * i as f32;
        gfx::fill_rounded(ctx, rect(12., y, 7., 7.), 1.5, blue.with_alpha(if i == 0 { 1. } else { 0.55 }))?;
        gfx::fill_rounded(ctx, rect(24., y + 2., w, 3.), 1.5, muted)?;
    }
    for i in 0..3 {
        let x = 89. + 49. * i as f32;
        folder(x, 34., 27.)?;
        gfx::fill_rounded(ctx, rect(x - 2., 61., 31., 3.), 1.5, muted)?;
        let y = 77. + 16. * i as f32;
        gfx::fill_rounded(ctx, rect(81., y, 8., 10.), 1., blue.with_alpha(0.65))?;
        gfx::fill_rounded(ctx, rect(95., y + 3., 80. - 13. * i as f32, 4.), 2., muted)?;
        gfx::fill_rounded(ctx, rect(193., y + 3., 26., 4.), 2., muted)?;
    }
    gfx::stroke_rounded(ctx, rect(0.5, 0.5, WIN_W - 1., WIN_H - 1.), 7.5, 1., ink.with_alpha(0.15))
}

/// Where the dock sits in the picture: above the Windows taskbar when it is
/// kept.
fn dock_top(c: &Choices) -> f32 {
    if c.hide { HERO - 12. - DOCK_H } else { HERO - TASKBAR_H - 10. - DOCK_H }
}

fn span(ms: i64) -> windows::Foundation::TimeSpan {
    windows::Foundation::TimeSpan { Duration: ms * 10_000 }
}

impl Layers {
    fn new(
        gfx: &Gfx,
        root: &windows::UI::Composition::ContainerVisual,
        image: &ID2D1Bitmap1,
        scale: f32,
        pins: &[Pin],
        bin: Option<&IconImage>,
    ) -> Result<Self> {
        let c = &gfx.compositor;
        let base = gfx.surface(W * scale, H * scale)?;
        gfx.draw(&base, scale, |ctx| {
            gfx::fill_rounded(ctx, rect(0., 0., W, H), 0., Color::rgba(24, 26, 32, 255))?;
            blurred_picture(ctx, image, 24., (0., 0., W, H))?;
            gfx::fill_rounded(ctx, rect(0., 0., W, H), 0., Color::rgba(0, 0, 0, 153))?;
            unsafe {
                ctx.DrawBitmap(image, Some(&rect(0., 0., W, HERO)), 1., D2D1_INTERPOLATION_MODE_LINEAR, None, None);
            }
            gfx::fill_rounded(ctx, rect(0., HERO, W, 1.), 0., white(0.12))
        })?;
        root.Children()?.InsertAtTop(&gfx.sprite(&base)?)?;
        let bar_height = config::TopBar::default().height * BAR_DETAIL_SCALE * BAR_SHADE_HEIGHT;
        let bar = gfx.surface(W * scale, (bar_height * scale).ceil())?;
        root.Children()?.InsertAtTop(&gfx.sprite(&bar)?)?;
        let preview = c.CreateContainerVisual()?;
        root.Children()?.InsertAtTop(&preview)?;
        let top = gfx.surface(W * scale, HERO * scale)?;
        preview.Children()?.InsertAtTop(&gfx.sprite(&top)?)?;
        let player = sound::Player::new(gfx, &preview)?;
        let PictureDock { visual: dock_slide, width: dock_width, sweep, stops, demo, icons } = build_dock(gfx, image, pins, bin, scale)?;
        // The band the dock lives in, clipped to the picture: sliding away,
        // it leaves through the picture's lower edge.
        let band = c.CreateContainerVisual()?;
        band.SetSize(gfx::v2(W * scale, HERO * scale))?;
        band.SetClip(&c.CreateInsetClip()?)?;
        let scene = c.CreateContainerVisual()?;
        band.Children()?.InsertAtTop(&scene)?;
        let dock = c.CreateContainerVisual()?;
        dock.Children()?.InsertAtTop(&dock_slide)?;
        band.Children()?.InsertAtTop(&dock)?;
        let hint = Self::rounded(gfx, 50. * scale, 4. * scale, 2. * scale, white(0.9))?;
        band.Children()?.InsertAtTop(&hint)?;
        preview.Children()?.InsertAtTop(&band)?;
        let window = gfx.surface(WIN_W * scale, WIN_H * scale)?;
        gfx.draw(&window, scale, draw_app_window)?;
        let page = c.CreateContainerVisual()?;
        page.SetSize(gfx::v2(W * scale, H * scale))?;
        let page_surface = gfx.surface(W * scale, H * scale)?;
        let topics = topics::Strip::new(gfx, &page, &page_surface, scale)?;
        let knob = Self::rounded(gfx, 16. * scale, 16. * scale, 8. * scale, white(1.))?;
        knob.SetIsVisible(false)?;
        gfx.implicit(&knob.cast()?, &["Offset"], SLIDE_MS)?;
        page.Children()?.InsertAtTop(&knob)?;
        root.Children()?.InsertAtTop(&page)?;
        Ok(Self {
            bar, preview, top, player, dock, dock_slide, scene, scene_for: None, window, round: None, dock_width,
            sweep, stops, icons, dock_top_now: 0., dock_shown: false, hint, auto_hidden: false,
            dock_hovered: None, demo, demo_on: true, demo_for: None, swell_on: true, page,
            page_surface, topics, pills: Vec::new(), pills_for: None, knob,
        })
    }

    fn rounded(gfx: &Gfx, w: f32, h: f32, radius: f32, color: Color) -> Result<windows::UI::Composition::SpriteVisual> {
        let c = &gfx.compositor;
        let v = c.CreateSpriteVisual()?;
        v.SetSize(gfx::v2(w, h))?;
        v.SetBrush(&c.CreateColorBrushWithColor(gfx::ui_color(color))?)?;
        let shape = c.CreateRoundedRectangleGeometry()?;
        shape.SetSize(gfx::v2(w, h))?;
        shape.SetCornerRadius(gfx::v2(radius, radius))?;
        v.SetClip(&c.CreateGeometricClipWithGeometry(&shape)?)?;
        Ok(v)
    }

    /// The highlights over what is chosen, the knob and the dock, where they
    /// belong now: moved, the highlights and the knob slide there.
    fn place(&mut self, gfx: &Gfx, scale: f32, nav: &Navigation, c: &Choices) -> Result<()> {
        let step = nav.step;
        if self.pills_for != Some(step) {
            self.topics.select(gfx, &self.page, step.topic(), scale)?;
            for (row, v) in self.pills.drain(..) {
                self.topics.parent(&self.page, row)?.Remove(&v)?;
            }
            // Retain the Samples pill while hidden so changing the
            // shortcut never replaces the moving selection above it.
            for &row in step.rows(true) {
                if row.count() < 2 || row == Topics {
                    continue;
                }
                let (_, _, w, h) = row.bounds();
                let width = w / row.count() as f32;
                let v = Self::rounded(gfx, (width - 6.) * scale, (h - 6.) * scale, 6. * scale, white(0.18))?;
                // In place before it may slide.
                v.SetOffset(Self::pill_at(row, c.selected(step, row), scale))?;
                gfx.implicit(&v.cast()?, &["Offset"], SLIDE_MS)?;
                self.topics.parent(&self.page, row)?.InsertAtTop(&v)?;
                self.pills.push((row, v));
            }
            self.pills_for = Some(step);
        }
        for (row, v) in &self.pills {
            if *row == Examples {
                v.SetIsVisible(c.search && nav.search.matches_example(c.example))?;
            }
            v.SetOffset(Self::pill_at(*row, c.selected(step, *row), scale))?;
        }
        let login = step.rows(c.search).contains(&Login);
        if login {
            let (x, y, w, _) = Login.bounds();
            let left = x + w - if c.login { 19. } else { 39. };
            self.knob.SetOffset(gfx::v3(left * scale, (y + 12.) * scale))?;
        }
        self.knob.SetIsVisible(login)?;
        // On the Start page, Taskless's panel rises from the dock.
        let start_page = step == Step::StartMenu;
        let desktop = matches!(step, Step::Desktop | Step::Review | Step::Bar);
        let shown = desktop || matches!(step, Step::Dock | Step::Animations) || (start_page && c.start);
        let top = if desktop { dock_top(c) } else { HERO - 12. - DOCK_H };
        self.dock.SetOffset(gfx::v3(((W - self.dock_width) / 2.) * scale, top * scale))?;
        self.auto_hidden = desktop && c.dock_show == 1;
        self.hint.SetOffset(gfx::v3((W / 2. - 25.) * scale, (desktop_bottom(c) - 9.) * scale))?;
        self.dock_top_now = top;
        self.dock_shown = shown;
        // No swell without magnification, nor while a window flies into
        // the dock (the icon it aims at stays put).
        let swell = c.magnify && step != Step::Animations;
        self.swell_on = swell;
        // Reset only when the page or setting changes. Resetting on every
        // draw can leave the last hovered icon magnified after pointer exit.
        if self.demo_for != Some((step, swell)) {
            self.demo_for = Some((step, swell));
            self.dock_hovered = None;
            if !self.demo_on {
                self.demo_on = true;
                self.sweep.StartAnimation(h!("PointerX"), &self.demo)?;
            }
            let a = gfx.compositor.CreateScalarKeyFrameAnimation()?;
            a.InsertKeyFrameWithEasingFunction(1., if swell { SWELL } else { 0. }, &gfx.ease()?)?;
            a.SetDuration(span(150))?;
            self.sweep.StartAnimation(h!("Amount"), &a)?;
        }
        self.reveal_dock(self.dock_hovered.is_some())?;
        let key = match step {
            Step::Dock => Some((step, c.dock_show, 0, 0)),
            Step::Animations => Some((step, c.effect, c.speed, 0)),
            _ => None,
        };
        if key != self.scene_for {
            self.scene_for = key;
            self.scene.Children()?.RemoveAll()?;
            self.dock_slide.StopAnimation(h!("Offset"))?;
            self.dock_slide.SetOffset(gfx::v3(0., 0.))?;
            self.round = None;
            for (_, art) in &self.icons {
                art.StopAnimation(h!("Scale"))?;
                art.StopAnimation(h!("Offset.Y"))?;
                art.SetScale(windows_numerics::Vector3 { X: 1., Y: 1., Z: 1. })?;
                art.SetOffset(gfx::v3(0., 0.))?;
            }
            match step {
                Step::Dock => self.dock_motion(gfx, scale, c.dock_show)?,
                Step::Animations => self.round = self.flight(gfx, scale, top, c.effect, SPEED_VALUES[c.speed] as f32)?,
                _ => {}
            }
        }
        Ok(())
    }

    fn reveal_dock(&self, pointed: bool) -> Result<()> {
        let hint = self.auto_hidden && !pointed;
        self.hint.SetIsVisible(hint)?;
        self.dock.SetIsVisible(self.dock_shown && !hint)
    }

    /// The user's pointer at `x, y` (DIPs) over the picture's dock, or
    /// away from it: the dock swells and snaps as the real one does.
    fn dock_pointer(&mut self, gfx: &Gfx, x: f32, y: f32) -> Result<()> {
        let left = (W - self.dock_width) / 2.;
        let over = self.dock_shown
            && y >= self.dock_top_now - ICON * SWELL - 4.
            && y <= self.dock_top_now + DOCK_H + if self.auto_hidden { 10. } else { 0. }
            && x >= left
            && x <= left + self.dock_width;
        let c = &gfx.compositor;
        let to = |value: f32, ms: i64, ease: &windows::UI::Composition::CompositionEasingFunction| -> Result<windows::UI::Composition::ScalarKeyFrameAnimation> {
            let a = c.CreateScalarKeyFrameAnimation()?;
            a.InsertKeyFrameWithEasingFunction(1., value, ease)?;
            a.SetDuration(span(ms))?;
            Ok(a)
        };
        if !over {
            if self.dock_hovered.take().is_some() {
                self.reveal_dock(false)?;
                self.sweep.StartAnimation(h!("Amount"), &to(0., 200, &gfx.ease()?.cast()?)?)?;
            }
            return Ok(());
        }
        let rel = x - left;
        let Some((i, &centre)) = self
            .stops
            .iter()
            .enumerate()
            .min_by(|a, b| (a.1 - rel).abs().total_cmp(&(b.1 - rel).abs()))
        else {
            return Ok(());
        };
        match self.dock_hovered {
            None => {
                // In: the swell rises where the pointer is (the demo stops).
                self.reveal_dock(true)?;
                self.demo_on = false;
                self.sweep.StopAnimation(h!("PointerX"))?;
                self.sweep.InsertScalar(h!("PointerX"), centre)?;
                self.sweep.InsertScalar(h!("Amount"), 0.)?;
                let swell = if self.swell_on { SWELL } else { 0. };
                self.sweep.StartAnimation(h!("Amount"), &to(swell, 150, &gfx.ease()?.cast()?)?)?;
            }
            Some(j) if j != i => {
                let snap: windows::UI::Composition::CompositionEasingFunction =
                    c.CreateCubicBezierEasingFunction(gfx::v2(0.25, 1.25), gfx::v2(0.45, 1.))?.cast()?;
                self.sweep.StartAnimation(h!("PointerX"), &to(centre, SNAP_MS, &snap)?)?;
            }
            _ => {}
        }
        self.dock_hovered = Some(i);
        Ok(())
    }

    /// A window in the picture, `x, y` (DIPs), from `surface`.
    fn app_window(&self, gfx: &Gfx, scale: f32, x: f32, y: f32) -> Result<windows::UI::Composition::SpriteVisual> {
        let v = gfx.sprite(&self.window)?;
        v.SetOffset(gfx::v3(x * scale, y * scale))?;
        self.scene.Children()?.InsertAtTop(&v)?;
        Ok(v)
    }

    /// The Dock page's loop (6 s): a window comes down over the dock's place
    /// and goes back up; the dock moves away from it, stays hidden but for
    /// a peek, or stays (`mode`: `dock.auto_hide`'s three choices). The
    /// small bar the hidden dock leaves shows while it is away.
    fn dock_motion(&self, gfx: &Gfx, scale: f32, mode: usize) -> Result<()> {
        use windows::UI::Composition::AnimationIterationBehavior;
        let c = &gfx.compositor;
        let ease = gfx.ease()?;
        let cycle = span(6000);
        let x = (W - WIN_W) / 2.;
        let edge = HERO - 12. - DOCK_H - WIN_H;
        let (above, over) = (edge - 28., edge + DOCK_H * 0.55);
        let window = self.app_window(gfx, scale, x, above)?;
        let fall = c.CreateVector3KeyFrameAnimation()?;
        for (t, y) in [(0., above), (0.15, above), (0.27, over), (0.6, over), (0.72, above), (1., above)] {
            fall.InsertKeyFrameWithEasingFunction(t, gfx::v3(x * scale, y * scale), &ease)?;
        }
        fall.SetDuration(cycle)?;
        fall.SetIterationBehavior(AnimationIterationBehavior::Forever)?;
        window.StartAnimation(h!("Offset"), &fall)?;
        // The dock's moves, down by its height and gap (out of the band).
        let away = (DOCK_H + 16.) * scale;
        let moves: &[(f32, f32)] = match mode {
            0 => &[(0., 0.), (0.24, 0.), (0.32, 1.), (0.7, 1.), (0.78, 0.), (1., 0.)],
            1 => &[(0., 1.), (0.36, 1.), (0.43, 0.), (0.58, 0.), (0.65, 1.), (1., 1.)],
            _ => &[(0., 0.), (1., 0.)],
        };
        let slide = c.CreateVector3KeyFrameAnimation()?;
        for &(t, out) in moves {
            slide.InsertKeyFrameWithEasingFunction(t, gfx::v3(0., out * away), &ease)?;
        }
        slide.SetDuration(cycle)?;
        slide.SetIterationBehavior(AnimationIterationBehavior::Forever)?;
        self.dock_slide.StartAnimation(h!("Offset"), &slide)?;
        if mode < 2 {
            let hint = Self::rounded(gfx, 40. * scale, 4. * scale, 2. * scale, white(0.75))?;
            hint.SetOffset(gfx::v3((W - 40.) / 2. * scale, (HERO - 7.) * scale))?;
            let seen = c.CreateScalarKeyFrameAnimation()?;
            for &(t, out) in moves {
                seen.InsertKeyFrameWithEasingFunction(t, out, &ease)?;
            }
            seen.SetDuration(cycle)?;
            seen.SetIterationBehavior(AnimationIterationBehavior::Forever)?;
            hint.StartAnimation(h!("Opacity"), &seen)?;
            self.scene.Children()?.InsertAtTop(&hint)?;
        }
        Ok(())
    }

    /// The Animations page's loop (4 s): a window goes into the dock's
    /// first app and comes back out, played by the real flights' code
    /// (`fly::play_round`) with the icon's own answer, or without one (it
    /// fades). `speed` is the animation speed chosen.
    fn flight(&self, gfx: &Gfx, scale: f32, dock_top: f32, effect: usize, speed: f32) -> Result<Option<crate::fly::Round>> {
        use crate::dock::{BOB_MS, BOB_PEAK, BOB_REACH, BOB_STEP_MS, BRACE_MS, BRACED, bob_impact, bob_lift, jelly_beats};
        use windows::UI::Composition::*;
        const TOTAL: f32 = 4000.;
        const LEAVES: f32 = 800.;
        const RETURNS: f32 = 2400.;
        let c = &gfx.compositor;
        let x = ((W - WIN_W) / 2. * scale).round();
        let y = ((dock_top + 30. - WIN_H) / 2. * scale).round();
        let forever = |a: &KeyFrameAnimation| -> Result<()> {
            a.SetDuration(span(TOTAL as i64))?;
            a.SetIterationBehavior(AnimationIterationBehavior::Forever)
        };
        if effect == 2 {
            let v = self.app_window(gfx, scale, x / scale, y / scale)?;
            let fade = c.CreateScalarKeyFrameAnimation()?;
            for (t, o) in [(0., 1.), (LEAVES, 1.), (LEAVES + 120., 0.), (RETURNS, 0.), (RETURNS + 120., 1.), (TOTAL, 1.)] {
                fade.InsertKeyFrame(t / TOTAL, o)?;
            }
            forever(&fade.cast()?)?;
            v.StartAnimation(h!("Opacity"), &fade)?;
            return Ok(None);
        }
        // Into the first app's icon, after the Start logo.
        let aimed = 1.min(self.stops.len() - 1);
        let middle = (W - self.dock_width) / 2. + self.stops[aimed];
        let icon_top = dock_top + (DOCK_H - ICON) / 2.;
        let icon = crate::fly::Area {
            left: (middle - ICON / 2.) * scale,
            top: icon_top * scale,
            right: (middle + ICON / 2.) * scale,
            bottom: (icon_top + ICON) * scale,
        };
        let size = self.window.Size()?;
        let place = crate::fly::Area { left: x, top: y, right: x + size.Width, bottom: y + size.Height };
        let root = c.CreateContainerVisual()?;
        root.SetSize(gfx::v2(W * scale, HERO * scale))?;
        self.scene.Children()?.InsertAtTop(&root)?;
        let slow = 1. / speed;
        let round = crate::fly::play_round(gfx, &root, &self.window, place, icon, effect == 1, slow, (TOTAL, LEAVES, RETURNS))?;

        // The icon swells as it drinks, squashes and wobbles back; the ones
        // beside it bob in turn (`Dock::brace` and `Dock::splash`).
        let ease = gfx.ease()?;
        let stretched = |x: f32, y: f32| windows_numerics::Vector3 { X: x, Y: y, Z: 1. };
        let (item, art) = &self.icons[aimed];
        let jelly = c.CreateVector3KeyFrameAnimation()?;
        jelly.InsertKeyFrame(0., stretched(1., 1.))?;
        for (t, x, y) in jelly_beats(round.head, round.end, false, slow) {
            jelly.InsertKeyFrameWithEasingFunction(t / TOTAL, stretched(x, y), &ease)?;
        }
        jelly.InsertKeyFrame((RETURNS - BRACE_MS * slow - 1.) / TOTAL, stretched(1., 1.))?;
        jelly.InsertKeyFrameWithEasingFunction((RETURNS - 1.) / TOTAL, stretched(BRACED.0, BRACED.1), &ease)?;
        for (t, x, y) in jelly_beats(0., 0., true, slow) {
            jelly.InsertKeyFrameWithEasingFunction((RETURNS + t) / TOTAL, stretched(x, y), &ease)?;
        }
        jelly.InsertKeyFrame(1., stretched(1., 1.))?;
        forever(&jelly.cast()?)?;
        art.StartAnimation(h!("Scale"), &jelly)?;
        for (other, art) in &self.icons {
            let d = other.abs_diff(*item);
            if d == 0 || d > BOB_REACH {
                continue;
            }
            let bob = c.CreateScalarKeyFrameAnimation()?;
            bob.InsertKeyFrame(0., 0.)?;
            for impact in [bob_impact(round.end, false, slow), RETURNS + bob_impact(0., true, slow)] {
                let start = impact + BOB_STEP_MS * slow * d as f32;
                bob.InsertKeyFrame(start / TOTAL, 0.)?;
                bob.InsertKeyFrameWithEasingFunction((start + BOB_MS * slow * BOB_PEAK) / TOTAL, bob_lift(ICON, d) * scale, &ease)?;
                bob.InsertKeyFrameWithEasingFunction((start + BOB_MS * slow) / TOTAL, 0., &ease)?;
            }
            bob.InsertKeyFrame(1., 0.)?;
            forever(&bob.cast()?)?;
            art.StartAnimation(h!("Offset.Y"), &bob)?;
        }
        Ok(Some(round))
    }

    fn pill_at(row: Row, index: usize, scale: f32) -> windows_numerics::Vector3 {
        let (x, y, w, _) = row.bounds();
        let width = w / row.count() as f32;
        gfx::v3((x + width * index as f32 + 3.) * scale, (y + 3.) * scale)
    }

    /// Peer tabs keep their labels and footer still. Only entering or
    /// leaving customization moves the whole page.
    fn slide_in(&self, gfx: &Gfx, before: Step, after: Step, scale: f32) -> Result<()> {
        let (panel, from, ms) = match (before.topic(), after.topic()) {
            (Some(i), Some(j)) => (&self.topics.details, if j > i { 12. } else { -12. }, TAB_MS),
            _ => {
                let ahead = before == Step::Desktop || after == Step::Review;
                (&self.page, if ahead { 36. } else { -36. }, PAGE_MS)
            }
        };
        let c = &gfx.compositor;
        let ease = gfx.ease()?;
        let offset = c.CreateVector3KeyFrameAnimation()?;
        offset.InsertKeyFrame(0., gfx::v3(from * scale, 0.))?;
        offset.InsertKeyFrameWithEasingFunction(1., gfx::v3(0., 0.), &ease)?;
        offset.SetDuration(span(ms))?;
        let fade = c.CreateScalarKeyFrameAnimation()?;
        fade.InsertKeyFrame(0., 0.)?;
        fade.InsertKeyFrameWithEasingFunction(1., 1., &ease)?;
        fade.SetDuration(span(ms))?;
        panel.StartAnimation(h!("Offset"), &offset)?;
        panel.StartAnimation(h!("Opacity"), &fade)?;
        if before.topic().is_some() && after.topic().is_some() {
            self.preview.StartAnimation(h!("Opacity"), &fade)?;
        } else {
            self.preview.SetOpacity(1.)?;
        }
        Ok(())
    }
}

/// What `build_dock` makes.
struct PictureDock {
    visual: windows::UI::Composition::ContainerVisual,
    /// Its width at rest (DIPs).
    width: f32,
    /// `PointerX` and `Amount`: the swell.
    sweep: windows::UI::Composition::CompositionPropertySet,
    /// The icons' middles at rest, and the pointer's round over them.
    stops: Vec<f32>,
    demo: windows::UI::Composition::ScalarKeyFrameAnimation,
    /// Each icon's place among the items (separators counted) and its art,
    /// which squashes and bobs inside its place.
    icons: Vec<(usize, windows::UI::Composition::ContainerVisual)>,
}

/// The dock as visuals: a frosted pill that stretches (a nine-grid keeps
/// its rounded ends), and the icons, separators and dots, all placed by
/// the real dock's warp (`dock_layout`) around a pointer that sweeps it,
/// on the compositor. Returns it and its width at rest.
fn build_dock(
    gfx: &Gfx,
    image: &ID2D1Bitmap1,
    pins: &[Pin],
    bin: Option<&IconImage>,
    s: f32,
) -> Result<PictureDock> {
    use windows::UI::Composition::*;
    enum Item<'a> {
        Logo,
        Icon(&'a IconImage, bool),
        Separator,
    }
    let mut items = vec![Item::Logo, Item::Separator];
    items.extend(pins.iter().map(|p| Item::Icon(&p.icon, p.open)));
    if let Some(bin) = bin {
        items.push(Item::Separator);
        items.push(Item::Icon(bin, false));
    }
    // Rest centres.
    let mut centres = Vec::new();
    // Match `Dock::layout` with a 7-pixel separator slot and 14 pixels
    // of end padding at default sizes. This keeps the outer icons clear
    // of the shelf's rounded corners.
    let mut x = END_PAD;
    for (i, item) in items.iter().enumerate() {
        let w = if matches!(item, Item::Separator) { SEPARATOR } else { ICON };
        centres.push(x + w / 2.);
        x += w + if i + 1 < items.len() { GAP } else { 0. };
    }
    let width = x + END_PAD;
    let c = &gfx.compositor;
    let dock = c.CreateContainerVisual()?;
    let props = c.CreatePropertySet()?;
    let first = centres[0];
    let last = *centres.last().unwrap();
    props.InsertScalar(h!("PointerX"), first - 40.)?;
    props.InsertScalar(h!("Amount"), 0.)?;
    let warp = |e: f32| crate::dock_layout::expression_of(&format!("{e:.3}"), REACH);
    let bind = |v: &Visual, property: &str, expression: String| -> Result<()> {
        let a = c.CreateExpressionAnimationWithExpression(&HSTRING::from(expression))?;
        a.SetReferenceParameter(h!("p"), &props)?;
        v.StartAnimation(&HSTRING::from(property), &a)
    };
    // The pill.
    let pill_surface = gfx.surface(width * s, DOCK_H * s)?;
    let (px, py) = ((W - width) / 2., HERO - 12. - DOCK_H);
    gfx.draw(&pill_surface, s, |ctx| {
        at(ctx, -px, -py, || frosted(ctx, image, rect(px, py, width, DOCK_H), DOCK_RADIUS, white(0.16), white(0.45)))
    })?;
    let grid = c.CreateNineGridBrush()?;
    // Filled, or the nine-grid draws the shelf at its own size in the
    // middle of the visual: it never widened and the end icons left it.
    let shelf = c.CreateSurfaceBrushWithSurface(&pill_surface)?;
    shelf.SetStretch(CompositionStretch::Fill)?;
    grid.SetSource(&shelf)?;
    grid.SetInsets((DOCK_RADIUS + 2.) * s)?;
    let pill = c.CreateSpriteVisual()?;
    pill.SetBrush(&grid)?;
    pill.SetSize(gfx::v2(width * s, DOCK_H * s))?;
    dock.Children()?.InsertAtTop(&pill)?;
    // Only wider, as the real dock's shelf: the grown icon rises above it.
    bind(&pill.cast()?, "Offset", format!("Vector3(({}) * {s}, 0, 0)", warp(0.)))?;
    bind(&pill.cast()?, "Size", format!("Vector2((({}) - ({})) * {s}, {})", warp(width), warp(0.), DOCK_H * s))?;
    let top = (DOCK_H - ICON) / 2.;
    let swell = |e: f32| {
        format!(
            "1 + p.Amount * (1 + Cos({} * Clamp({e:.3} - p.PointerX, {}, {REACH}))) * 0.5",
            std::f32::consts::PI / REACH,
            -REACH
        )
    };
    let mut icons = Vec::new();
    for (index, (item, &e)) in items.iter().zip(&centres).enumerate() {
        match item {
            Item::Separator => {
                let v = Layers::rounded(gfx, s.max(1.), DOCK_H * 0.6 * s, 0., white(0.4))?;
                v.SetOffset(gfx::v3((e - 0.5) * s, DOCK_H * 0.2 * s))?;
                dock.Children()?.InsertAtTop(&v)?;
                bind(&v.cast()?, "Offset", format!("Vector3((({}) - 0.5) * {s}, {}, 0)", warp(e), DOCK_H * 0.2 * s))?;
            }
            Item::Logo | Item::Icon(..) => {
                // Drawn 1.6 times bigger, to stay sharp when it swells.
                let sharp = 1.6;
                let surface = gfx.surface(ICON * s * sharp, ICON * s * sharp)?;
                gfx.draw(&surface, s * sharp, |ctx| match item {
                    Item::Icon(icon, _) => {
                        crate::icon::paint(ctx, icon, ICON);
                        Ok(())
                    }
                    _ => crate::dock::draw_start_logo(ctx, ICON),
                })?;
                // Centre the magnified icon at its displaced position and
                // keep its bottom on the baseline. Scaling about a fixed
                // anchor would push the outer icons beyond the dock.
                let v = c.CreateContainerVisual()?;
                v.SetSize(gfx::v2(ICON * s, ICON * s))?;
                v.SetOffset(gfx::v3((e - ICON / 2.) * s, top * s))?;
                let art = c.CreateContainerVisual()?;
                art.SetRelativeSizeAdjustment(gfx::v2(1., 1.))?;
                // About its bottom centre, as the real dock's.
                art.SetCenterPoint(gfx::v3(ICON / 2. * s, ICON * s))?;
                let sprite = gfx.sprite(&surface)?;
                sprite.SetSize(gfx::v2(0., 0.))?;
                sprite.SetRelativeSizeAdjustment(gfx::v2(1., 1.))?;
                art.Children()?.InsertAtTop(&sprite)?;
                v.Children()?.InsertAtTop(&art)?;
                dock.Children()?.InsertAtTop(&v)?;
                icons.push((index, art));
                let size = format!("({ICON} * ({}))", swell(e));
                bind(&v.cast()?, "Size", format!("Vector2({size} * {s}, {size} * {s})"))?;
                bind(
                    &v.cast()?,
                    "Offset",
                    format!("Vector3((({}) - {size} * 0.5) * {s}, ({} - {size}) * {s}, 0)", warp(e), top + ICON),
                )?;
                if let Item::Icon(_, true) = item {
                    let dot = Layers::rounded(gfx, 4. * s, 4. * s, 2. * s, white(0.9))?;
                    dot.SetOffset(gfx::v3((e - 2.) * s, (top + ICON + 2.) * s))?;
                    dock.Children()?.InsertAtTop(&dot)?;
                    bind(&dot.cast()?, "Offset", format!("Vector3((({}) - 2) * {s}, {}, 0)", warp(e), (top + ICON + 2.) * s))?;
                }
            }
        }
    }
    // The pointer goes from icon to icon and back, as in the README's
    // recording of the real dock: the swell's centre jumps to each icon's
    // middle with the dock's own snap (300 ms, overshooting), rests there,
    // and the swell never falls.
    let stops: Vec<f32> = items
        .iter()
        .zip(&centres)
        .filter(|(item, _)| !matches!(item, Item::Separator))
        .map(|(_, &e)| e)
        .collect();
    let mut path = stops.clone();
    path.extend(stops.iter().rev().skip(1).take(stops.len().saturating_sub(2)));
    let rest = 520.;
    let travel = SNAP_MS as f32;
    let total = path.len() as f32 * (travel + rest);
    let at_ms = |ms: f32| (ms / total).clamp(0., 1.);
    let snap = c.CreateCubicBezierEasingFunction(gfx::v2(0.25, 1.25), gfx::v2(0.45, 1.))?;
    let pointer = c.CreateScalarKeyFrameAnimation()?;
    pointer.InsertKeyFrame(0., path[0])?;
    let mut t = 0.;
    let mut from = path[0];
    for &to in path.iter().skip(1).chain(std::iter::once(&path[0])) {
        t += rest;
        pointer.InsertKeyFrame(at_ms(t), from)?;
        t += travel;
        pointer.InsertKeyFrameWithEasingFunction(at_ms(t), to, &snap)?;
        from = to;
    }
    pointer.SetDuration(span(total as i64))?;
    pointer.SetIterationBehavior(AnimationIterationBehavior::Forever)?;
    props.InsertScalar(h!("Amount"), SWELL)?;
    let _ = (first, last);
    props.StartAnimation(h!("PointerX"), &pointer)?;
    Ok(PictureDock { visual: dock, width, sweep: props, stops, demo: pointer, icons })
}

/// Taskless blue (the Control Center's radios): the main button, a toggle
/// on.
const BLUE: Color = Color::rgba(59, 130, 246, 255);
/// The summary's icons: the same blue, lighter on the dark glass.
const LIGHT_BLUE: Color = Color::rgba(96, 165, 250, 255);

fn white(alpha: f32) -> Color {
    Color::rgba(255, 255, 255, (alpha * 255.0).round() as u8)
}

/// The picture blurred (`sigma` in its own pixels) and more vivid, scaled
/// to cover the `x, y, w, h` box, its edges kept opaque.
fn blurred_picture(ctx: &ID2D1DeviceContext, image: &ID2D1Bitmap1, sigma: f32, (x, y, w, h): Bounds) -> Result<()> {
    use windows::Win32::Graphics::Direct2D::Common::{D2D1_BORDER_MODE_HARD, D2D1_COMPOSITE_MODE_SOURCE_OVER};
    unsafe {
        let size = image.GetSize();
        let border = ctx.CreateEffect(&CLSID_D2D1Border)?;
        border.SetInput(0, &image.cast::<ID2D1Image>()?, true);
        let blur = ctx.CreateEffect(&CLSID_D2D1GaussianBlur)?;
        blur.SetInput(0, &border.GetOutput()?, true);
        blur.SetValue(
            D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32,
            D2D1_PROPERTY_TYPE_FLOAT,
            &sigma.to_le_bytes(),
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
            &1.3f32.to_le_bytes(),
        )?;
        let k = (w / size.width).max(h / size.height);
        let base = gfx::push_transform(ctx, k, x + (w - size.width * k) / 2.0, y + (h - size.height * k) / 2.0);
        let clip = rect((w - size.width * k) / -2.0 / k, (h - size.height * k) / -2.0 / k, w / k, h / k);
        ctx.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_ALIASED);
        ctx.DrawImage(
            &vivid.GetOutput()?,
            None,
            None,
            D2D1_INTERPOLATION_MODE_LINEAR,
            D2D1_COMPOSITE_MODE_SOURCE_OVER,
        );
        ctx.PopAxisAlignedClip();
        ctx.SetTransform(&base);
    }
    Ok(())
}

/// Something drawn at its own origin, `x, y` away.
fn at(ctx: &ID2D1DeviceContext, x: f32, y: f32, paint: impl FnOnce() -> Result<()>) -> Result<()> {
    let base = gfx::push_transform(ctx, 1.0, x, y);
    let done = paint();
    unsafe { ctx.SetTransform(&base) };
    done
}

/// Frosted glass over the picture: what is behind `r`, blurred, under a
/// `tint`, with a light rim.
fn frosted(ctx: &ID2D1DeviceContext, image: &ID2D1Bitmap1, r: windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F, radius: f32, tint: Color, rim: Color) -> Result<()> {
    unsafe {
        let factory = ctx.GetFactory()?;
        let shape = factory.CreateRoundedRectangleGeometry(&D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius })?;
        let params = D2D1_LAYER_PARAMETERS1 {
            contentBounds: r,
            geometricMask: std::mem::ManuallyDrop::new(Some(shape.cast()?)),
            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            maskTransform: windows_numerics::Matrix3x2::identity(),
            opacity: 1.,
            opacityBrush: std::mem::ManuallyDrop::new(None),
            layerOptions: D2D1_LAYER_OPTIONS1_NONE,
        };
        ctx.PushLayer(&params, None);
        let painted = blurred_picture(ctx, image, 10., (0., 0., W, HERO));
        ctx.PopLayer();
        drop(std::mem::ManuallyDrop::into_inner(params.geometricMask));
        painted?;
    }
    gfx::fill_rounded(ctx, r, radius, tint)?;
    gfx::stroke_rounded(ctx, r, radius, 1., rim)
}

/// The Windows 11 taskbar's height in the picture.
const TASKBAR_H: f32 = 30.;

fn desktop_bottom(c: &Choices) -> f32 {
    if c.hide { HERO } else { HERO - TASKBAR_H }
}

/// Preview the Windows 11 taskbar when it stays visible. Start, search,
/// task view and pinned apps sit in the centre with open apps underlined.
/// The tray and clock sit on the right.
fn draw_windows_taskbar(gfx: &Gfx, ctx: &ID2D1DeviceContext, pins: &[Pin], c: &Choices) -> Result<()> {
    let y = HERO - TASKBAR_H;
    gfx::fill_rounded(ctx, rect(0., y, W, TASKBAR_H), 0., Color::rgba(32, 32, 36, 235))?;
    gfx::fill_rounded(ctx, rect(0., y, W, 1.), 0., white(0.08))?;
    const SIDE: f32 = 18.;
    const STEP: f32 = 26.;
    let glyphs = gfx.text_format("Segoe Fluent Icons", 13., DWRITE_FONT_WEIGHT_NORMAL)?;
    let n = 3 + pins.len();
    let mut x = (W - STEP * n as f32) / 2. + (STEP - SIDE) / 2.;
    let mid = y + (TASKBAR_H - SIDE) / 2.;
    at(ctx, x, mid, || crate::dock::draw_start_logo(ctx, SIDE))?;
    x += STEP;
    for glyph in ["\u{E721}", "\u{E7C4}"] {
        let b = gfx.layout(glyph, &glyphs, SIDE)?;
        gfx::draw_text(ctx, &b, x + (SIDE - b.width) / 2., mid, white(0.9))?;
        x += STEP;
    }
    for pin in pins {
        at(ctx, x, mid, || {
            crate::icon::paint(ctx, &pin.icon, SIDE);
            Ok(())
        })?;
        if pin.open {
            gfx::fill_rounded(ctx, rect(x + SIDE / 2. - 3., y + TASKBAR_H - 3., 6., 2.), 1., white(0.6))?;
        }
        x += STEP;
    }
    let small = gfx.text_format("Segoe UI Variable Text", 9., DWRITE_FONT_WEIGHT_NORMAL)?;
    let tray = gfx.text_format("Segoe Fluent Icons", 11., DWRITE_FONT_WEIGHT_NORMAL)?;
    let now = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let time = format!("{:02}:{:02}", now.wHour, now.wMinute);
    let date = if c.lang == Lang::Fr {
        format!("{:02}/{:02}/{}", now.wDay, now.wMonth, now.wYear)
    } else {
        format!("{}/{}/{}", now.wMonth, now.wDay, now.wYear)
    };
    let t = gfx.layout(&time, &small, 12.)?;
    let d = gfx.layout(&date, &small, 12.)?;
    let right = W - 10.;
    gfx::draw_text(ctx, &t, right - t.width, y + 3., white(0.95))?;
    gfx::draw_text(ctx, &d, right - d.width, y + 15., white(0.95))?;
    let icons = gfx.layout("\u{E70E}   \u{E701}  \u{E767}", &tray, TASKBAR_H)?;
    gfx::draw_text(ctx, &icons, right - d.width.max(t.width) - 12. - icons.width, y, white(0.9))
}

/// Taskless's glass Start panel rises from the dock's Start button.
/// The Windows panel is dark and centred. Both previews reuse dock icons.
/// The actual Taskless Start menu begins with its own empty set of pins.
fn draw_start_preview(gfx: &Gfx, ctx: &ID2D1DeviceContext, image: &ID2D1Bitmap1, pins: &[Pin], c: &Choices, dock_left: f32) -> Result<()> {
    let fr = c.lang == Lang::Fr;
    let bold = gfx.text_format("Segoe UI Variable Text", 10., DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
    let small = gfx.text_format("Segoe UI Variable Text", 8.5, DWRITE_FONT_WEIGHT_NORMAL)?;
    let glyph = gfx.text_format("Segoe Fluent Icons", 11., DWRITE_FONT_WEIGHT_NORMAL)?;
    let text = |t: &str, f: &IDWriteTextFormat, x: f32, y: f32, h: f32, color: Color| -> Result<f32> {
        let b = gfx.layout(t, f, h)?;
        gfx::draw_text(ctx, &b, x, y, color)?;
        Ok(b.width)
    };
    let app = |pin: &Pin, x: f32, y: f32, cell: f32| -> Result<()> {
        at(ctx, x + (cell - 24.) / 2., y, || {
            crate::icon::paint(ctx, &pin.icon, 24.);
            Ok(())
        })?;
        let b = crate::start::centred(gfx, &pin.name, &small, cell - 4., 13.)?;
        gfx::draw_text(ctx, &b, x + 2., y + 26., white(0.95))
    };
    if c.start {
        // Leave the entire magnified icon clear of the menu.
        let cols = pins.len().clamp(2, 5);
        let (w, h) = (if cols <= 3 { 216. } else { 284. }, if pins.len() > cols { 174. } else { 132. });
        let (x, y) = ((dock_left - 6.).max(10.), HERO - 12. - DOCK_H - ICON * SWELL - 7. - h);
        frosted(ctx, image, rect(x, y, w, h), 16., Color::rgba(11, 28, 48, 132), white(0.38))?;
        gfx::fill_rounded(ctx, rect(x + 10., y + 10., w - 20., 22.), 11., white(0.14))?;
        text("\u{E721}", &glyph, x + 18., y + 10., 22., white(0.9))?;
        text(c.lang.t("search"), &small, x + 36., y + 10., 22., white(0.85))?;
        text(c.lang.t("all_apps"), &bold, x + 14., y + 38., 14., white(0.95))?;
        let cell = (w - 20.) / cols as f32;
        let mut apps: Vec<_> = pins.iter().collect();
        apps.sort_by_cached_key(|a| a.name.to_lowercase());
        for (i, pin) in apps.into_iter().enumerate() {
            app(pin, x + 10. + cell * (i % cols) as f32, y + 57. + 42. * (i / cols) as f32, cell)?;
        }
        gfx::fill_rounded(ctx, rect(x + 10., y + h - 28., w - 20., 1.), 0., white(0.22))?;
        text("\u{E713}", &glyph, x + 14., y + h - 28., 28., white(0.95))?;
        text(c.lang.t("settings"), &small, x + 31., y + h - 28., 28., white(0.95))?;
        text("\u{E7E8}", &glyph, x + w - 26., y + h - 28., 28., white(0.95))?;
    } else {
        let (w, h) = (294., 192.);
        let (x, y) = ((W - w) / 2., desktop_bottom(c) - 8. - h);
        gfx::fill_rounded(ctx, rect(x, y, w, h), 7., Color::rgba(32, 32, 34, 248))?;
        gfx::stroke_rounded(ctx, rect(x, y, w, h), 7., 1., white(0.12))?;
        let field = rect(x + 14., y + 10., w - 28., 20.);
        gfx::fill_rounded(ctx, field, 10., Color::rgba(26, 26, 28, 255))?;
        gfx::stroke_rounded(ctx, field, 10., 1., white(0.1))?;
        text("\u{E721}", &glyph, x + 21., y + 10., 20., white(0.7))?;
        text(if fr { "Rechercher des applications et des documents" } else { "Search for apps, settings, and documents" }, &small, x + 38., y + 10., 20., white(0.8))?;
        text(c.lang.t("pinned"), &bold, x + 18., y + 38., 14., white(0.95))?;
        let all = if fr { "Toutes  \u{203A}" } else { "All  \u{203A}" };
        let b = gfx.layout(all, &small, 14.)?;
        gfx::fill_rounded(ctx, rect(x + w - 24. - b.width, y + 38., b.width + 10., 14.), 3., white(0.09))?;
        gfx::draw_text(ctx, &b, x + w - 19. - b.width, y + 38., white(0.9))?;
        let cell = (w - 36.) / pins.len().clamp(3, 5) as f32;
        for (i, pin) in pins.iter().take(5).enumerate() {
            app(pin, x + 18. + cell * i as f32, y + 60., cell)?;
        }
        text(if fr { "Nos recommandations" } else { "Recommended" }, &bold, x + 18., y + 107., 14., white(0.95))?;
        for i in 0..2 {
            let (rx, ry) = (x + 18. + 130. * i as f32, y + 131.);
            text("\u{E8A5}", &glyph, rx, ry, 14., Color::rgba(96, 165, 250, 255))?;
            gfx::fill_rounded(ctx, rect(rx + 16., ry + 3., 64., 3.), 1.5, white(0.3))?;
            gfx::fill_rounded(ctx, rect(rx + 16., ry + 9., 40., 2.5), 1.25, white(0.16))?;
        }
        // The account and power, on a darker band.
        let band = y + h - 26.;
        gfx::fill_rounded(ctx, rect(x + 1., band, w - 2., 25.), 6., Color::rgba(24, 24, 26, 255))?;
        gfx::fill_rounded(ctx, rect(x + 16., band + 6., 13., 13.), 6.5, Color::rgba(96, 165, 250, 255))?;
        text(if fr { "Utilisateur" } else { "User" }, &small, x + 34., band + 6., 13., white(0.9))?;
        text("\u{E7E8}", &glyph, x + w - 24., band + 5., 15., white(0.9))?;
    }
    Ok(())
}

/// The Bar page identifies its readings as examples. Elsewhere only show
/// the selected module names. The sampler starts with the shell.
fn preview_stats(c: &Choices, examples: bool) -> Vec<String> {
    if examples {
        use taskless_monitor::{CpuStats, GpuStats, MemoryStats, NetworkStats, Snapshot};
        let sample = Snapshot {
            cpu: CpuStats { usage: 8., ..Default::default() },
            memory: MemoryStats { used_bytes: 11 << 30, total_bytes: 32 << 30, ..Default::default() },
            gpus: vec![GpuStats {
                usage: 12.,
                temperature_c: Some(42.),
                dedicated_used_bytes: 3200 << 20,
                ..Default::default()
            }],
            network: NetworkStats { rx_bytes_per_sec: 1_400_000., tx_bytes_per_sec: 86_000., ..Default::default() },
            ..Default::default()
        };
        return c.modules().iter()
            .filter_map(|m| crate::format::module(m, &sample, c.lang))
            .collect();
    }
    c.modules().iter().map(|&m| match m {
        "cpu" => "CPU",
        "gpu" => "GPU",
        "gpu_temp" => "Temp.",
        "ram" => "RAM",
        "vram" => "VRAM",
        "net" if c.lang == Lang::Fr => "Réseau",
        "net" => "Network",
        _ => m,
    }).map(str::to_owned).collect()
}

/// Reuse the live bar's geometry, including the spacing between individual
/// metrics and tray icons. Zoom in on the interactive Bar page.
fn draw_bar_preview(
    gfx: &Gfx,
    ctx: &ID2D1DeviceContext,
    tray: &mut TrayPreview,
    c: &Choices,
    clock: &str,
    desktop: Option<PreviewDesktop>,
) -> Result<()> {
    use crate::topbar::{self, TRAY_ICON, Zone};
    let bar = config::TopBar::default();
    let h = bar.height;
    let family = "Segoe UI Variable Text";
    let words = gfx.text_format(family, bar.font_size, DWRITE_FONT_WEIGHT_MEDIUM)?;
    let bold = gfx.text_format(family, bar.font_size, DWRITE_FONT_WEIGHT_BOLD)?;
    let glyphs = gfx.text_format("Segoe Fluent Icons", TRAY_ICON, DWRITE_FONT_WEIGHT_NORMAL)?;
    let app = gfx.layout("Taskless", &bold, h)?;
    let mut pieces = vec![(Zone::Start, None, TRAY_ICON)];
    let app_w = app.width;
    pieces.push((Zone::App, Some((app, 0.)), app_w));
    let left = pieces.len();
    let examples = desktop.is_none();
    for label in preview_stats(c, examples) {
        let block = gfx.layout(&label, &words, h)?;
        let w = block.width;
        pieces.push((Zone::Stat(topbar::StatKind::Cpu), Some((block, 0.)), w));
    }
    let ink = |zone, block: gfx::TextBlock| {
        let (offset, width) = block.ink();
        (zone, Some((block, offset)), width)
    };
    let (tray_icons, arrow) = tray_layout(c.tray, tray.promoted, tray.icons.len());
    if arrow {
        let font = gfx.text_format("Segoe Fluent Icons", bar.font_size, DWRITE_FONT_WEIGHT_NORMAL)?;
        let glyph = if tray.expanded { "\u{E70E}" } else { "\u{E70D}" };
        pieces.push(ink(Zone::TrayMore, gfx.layout(glyph, &font, h)?));
    }
    for i in 0..tray_icons {
        pieces.push((Zone::Tray(i), None, TRAY_ICON));
    }
    pieces.push(ink(Zone::Network, gfx.layout("\u{E701}", &glyphs, h)?));
    pieces.push(ink(Zone::Sound, gfx.layout("\u{E767}", &glyphs, h)?));
    pieces.push((Zone::Control, None, TRAY_ICON));
    pieces.push(ink(Zone::Clock, gfx.layout(clock, &words, h)?));

    // At most the dock's magnification on the Bar page. Even when all
    // icons are visible, leave a gap between the app and the readings.
    let span = W / desktop.map_or(BAR_DETAIL_SCALE, |d| d.bar_scale(bar.font_size));
    let layout = |width| topbar::layout_row(width, h, &pieces, left, true)
        .map_err(|_| Error::from(E_FAIL));
    let (mut xs, capsules) = layout(span)?;
    let mut width = span;
    if let [(x, first), (next, _), ..] = &capsules[..] {
        let missing = x + first + topbar::CAPSULE_GAP - next;
        if missing > 0. {
            let (last, w) = capsules[capsules.len() - 1];
            width = (last + w + x).max(span) + missing;
            (xs, _) = layout(width)?;
        }
    }
    let k = W / width;
    // On the desktop the live bar has no capsules. Fade into the sky
    // gradually so white text stays readable even over the clouds.
    let shade = |a| Color::rgba(4, 17, 38, a);
    topbar::fill_vertical(
        ctx, rect(0., 0., W, h * k * BAR_SHADE_HEIGHT), 0.,
        &[(0., shade(148)), (0.27, shade(136)), (0.72, shade(24)), (1., shade(0))],
    )?;
    tray.chevron = None;
    let base = gfx::push_transform(ctx, k, 0., 0.);
    let painted = (|| -> Result<()> {
        for ((zone, text, w), x) in pieces.into_iter().zip(xs) {
            // Follow the rendered icons even if the user's notification
            // icons or clock force the row to shrink.
            let shortcut = ((x - 6.) * k, 0., (w + 12.) * k, (h * k).max(22.));
            match zone {
                Zone::TrayMore if examples => tray.chevron = Some((x * k, 0., w * k, h * k)),
                Zone::Sound => tray.speaker = shortcut,
                Zone::Control => tray.controls = shortcut,
                _ => {}
            }
            match zone {
                Zone::Start => topbar::draw_logo(ctx, x, h, w, white(1.))?,
                Zone::Control => topbar::draw_control(ctx, x, h, w, white(1.))?,
                Zone::Tray(i) => at(ctx, x, (h - w) / 2., || {
                    crate::icon::paint(ctx, &tray.icons[i], w);
                    Ok(())
                })?,
                _ => if let Some((block, offset)) = text {
                    gfx::draw_text(ctx, &block, x - offset, 0., white(1.))?;
                },
            }
        }
        Ok(())
    })();
    unsafe { ctx.SetTransform(&base) };
    painted
}

/// Only Dock, Animations and Taskless Start use the whole lower edge for
/// their own demo dock. The other scenes respect the taskbar choice.
#[allow(clippy::too_many_arguments)]
fn draw_picture_top(
    gfx: &Gfx,
    layers: &mut Layers,
    image: &ID2D1Bitmap1,
    scale: f32,
    nav: &Navigation,
    c: &Choices,
    pins: &[Pin],
    tray: &TrayPreview,
) -> Result<()> {
    let step = nav.step;
    let dock_left = (W - layers.dock_width) / 2.;
    layers.player.update(gfx, scale, nav, c)?;
    gfx.draw(&layers.top, scale, |ctx| {
        let demo_dock = matches!(step, Step::Dock | Step::Animations) || (step == Step::StartMenu && c.start);
        if !c.hide && !demo_dock {
            draw_windows_taskbar(gfx, ctx, pins, c)?;
        }
        match step {
            Step::StartMenu => draw_start_preview(gfx, ctx, image, pins, c, dock_left),
            Step::Search => nav.search.draw(gfx, ctx, image, c, pins),
            Step::Control if c.center => nav.center.draw(gfx, ctx, image, c, &nav.sound),
            Step::Control | Step::Sound => nav.sound.draw(gfx, ctx, image, c, nav.volume_preview),
            Step::Desktop | Step::Review | Step::Bar => {
                // Centre the title in the sky between the bar and the
                // rising icons, even with both taskbars on the screen.
                let logo = gfx.text_format("Segoe UI Variable Display", 64., DWRITE_FONT_WEIGHT_BOLD)?;
                let title = gfx.layout("Taskless", &logo, 82.)?;
                let x = (W - title.width) / 2.;
                let y = (30. + dock_top(c) - ICON * SWELL - 82.) / 2.;
                if tray.expanded {
                    tray.draw_hidden(ctx, image)?;
                }
                gfx::draw_text(ctx, &title, x, if tray.expanded { y.max(108.) } else { y }, white(1.))
            }
            Step::AltTab | Step::Dock | Step::Animations => Ok(()),
        }
    })
}


/// The settings over the blurred picture (the sharp picture and what sits
/// on it are layers of their own, above).
fn draw(
    gfx: &Gfx,
    surface: &windows::UI::Composition::CompositionDrawingSurface,
    scale: f32,
    nav: &Navigation,
    c: &Choices,
    focus: Option<Row>,
    hover: Option<(Row, usize)>,
) -> Result<()> {
    let step = nav.step;
    let fr = c.lang == Lang::Fr;
    let t = |a: &'static str, b: &'static str| if fr { a } else { b };
    let ink = white(1.);
    let muted = white(0.7);
    let font = "Segoe UI Variable Text";
    let title = gfx.text_format("Segoe UI Variable Display", 25., DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
    let normal = gfx.text_format(font, 14., DWRITE_FONT_WEIGHT_NORMAL)?;
    let medium = gfx.text_format(font, 13., DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
    let symbol = gfx.text_format("Segoe Fluent Icons", 13., DWRITE_FONT_WEIGHT_NORMAL)?;
    gfx.draw(surface, scale, |ctx| {
        let label = |text: &str, format: &IDWriteTextFormat, (x, y, w, h): Bounds, color| {
            let b = gfx.layout(text, format, h)?;
            let left = if w == 0. { x } else { x + (w - b.width) / 2. };
            gfx::draw_text(ctx, &b, left, y, color)
        };
        let hovered = |row: Row| hover.is_some_and(|(r, _)| r == row);
        if step == Step::Review {
            label(t("Avant de lancer Taskless", "Before you start"), &title, (EDGE, HERO + 16., 0., 36.), ink)?;
            let desktop = match (c.hide, c.all) {
                (true, true) => t("Taskless remplace la barre des tâches sur tous les écrans.", "Taskless replaces the taskbar on all screens."),
                (true, false) => t("Taskless sur l’écran principal. Barre Windows masquée sur tous les écrans.", "Taskless on the main screen. Windows taskbar hidden on all screens."),
                (false, true) => t("Taskless sur tous les écrans. La barre Windows reste visible.", "Taskless on all screens. The Windows taskbar stays visible."),
                (false, false) => t("Taskless sur l’écran principal. La barre Windows reste visible.", "Taskless on the main screen. The Windows taskbar stays visible."),
            };
            let keys = match (c.start, c.layout() != "windows") {
                (true, true) => t("Taskless gère la touche Windows et Alt + Tab.", "Taskless handles the Windows key and Alt + Tab."),
                (true, false) => t("Taskless gère la touche Windows. Alt + Tab reste inchangé.", "Taskless handles the Windows key. Alt + Tab stays with Windows."),
                (false, true) => t("Taskless gère Alt + Tab. Le menu Démarrer de Windows reste actif.", "Taskless handles Alt + Tab. The Windows Start menu stays active."),
                (false, false) => t("Windows conserve le menu Démarrer et Alt + Tab.", "Windows keeps Start and Alt + Tab."),
            };
            let shortcut = if c.search {
                t("Alt + Espace ouvre Taskless Search à la place du menu de la fenêtre.",
                  "Alt + Space opens Taskless Search in place of the window menu.")
            } else {
                t("Alt + Espace ouvre le menu de la fenêtre.", "Alt + Space opens the window menu.")
            };
            let audio = match (c.center, c.volume) {
                (true, true) => t("Taskless affiche le centre de contrôle et gère les touches de volume.", "Taskless shows Control Center and handles the volume keys."),
                (true, false) => t("Taskless affiche le centre de contrôle. Windows gère le volume.", "Taskless shows Control Center. Windows handles the volume keys."),
                (false, true) => t("Taskless gère les touches de volume. Windows garde ses réglages rapides.", "Taskless handles the volume keys. Windows keeps Quick Settings."),
                (false, false) => t("Windows conserve ses réglages rapides et ses touches de volume.", "Windows keeps Quick Settings and the volume keys."),
            };
            let lines = [
                ("\u{E7F4}", desktop),
                ("\u{E8A0}", t("La barre du haut réserve un espace sur chaque écran choisi.", "The top bar reserves space on each selected screen.")),
                ("\u{E765}", keys),
                ("\u{E721}", shortcut),
                ("\u{E767}", audio),
            ];
            for (i, (icon, text)) in lines.into_iter().enumerate() {
                let y = HERO + 49. + i as f32 * 20.;
                label(icon, &symbol, (EDGE, y, 18., 20.), LIGHT_BLUE)?;
                label(text, &normal, (EDGE + 28., y, 0., 20.), ink)?;
            }
            let undo = gfx.text_format(font, 13., DWRITE_FONT_WEIGHT_NORMAL)?;
            label(
                t("Pour revenir au bureau Windows, faites un clic droit sur Démarrer puis choisissez « Quitter Taskless ».",
                  "To restore your Windows desktop, right-click Start and choose Quit Taskless."),
                &undo, (EDGE, HERO + 151., 0., 23.), muted,
            )?;
        } else {
            if step == Step::Desktop {
                label(t("Votre bureau", "Your desktop"), &title, (EDGE, HERO + 17., 0., 36.), ink)?;
            }
            let hint = match step {
                Step::Desktop if !c.hide => t("Le dock s’affichera au-dessus de la barre des tâches Windows.", "The dock will sit above the Windows taskbar."),
                Step::Desktop if !c.all => t("La barre des tâches Windows sera aussi masquée sur les autres écrans.", "The Windows taskbar will be hidden on the other screens too."),
                Step::Desktop => t("Le dock reprend vos applications épinglées à la barre des tâches Windows.", "The dock starts with the apps pinned to your Windows taskbar."),
                Step::Dock => [
                    t("Le dock s’écarte quand une fenêtre le recouvre. Pointez le bas de l’écran pour le rappeler.", "The dock moves away when covered. Point to the bottom of the screen to bring it back."),
                    t("Pointez le bas de l’écran pour faire apparaître le dock.", "Point to the bottom of the screen to show the dock."),
                    t("Le dock reste visible devant vos fenêtres.", "The dock stays visible in front of your windows."),
                ][c.dock_show],
                Step::Bar => t("Choisissez ce qui apparaît à côté de l’horloge. Les mesures sont des exemples.", "Choose what appears next to the clock. The readings are examples."),
                Step::StartMenu => t("Quel menu ouvrir avec la touche Windows ou le bouton Démarrer ?", "Which menu should the Windows key or Start button open?"),
                Step::Search if c.search => t("Essayez un exemple ou cliquez dans le champ pour écrire. Rien ne sera lancé.",
                                             "Try an example or click the field to type. Nothing will open."),
                Step::Search => t("Alt + Espace ouvre le menu de la fenêtre active pour la déplacer, la réduire ou la fermer.",
                                  "Alt + Space opens the active window’s menu to move, minimize or close it."),
                Step::AltTab => t("Cliquez sur une fenêtre, faites défiler la molette ou utilisez les flèches du clavier.", "Click a window, scroll or use the arrow keys to try the switcher."),
                Step::Control if c.center => t("Essayez le Wi-Fi, le Bluetooth et les curseurs. Vos réglages restent inchangés.", "Try Wi-Fi, Bluetooth and the sliders. Your system settings stay unchanged."),
                Step::Sound if nav.volume_preview => t("Faites glisser le curseur pour essayer l’indicateur de volume.", "Drag the slider to try the volume indicator."),
                Step::Sound if c.center => t("Testez le mixeur et le lecteur sans modifier le son de votre ordinateur.", "Try the mixer and player without changing your computer’s sound."),
                Step::Control | Step::Sound => t("Essayez les réglages rapides de Windows dans l’aperçu.", "Try Windows Quick Settings in the preview."),
                Step::Animations => t("Regardez la fenêtre se réduire dans le dock, puis revenir à sa place.", "Watch the window minimize into the dock and return."),
                Step::Review => unreachable!(),
            };
            let warning = step == Step::Desktop && c.hide && !c.all;
            label(hint, &normal, (EDGE, HERO + 58., 0., 26.), if warning { Color::rgba(255, 218, 154, 255) } else { white(0.82) })?;
            if step == Step::Search && !c.search {
                label(t("Taskless Search reste accessible par clic droit sur Démarrer.",
                        "You can still right-click Start to open Taskless Search."),
                      &normal, (EDGE, HERO + 160., 0., 42.), muted)?;
            }
        }
        gfx::fill_rounded(ctx, rect(EDGE, FOOT - 19., W - EDGE * 2., 1.), 0., white(0.13))?;
        for &row in step.rows(c.search) {
            let bounds @ (x, y, w, h) = row.bounds();
            let count = row.count();
            let caption = match row {
                Taskbar => t("Barre des tâches Windows", "Windows taskbar"),
                Start => t("Menu Démarrer", "Start menu"),
                Shortcut => t("Alt + Espace", "Alt + Space"),
                Examples => t("Exemples", "Examples"),
                Screens => t("Afficher Taskless sur", "Show Taskless on"),
                Switcher => "Alt + Tab",
                DockShow => t("Visibilité", "Visibility"),
                Magnify => t("Grossissement", "Magnification"),
                Stats => t("Statistiques", "Stats"),
                Tray => t("Icônes des apps", "App icons"),
                Center | CenterLook => t("Centre de contrôle", "Control Center"),
                Volume => t("Indicateur de volume", "Volume indicator"),
                Effect => t("Effet", "Effect"),
                Speed => t("Vitesse", "Speed"),
                _ => "",
            };
            if !caption.is_empty() {
                label(caption, &normal, (EDGE, y, 0., h), ink)?;
            }
            if focus == Some(row) {
                gfx::stroke_rounded(ctx, rect(x - 3., y - 3., w + 6., h + 6.), 10., 1.5, white(0.7))?;
            }
            match row {
                Topics => {
                    let tab = gfx.text_format(font, 12.5, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
                    for (i, section) in TOPICS.iter().enumerate() {
                        let text = match section {
                            Step::Dock => "Dock",
                            Step::Bar => t("Barre du haut", "Top bar"),
                            Step::StartMenu => t("Démarrer", "Start"),
                            Step::Search => t("Recherche", "Search"),
                            Step::AltTab => "Alt+Tab",
                            Step::Control => t("Centre de contrôle", "Control Center"),
                            Step::Sound => t("Son", "Sound"),
                            Step::Animations => "Animations",
                            _ => unreachable!(),
                        };
                        let (left, _, width, _) = tab_bounds(i);
                        if step != *section && hover == Some((Topics, i)) {
                            gfx::fill_rounded(ctx, rect(left + 2., y, width - 4., h), 8., white(0.08))?;
                        }
                        label(text, &tab, (left, y, width, h), if step == *section { ink } else { white(0.78) })?;
                    }
                }
                Close => {
                    if hovered(Close) {
                        gfx::fill_rounded(ctx, rect(x, y, w, h), h / 2., white(0.12))?;
                    }
                    label("\u{E8BB}", &symbol, bounds, if hovered(Close) { ink } else { muted })?
                }
                Login => {
                    let text = t(
                        "Lancer Taskless à l’ouverture de session",
                        "Start Taskless when I sign in",
                    );
                    label(text, &normal, (x, y, 0., h), ink)?;
                    gfx::fill_rounded(
                        ctx,
                        rect(x + w - 42., y + 9., 42., 22.),
                        11.,
                        match (c.login, hovered(Login)) {
                            (true, false) => BLUE,
                            (true, true) => Color::rgba(96, 150, 250, 255),
                            (false, false) => white(0.25),
                            (false, true) => white(0.35),
                        },
                    )?;
                }
                Next | Back | Customize => {
                    let text = match row {
                        Next if step == Step::Review && nav.read_only => t("Fermer l’aperçu", "Close preview"),
                        Next if step == Step::Review => t("Lancer Taskless", "Start Taskless"),
                        Next => t("Voir le récapitulatif", "Review settings"),
                        Customize => t("Personnaliser", "Customize"),
                        Back if step == Step::Review => t("Retour", "Back"),
                        _ => t("Retour au bureau", "Desktop settings"),
                    };
                    let bg = match (row, hovered(row)) {
                        (Next, true) => Color::rgba(45, 122, 237, 255),
                        (Next, false) => Color::rgba(22, 101, 218, 255),
                        (_, true) => white(0.17),
                        _ => white(0.1),
                    };
                    gfx::fill_rounded(ctx, rect(x, y, w, h), 8., bg)?;
                    label(text, &medium, bounds, ink)?;
                }
                _ => {
                    gfx::fill_rounded(ctx, rect(x, y, w, h), 8., Color::rgba(4, 17, 33, 85))?;
                    gfx::stroke_rounded(ctx, rect(x + 0.5, y + 0.5, w - 1., h - 1.), 8., 1., white(0.1))?;
                    let width = w / count as f32;
                    for i in 0..count {
                        let text = match row {
                            Language => ["FR", "EN"][i],
                            Taskbar => [t("Masquer", "Hide"), t("Garder", "Keep")][i],
                            Start => ["Taskless", "Windows"][i],
                            Shortcut => ["Taskless Search", t("Menu de la fenêtre", "Window menu")][i],
                            Examples => [t("Apps et fichiers", "Apps and files"), t("Commandes", "Commands"), t("Calcul", "Calculator")][i],
                            Screens => [
                                t("Tous les écrans", "All screens"),
                                t("Écran principal", "Main screen"),
                            ][i],
                            Switcher => ALT_TAB[i].label(c.lang),
                            DockShow => [t("Automatique", "Moves away"), t("Caché", "Hidden"), t("Toujours visible", "Always shown")][i],
                            Magnify => [t("Oui", "On"), t("Non", "Off")][i],
                            Center | Volume => ["Taskless", "Windows"][i],
                            CenterLook => [t("Tuiles", "Tiles"), t("Panneau", "Panel"), "Windows"][i],
                            Stats => [t("Complètes", "All"), t("Essentielles", "Essentials"), t("Aucune", "None")][i],
                            Tray => [t("Comme Windows", "Like Windows"), t("Toutes", "All"), t("Aucune", "None")][i],
                            Effect => [t("Génie", "Genie"), t("Simple", "Scale"), t("Aucun", "None")][i],
                            Speed => ["1×", t("1,5×", "1.5×"), "2×"][i],
                            _ => unreachable!(),
                        };
                        let left = x + width * i as f32;
                        let selected = c.selected(step, row) == i
                            && (row != Examples || nav.search.matches_example(i));
                        if !selected && hover == Some((row, i)) {
                            gfx::fill_rounded(ctx, rect(left + 3., y + 3., width - 6., h - 6.), 6., white(0.07))?;
                        }
                        label(
                            text,
                            &medium,
                            (left, y, width, h),
                            if selected { ink } else { white(0.65) },
                        )?;
                    }
                }
            }
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_preview_fits_in_logical_coordinates() {
        for (w, h) in [(2560. / 1.25, 1402. / 1.25), (1920., 1050.), (1366., 738.)] {
            let d = PreviewDesktop::fit(w, h);
            assert!((d.screen.1 - HERO).abs() < 0.001);
            assert!((d.screen.0 / d.screen.1 - w / h).abs() < 0.001);
        }
        let wide = PreviewDesktop::fit(3440., 1400.);
        assert_eq!(wide.screen.0, W);
        assert!(wide.screen.1 < HERO);
    }

    #[test]
    fn preview_bar_keeps_the_clock_legible_without_enlarging_the_desktop() {
        let bar = config::TopBar::default();
        for (w, h) in [(2048., 1121.6), (1920., 1080.), (3440., 1400.), (1366., 738.)] {
            let d = PreviewDesktop::fit(w, h);
            let k = d.bar_scale(bar.font_size);
            assert!((bar.font_size * k - MIN_PREVIEW_FONT).abs() < 0.01);
            assert!(d.scale < k && k < BAR_DETAIL_SCALE);
        }
        let small = PreviewDesktop::fit(704., 414.);
        assert_eq!(small.bar_scale(bar.font_size), small.scale);
    }

    #[test]
    fn setup_uses_the_windows_display_language_when_supported() {
        assert_eq!(setup_language(0x040c), Lang::Fr); // France
        assert_eq!(setup_language(0x0c0c), Lang::Fr); // French Canada
        assert_eq!(setup_language(0x0809), Lang::En); // United Kingdom
        assert_eq!(setup_language(0x041d), Lang::En); // Swedish
        let mut c = Choices::new(setup_language(0x0409));
        c.choose(Language, 0);
        assert_eq!(c.lang, Lang::Fr);
    }

    #[test]
    fn tray_follows_windows_visibility_and_never_invents_a_chevron() {
        assert_eq!(tray_layout(0, 0, 0), (0, false));
        assert_eq!(tray_layout(0, 0, 4), (0, true));
        assert_eq!(tray_layout(0, 1, 9), (1, true));
        assert_eq!(tray_layout(0, 3, 3), (3, false));
        assert_eq!(tray_layout(1, 1, 9), (9, false));
        assert_eq!(tray_layout(2, 1, 9), (0, false));
    }

    #[test]
    fn dock_entries_fall_back_and_stop_at_ten() {
        assert_eq!(dock_entries(vec![]), vec![EXPLORER.to_string(), SETTINGS.to_string()]);
        let many: Vec<String> = (0..15).map(|i| format!("pin{i}.lnk")).collect();
        assert_eq!(dock_entries(many.clone()), many[..10].to_vec());
    }

    #[test]
    fn quick_setup_and_customization_return_to_the_right_page() {
        let mut nav = Navigation::new(false);
        nav.navigate(Next, 0);
        assert_eq!(nav.step, Step::Review);
        nav.navigate(Back, 0);
        assert_eq!(nav.step, Step::Desktop);
        nav.navigate(Customize, 0);
        assert_eq!(nav.step, Step::Dock);
        for (i, section) in TOPICS.into_iter().enumerate().rev() {
            nav.navigate(Topics, i);
            assert_eq!(nav.step, section);
            assert_eq!(nav.step.rows(true)[0], Topics);
            nav.navigate(Next, 0);
            assert_eq!(nav.step, Step::Review);
            nav.navigate(Back, 0);
            assert_eq!(nav.step, section);
            nav.navigate(Back, 0);
            assert_eq!(nav.step, Step::Desktop);
            nav.navigate(Customize, 0);
            assert_eq!(nav.step, section);
        }
    }

    #[test]
    fn sound_and_control_center_share_the_provider_and_keep_the_last_look() {
        let mut c = Choices::new(Lang::En);
        assert_eq!(c.selected(Step::Control, CenterLook), 0);
        c.choose(CenterLook, 1);
        assert_eq!(c.selected(Step::Sound, Center), 0);
        c.choose(Center, 1);
        assert_eq!(c.selected(Step::Control, CenterLook), 2);
        c.choose(Center, 0);
        assert_eq!(c.selected(Step::Control, CenterLook), 1);
        c.choose(CenterLook, 2);
        assert_eq!(c.selected(Step::Sound, Center), 1);
        assert!(c.volume);
    }

    #[test]
    fn all_controls_fit_below_the_preview_and_have_distinct_targets() {
        assert_eq!(TAB_WIDTHS.iter().sum::<f32>(), Topics.bounds().2);
        for page in TOPICS.into_iter().chain([Step::Desktop, Step::Review]) {
            let rows = page.rows(true);
            for &row in rows {
                let (x, y, w, h) = row.bounds();
                assert!(x >= 0. && y >= HERO && x + w <= W && y + h <= H);
                for other in rows.iter().filter(|&&other| other != row) {
                    let (l, t, dw, dh) = other.bounds();
                    assert!(l >= x + w || l + dw <= x || t >= y + h || t + dh <= y);
                }
                for scale in [0.85, 1., 1.25, 2.] {
                    for i in 0..row.count() {
                        let cx = if row == Topics {
                            let (left, _, width, _) = tab_bounds(i);
                            left + width / 2.
                        } else {
                            x + w * (i as f32 + 0.5) / row.count() as f32
                        };
                        let lp = LPARAM((cx * scale) as isize | ((((y + h / 2.) * scale) as isize) << 16));
                        assert_eq!(hit(rows, lp, scale), Some((row, i)));
                    }
                }
            }
        }
    }

    #[test]
    fn search_shortcut_is_independent_and_examples_disappear_for_windows() {
        let mut c = Choices::new(Lang::En);
        assert_eq!(c.search, config::Config::default().general.search_shortcut);
        c.choose(Start, 1);
        c.choose(Switcher, 3);
        assert!(c.search);
        c.choose(Examples, 2);
        c.choose(Shortcut, 1);
        assert_eq!(c.selected(Step::Search, Shortcut), 1);
        assert!(!Step::Search.rows(c.search).contains(&Examples));
        c.choose(Shortcut, 0);
        assert!(Step::Search.rows(c.search).contains(&Examples));
        assert_eq!(c.selected(Step::Search, Examples), 2);
        assert!(!c.start);
        assert_eq!(c.layout(), "windows");
    }

    #[test]
    fn first_run_is_explicit_and_never_replaces_a_profile() {
        let dir = std::env::temp_dir().join(format!("taskless-welcome-{}", std::process::id()));
        let path = dir.join("config.toml");
        let _ = config::load(&path);
        assert!(!path.exists());
        let mut c = Choices::new(Lang::Fr);
        assert!(!c.login);
        for row in [Language, Taskbar, Start, Shortcut, Screens, Login] {
            c.choose(row, 1);
        }
        c.choose(Switcher, 3);
        for row in [DockShow, Stats, Tray, Effect, Speed] {
            c.choose(row, 2);
        }
        c.choose(CenterLook, 1);
        for row in [Magnify, Center, Volume] {
            c.choose(row, 1);
        }
        c.save(&path).unwrap();
        let (cfg, err) = config::load(&path);
        assert_eq!(err, None);
        assert_eq!(cfg.general.locale, "en-US");
        assert!(cfg.general.start_at_login);
        assert!(!cfg.general.hide_native_taskbar && !cfg.general.own_start_menu);
        assert!(!cfg.general.search_shortcut);
        assert!(!cfg.general.manage_admin_windows);
        assert_eq!(cfg.dock.monitors, config::Monitors::Primary);
        assert_eq!(cfg.topbar.monitors, cfg.dock.monitors);
        assert_eq!(cfg.alt_tab.style, "windows");
        assert_eq!(cfg.dock.auto_hide, "never");
        assert_eq!(cfg.dock.magnification, 1.0);
        assert!(cfg.topbar.modules.is_empty());
        assert_eq!(cfg.topbar.tray, "off");
        assert!(!cfg.general.own_control_center && !cfg.general.own_volume_osd);
        assert_eq!(cfg.general.control_center_look, "panel");
        assert!(!cfg.dock.minimize_into_dock);
        assert_eq!(cfg.general.animation_speed, 2.0);
        assert!(first_run(&path, false).unwrap());
        for existing in ["# custom\n[dock]\nicon_size = 63\n", "still editing = ["] {
            std::fs::write(&path, existing).unwrap();
            assert!(first_run(&path, false).unwrap());
            assert!(c.save(&path).is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), existing);
        }
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
