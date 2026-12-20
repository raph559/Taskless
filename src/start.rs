//! The glass Start panel opens above the dock's Start button. The
//! search field, pinned and recent apps, and alphabetized app grid
//! appear in sequence. The footer holds Settings and power controls.
//!
//! Like a menu it takes the focus while open: typing filters the apps,
//! arrows move the selection, Enter launches it, Escape clears the search
//! and then closes, a click elsewhere closes it. Its surface is drawn again
//! only when what it shows changes (typing, scrolling, a list or icons
//! arriving); the hover highlight is a visual that glides.

use crate::config::{Color, Config};
use crate::format::Lang;
use crate::gfx::{self, Gfx, Glass, TextBlock, v2, v3};
use crate::icon::IconImage;
use crate::motion::Motion;
use crate::search::field::{Edit, Field};
use crate::shell::apps::StartApp;
use crate::shell::files::FoundFile;
use std::collections::HashMap;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

/// The grid: columns, a cell's size, its icon, a section title's height
/// (DIPs).
const COLS: usize = 5;
const CELL_W: f32 = 100.0;
const CELL_H: f32 = 92.0;
const ICON: f32 = 44.0;
const HEADER_H: f32 = 28.0;
/// A letter's title in "All apps".
const LETTER_H: f32 = 26.0;
/// A found file's row in the search, and its icon.
const FILE_H: f32 = 44.0;
const FILE_ICON: f32 = 28.0;
/// The files a search shows at most.
pub const FILES_SHOWN: usize = 6;
/// How far a notch of the wheel scrolls (DIPs).
const WHEEL_STEP: f32 = 72.0;
/// How long the list glides to where the wheel sent it (ms).
const SCROLL_MS: i64 = 170;
/// Room inside the panel's edges, the search capsule's height.
const PAD: f32 = 18.0;
const SEARCH_H: f32 = 36.0;
/// Where the search's text starts.
const SEARCH_X: f32 = PAD + 40.0;
/// The list: its top and height (a title, a row of pinned apps, a title
/// and three rows of apps).
const LIST_TOP: f32 = PAD + SEARCH_H + 8.0;
const LIST_H: f32 = 2.0 * HEADER_H + 4.0 * CELL_H;
/// The bottom row (Settings, power) and its buttons.
const FOOTER_TOP: f32 = LIST_TOP + LIST_H + 6.0;
const BUTTON_H: f32 = 32.0;
const SETTINGS_W: f32 = 128.0;
/// Between the panel and the Start button, and the room for its shadow.
const GAP: f32 = 10.0;
const SHADOW: f32 = 22.0;
/// Coming out of the Start button: how small it starts, how long it grows
/// (ms of animation time); the content's strips then rise one after the
/// other.
const FROM_SCALE: f32 = 0.3;
const OPEN_MS: i64 = 260;
const STRIPS: usize = 7;
const STRIP_DELAY_MS: i64 = 70;
const STRIP_STAGGER_MS: i64 = 24;
const STRIP_MS: i64 = 220;
/// The closing fade (ms of animation time).
pub const CLOSE_MS: i64 = 120;

/// The size of the icons to ask the shell for, at a screen's scale.
pub fn icon_px(scale: f32) -> i32 {
    (ICON * scale).round() as i32
}

fn panel_w() -> f32 {
    2.0 * PAD + COLS as f32 * CELL_W
}

fn panel_h() -> f32 {
    FOOTER_TOP + BUTTON_H + 2.0 * 6.0 + 4.0
}

/// Lower case, accents taken off: "Éteindre" finds "eteindre".
pub fn fold(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'à' | 'â' | 'ä' | 'á' | 'ã' | 'å' => 'a',
            'ç' => 'c',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'î' | 'ï' | 'í' | 'ì' => 'i',
            'ô' | 'ö' | 'ó' | 'ò' | 'õ' => 'o',
            'û' | 'ü' | 'ú' | 'ù' => 'u',
            'ÿ' | 'ý' => 'y',
            'ñ' => 'n',
            c => c,
        })
        .collect()
}

/// How well `name` matches `query`: 0 starts with it, 1 has a word
/// starting with it, 2 contains it; none if not at all. Any name matches
/// an empty query.
pub fn rank(name: &str, query: &str) -> Option<u8> {
    let q = fold(query.trim());
    if q.is_empty() {
        return Some(0);
    }
    let n = fold(name);
    if n.starts_with(&q) {
        Some(0)
    } else if n.split(|c: char| !c.is_alphanumeric()).any(|w| w.starts_with(&q)) {
        Some(1)
    } else if n.contains(&q) {
        Some(2)
    } else {
        None
    }
}

/// The apps matching `query`, best first, by name within a rank (`apps`
/// is sorted by name).
pub fn matches(apps: &[StartApp], query: &str) -> Vec<usize> {
    let mut found: Vec<(u8, usize)> = apps
        .iter()
        .enumerate()
        .filter_map(|(i, a)| rank(&a.name, query).map(|r| (r, i)))
        .collect();
    found.sort();
    found.into_iter().map(|(_, i)| i).collect()
}

/// A row of the list: a section's title, or cells (places in the list of
/// apps shown, in reading order).
#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Header(String),
    /// A first character's title in "All apps".
    Letter(String),
    Cells(std::ops::Range<usize>),
    /// A found file (searching only), by its place among those found.
    File(usize),
}

impl Row {
    fn height(&self) -> f32 {
        match self {
            Row::Header(_) => HEADER_H,
            Row::Letter(_) => LETTER_H,
            Row::Cells(_) => CELL_H,
            Row::File(_) => FILE_H,
        }
    }
}

/// The title an app's name files under in "All apps": its first letter,
/// accents off, or "#" for a digit or a sign.
pub fn initial(name: &str) -> String {
    match fold(name.trim()).chars().next() {
        Some(c) if c.is_ascii_alphabetic() => c.to_ascii_uppercase().to_string(),
        Some(c) if c.is_alphabetic() => c.to_uppercase().to_string(),
        _ => "#".into(),
    }
}

/// Arrange pinned, recent and all apps in reading order under separate
/// headings. A search returns one entry per matching app, best matches
/// first, across all sections.
pub fn arrange(
    pinned: &[StartApp],
    recent: &[StartApp],
    apps: &[StartApp],
    query: &str,
    titles: [&str; 3],
) -> (Vec<StartApp>, Vec<Row>) {
    let mut rows = Vec::new();
    let chunks = |rows: &mut Vec<Row>, from: usize, n: usize| {
        let mut i = from;
        while i < from + n {
            let end = (i + COLS).min(from + n);
            rows.push(Row::Cells(i..end));
            i = end;
        }
    };
    if query.trim().is_empty() {
        let mut shown = Vec::new();
        for (title, section) in titles.iter().zip([pinned, recent, apps]) {
            if section.is_empty() {
                continue;
            }
            rows.push(Row::Header(title.to_string()));
            if std::ptr::eq(section, apps) {
                // Group the full app list by first character.
                let mut i = 0;
                while i < section.len() {
                    let letter = initial(&section[i].name);
                    let end = (i..section.len())
                        .find(|&j| initial(&section[j].name) != letter)
                        .unwrap_or(section.len());
                    rows.push(Row::Letter(letter));
                    chunks(&mut rows, shown.len() + i, end - i);
                    i = end;
                }
            } else {
                chunks(&mut rows, shown.len(), section.len());
            }
            shown.extend_from_slice(section);
        }
        return (shown, rows);
    }
    let mut all: Vec<StartApp> = apps.to_vec();
    for p in pinned.iter().chain(recent) {
        if !all.iter().any(|a| a.name.eq_ignore_ascii_case(&p.name)) {
            all.push(p.clone());
        }
    }
    all.sort_by_key(|a| a.name.to_lowercase());
    let shown: Vec<StartApp> = matches(&all, query)
        .into_iter()
        .map(|i| all[i].clone())
        .collect();
    chunks(&mut rows, 0, shown.len());
    (shown, rows)
}

/// Match an executable to an All apps entry by its target filename.
/// For games listed by title, fall back to a name starting with the
/// executable's parent folder or file stem.
pub fn same_in_list(path: &str, apps: &[StartApp]) -> Option<StartApp> {
    let p = std::path::Path::new(path);
    if !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) {
        return None;
    }
    let file = p.file_name()?.to_string_lossy().to_lowercase();
    if let Some(a) = apps
        .iter()
        .find(|a| a.target.to_lowercase().ends_with(&format!("\\{file}")))
    {
        return Some(a.clone());
    }
    let stem = fold(&p.file_stem()?.to_string_lossy());
    let stem = stem.trim_end_matches(|c: char| c.is_ascii_digit() || c == '_' || c == '-');
    let folder = p
        .parent()
        .and_then(|f| f.file_name())
        .map(|f| fold(&f.to_string_lossy()))
        .unwrap_or_default();
    [folder.as_str(), stem]
        .into_iter()
        .filter(|k| k.len() >= 4)
        .find_map(|k| apps.iter().find(|a| fold(&a.name).starts_with(k)))
        .cloned()
}

/// What is under a point of the panel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit {
    /// An app, by its place among those shown.
    App(usize),
    /// A found file, by its place among them.
    File(usize),
    Settings,
    Power,
}

/// What the panel asks of Taskless after a key or a click.
pub enum Action {
    None,
    Launch(StartApp),
    /// Opens a found file or folder.
    Open(FoundFile),
    Settings,
    /// The power menu, above this point (screen pixels).
    Power(POINT),
    Close,
}

pub struct StartPanel {
    pub hwnd: HWND,
    /// The window that had the focus before the panel took it.
    pub previous: HWND,
    pinned: Vec<StartApp>,
    recent: Vec<StartApp>,
    apps: Vec<StartApp>,
    icons: HashMap<String, IconImage>,
    search: Field,
    /// The arrows move among the apps: Up, Down or Tab went to them since
    /// the search was last edited.
    in_grid: bool,
    /// Files and folders found for the search (shown under the apps).
    files: Vec<FoundFile>,
    /// The apps shown in reading order, and the list's rows.
    shown: Vec<StartApp>,
    rows: Vec<Row>,
    /// How far the list is scrolled (DIPs).
    scroll: f32,
    /// What the highlight is on.
    selected: Option<Hit>,
    lang: Lang,
    text: Color,
    s: f32,
    /// The panel's corner in the window (the shadow's room), in pixels.
    m: f32,
    surface: CompositionDrawingSurface,
    /// Draw the whole list once on a tall surface. The compositor
    /// animates the surface within the clipped viewport when scrolling.
    list: SpriteVisual,
    list_surface: Option<CompositionDrawingSurface>,
    /// The highlight on an app (inside the list, scrolling with it), the
    /// one on the bottom row's buttons, and where the list is.
    cell_highlight: SpriteVisual,
    highlight: SpriteVisual,
    thumb: SpriteVisual,
    /// The scroll bar held: where on the thumb it was taken (DIPs from
    /// its top).
    drag: Option<f32>,
    /// The pointer over the scroll bar (or holding it): the thumb widens.
    bar_hot: bool,
    root: ContainerVisual,
    search_format: IDWriteTextFormat,
    label_format: IDWriteTextFormat,
    header_format: IDWriteTextFormat,
    file_format: IDWriteTextFormat,
    glyph_format: IDWriteTextFormat,
    tracking: bool,
    _target: DesktopWindowTarget,
    _panel: Glass,
}

impl StartPanel {
    /// Opens above `anchor` (the Start button's top middle, on screen),
    /// or below it if `below` (the top bar's Start), coming out of it,
    /// taking the focus if `focus`.
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        gfx: &Gfx,
        class: PCWSTR,
        config: &Config,
        lang: Lang,
        anchor: POINT,
        pinned: Vec<StartApp>,
        recent: Vec<StartApp>,
        apps: Vec<StartApp>,
        icons: HashMap<String, IconImage>,
        focus: bool,
        below: bool,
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
        let screen = info.rcMonitor;
        let (pw, ph, m) = (
            (panel_w() * s).round(),
            (panel_h() * s).round(),
            (SHADOW * s).round(),
        );
        let x = (anchor.x - (pw / 2.0) as i32)
            .clamp(screen.left + 8, (screen.right - pw as i32 - 8).max(screen.left));
        let y = if below {
            anchor.y + (GAP * s) as i32
        } else {
            anchor.y - (GAP * s) as i32 - ph as i32
        }
        .clamp(screen.top + 8, (screen.bottom - ph as i32 - 8).max(screen.top));
        let window = RECT {
            left: x - m as i32,
            top: y - m as i32,
            right: x + (pw + m) as i32,
            bottom: y + (ph + m) as i32,
        };
        let hwnd = crate::win::create_menu_window(class, window)?;
        let (target, root) = gfx.target(hwnd)?;
        let c = &gfx.compositor;
        let panel = crate::menu::panel(gfx, &root, config, s, (pw, ph), m)?;

        // The menus' highlight: the text's color, faint, a rounded shape
        // that glides between cells and buttons.
        let highlight = c.CreateSpriteVisual()?;
        highlight.SetBrush(
            &c.CreateColorBrushWithColor(gfx::ui_color(config.theme.text.with_alpha(0.14)))?,
        )?;
        let geometry = c.CreateRoundedRectangleGeometry()?;
        geometry.SetCornerRadius(v2(12.0 * s, 12.0 * s))?;
        gfx.bind(&geometry.cast()?, "Size", "frame.Size", &highlight.cast()?)?;
        highlight.SetClip(&c.CreateGeometricClipWithGeometry(&geometry)?)?;
        highlight.SetOpacity(0.0)?;
        gfx.implicit(
            &highlight.cast()?,
            &["Offset", "Size", "Opacity"],
            Motion::Start.ms(crate::topbar::HOVER_MS),
        )?;
        root.Children()?.InsertAtTop(&highlight)?;

        // The content, shown as horizontal strips of one surface, so that
        // they can rise one after the other as the panel opens.
        let surface = gfx.surface(pw, ph)?;
        let brush = c.CreateSurfaceBrushWithSurface(&surface)?;
        let ease = gfx.ease()?;
        for (k, (top, bottom)) in strips().iter().enumerate() {
            let strip = c.CreateSpriteVisual()?;
            strip.SetBrush(&brush)?;
            strip.SetSize(v2(pw, ph))?;
            // Align strip boundaries to whole pixels to avoid faint
            // seams across the icons.
            let clip = c.CreateInsetClip()?;
            clip.SetTopInset((top * s).round())?;
            clip.SetBottomInset((ph - (bottom * s).round()).max(0.0))?;
            strip.SetClip(&clip)?;
            strip.SetOffset(v3(m, m + 14.0 * s))?;
            strip.SetOpacity(0.0)?;
            let delay = STRIP_DELAY_MS + k as i64 * STRIP_STAGGER_MS;
            let rise = c.CreateVector3KeyFrameAnimation()?;
            rise.InsertKeyFrameWithEasingFunction(1.0, v3(m, m), &ease)?;
            rise.SetDuration(span(STRIP_MS))?;
            rise.SetDelayTime(span(delay))?;
            strip.StartAnimation(h!("Offset"), &rise)?;
            let show = c.CreateScalarKeyFrameAnimation()?;
            show.InsertKeyFrameWithEasingFunction(1.0, 1.0, &ease)?;
            show.SetDuration(span(STRIP_MS))?;
            show.SetDelayTime(span(delay))?;
            strip.StartAnimation(h!("Opacity"), &show)?;
            root.Children()?.InsertAtTop(&strip)?;
        }

        // The list, clipped to its area, rising with the strips.
        let list_clip = c.CreateContainerVisual()?;
        list_clip.SetSize(v2(pw, (LIST_H * s).round()))?;
        list_clip.SetClip(&c.CreateInsetClip()?)?;
        list_clip.SetOffset(v3(m, m + (LIST_TOP * s).round() + 14.0 * s))?;
        list_clip.SetOpacity(0.0)?;
        let delay = STRIP_DELAY_MS + 2 * STRIP_STAGGER_MS;
        let rise = c.CreateVector3KeyFrameAnimation()?;
        rise.InsertKeyFrameWithEasingFunction(1.0, v3(m, m + (LIST_TOP * s).round()), &ease)?;
        rise.SetDuration(span(STRIP_MS))?;
        rise.SetDelayTime(span(delay))?;
        list_clip.StartAnimation(h!("Offset"), &rise)?;
        let show = c.CreateScalarKeyFrameAnimation()?;
        show.InsertKeyFrameWithEasingFunction(1.0, 1.0, &ease)?;
        show.SetDuration(span(STRIP_MS))?;
        show.SetDelayTime(span(delay))?;
        list_clip.StartAnimation(h!("Opacity"), &show)?;
        root.Children()?.InsertAtTop(&list_clip)?;
        let list = c.CreateSpriteVisual()?;
        gfx.implicit(&list.cast()?, &["Offset"], Motion::Start.ms(SCROLL_MS))?;
        list_clip.Children()?.InsertAtTop(&list)?;
        let cell_highlight = c.CreateSpriteVisual()?;
        cell_highlight.SetBrush(
            &c.CreateColorBrushWithColor(gfx::ui_color(config.theme.text.with_alpha(0.14)))?,
        )?;
        let geometry = c.CreateRoundedRectangleGeometry()?;
        geometry.SetCornerRadius(v2(12.0 * s, 12.0 * s))?;
        gfx.bind(&geometry.cast()?, "Size", "frame.Size", &cell_highlight.cast()?)?;
        cell_highlight.SetClip(&c.CreateGeometricClipWithGeometry(&geometry)?)?;
        cell_highlight.SetOpacity(0.0)?;
        gfx.implicit(
            &cell_highlight.cast()?,
            &["Offset", "Size", "Opacity"],
            Motion::Start.ms(crate::topbar::HOVER_MS),
        )?;
        list.Children()?.InsertAtTop(&cell_highlight)?;
        let thumb = c.CreateSpriteVisual()?;
        thumb.SetBrush(&c.CreateColorBrushWithColor(gfx::ui_color(Color::rgba(255, 255, 255, 70)))?)?;
        thumb.SetOpacity(0.0)?;
        // Keep the ends round at any width.
        let round = c.CreateRoundedRectangleGeometry()?;
        let tv: Visual = thumb.cast()?;
        gfx.bind(&round.cast()?, "Size", "frame.Size", &tv)?;
        gfx.bind(&round.cast()?, "CornerRadius", "Vector2(frame.Size.X / 2, frame.Size.X / 2)", &tv)?;
        thumb.SetClip(&c.CreateGeometricClipWithGeometry(&round)?)?;
        gfx.implicit(&thumb.cast()?, &["Offset", "Size"], Motion::Start.ms(SCROLL_MS))?;
        root.Children()?.InsertAtTop(&thumb)?;

        let search_format = gfx.text_format(&config.theme.font, 14.0, DWRITE_FONT_WEIGHT_NORMAL)?;
        let label_format = gfx.text_format(&config.theme.font, 12.0, DWRITE_FONT_WEIGHT_NORMAL)?;
        let header_format =
            gfx.text_format(&config.theme.font, 12.5, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        let glyph_format =
            gfx.text_format(&config.theme.icon_font, 15.0, DWRITE_FONT_WEIGHT_NORMAL)?;
        let file_format = gfx.text_format(&config.theme.font, 13.0, DWRITE_FONT_WEIGHT_NORMAL)?;

        let (shown, rows) = arrange(&pinned, &recent, &apps, "", titles(lang));
        let mut state = Self {
            hwnd,
            previous,
            pinned,
            recent,
            apps,
            icons,
            search: Field::default(),
            in_grid: false,
            files: Vec::new(),
            shown,
            rows,
            scroll: 0.0,
            selected: None,
            lang,
            text: config.theme.text,
            s,
            m,
            surface,
            list,
            list_surface: None,
            cell_highlight,
            highlight,
            thumb,
            drag: None,
            bar_hot: false,
            root: root.clone(),
            search_format,
            label_format,
            header_format,
            file_format,
            glyph_format,
            tracking: false,
            _target: target,
            _panel: panel,
        };
        state.draw(gfx)?;

        // Comes out of the Start button: grows from it as it fades in.
        root.SetCenterPoint(windows_numerics::Vector3 {
            X: (anchor.x - window.left) as f32,
            Y: (anchor.y - window.top) as f32,
            Z: 0.0,
        })?;
        root.SetOpacity(0.0)?;
        root.SetScale(windows_numerics::Vector3 {
            X: FROM_SCALE,
            Y: FROM_SCALE,
            Z: 1.0,
        })?;
        let fade = c.CreateScalarKeyFrameAnimation()?;
        fade.InsertKeyFrameWithEasingFunction(1.0, 1.0, &ease)?;
        fade.SetDuration(span(OPEN_MS * 2 / 3))?;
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
        grow.SetDuration(span(OPEN_MS))?;
        root.StartAnimation(h!("Scale"), &grow)?;
        unsafe {
            if focus {
                let _ = ShowWindow(hwnd, SW_SHOW);
                take_focus(hwnd);
            } else {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
        }
        Ok(state)
    }

    /// The lists came (again).
    pub fn set_apps(
        &mut self,
        gfx: &Gfx,
        pinned: Vec<StartApp>,
        recent: Vec<StartApp>,
        apps: Vec<StartApp>,
    ) -> Result<()> {
        self.pinned = pinned;
        self.recent = recent;
        self.apps = apps;
        self.arranged();
        self.scroll = self.scroll.min(self.max_scroll());
        self.select(None)?;
        self.draw(gfx)
    }

    fn arranged(&mut self) {
        let (shown, rows) = arrange(
            &self.pinned,
            &self.recent,
            &self.apps,
            self.search.text(),
            titles(self.lang),
        );
        self.shown = shown;
        self.rows = rows;
        // Found files under the apps, while searching.
        if !self.query().trim().is_empty() && !self.files.is_empty() {
            self.rows.push(Row::Header(self.lang.t("files").to_string()));
            self.rows.extend((0..self.files.len()).map(Row::File));
        }
    }

    /// What the search is now.
    pub fn query(&self) -> &str {
        self.search.text()
    }

    /// The size the panel's file icons are drawn at, in pixels.
    pub fn icon_px(&self) -> i32 {
        (FILE_ICON * self.s).round() as i32
    }

    /// Files found for `query`: shown if it is still the search.
    pub fn set_files(&mut self, gfx: &Gfx, query: &str, files: Vec<FoundFile>) -> Result<()> {
        if query != self.query() {
            return Ok(());
        }
        let selected = self.selected;
        self.files = files;
        self.arranged();
        self.scroll = self.scroll.min(self.max_scroll());
        self.draw(gfx)?;
        // A file selected stays on a file that still is.
        self.selected = None;
        let keep = match selected {
            Some(Hit::File(i)) if i >= self.files.len() => None,
            other => other,
        };
        self.select(keep)
    }

    /// Icons came: drawn if any is in sight.
    pub fn add_icons(&mut self, gfx: &Gfx, icons: &[(String, IconImage)]) -> Result<()> {
        let redraw = icons.iter().any(|(t, _)| {
            self.shown.iter().any(|a| &a.icon == t) || self.files.iter().any(|f| &f.path == t)
        });
        for (t, image) in icons {
            self.icons.insert(t.clone(), image.clone());
        }
        if redraw { self.draw_list(gfx) } else { Ok(()) }
    }

    /// The list where `scroll` puts it (gliding), and its thumb.
    fn apply_scroll(&self) -> Result<()> {
        let s = self.s;
        self.list.SetOffset(v3(0.0, -(self.scroll * s).round()))?;
        let max = self.max_scroll();
        if max <= 0.0 {
            return self.thumb.SetOpacity(0.0);
        }
        let (top, thumb) = self.thumb_box();
        let wide = if self.bar_hot { 6.0 } else { 3.0 };
        self.thumb.SetSize(v2(wide * s, thumb * s))?;
        self.thumb.SetOffset(v3(self.m + (panel_w() - PAD / 2.0 - 0.5 - wide / 2.0) * s, self.m + top * s))?;
        self.thumb.SetOpacity(1.0)
    }

    /// The thumb's top and height on the panel (DIPs).
    fn thumb_box(&self) -> (f32, f32) {
        let max = self.max_scroll().max(1.0);
        let track = LIST_H - 8.0;
        let thumb = (track * LIST_H / (LIST_H + max)).max(18.0);
        (LIST_TOP + 4.0 + (track - thumb) * self.scroll / max, thumb)
    }

    /// Whether a window point (pixels) is on the scroll bar: the margin
    /// right of the apps, along the list, when the list scrolls.
    pub fn on_bar(&self, x: i32, y: i32) -> bool {
        let (x, y) = ((x as f32 - self.m) / self.s, (y as f32 - self.m) / self.s);
        self.max_scroll() > 0.0
            && x >= panel_w() - PAD
            && x < panel_w()
            && (LIST_TOP..LIST_TOP + LIST_H).contains(&y)
    }

    /// Begin a scrollbar drag at window coordinate `y` in pixels.
    /// Preserve the grab point on the thumb. A press on the track first
    /// centers the thumb under the pointer.
    pub fn take_bar(&mut self, y: i32) -> Result<()> {
        let at = (y as f32 - self.m) / self.s;
        let (top, thumb) = self.thumb_box();
        let grab = if (top..top + thumb).contains(&at) { at - top } else { thumb / 2.0 };
        self.drag = Some(grab);
        self.bar_hot = true;
        // Follows the pointer at once, no glide.
        self.list.SetImplicitAnimations(None)?;
        self.thumb.SetImplicitAnimations(None)?;
        self.drag_bar(y as f32)
    }

    /// The held scroll bar follows the pointer (window pixels).
    fn drag_bar(&mut self, y: f32) -> Result<()> {
        let Some(grab) = self.drag else {
            return Ok(());
        };
        let y = (y - self.m) / self.s;
        let (_, thumb) = self.thumb_box();
        let track = LIST_H - 8.0 - thumb;
        let max = self.max_scroll();
        let to = if track > 0.0 { (y - grab - LIST_TOP - 4.0) / track * max } else { 0.0 };
        self.scroll = to.clamp(0.0, max);
        self.select(None)?;
        self.apply_scroll()
    }

    pub fn holding_bar(&self) -> bool {
        self.drag.is_some()
    }

    /// The scroll bar let go: the list glides again.
    pub fn release_bar(&mut self, gfx: &Gfx) -> Result<()> {
        if self.drag.take().is_none() {
            return Ok(());
        }
        gfx.implicit(&self.list.cast()?, &["Offset"], Motion::Start.ms(SCROLL_MS))?;
        gfx.implicit(&self.thumb.cast()?, &["Offset", "Size"], Motion::Start.ms(SCROLL_MS))?;
        Ok(())
    }

    /// Each row's top in the whole list (DIPs).
    fn tops(&self) -> Vec<f32> {
        let mut y = 0.0;
        self.rows
            .iter()
            .map(|row| {
                let top = y;
                y += row.height();
                top
            })
            .collect()
    }

    /// Return visible rows, including partial ones, with top offsets
    /// in DIPs relative to the panel. The fixed clip keeps the bottom
    /// margin constant while the list scrolls.
    fn visible_rows(&self) -> Vec<(usize, f32)> {
        self.tops()
            .into_iter()
            .enumerate()
            .filter(|&(r, top)| top < self.scroll + LIST_H && top + self.rows[r].height() > self.scroll)
            .map(|(r, top)| (r, LIST_TOP + top - self.scroll))
            .collect()
    }

    /// The cells in sight: (place among the apps shown, its box in DIPs).
    fn visible_cells(&self) -> Vec<(usize, (f32, f32, f32, f32))> {
        let mut out = Vec::new();
        for (r, y) in self.visible_rows() {
            if let Row::Cells(range) = &self.rows[r] {
                for k in range.clone() {
                    let col = (k - range.start) as f32;
                    out.push((k, (PAD + col * CELL_W, y, CELL_W, CELL_H)));
                }
            }
        }
        out
    }

    /// How far the list scrolls at most.
    fn max_scroll(&self) -> f32 {
        let total: f32 = self.rows.iter().map(Row::height).sum();
        (total - LIST_H).max(0.0)
    }

    fn row_of(&self, k: usize) -> Option<usize> {
        self.rows
            .iter()
            .position(|row| matches!(row, Row::Cells(range) if range.contains(&k)))
    }

    fn settings_box() -> (f32, f32, f32, f32) {
        (PAD - 6.0, FOOTER_TOP + 6.0, SETTINGS_W, BUTTON_H)
    }

    fn power_box() -> (f32, f32, f32, f32) {
        (panel_w() - PAD - BUTTON_H + 6.0, FOOTER_TOP + 6.0, BUTTON_H, BUTTON_H)
    }

    /// What is under a window point (pixels).
    pub fn hit(&self, x: i32, y: i32) -> Option<Hit> {
        let (x, y) = ((x as f32 - self.m) / self.s, (y as f32 - self.m) / self.s);
        let inside =
            |b: (f32, f32, f32, f32)| x >= b.0 && x < b.0 + b.2 && y >= b.1 && y < b.1 + b.3;
        if inside(Self::settings_box()) {
            return Some(Hit::Settings);
        }
        if inside(Self::power_box()) {
            return Some(Hit::Power);
        }
        if y < LIST_TOP || y >= LIST_TOP + LIST_H {
            return None;
        }
        if let Some(i) = self.visible_rows().into_iter().find_map(|(r, top)| match self.rows[r] {
            Row::File(i) if inside((PAD, top, panel_w() - 2.0 * PAD, FILE_H)) => Some(i),
            _ => None,
        }) {
            return Some(Hit::File(i));
        }
        self.visible_cells()
            .into_iter()
            .find(|(_, b)| inside(*b))
            .map(|(k, _)| Hit::App(k))
    }

    /// Moves the highlight onto `hit` (or away).
    fn select(&mut self, hit: Option<Hit>) -> Result<()> {
        if hit == self.selected {
            return Ok(());
        }
        let was = self.selected;
        self.selected = hit;
        let (s, m) = (self.s, self.m);
        // An app's highlight lives in the list (list coordinates); the
        // buttons' in the panel.
        let (visual, other, b) = match hit {
            Some(Hit::App(k)) => {
                let tops = self.tops();
                let cell = self.rows.iter().enumerate().find_map(|(r, row)| match row {
                    Row::Cells(range) if range.contains(&k) => {
                        Some(((k - range.start) as f32, tops[r]))
                    }
                    _ => None,
                });
                let b = cell.map(|(col, top)| {
                    let x = PAD + col * CELL_W + 4.0;
                    (v3(x * s, (top + 2.0) * s), v2((CELL_W - 8.0) * s, (CELL_H - 4.0) * s))
                });
                (&self.cell_highlight, &self.highlight, b)
            }
            Some(Hit::File(i)) => {
                let tops = self.tops();
                let b = self.rows.iter().position(|row| *row == Row::File(i)).map(|r| {
                    (
                        v3((PAD + 2.0) * s, (tops[r] + 2.0) * s),
                        v2((panel_w() - 2.0 * PAD - 4.0) * s, (FILE_H - 4.0) * s),
                    )
                });
                (&self.cell_highlight, &self.highlight, b)
            }
            Some(Hit::Settings) | Some(Hit::Power) => {
                let (x, y, w, h) = if hit == Some(Hit::Settings) {
                    Self::settings_box()
                } else {
                    Self::power_box()
                };
                (&self.highlight, &self.cell_highlight, Some((v3(m + x * s, m + y * s), v2(w * s, h * s))))
            }
            None => {
                self.cell_highlight.SetOpacity(0.0)?;
                return self.highlight.SetOpacity(0.0);
            }
        };
        other.SetOpacity(0.0)?;
        let Some((offset, size)) = b else {
            return visual.SetOpacity(0.0);
        };
        let same_kind = matches!(
            (was, hit),
            (Some(Hit::App(_) | Hit::File(_)), Some(Hit::App(_) | Hit::File(_)))
                | (Some(Hit::Settings | Hit::Power), Some(Hit::Settings | Hit::Power))
        );
        if same_kind {
            visual.SetOffset(offset)?;
            visual.SetSize(size)?;
        } else {
            // Appears in place rather than gliding in from the last one.
            let implicit = visual.ImplicitAnimations()?;
            visual.SetImplicitAnimations(None)?;
            visual.SetOffset(offset)?;
            visual.SetSize(size)?;
            visual.SetImplicitAnimations(&implicit)?;
        }
        visual.SetOpacity(1.0)
    }

    pub fn on_mouse_move(&mut self, x: i32, y: i32) -> Result<()> {
        if self.drag.is_some() {
            return self.drag_bar(y as f32);
        }
        let hot = self.on_bar(x, y);
        if hot != self.bar_hot {
            self.bar_hot = hot;
            self.apply_scroll()?;
        }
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
        let hit = self.hit(x, y);
        self.select(hit)
    }

    pub fn on_mouse_leave(&mut self) -> Result<()> {
        self.tracking = false;
        if self.bar_hot && self.drag.is_none() {
            self.bar_hot = false;
            self.apply_scroll()?;
        }
        self.select(None)
    }

    /// The wheel: `WHEEL_STEP` per notch.
    pub fn on_wheel(&mut self, gfx: &Gfx, delta: i16) -> Result<()> {
        let by = -(delta as f32) / 120.0 * WHEEL_STEP;
        let to = (self.scroll + by).clamp(0.0, self.max_scroll());
        let _ = gfx;
        if (to - self.scroll).abs() > 0.1 {
            self.scroll = to;
            self.select(None)?;
            self.apply_scroll()?;
        }
        Ok(())
    }

    /// The app under a window point.
    pub fn app_at(&self, x: i32, y: i32) -> Option<StartApp> {
        match self.hit(x, y) {
            Some(Hit::App(k)) => Some(self.shown[k].clone()),
            _ => None,
        }
    }

    /// The file or folder found at a window point.
    pub fn file_at(&self, x: i32, y: i32) -> Option<FoundFile> {
        match self.hit(x, y) {
            Some(Hit::File(i)) => self.files.get(i).cloned(),
            _ => None,
        }
    }

    /// What a click at a window point does.
    pub fn click(&self, x: i32, y: i32) -> Action {
        match self.hit(x, y) {
            Some(Hit::App(k)) => Action::Launch(self.shown[k].clone()),
            Some(Hit::File(i)) => Action::Open(self.files[i].clone()),
            Some(Hit::Settings) => Action::Settings,
            Some(Hit::Power) => Action::Power(self.power_anchor()),
            None => Action::None,
        }
    }

    /// The power button's top middle, on screen.
    fn power_anchor(&self) -> POINT {
        let mut r = RECT::default();
        unsafe {
            let _ = GetWindowRect(self.hwnd, &mut r);
        }
        let (x, y, w, _) = Self::power_box();
        POINT {
            x: r.left + (self.m + (x + w / 2.0) * self.s) as i32,
            y: r.top + (self.m + y * self.s) as i32,
        }
    }

    /// A typed character goes to the search.
    pub fn on_char(&mut self, gfx: &Gfx, unit: u16) -> Result<()> {
        if self.search.character(unit) { self.searched(gfx) } else { Ok(()) }
    }

    /// Whether a window point is on the search capsule.
    pub fn on_field(&self, x: i32, y: i32) -> bool {
        let (x, y) = ((x as f32 - self.m) / self.s, (y as f32 - self.m) / self.s);
        (PAD..panel_w() - PAD).contains(&x) && (PAD..PAD + SEARCH_H).contains(&y)
    }

    /// A press on the search capsule, or the pointer dragged from there:
    /// the caret goes under it, the selection follows.
    pub fn place_caret(&mut self, gfx: &Gfx, x: i32, extend: bool) -> Result<()> {
        let x = (x as f32 - self.m) / self.s - SEARCH_X;
        self.in_grid = false;
        self.search.dragging = true;
        self.search.place(gfx, &self.search_format, SEARCH_H, x, extend)?;
        self.draw_base(gfx)
    }

    /// A panel point (DIPs) in window pixels.
    #[cfg(debug_assertions)]
    pub fn window_point(&self, (x, y): (f32, f32)) -> (i32, i32) {
        ((x * self.s + self.m) as i32, (y * self.s + self.m) as i32)
    }

    pub fn selecting(&self) -> bool {
        self.search.dragging
    }

    /// The pointer let go of the search. True if it held it.
    pub fn end_selecting(&mut self) -> bool {
        std::mem::take(&mut self.search.dragging)
    }

    fn searched(&mut self, gfx: &Gfx) -> Result<()> {
        // The files found still matching stay until the search's own come.
        self.in_grid = false;
        let query = self.query().to_owned();
        self.files.retain(|f| !query.trim().is_empty() && rank(&f.name, &query).is_some());
        self.arranged();
        self.scroll = 0.0;
        self.selected = None;
        let first = if query.is_empty() {
            None
        } else if !self.shown.is_empty() {
            Some(Hit::App(0))
        } else if !self.files.is_empty() {
            Some(Hit::File(0))
        } else {
            None
        };
        self.highlight.SetOpacity(0.0)?;
        self.cell_highlight.SetOpacity(0.0)?;
        self.draw(gfx)?;
        self.select(first)
    }

    /// Moves the selection by `by` apps (the files under them one a row),
    /// keeping it in sight (with its section's title if it starts one).
    fn step(&mut self, gfx: &Gfx, by: isize) -> Result<()> {
        let (n, f) = (self.shown.len() as isize, self.files.len() as isize);
        if n + f == 0 {
            return Ok(());
        }
        let now = match self.selected {
            Some(Hit::App(i)) => i as isize,
            Some(Hit::File(i)) => n + i as isize,
            _ => -by.signum(),
        };
        let to = if now >= n {
            // Among the files, a row a step (four for a page).
            now + by.signum() * if by.abs() >= (COLS * 4) as isize { 4 } else { 1 }
        } else if now + by >= n && f > 0 {
            n
        } else {
            now + by
        };
        let to = to.clamp(0, n + f - 1);
        let (hit, row, height) = if to >= n {
            let i = (to - n) as usize;
            (Hit::File(i), self.rows.iter().position(|r| *r == Row::File(i)), FILE_H)
        } else {
            (Hit::App(to as usize), self.row_of(to as usize), CELL_H)
        };
        if let Some(row) = row {
            let tops = self.tops();
            // Its row whole in sight, with the titles just above it.
            let mut first = row;
            while first > 0 && !matches!(self.rows[first - 1], Row::Cells(_) | Row::File(_)) {
                first -= 1;
            }
            let (top, bottom) = (tops[first], tops[row] + height);
            let mut scroll = self.scroll;
            if tops[row] < scroll {
                scroll = top;
            } else if bottom > scroll + LIST_H {
                scroll = bottom - LIST_H;
            }
            let scroll = scroll.clamp(0.0, self.max_scroll());
            if (scroll - self.scroll).abs() > 0.1 {
                let _ = gfx;
                self.scroll = scroll;
                self.apply_scroll()?;
            }
        }
        self.select(Some(hit))
    }

    pub fn on_key(&mut self, gfx: &Gfx, vk: VIRTUAL_KEY, ctrl: bool, shift: bool) -> Result<Action> {
        let n = self.shown.len();
        if edits(vk, ctrl || shift, !self.query().is_empty(), self.in_grid) {
            match self.search.key(self.hwnd, vk.0, ctrl, shift) {
                Edit::Ignored => {}
                Edit::Moved => {
                    self.in_grid = false;
                    self.draw_base(gfx)?;
                }
                Edit::Text => self.searched(gfx)?,
            }
            return Ok(Action::None);
        }
        self.in_grid = !matches!(vk, VK_ESCAPE | VK_RETURN);
        match vk {
            VK_ESCAPE if !self.query().is_empty() => {
                self.search.clear();
                self.searched(gfx)?;
            }
            VK_ESCAPE => return Ok(Action::Close),
            VK_RETURN => {
                return Ok(match self.selected {
                    Some(Hit::App(k)) => Action::Launch(self.shown[k].clone()),
                    Some(Hit::File(i)) => Action::Open(self.files[i].clone()),
                    Some(Hit::Settings) => Action::Settings,
                    Some(Hit::Power) => Action::Power(self.power_anchor()),
                    None if !self.query().is_empty() && n > 0 => {
                        Action::Launch(self.shown[0].clone())
                    }
                    None => Action::None,
                });
            }
            VK_TAB if shift => self.step(gfx, -1)?,
            VK_LEFT => self.step(gfx, -1)?,
            VK_RIGHT | VK_TAB => self.step(gfx, 1)?,
            VK_UP => self.step(gfx, -(COLS as isize))?,
            VK_DOWN => self.step(gfx, COLS as isize)?,
            VK_PRIOR => self.step(gfx, -((COLS * 4) as isize))?,
            VK_NEXT => self.step(gfx, (COLS * 4) as isize)?,
            _ => {}
        }
        Ok(Action::None)
    }

    /// Draws the panel and its list.
    fn draw(&mut self, gfx: &Gfx) -> Result<()> {
        self.draw_base(gfx)?;
        self.draw_list(gfx)
    }

    /// The search capsule, a note over an empty list, the bottom row.
    fn draw_base(&mut self, gfx: &Gfx) -> Result<()> {
        let (w, s) = (panel_w(), self.s);
        let text = self.text;
        let soft = text.with_alpha(0.6);
        let t = |k| self.lang.t(k);
        let glyph = |g: char| gfx.layout(&g.to_string(), &self.glyph_format, BUTTON_H);
        let search_glyph = glyph('\u{E721}')?;
        let settings_glyph = glyph('\u{E713}')?;
        let power_glyph = glyph('\u{E7E8}')?;
        let settings_label = gfx.layout(t("settings"), &self.label_format, BUTTON_H)?;
        let field = (SEARCH_X, PAD, w - PAD - 16.0 - SEARCH_X, SEARCH_H);
        let typed = if self.query().is_empty() {
            None
        } else {
            Some(self.search.line(gfx, &self.search_format, field.2, SEARCH_H)?)
        };
        let placeholder = gfx.layout(t("search"), &self.search_format, SEARCH_H)?;
        let note = if self.apps.is_empty() && self.pinned.is_empty() {
            Some(t("loading"))
        } else if self.shown.is_empty() && self.files.is_empty() {
            Some(t("no_results"))
        } else {
            None
        };
        let note = note
            .map(|n| centred(gfx, n, &self.search_format, w - 2.0 * PAD, CELL_H))
            .transpose()?;
        gfx.draw(&self.surface, s, |ctx| {
            // The search capsule.
            gfx::fill_rounded(
                ctx,
                gfx::rect(PAD, PAD, w - 2.0 * PAD, SEARCH_H),
                SEARCH_H / 2.0,
                Color::rgba(255, 255, 255, 22),
            )?;
            gfx::draw_text(ctx, &search_glyph, PAD + 12.0, PAD + (SEARCH_H - BUTTON_H) / 2.0, soft)?;
            let text_x = SEARCH_X;
            match &typed {
                // The caret is still: no blinking redraws.
                Some(line) => line.draw(ctx, field, SEARCH_H - 16.0, text)?,
                None => {
                    gfx::fill_rounded(
                        ctx,
                        gfx::rect(text_x - 1.0, PAD + 9.0, 1.5, SEARCH_H - 18.0),
                        0.75,
                        text,
                    )?;
                    gfx::draw_text(ctx, &placeholder, text_x + 4.0, PAD, soft)?;
                }
            }
            if let Some(note) = &note {
                gfx::draw_text(ctx, note, PAD, LIST_TOP + CELL_H, soft)?;
            }
            // The bottom row.
            gfx::fill_rounded(
                ctx,
                gfx::rect(PAD, FOOTER_TOP, w - 2.0 * PAD, 1.0),
                0.5,
                Color::rgba(255, 255, 255, 26),
            )?;
            let (sx, sy, _, _) = Self::settings_box();
            gfx::draw_text(ctx, &settings_glyph, sx + 10.0, sy, soft)?;
            gfx::draw_text(ctx, &settings_label, sx + 36.0, sy, text)?;
            let (px, py, pw, _) = Self::power_box();
            gfx::draw_text(ctx, &power_glyph, px + (pw - power_glyph.width) / 2.0, py, text)?;
            Ok(())
        })
    }

    /// The whole list, once, on its tall surface (at most 16 000 pixels:
    /// the GPU's limit, some 170 rows at 125 %).
    fn draw_list(&mut self, gfx: &Gfx) -> Result<()> {
        let (w, s) = (panel_w(), self.s);
        let text = self.text;
        let soft = text.with_alpha(0.6);
        let total: f32 = self.rows.iter().map(Row::height).sum();
        let height = (total * s).ceil().clamp(1.0, 16_000.0);
        let size_now = self.list_surface.as_ref().and_then(|l| l.Size().ok());
        if size_now.is_none_or(|sz| (sz.Height - height).abs() > 0.5) {
            let surface = gfx.surface(w * s, height)?;
            self.list.SetBrush(&gfx.compositor.CreateSurfaceBrushWithSurface(&surface)?)?;
            self.list.SetSize(v2((w * s).ceil(), height))?;
            self.list_surface = Some(surface);
        }
        let tops = self.tops();
        let mut titles: Vec<(f32, TextBlock)> = Vec::new();
        type Cell<'a> = ((f32, f32), TextBlock, Option<&'a IconImage>);
        let mut cells: Vec<Cell> = Vec::new();
        type FileRow<'a> = (f32, TextBlock, TextBlock, Option<&'a IconImage>, bool);
        let mut files: Vec<FileRow> = Vec::new();
        let line_w = w - 2.0 * PAD - (FILE_ICON + 26.0);
        for (r, row) in self.rows.iter().enumerate() {
            let top = tops[r];
            if top * s > height {
                break;
            }
            match row {
                Row::Header(title) => titles.push((top, gfx.layout(title, &self.header_format, HEADER_H)?)),
                Row::Letter(letter) => titles.push((top, gfx.layout(letter, &self.header_format, LETTER_H)?)),
                Row::Cells(range) => {
                    for k in range.clone() {
                        let app = &self.shown[k];
                        let label = centred(gfx, &app.name, &self.label_format, CELL_W - 10.0, 20.0)?;
                        let x = PAD + (k - range.start) as f32 * CELL_W;
                        cells.push(((x, top), label, self.icons.get(&app.icon)));
                    }
                }
                Row::File(i) => {
                    let f = &self.files[*i];
                    let name = leading(gfx, &f.name, &self.file_format, line_w, 18.0)?;
                    let folder = leading(gfx, &f.folder, &self.label_format, line_w, 16.0)?;
                    files.push((top, name, folder, self.icons.get(&f.path), f.dir));
                }
            }
        }
        let Some(surface) = &self.list_surface else {
            return Ok(());
        };
        gfx.draw(surface, s, |ctx| {
            for (y, title) in &titles {
                gfx::draw_text(ctx, title, PAD + 8.0, *y + 2.0, soft)?;
            }
            for ((x, y), label, icon) in &cells {
                let r = gfx::rect(x + (CELL_W - ICON) / 2.0, y + 10.0, ICON, ICON);
                match icon {
                    Some(icon) => unsafe {
                        ctx.DrawBitmap(
                            &icon.bitmap,
                            Some(&r),
                            1.0,
                            D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                            Some(&icon.src),
                            None,
                        );
                    },
                    None => gfx::fill_rounded(ctx, r, 10.0, Color::rgba(255, 255, 255, 18))?,
                }
                gfx::draw_text(ctx, label, x + 5.0, y + 10.0 + ICON + 8.0, text)?;
            }
            // Found files: icon, name, and the folder they are in.
            for (y, name, folder, icon, _) in &files {
                let r = gfx::rect(PAD + 10.0, y + (FILE_H - FILE_ICON) / 2.0, FILE_ICON, FILE_ICON);
                match icon {
                    Some(icon) => unsafe {
                        ctx.DrawBitmap(
                            &icon.bitmap,
                            Some(&r),
                            1.0,
                            D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                            Some(&icon.src),
                            None,
                        );
                    },
                    None => gfx::fill_rounded(ctx, r, 6.0, Color::rgba(255, 255, 255, 18))?,
                }
                let x = PAD + 10.0 + FILE_ICON + 12.0;
                gfx::draw_text(ctx, name, x, y + 5.0, text)?;
                gfx::draw_text(ctx, folder, x, y + 23.0, soft)?;
            }
            Ok(())
        })?;
        self.apply_scroll()
    }

    /// Takes the focus back (its power menu closed).
    pub fn refocus(&self) {
        unsafe {
            take_focus(self.hwnd);
        }
    }

    /// Fades out and stops taking input; destroy the window once it ends.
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
        shrink.InsertKeyFrameWithEasingFunction(
            1.0,
            windows_numerics::Vector3 {
                X: 0.9,
                Y: 0.9,
                Z: 1.0,
            },
            &ease,
        )?;
        shrink.SetDuration(span(CLOSE_MS))?;
        self.root.StartAnimation(h!("Scale"), &shrink)
    }

    pub fn destroy(&self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

/// Whether a key goes to the search rather than moves among the apps or
/// acts on one. Left and Right follow the text until Up, Down or Tab goes
/// to the apps; with Ctrl or Shift they are always the text's.
fn edits(vk: VIRTUAL_KEY, modified: bool, typed: bool, in_grid: bool) -> bool {
    match vk {
        VK_LEFT | VK_RIGHT => typed && (modified || !in_grid),
        VK_UP | VK_DOWN | VK_PRIOR | VK_NEXT | VK_TAB | VK_RETURN | VK_ESCAPE => false,
        _ => true,
    }
}

/// The section titles: pinned, recent, all apps.
fn titles(lang: Lang) -> [&'static str; 3] {
    [lang.t("pinned"), lang.t("recent_apps"), lang.t("all_apps")]
}

/// The content's strips (DIPs from the panel's top): the search, the list
/// in equal parts, the bottom row.
fn strips() -> Vec<(f32, f32)> {
    let mut out = vec![(0.0, LIST_TOP)];
    let parts = STRIPS - 2;
    let h = LIST_H / parts as f32;
    for k in 0..parts {
        out.push((LIST_TOP + k as f32 * h, LIST_TOP + (k + 1) as f32 * h));
    }
    out.push((LIST_TOP + LIST_H, panel_h()));
    out
}

fn span(ms: i64) -> windows::Foundation::TimeSpan {
    Motion::Start.span(ms)
}

/// One line of `text` centred in `w`, cut with an ellipsis.
pub(crate) fn centred(gfx: &Gfx, text: &str, format: &IDWriteTextFormat, w: f32, h: f32) -> Result<TextBlock> {
    unsafe {
        let layout = gfx
            .dwrite
            .CreateTextLayout(&gfx::wide(text), format, w.max(1.0), h)?;
        layout.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
        layout.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        layout.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        let sign = gfx.dwrite.CreateEllipsisTrimmingSign(format)?;
        let trimming = DWRITE_TRIMMING {
            granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
            delimiter: 0,
            delimiterCount: 0,
        };
        layout.SetTrimming(&trimming, &sign)?;
        Ok(TextBlock { layout, width: w })
    }
}

/// One line of `text` from the left in `w`, cut with an ellipsis.
pub(crate) fn leading(gfx: &Gfx, text: &str, format: &IDWriteTextFormat, w: f32, h: f32) -> Result<TextBlock> {
    unsafe {
        let layout = gfx
            .dwrite
            .CreateTextLayout(&gfx::wide(text), format, w.max(1.0), h)?;
        layout.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)?;
        layout.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        let sign = gfx.dwrite.CreateEllipsisTrimmingSign(format)?;
        let trimming = DWRITE_TRIMMING {
            granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
            delimiter: 0,
            delimiterCount: 0,
        };
        layout.SetTrimming(&trimming, &sign)?;
        Ok(TextBlock { layout, width: w })
    }
}

/// Brings `hwnd` to the front with the keyboard focus. Opened by the
/// Windows key, Taskless has had no input of its own: Windows refuses
/// the foreground then, unless an input of ours comes first (an
/// unassigned key, which nothing acts on).
unsafe fn take_focus(hwnd: HWND) {
    unsafe {
        let _ = SetForegroundWindow(hwnd);
        if GetForegroundWindow() != hwnd {
            crate::shell::winkey::nudge();
            let _ = SetForegroundWindow(hwnd);
        }
        let _ = SetFocus(Some(hwnd));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str) -> StartApp {
        StartApp {
            name: name.into(),
            target: format!("shell:AppsFolder\\{name}"),
            icon: String::new(),
        }
    }

    #[test]
    fn search_folds_case_and_accents() {
        assert_eq!(rank("Éditeur du Registre", "edit"), Some(0));
        assert_eq!(rank("Paramètres", "PARAME"), Some(0));
        assert_eq!(rank("Visual Studio Code", "code"), Some(1));
        assert_eq!(rank("Notepad++", "pad"), Some(2));
        assert_eq!(rank("Steam", "opera"), None);
        assert_eq!(rank("Steam", "  "), Some(0));
    }

    #[test]
    fn arrows_edit_the_search_until_they_go_to_the_apps() {
        for key in [VK_LEFT, VK_RIGHT] {
            assert!(edits(key, false, true, false));
            assert!(!edits(key, false, true, true));
            // Selecting text or jumping a word, wherever the arrows were.
            assert!(edits(key, true, true, true));
            // Nothing typed: straight to the apps.
            assert!(!edits(key, false, false, false));
        }
        for key in [VK_HOME, VK_END, VK_BACK, VK_DELETE, VK_A] {
            assert!(edits(key, true, true, true));
        }
        for key in [VK_UP, VK_DOWN, VK_TAB, VK_RETURN, VK_ESCAPE] {
            assert!(!edits(key, false, true, false));
        }
    }

    #[test]
    fn best_matches_come_first_then_by_name() {
        let apps = vec![
            app("Google Chrome"),
            app("Microsoft Edge"),
            app("Opera GX"),
            app("Visual Studio Code"),
        ];
        let found: Vec<&str> = matches(&apps, "o")
            .into_iter()
            .map(|i| apps[i].name.as_str())
            .collect();
        // "Opera" starts with it; the others only contain it, by name.
        assert_eq!(
            found,
            ["Opera GX", "Google Chrome", "Microsoft Edge", "Visual Studio Code"]
        );
        assert_eq!(matches(&apps, "").len(), 4);
    }

    #[test]
    fn pinned_apps_come_first_under_their_title() {
        let pinned = vec![app("Opera GX"), app("Steam")];
        let apps: Vec<StartApp> = (0..7).map(|i| app(&format!("App {i}"))).collect();
        let recent = vec![app("Discord")];
        let (shown, rows) = arrange(&pinned, &recent, &apps, "", ["P", "R", "A"]);
        assert_eq!(shown.len(), 10);
        assert_eq!(shown[0].name, "Opera GX");
        assert_eq!(shown[2].name, "Discord");
        let h = |t: &str| Row::Header(t.into());
        assert_eq!(
            rows,
            [
                h("P"),
                Row::Cells(0..2),
                h("R"),
                Row::Cells(2..3),
                h("A"),
                Row::Letter("A".into()),
                Row::Cells(3..8),
                Row::Cells(8..10)
            ]
        );
        // No pinned app: no empty title.
        let (_, rows) = arrange(&[], &recent, &apps, "", ["P", "R", "A"]);
        assert_eq!(rows[0], h("R"));
    }

    #[test]
    fn a_program_is_found_as_all_apps_lists_it() {
        let mut steam_game = app("Skyport Flight Simulator");
        steam_game.target = "shell:AppsFolder\\steam://rungameid/123456".into();
        let mut steam = app("Steam");
        steam.target = "shell:AppsFolder\\{7C5A40EF}\\Steam\\steam.exe".into();
        let apps = vec![steam.clone(), steam_game.clone()];
        let game = r"C:\Program Files (x86)\Steam\steamapps\common\Skyport\skyport64.exe";
        assert_eq!(same_in_list(game, &apps), Some(steam_game));
        assert_eq!(same_in_list(r"C:\Program Files (x86)\Steam\steam.exe", &apps), Some(steam));
        assert_eq!(same_in_list(r"C:\Tools\abc.exe", &apps), None);
        assert_eq!(same_in_list("shell:AppsFolder\\X!App", &apps), None);
    }

    #[test]
    fn all_apps_are_filed_by_first_character() {
        let apps = vec![app("7 Days to Die"), app("Audacity"), app("Éditeur"), app("Edge")];
        let (_, rows) = arrange(&[], &[], &apps, "", ["P", "R", "A"]);
        assert_eq!(
            rows,
            [
                Row::Header("A".into()),
                Row::Letter("#".into()),
                Row::Cells(0..1),
                Row::Letter("A".into()),
                Row::Cells(1..2),
                Row::Letter("E".into()),
                Row::Cells(2..4)
            ]
        );
    }

    #[test]
    fn searching_shows_one_grid_without_titles_or_twins() {
        let pinned = vec![app("Steam")];
        let apps = vec![app("Steam"), app("Stellaris"), app("Opera GX")];
        let (shown, rows) = arrange(&pinned, &[app("Stellaris")], &apps, "ste", ["P", "R", "A"]);
        let names: Vec<&str> = shown.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["Steam", "Stellaris"]);
        assert_eq!(rows, [Row::Cells(0..2)]);
    }
}
