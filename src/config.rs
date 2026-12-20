//! User configuration, read from `%APPDATA%\Taskless\config.toml`.
//!
//! Every field has a default, so a missing file, a missing section or a
//! typo in one value never stops Taskless from starting: the bad value is
//! reported and its default is used instead.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
#[derive(Default)]
pub struct Config {
    pub general: General,
    pub theme: Theme,
    pub topbar: TopBar,
    pub dock: Dock,
    pub alt_tab: AltTab,
    pub animations: Animations,
}

/// Speeds of their own for some animations (see motion.rs).
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Animations {
    /// Windows flying into the dock and out of it, or closing.
    pub windows: Speed,
    /// The dock coming up and going away.
    pub dock: Speed,
    /// The dock's icons: magnification, moves, launches.
    pub icons: Speed,
    /// The Start menu and Taskless Search.
    pub start: Speed,
    /// The Control Center, menus, window previews, volume indicator.
    pub panels: Speed,
    pub alt_tab: Speed,
}

/// `"auto"`, or a speed as `general.animation_speed`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Speed {
    /// Follows `general.animation_speed`.
    #[default]
    General,
    Times(f32),
}

impl Speed {
    pub fn or(self, general: f32) -> f32 {
        match self {
            Self::General => general,
            Self::Times(s) => s,
        }
    }
}

impl Serialize for Speed {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::General => s.serialize_str("auto"),
            Self::Times(v) => s.serialize_f32(*v),
        }
    }
}

impl<'de> Deserialize<'de> for Speed {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(match toml::Value::deserialize(d)? {
            toml::Value::Float(v) if v.is_finite() => Self::Times(v.clamp(0.0, 10.0) as f32),
            toml::Value::Integer(v) => Self::Times(v.clamp(0, 10) as f32),
            // Anything else follows the general speed, without losing
            // the rest of the file.
            _ => Self::General,
        })
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct AltTab {
    /// Taskless's window switcher on Alt+Tab: "cards" (window stills in a
    /// glass panel), "icons" (app icons in a capsule), "stage" (a
    /// carousel over the blurred desktop) or "windows" (Windows's own).
    pub style: String,
}

impl Default for AltTab {
    fn default() -> Self {
        Self { style: "cards".into() }
    }
}

impl AltTab {
    /// Whether Taskless takes Alt+Tab over.
    pub fn taskless(&self) -> bool {
        self.style != "windows"
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct General {
    /// Hides the Windows taskbar while Taskless runs and restores it on exit.
    pub hide_native_taskbar: bool,
    /// Locale for dates, number formats and menus, e.g. "fr-FR".
    /// Empty means the Windows regional setting.
    pub locale: String,
    /// "software" (default) or "gpu": who draws text and icons. The GPU
    /// always composes, blurs and animates.
    pub renderer: String,
    /// Starts Taskless when the user signs in (release builds only).
    pub start_at_login: bool,
    /// Animation speed multiplier. A value of 1 plays at normal speed,
    /// 2 doubles the speed and 0.5 halves it. At 0, window animations
    /// are disabled and all other transitions complete immediately.
    pub animation_speed: f32,
    /// Restores, closes and animates the windows of apps run as
    /// administrator (Task Manager), through an elevated helper started by
    /// a scheduled task. Windows asks for confirmation once, when the task
    /// is made.
    pub manage_admin_windows: bool,
    /// Taskless's own Start panel, opened by the dock's Start button and a
    /// lone press of the Windows key. Off: Windows's Start menu for both.
    pub own_start_menu: bool,
    /// Alt+Space opens Taskless Search independently of the Start menu.
    pub search_shortcut: bool,
    /// Taskless's Control Center (sound, what is playing), opened by the
    /// top bar's Control Center and sound icons. Off: Windows's quick
    /// settings for both.
    pub own_control_center: bool,
    /// How the Control Center holds its blocks: "tiles" (glass tiles of
    /// their own) or "panel" (one glass panel holding them).
    pub control_center_look: String,
    /// The volume keys show Taskless's indicator at the top right, not
    /// Windows's flyout (Taskless takes the keys and sets the volume).
    pub own_volume_osd: bool,
    /// The apps pinned at the top of the Start panel, apart from the
    /// dock's ("shell:AppsFolder\<id>" mostly); pinned from the panel.
    pub start_pinned: Vec<String>,
    /// Checks GitHub Releases at startup (at most every 6 hours) for a
    /// newer version of Taskless.
    pub check_updates: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Theme {
    pub font: String,
    pub icon_font: String,
    pub text: Color,
    pub text_secondary: Color,
    pub accent: Color,
    /// Tint laid over the blurred backdrop of the top bar.
    pub bar_tint: Color,
    /// Tint laid over the blurred backdrop of the dock and panels.
    pub glass_tint: Color,
    /// Strength of the light edge on glass surfaces, 0–1.
    pub glass_highlight: f32,
}

/// Presets follow Windows when displays change. A list follows the
/// physical displays picked in Settings, even if Windows renumbers them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Monitors {
    All,
    Primary,
    #[serde(untagged)]
    Selected(Vec<String>),
}

impl<'de> Deserialize<'de> for Monitors {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Value {
            Preset(String),
            Ids(Vec<String>),
        }

        Ok(match Value::deserialize(d)? {
            Value::Preset(mode) if mode == "primary" => Self::Primary,
            // Before explicit lists, unrecognized strings meant "all".
            // Keep that fallback without discarding unrelated settings.
            Value::Preset(_) => Self::All,
            Value::Ids(ids) => Self::Selected(ids),
        })
    }
}

impl Monitors {
    pub fn select(&self, monitors: Vec<crate::win::Monitor>) -> Vec<crate::win::Monitor> {
        self.filter(monitors, |m| m.primary, crate::win::Monitor::display_id)
    }

    fn filter<T: Clone>(
        &self,
        mut monitors: Vec<T>,
        primary: impl Fn(&T) -> bool,
        id: impl Fn(&T) -> String,
    ) -> Vec<T> {
        match self {
            Self::All => {}
            Self::Primary => monitors.retain(primary),
            Self::Selected(ids) => {
                // Never lose the last bar or dock when a cable is
                // unplugged. This fallback leaves the saved list intact.
                let fallback = monitors.iter().find(|m| primary(m)).cloned();
                monitors.retain(|m| ids.contains(&id(m)));
                if monitors.is_empty() {
                    monitors.extend(fallback);
                }
            }
        }
        monitors
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct TopBar {
    pub enabled: bool,
    pub height: f32,
    pub font_size: f32,
    pub monitors: Monitors,
    /// Keeps maximized windows below the bar, so their title bars stay
    /// reachable.
    pub reserve_space: bool,
    /// Takes the color of the window just below the bar, so the two blend
    /// instead of meeting at a hard edge. Off: `theme.bar_tint`.
    pub adaptive_tint: bool,
    /// "glass": the groups (Start and app, stats, tray and clock) sit in
    /// glass capsules (veil, sheen, bevel rim); "islands": flatter
    /// capsules; "flat": none. The bar takes the app's color either way
    /// (`adaptive_tint`).
    pub style: String,
    /// Dragging an empty part of the bar moves the window below it:
    /// "system" (the window's own move loop, with Snap), "taskless"
    /// (Taskless moves it), or "off".
    pub drag_window: String,
    /// The apps' tray icons (notification area): "windows" shows in the
    /// bar the ones Windows shows on its taskbar and puts the rest behind
    /// an arrow; "all" shows them all; "off" hosts none.
    pub tray: String,
    pub show_active_app: bool,
    /// Stats shown in the bar, in order. Available: cpu, cpu_freq, gpu,
    /// gpu_temp, gpu_power, ram, vram, net, net_down, net_up.
    pub modules: Vec<String>,
    pub stats_interval_ms: u64,
    /// Windows date and time pictures, e.g. "ddd d MMM" and "HH:mm".
    pub date_format: String,
    pub time_format: String,
    /// Taskless's Clock & Calendar flyout panel when clicking the bar's
    /// clock. Off: Windows's notification center (Win+N).
    pub own_clock_panel: bool,
    /// Optional world clocks displayed in the Clock & Calendar panel, e.g.
    /// ["New York", "Tokyo"] or ["Paris=Romance Standard Time"].
    pub world_clocks: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Dock {
    pub enabled: bool,
    pub icon_size: f32,
    pub spacing: f32,
    pub padding: f32,
    pub margin_bottom: f32,
    pub corner_radius: f32,
    /// "liquid" (nearly clear, vivid, soft edge sheen), "frosted" (grey
    /// frosted, uses `theme.glass_tint`) or "smoked" (dark).
    pub glass: String,
    /// Hovered icon scale; 1.0 turns magnification off.
    pub magnification: f32,
    /// How far magnification reaches, in icon widths on each side of the
    /// pointer. Small values make the hovered icon stand out from its
    /// neighbours; large values swell the whole dock.
    pub magnification_spread: f32,
    /// true: magnification locks onto the hovered icon and snaps to the next
    /// one when the pointer crosses over. false: it follows the pointer
    /// continuously.
    pub magnification_snap: bool,
    /// Duration of the jump from one icon to the next, in milliseconds.
    pub magnification_snap_ms: u32,
    /// Keeps maximized windows above the dock. Off: windows extend beneath
    /// the dock, which floats over them.
    pub reserve_space: bool,
    pub monitors: Monitors,
    /// "dodge": slides away while a window on its screen is under it;
    /// "always": hidden until the pointer touches the screen's bottom edge;
    /// "never": always shown. Pushing the pointer to the bottom edge
    /// brings a hidden dock back.
    pub auto_hide: String,
    /// While the dock is hidden, a small bar at the bottom edge shows where
    /// to point to bring it back.
    pub hint: bool,
    pub start_button: bool,
    pub show_recent: bool,
    pub recent_max: usize,
    pub show_trash: bool,
    /// A minimizing window flies into its dock icon (Taskless draws it;
    /// Windows 11 does not aim its own animation at the dock).
    pub minimize_into_dock: bool,
    /// How windows go into the dock and come out of it: "genie" (they pour
    /// into their icon) or "scale" (simpler: they shrink straight into it).
    pub minimize_effect: String,
    /// Clicking the icon of the active window minimizes it, as on Windows.
    pub click_minimizes: bool,
    /// Shortcuts (.lnk), programs (.exe) or "shell:AppsFolder\<AUMID>".
    /// Empty imports the apps pinned to the Windows taskbar.
    pub pinned: Vec<String>,
}

impl Default for General {
    fn default() -> Self {
        Self {
            hide_native_taskbar: true,
            locale: String::new(),
            renderer: "software".into(),
            start_at_login: true,
            animation_speed: 1.0,
            manage_admin_windows: false,
            own_start_menu: true,
            search_shortcut: true,
            own_control_center: true,
            control_center_look: "tiles".into(),
            own_volume_osd: true,
            start_pinned: Vec::new(),
            check_updates: true,
        }
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            font: "Segoe UI Variable Text".into(),
            icon_font: "Segoe Fluent Icons".into(),
            text: Color::rgba(255, 255, 255, 242),
            text_secondary: Color::rgba(255, 255, 255, 160),
            accent: Color::rgba(10, 132, 255, 255),
            bar_tint: Color::rgba(18, 20, 30, 110),
            // Neutral grey, so the glass reads on white pages as well as
            // dark ones (a white tint vanished on light backgrounds).
            glass_tint: Color::rgba(140, 140, 150, 40),
            glass_highlight: 0.5,
        }
    }
}

impl Default for TopBar {
    fn default() -> Self {
        Self {
            enabled: true,
            height: 30.0,
            font_size: 13.0,
            monitors: Monitors::All,
            reserve_space: true,
            adaptive_tint: true,
            style: "glass".into(),
            drag_window: "system".into(),
            tray: "windows".into(),
            show_active_app: true,
            modules: ["cpu", "gpu", "gpu_temp", "ram", "vram", "net"]
                .map(String::from)
                .to_vec(),
            stats_interval_ms: 1000,
            date_format: "ddd d MMM".into(),
            time_format: "HH:mm".into(),
            own_clock_panel: true,
            world_clocks: Vec::new(),
        }
    }
}

impl Default for Dock {
    fn default() -> Self {
        Self {
            enabled: true,
            icon_size: 40.0,
            spacing: 6.0,
            padding: 6.0,
            // Leave a small gap between the dock and the screen edge.
            margin_bottom: 14.0,
            // Frosted until the refracting glass replaces it: the first
            // "liquid" (saturated blur) looked garish on dark pages.
            glass: "frosted".into(),
            corner_radius: 22.0,
            magnification: 1.5,
            magnification_spread: 1.6,
            magnification_snap: true,
            magnification_snap_ms: 300,
            reserve_space: false,
            monitors: Monitors::All,
            auto_hide: "dodge".into(),
            hint: true,
            start_button: true,
            show_recent: true,
            recent_max: 3,
            show_trash: true,
            minimize_into_dock: true,
            minimize_effect: "genie".into(),
            click_minimizes: true,
            pinned: Vec::new(),
        }
    }
}

/// An sRGB color written "#RRGGBB" or "#RRGGBBAA".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    /// Perceived brightness, 0 (black) to 1 (white).
    pub fn luminance(self) -> f32 {
        (0.2126 * self.r as f32 + 0.7152 * self.g as f32 + 0.0722 * self.b as f32) / 255.0
    }

    /// Readable text on this background: near-white or near-black.
    pub fn text_on(self) -> Color {
        if self.luminance() > 0.6 {
            Color::rgba(20, 20, 24, 235)
        } else {
            Color::rgba(255, 255, 255, 242)
        }
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub fn with_alpha(self, a: f32) -> Self {
        Self {
            a: (self.a as f32 * a.clamp(0.0, 1.0)).round() as u8,
            ..self
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        let hex = s.strip_prefix('#')?;
        let byte = |i: usize| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok();
        match hex.len() {
            6 => Some(Self::rgba(byte(0)?, byte(2)?, byte(4)?, 255)),
            8 => Some(Self::rgba(byte(0)?, byte(2)?, byte(4)?, byte(6)?)),
            _ => None,
        }
    }
}

impl Serialize for Color {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&format!(
            "#{:02X}{:02X}{:02X}{:02X}",
            self.r, self.g, self.b, self.a
        ))
    }
}

impl<'de> Deserialize<'de> for Color {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Color::parse(&s).ok_or_else(|| {
            serde::de::Error::custom(format!(
                "invalid color {s:?}, expected #RRGGBB or #RRGGBBAA"
            ))
        })
    }
}

pub fn config_dir() -> PathBuf {
    known_dir("APPDATA").join("Taskless")
}

pub fn state_dir() -> PathBuf {
    known_dir("LOCALAPPDATA").join("Taskless")
}

fn known_dir(var: &str) -> PathBuf {
    std::env::var_os(var)
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}

pub fn config_path() -> PathBuf {
    // Debug builds can test the settings window on a scratch copy.
    #[cfg(debug_assertions)]
    if let Some(p) = std::env::var_os("TASKLESS_CONFIG") {
        return PathBuf::from(p);
    }
    config_dir().join("config.toml")
}

/// Parses a config file's text. On error, returns the defaults and the message.
pub fn parse(text: &str) -> (Config, Option<String>) {
    match toml::from_str::<Config>(text) {
        Ok(mut c) => {
            c.sanitize();
            (c, None)
        }
        Err(e) => (Config::default(), Some(e.to_string())),
    }
}

/// Reading (including --diagnose) must not mark first-run setup as complete.
pub fn load(path: &Path) -> (Config, Option<String>) {
    match std::fs::read_to_string(path) {
        Ok(text) => parse(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Config::default(), None),
        Err(e) => (Config::default(), Some(e.to_string())),
    }
}

impl Config {
    fn sanitize(&mut self) {
        let t = &mut self.topbar;
        t.height = t.height.clamp(20.0, 64.0);
        t.font_size = t.font_size.clamp(8.0, 32.0);
        t.stats_interval_ms = t.stats_interval_ms.clamp(250, 60_000);
        let d = &mut self.dock;
        d.icon_size = d.icon_size.clamp(16.0, 128.0);
        d.magnification = d.magnification.clamp(1.0, 3.0);
        d.magnification_spread = d.magnification_spread.clamp(0.6, 5.0);
        d.magnification_snap_ms = d.magnification_snap_ms.clamp(0, 2000);
        if !matches!(d.auto_hide.as_str(), "dodge" | "always" | "never") {
            d.auto_hide = "dodge".into();
        }
        d.spacing = d.spacing.clamp(0.0, 64.0);
        d.padding = d.padding.clamp(0.0, 64.0);
        d.margin_bottom = d.margin_bottom.clamp(0.0, 200.0);
        d.corner_radius = d.corner_radius.clamp(0.0, 64.0);
        d.recent_max = d.recent_max.min(10);
        if !matches!(d.minimize_effect.as_str(), "genie" | "scale") {
            d.minimize_effect = "genie".into();
        }
        let a = &mut self.alt_tab;
        if !matches!(a.style.as_str(), "cards" | "icons" | "stage" | "windows") {
            a.style = "cards".into();
        }
        let g = &mut self.general;
        g.animation_speed = if g.animation_speed.is_finite() {
            g.animation_speed.clamp(0.0, 10.0)
        } else {
            1.0
        };
        self.theme.glass_highlight = self.theme.glass_highlight.clamp(0.0, 1.0);
    }
}

/// The value of `table.key` in `config`, as TOML (`None` if there is no
/// such setting).
pub fn value_of(config: &Config, table: &str, key: &str) -> Option<toml::Value> {
    toml::Value::try_from(config)
        .ok()?
        .get(table)?
        .get(key)
        .cloned()
}

/// The default of `table.key`, as a value to write.
pub fn default_value(table: &str, key: &str) -> Option<toml_edit::Value> {
    let mut v = value_of(&Config::default(), table, key)?;
    // Settings are f32: 1.6 reads back as 1.600000023841858 in f64.
    if let toml::Value::Float(f) = v {
        v = toml::Value::Float((f as f32).to_string().parse().unwrap_or(f));
    }
    let doc: toml_edit::DocumentMut = format!("v = {v}").parse().ok()?;
    doc.get("v")?.as_value().cloned()
}

#[cfg(test)]
/// Update one setting and preserve comments, including trailing ones.
/// Check that the original file and the proposed edit both parse before
/// writing, so an incomplete manual edit cannot be overwritten.
pub fn set_value(
    path: &Path,
    table: &str,
    key: &str,
    value: toml_edit::Value,
) -> std::io::Result<()> {
    set_values(path, &[(table, key, value)])
}

/// Writes several settings at once, as `set_value` does one.
pub fn set_values(path: &Path, values: &[(&str, &str, toml_edit::Value)]) -> std::io::Result<()> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => DEFAULT_FILE.to_string(),
        Err(e) => return Err(e),
    };
    std::fs::write(path, edited(&text, values)?)
}

/// Publish a complete config only after confirmation. MoveFileW won't
/// replace a file another instance or the user created during setup.
pub fn create(path: &Path, values: &[(&str, &str, toml_edit::Value)]) -> std::io::Result<()> {
    use std::io::Write;
    use windows::Win32::Storage::FileSystem::MoveFileW;
    use windows::core::HSTRING;
    let text = edited(DEFAULT_FILE, values)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = std::fs::File::create_new(&temp)?;
    let written = file.write_all(text.as_bytes()).and_then(|_| file.sync_all());
    drop(file);
    let result = written.and_then(|_| unsafe {
        MoveFileW(&HSTRING::from(temp.as_os_str()), &HSTRING::from(path.as_os_str()))
            .map_err(std::io::Error::other)
    });
    if result.is_err() {
        let _ = std::fs::remove_file(temp);
    }
    result
}

fn edited(text: &str, values: &[(&str, &str, toml_edit::Value)]) -> std::io::Result<String> {
    let invalid = |e: String| std::io::Error::new(std::io::ErrorKind::InvalidData, e);
    if let (_, Some(e)) = parse(text) {
        return Err(invalid(format!("the file has an error: {e}")));
    }
    let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e| invalid(format!("{e}")))?;
    for (table, key, value) in values {
        if !doc.contains_table(table) {
            doc[*table] = toml_edit::table();
        }
        let mut value = value.clone();
        if let Some(old) = doc[*table].get(key).and_then(|i| i.as_value()) {
            *value.decor_mut() = old.decor().clone();
        }
        doc[*table][*key] = toml_edit::Item::Value(value);
    }
    let out = doc.to_string();
    if let (_, Some(e)) = parse(&out) {
        return Err(invalid(e));
    }
    Ok(out)
}

/// What going from one config to another needs redone. Settings not
/// named here are read where they are used (animation speed, window
/// flights, click to minimize, the dock's visibility mode, ...).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// The docks' look or geometry.
    pub docks: bool,
    /// The bars' look or geometry.
    pub bars: bool,
    /// Which items the docks list (Start, recents, Recycle Bin).
    pub items: bool,
    /// What the bars show (stats, clock formats, the active app, tray).
    pub bar_content: bool,
}

impl Changes {
    pub fn any_ui(&self) -> bool {
        self.docks || self.bars
    }
}

pub fn changes(old: &Config, new: &Config) -> Changes {
    let (o, n) = (&old.dock, &new.dock);
    let items = o.start_button != n.start_button
        || o.show_recent != n.show_recent
        || o.recent_max != n.recent_max
        || o.show_trash != n.show_trash;
    let (ot, nt) = (&old.topbar, &new.topbar);
    let bar_content = ot.modules != nt.modules
        || ot.show_active_app != nt.show_active_app
        || ot.date_format != nt.date_format
        || ot.time_format != nt.time_format
        || ot.tray != nt.tray
        || ot.drag_window != nt.drag_window
        || old.general.locale != new.general.locale;
    // The rest of each section, with what is read elsewhere taken out.
    let mut dock = n.clone();
    dock.start_button = o.start_button;
    dock.show_recent = o.show_recent;
    dock.recent_max = o.recent_max;
    dock.show_trash = o.show_trash;
    dock.auto_hide = o.auto_hide.clone();
    dock.minimize_into_dock = o.minimize_into_dock;
    dock.minimize_effect = o.minimize_effect.clone();
    dock.click_minimizes = o.click_minimizes;
    let mut bar = nt.clone();
    bar.modules = ot.modules.clone();
    bar.show_active_app = ot.show_active_app;
    bar.date_format = ot.date_format.clone();
    bar.time_format = ot.time_format.clone();
    bar.tray = ot.tray.clone();
    bar.drag_window = ot.drag_window.clone();
    bar.stats_interval_ms = ot.stats_interval_ms;
    bar.own_clock_panel = ot.own_clock_panel;
    bar.world_clocks = ot.world_clocks.clone();
    let theme = old.theme != new.theme;
    let (og, ng) = (&old.general, &new.general);
    Changes {
        // The dock sits on the screen edge or on the work area depending
        // on whether the Windows taskbar is hidden; its labels follow the
        // language.
        docks: dock != *o
            || theme
            || og.hide_native_taskbar != ng.hide_native_taskbar
            || og.locale != ng.locale
            || og.renderer != ng.renderer,
        bars: bar != *ot || theme || og.renderer != ng.renderer,
        items,
        bar_content,
    }
}

/// Adds or removes a pinned app in the config file, keeping its comments.
pub fn set_pinned(path: &Path, pinned: &[String]) -> std::io::Result<()> {
    let text = std::fs::read_to_string(path).unwrap_or_else(|_| DEFAULT_FILE.to_string());
    let mut doc: toml_edit::DocumentMut = text
        .parse()
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let mut array = toml_edit::Array::new();
    for p in pinned {
        array.push_formatted(toml_edit::Value::from(p.as_str()).decorated("\n    ", ""));
    }
    array.set_trailing("\n");
    array.set_trailing_comma(true);
    if !doc.contains_table("dock") {
        doc["dock"] = toml_edit::table();
    }
    doc["dock"]["pinned"] = toml_edit::value(array);
    std::fs::write(path, doc.to_string())
}

pub const DEFAULT_FILE: &str = r##"# Taskless configuration. Saved changes apply immediately.
#
# Every setting below shows its default value. Remove the leading "#" from a
# line to change it; commented lines keep following Taskless's defaults.

[general]
# Hides the Windows taskbar while Taskless runs; it comes back when Taskless
# exits. If it ever stays hidden, run: taskless --restore-taskbar
# hide_native_taskbar = true
# Dates, numbers and menus. Empty = Windows regional setting. Example: "fr-FR".
# locale = ""
# Who draws text and icons: "software" (least memory) or "gpu".
# The GPU composes, blurs and animates in both cases. Needs a restart.
# renderer = "software"
# Start Taskless when you sign in to Windows.
# start_at_login = true
# How fast animations play: 2 = twice as fast, 1.5, 0.5 = twice as slow,
# 0 = off.
# animation_speed = 1.0
# Restore, close and animate apps run as administrator (Task Manager)
# through a helper run as administrator. Windows asks once, to create it.
# manage_admin_windows = false
# Taskless's Start panel on the Start button and the Windows key; false:
# Windows's Start menu.
# own_start_menu = true
# Alt+Space opens Taskless Search. Set to false to keep the window menu.
# search_shortcut = true
# Taskless's Control Center (sound, what is playing) on the top bar's
# Control Center and sound icons; false: Windows's quick settings.
# own_control_center = true
# How the Control Center holds its blocks: "tiles" (glass tiles of their
# own) or "panel" (one glass panel holding them).
# control_center_look = "tiles"
# The volume keys show Taskless's indicator at the top right; false:
# Windows's volume flyout.
# own_volume_osd = true
# The apps pinned at the top of the Start panel (right click on an app
# there to pin or unpin it).
# start_pinned = []
# Check GitHub Releases at startup (at most every 6 hours) for a newer
# version of Taskless.
# check_updates = true

[alt_tab]
# The window switcher on Alt+Tab: "cards", "icons", "stage", or "windows"
# (Windows's own).
# style = "cards"

[animations]
# A speed of its own for one kind of animation: a number as above, or
# "auto" to follow animation_speed.
# windows = "auto"           # windows flying into the dock, closing
# dock = "auto"              # the dock coming up and going away
# icons = "auto"             # the dock's icons
# start = "auto"             # the Start menu and Taskless Search
# panels = "auto"            # the Control Center, menus, previews, volume
# alt_tab = "auto"

[theme]
# font = "Segoe UI Variable Text"
# icon_font = "Segoe Fluent Icons"
# text = "#FFFFFFF2"
# text_secondary = "#FFFFFFA0"
# accent = "#0A84FF"
# bar_tint = "#12141E6E"     # over the blurred desktop, top bar
# glass_tint = "#8C8C9628"   # over the blurred desktop, dock and panels
# glass_highlight = 0.5      # light on glass edges, 0 to 1

[topbar]
# enabled = true
# height = 30
# font_size = 13
# monitors = "all"           # "all", "primary" or a list of display IDs set in Settings
# reserve_space = true       # maximized windows stay below the bar
# adaptive_tint = true       # take the color of the window below the bar
# style = "glass"            # "glass": groups in glass capsules; "islands":
#                            # flatter capsules; "flat": none
# drag_window = "system"     # drag the bar's empty space to move the window
#                            # below: "system", "taskless" or "off"
# The apps' tray icons: "windows" (those Windows shows on its taskbar,
# the rest behind an arrow), "all" (every icon in the bar) or "off".
# tray = "windows"
# show_active_app = true
# cpu, cpu_freq, gpu, gpu_temp, gpu_power, ram, vram, net, net_down, net_up
# modules = ["cpu", "gpu", "gpu_temp", "ram", "vram", "net"]
# stats_interval_ms = 1000
# date_format = "ddd d MMM"
# time_format = "HH:mm"
# Taskless's Clock & Calendar panel on the top bar's clock; false:
# Windows's notification center.
# own_clock_panel = true
# Optional world clocks in the clock panel, e.g. ["New York", "Tokyo"]
# or ["Paris=Romance Standard Time"].
# world_clocks = []

[dock]
# enabled = true
# monitors = "all"           # "all", "primary" or a list of display IDs set in Settings
# "dodge": slides away while a window is under it; "always": hidden
# until the pointer touches the bottom edge; "never": always shown.
# auto_hide = "dodge"
# hint = true                # small bar at the bottom edge while the dock is hidden
# icon_size = 40
# spacing = 6
# padding = 6
# margin_bottom = 14
# corner_radius = 22
# glass = "frosted"          # "frosted", "smoked", "liquid", or "refraction":
#                            # live, bent at the edge (a GPU capture of what
#                            # is behind; Windows 11 26H1 or later)
# magnification = 1.5        # 1 = off
# magnification_spread = 1.6 # icons each side; lower = only the hovered one grows
# magnification_snap = true  # lock onto the hovered icon; false = follow the pointer
# magnification_snap_ms = 300 # duration of the jump between icons
# reserve_space = false      # true: maximized windows stop above the dock
# start_button = true
# show_recent = true
# recent_max = 3
# show_trash = true
# minimize_into_dock = true  # minimizing windows fly into their dock icon
# minimize_effect = "genie"  # "genie", or "scale": simpler, straight into the icon
# click_minimizes = true
# Shortcuts (.lnk), programs (.exe) or "shell:AppsFolder\\<AUMID>".
# Empty starts from the apps pinned to the Windows taskbar.
# pinned = []
"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alt_tab_defaults_to_cards() {
        assert_eq!(Config::default().alt_tab.style, "cards");
    }

    #[test]
    fn alt_tab_bad_value_falls_back() {
        let (c, e) = parse("[alt_tab]\nstyle = \"cube\"\n");
        assert_eq!(e, None);
        assert_eq!(c.alt_tab.style, "cards");
    }

    #[test]
    fn alt_tab_reads_stage() {
        let c = parse("[alt_tab]\nstyle = \"stage\"\n").0;
        assert_eq!(c.alt_tab.style, "stage");
        assert!(c.alt_tab.taskless());
        assert!(!parse("[alt_tab]\nstyle = \"windows\"\n").0.alt_tab.taskless());
    }

    #[test]
    fn default_file_matches_defaults() {
        let (config, error) = parse(DEFAULT_FILE);
        assert_eq!(error, None);
        assert_eq!(config, Config::default());
    }

    #[test]
    fn empty_file_gives_defaults() {
        assert_eq!(parse("").0, Config::default());
    }

    #[test]
    fn search_shortcut_defaults_on_and_can_be_disabled_independently() {
        let existing = "[general]\nown_start_menu = false\n";
        let (before, error) = parse(existing);
        assert_eq!(error, None);
        assert!(before.general.search_shortcut);

        let text = edited(existing, &[("general", "search_shortcut", false.into())]).unwrap();
        let (after, error) = parse(&text);
        assert_eq!(error, None);
        assert!(!after.general.search_shortcut);
        assert!(!after.general.own_start_menu);
        assert_eq!(parse(&toml::to_string(&after).unwrap()), (after, None));
    }

    #[test]
    fn partial_section_keeps_other_defaults() {
        let (c, e) = parse("[dock]\nicon_size = 64\n");
        assert_eq!(e, None);
        assert_eq!(c.dock.icon_size, 64.0);
        assert_eq!(c.dock.magnification, Dock::default().magnification);
        assert_eq!(c.topbar, TopBar::default());
    }

    #[test]
    fn bad_value_reports_and_falls_back() {
        let (c, e) = parse("[theme]\naccent = \"blue\"\n");
        assert!(e.unwrap().contains("invalid color"));
        assert_eq!(c, Config::default());
    }

    #[test]
    fn an_animation_follows_the_general_speed_or_its_own() {
        let (c, e) = parse("[general]\nanimation_speed = 1.5\n[animations]\nwindows = 2\ndock = 0.5\nstart = \"auto\"\n");
        assert_eq!(e, None);
        assert_eq!(c.animations.windows.or(1.5), 2.0);
        assert_eq!(c.animations.dock.or(1.5), 0.5);
        assert_eq!(c.animations.start.or(1.5), 1.5);
        assert_eq!(c.animations.alt_tab, Speed::General);
        assert_eq!(parse(&toml::to_string(&c).unwrap()), (c, None));
        // Out of range, or not a speed: the rest of the file still counts.
        let (c, e) = parse("[animations]\nwindows = -3\ndock = nan\nicons = \"fast\"\npanels = 99\n[dock]\nicon_size = 48\n");
        assert_eq!(e, None);
        assert_eq!(c.animations.windows, Speed::Times(0.0));
        assert_eq!((c.animations.dock, c.animations.icons), (Speed::General, Speed::General));
        assert_eq!(c.animations.panels, Speed::Times(10.0));
        assert_eq!(c.dock.icon_size, 48.0);
    }

    #[test]
    fn animation_settings_fall_back_when_wrong() {
        let (c, e) = parse("[general]\nanimation_speed = 1.5\n[dock]\nminimize_effect = \"scale\"\n");
        assert_eq!(e, None);
        assert_eq!(c.general.animation_speed, 1.5);
        assert_eq!(c.dock.minimize_effect, "scale");
        let (c, _) = parse("[general]\nanimation_speed = -3\n[dock]\nminimize_effect = \"swirl\"\n");
        assert_eq!(c.general.animation_speed, 0.0);
        assert_eq!(c.dock.minimize_effect, "genie");
        let (c, _) = parse("[general]\nanimation_speed = nan\n");
        assert_eq!(c.general.animation_speed, 1.0);
    }

    #[test]
    fn out_of_range_values_are_clamped() {
        let (c, _) = parse("[dock]\nmagnification = 9\nicon_size = 2\n");
        assert_eq!(c.dock.magnification, 3.0);
        assert_eq!(c.dock.icon_size, 16.0);
    }

    #[test]
    fn unknown_auto_hide_falls_back_to_dodge() {
        assert_eq!(
            parse("[dock]\nauto_hide = \"sometimes\"\n")
                .0
                .dock
                .auto_hide,
            "dodge"
        );
        assert_eq!(
            parse("[dock]\nauto_hide = \"always\"\n").0.dock.auto_hide,
            "always"
        );
    }

    #[test]
    fn text_contrasts_with_background() {
        assert_eq!(Color::rgba(250, 250, 250, 255).text_on().r, 20);
        assert_eq!(Color::rgba(15, 15, 18, 255).text_on().r, 255);
    }

    #[test]
    fn colors_parse() {
        assert_eq!(
            Color::parse("#0A84FF"),
            Some(Color::rgba(10, 132, 255, 255))
        );
        assert_eq!(
            Color::parse("#12141E6E"),
            Some(Color::rgba(0x12, 0x14, 0x1E, 0x6E))
        );
        assert_eq!(Color::parse("0A84FF"), None);
        assert_eq!(Color::parse("#0A84F"), None);
    }

    fn scratch(name: &str, text: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "taskless-test-{}-{name}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn unrecognized_monitor_presets_keep_other_settings() {
        let (config, error) = parse("[dock]\nmonitors='both'\nicon_size=53");
        assert_eq!(error, None);
        assert_eq!(config.dock.monitors, Monitors::All);
        assert_eq!(config.dock.icon_size, 53.0);
    }

    #[test]
    fn dock_and_bar_keep_independent_display_ids_and_presets() {
        let text = "[dock]\nmonitors='primary'\n[topbar]\nmonitors='all' # choice\n";
        let (before, error) = parse(text);
        assert_eq!(error, None);
        assert_eq!(before.dock.monitors, Monitors::Primary);
        assert_eq!(before.topbar.monitors, Monitors::All);
        let ids = [r"\\?\DISPLAY#LG#01", r"\\?\DISPLAY#LG#02"];
        let screens = toml_edit::Value::Array(toml_edit::Array::from_iter(ids));
        let updated = edited(text, &[("topbar", "monitors", screens)]).unwrap();
        assert!(updated.contains("# choice"));
        let (after, error) = parse(&updated);
        assert_eq!(error, None);
        assert_eq!(after.topbar.monitors, Monitors::Selected(ids.map(String::from).to_vec()));
        assert_eq!(after.dock.monitors, Monitors::Primary);
        let changed = changes(&before, &after);
        assert!(changed.bars && !changed.docks);
        assert_eq!(parse(&toml::to_string(&after).unwrap()), (after, None));
    }

    #[test]
    fn monitor_selection_survives_disconnection_and_a_new_primary() {
        let selected = Monitors::Selected(vec!["lg".into(), "dell".into()]);
        let choose = |ids: &[&str], main: &str| {
            selected.filter(
                ids.iter().map(|s| s.to_string()).collect(),
                |m| m == main,
                String::clone,
            )
        };
        assert_eq!(choose(&["lg", "hp", "dell"], "hp"), ["lg", "dell"]);
        assert_eq!(choose(&["hp", "dell"], "hp"), ["dell"]);
        assert_eq!(choose(&["hp", "asus"], "asus"), ["asus"]);
        assert_eq!(choose(&["hp", "lg"], "hp"), ["lg"]);
        assert!(choose(&[], "").is_empty());
    }

    #[test]
    fn serialized_defaults_parse_back() {
        let text = toml::to_string(&Config::default()).unwrap();
        assert_eq!(parse(&text), (Config::default(), None));
        assert_eq!(
            value_of(&Config::default(), "dock", "auto_hide"),
            Some(toml::Value::String("dodge".into()))
        );
        assert_eq!(value_of(&Config::default(), "dock", "nope"), None);
    }

    #[test]
    fn set_value_writes_and_keeps_comments() {
        let path = scratch("write", DEFAULT_FILE);
        set_value(&path, "dock", "auto_hide", "never".into()).unwrap();
        set_value(&path, "general", "animation_speed", 1.5.into()).unwrap();
        set_value(&path, "dock", "recent_max", 5.into()).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# Taskless configuration"));
        assert!(text.contains("# auto_hide = \"dodge\""));
        let c = parse(&text).0;
        assert_eq!(c.dock.auto_hide, "never");
        assert_eq!(c.general.animation_speed, 1.5);
        assert_eq!(c.dock.recent_max, 5);
        // Changing it again replaces the value in place.
        set_value(&path, "dock", "auto_hide", "always".into()).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.matches("auto_hide = \"").count(), 2);
        assert_eq!(parse(&text).0.dock.auto_hide, "always");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn set_value_keeps_the_comment_after_a_value() {
        let path = scratch("inline", "[dock]\nglass = \"refraction\"  # mine\n");
        set_value(&path, "dock", "glass", "smoked".into()).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text, "[dock]\nglass = \"smoked\"  # mine\n");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn defaults_can_be_written_back() {
        let path = scratch("defaults", "[dock]\nicon_size = 64\nglass = \"smoked\"\n");
        let values: Vec<_> = [("dock", "icon_size"), ("dock", "glass"), ("topbar", "modules")]
            .iter()
            .map(|(t, k)| (*t, *k, default_value(t, k).unwrap()))
            .collect();
        set_values(&path, &values).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let (c, e) = parse(&text);
        assert_eq!(
            default_value("dock", "magnification_spread").unwrap().to_string().trim(),
            "1.6"
        );
        assert_eq!(e, None);
        assert_eq!(c, Config::default());
        assert!(default_value("dock", "nope").is_none());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn set_value_refuses_a_broken_file() {
        let broken = "[dock]\nicon_size = \"big\"\n";
        let path = scratch("broken", broken);
        assert!(set_value(&path, "dock", "auto_hide", "never".into()).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn set_value_refuses_an_invalid_value() {
        let path = scratch("invalid", DEFAULT_FILE);
        assert!(set_value(&path, "dock", "auto_hide", 5.into()).is_err());
        assert!(set_value(&path, "dock", "no_such_key", true.into()).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), DEFAULT_FILE);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn changes_name_only_what_needs_redoing() {
        let old = Config::default();
        let mut new = old.clone();
        new.general.animation_speed = 2.0;
        new.dock.auto_hide = "never".into();
        new.dock.minimize_effect = "scale".into();
        new.topbar.stats_interval_ms = 2000;
        assert_eq!(changes(&old, &new), Changes::default());
        let mut items = old.clone();
        items.dock.show_trash = false;
        assert_eq!(
            changes(&old, &items),
            Changes {
                items: true,
                ..Default::default()
            }
        );
        let mut content = old.clone();
        content.topbar.modules.pop();
        assert_eq!(
            changes(&old, &content),
            Changes {
                bar_content: true,
                ..Default::default()
            }
        );
        let mut dock = old.clone();
        dock.dock.icon_size = 48.0;
        assert_eq!(
            changes(&old, &dock),
            Changes {
                docks: true,
                ..Default::default()
            }
        );
        let mut bar = old.clone();
        bar.topbar.height = 34.0;
        assert_eq!(
            changes(&old, &bar),
            Changes {
                bars: true,
                ..Default::default()
            }
        );
        let mut theme = old.clone();
        theme.theme.glass_highlight = 0.2;
        let c = changes(&old, &theme);
        assert!(c.docks && c.bars);
        let mut taskbar = old.clone();
        taskbar.general.hide_native_taskbar = false;
        assert!(changes(&old, &taskbar).docks);
    }

    #[test]
    fn set_pinned_keeps_comments() {
        let dir = std::env::temp_dir().join(format!("taskless-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, DEFAULT_FILE).unwrap();
        set_pinned(
            &path,
            &["C:\\a.lnk".into(), "shell:AppsFolder\\X!App".into()],
        )
        .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# Taskless configuration"));
        let (c, e) = parse(&text);
        assert_eq!(e, None);
        assert_eq!(
            c.dock.pinned,
            vec![
                "C:\\a.lnk".to_string(),
                "shell:AppsFolder\\X!App".to_string()
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clock_panel_world_clocks_and_updates_defaults_and_fallbacks() {
        let def = Config::default();
        assert!(def.topbar.own_clock_panel);
        assert!(def.topbar.world_clocks.is_empty());
        assert!(def.general.check_updates);

        // Partial sections preserve true defaults when omitted.
        let (partial, err) = parse("[topbar]\nheight = 34\n[general]\nlocale = \"en-US\"\n");
        assert_eq!(err, None);
        assert!(partial.topbar.own_clock_panel);
        assert!(partial.topbar.world_clocks.is_empty());
        assert!(partial.general.check_updates);

        // Explicit values parse and round-trip cleanly without rebuilding UI surfaces.
        let (custom, err) = parse(
            "[general]\ncheck_updates = false\n[topbar]\nown_clock_panel = false\nworld_clocks = [\"New York\", \"Tokyo\"]\n",
        );
        assert_eq!(err, None);
        assert!(!custom.general.check_updates);
        assert!(!custom.topbar.own_clock_panel);
        assert_eq!(custom.topbar.world_clocks, ["New York", "Tokyo"]);
        assert_eq!(changes(&def, &custom), Changes::default());
        assert_eq!(parse(&toml::to_string(&custom).unwrap()), (custom, None));

        // Bad types report an error and fall back cleanly to defaults.
        for bad in [
            "[topbar]\nown_clock_panel = \"yes\"\n",
            "[topbar]\nworld_clocks = \"Tokyo\"\n",
            "[general]\ncheck_updates = 1\n",
        ] {
            let (fallback, err) = parse(bad);
            assert!(err.is_some(), "expected parse error for {bad:?}");
            assert_eq!(fallback, Config::default());
        }
    }
}
