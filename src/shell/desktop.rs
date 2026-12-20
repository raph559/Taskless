//! Keeps the desktop's icons where the user put them.
//!
//! Explorer saves one arrangement of the icons per grid (columns and rows
//! of each screen). Reserving or giving back a strip changes the grid, and
//! so does a game's resolution: Explorer then brings up whatever it last
//! saved for that size, possibly years old, with icons on other screens.
//!
//! A thread of its own (the calls go to Explorer's process) remembers each
//! icon's cell, from before Taskless reserves anything. Once the work
//! areas have settled, the icons that left their cell are put back, also
//! when Taskless quits. What the user moves meanwhile is remembered as
//! they leave the desktop.

use crate::win;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::Common::{ITEMIDLIST, STRRET};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

/// Explorer lays its icons out a moment after the work areas change, and
/// several changes come together.
const SETTLE: Duration = Duration::from_millis(900);
/// Between putting icons back and checking that they stayed.
const CONFIRM: Duration = Duration::from_millis(700);
const TRIES: u32 = 3;

/// An icon by its name in the desktop folder (a file name, or `::{CLSID}`
/// for the Recycle Bin and its like), and its place in the view.
#[derive(Clone, Debug, PartialEq)]
struct Icon {
    name: String,
    at: POINT,
}

/// A screen, as the icons' arrangement depends on it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Screen {
    name: String,
    /// Left, top, right, bottom.
    rect: [i32; 4],
    scale: f32,
}

/// An icon's place on a screen's grid.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Cell {
    name: String,
    screen: usize,
    column: i32,
    row: i32,
    /// Its place within the cell, in pixels.
    within: [i32; 2],
}

/// The icons' places for one arrangement of the screens.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Layout {
    screens: Vec<Screen>,
    cells: Vec<Cell>,
}

/// What a run leaves behind if it does not end by quitting.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    /// What Explorer showed when Taskless started.
    found: Layout,
    /// Where the icons belong since.
    last: Layout,
}

/// The grid Explorer lays icons out on now.
#[derive(Clone, Debug)]
struct Grid {
    screens: Vec<Screen>,
    works: Vec<RECT>,
    /// The view's origin: the virtual screen's corner.
    origin: POINT,
    /// The cells' size at 100 %.
    cell: (f32, f32),
}

impl Grid {
    fn cell(&self, screen: usize) -> (i32, i32) {
        let s = self.screens[screen].scale;
        (((self.cell.0 * s + 0.01) as i32).max(1), ((self.cell.1 * s + 0.01) as i32).max(1))
    }

    /// Whole columns and rows of a screen. Explorer keeps no icon on a row
    /// cut by the work area's end.
    fn size(&self, screen: usize) -> (i32, i32) {
        let (w, h) = self.cell(screen);
        let r = self.works[screen];
        (((r.right - r.left) / w).max(1), ((r.bottom - r.top) / h).max(1))
    }

    fn cell_of(&self, icon: &Icon) -> Option<Cell> {
        let (x, y) = (icon.at.x + self.origin.x, icon.at.y + self.origin.y);
        let screen = self
            .screens
            .iter()
            .position(|s| (s.rect[0]..s.rect[2]).contains(&x) && (s.rect[1]..s.rect[3]).contains(&y))?;
        let (w, h) = self.cell(screen);
        let (x, y) = (x - self.works[screen].left, y - self.works[screen].top);
        Some(Cell {
            name: icon.name.clone(),
            screen,
            column: x.div_euclid(w),
            row: y.div_euclid(h),
            within: [x.rem_euclid(w), y.rem_euclid(h)],
        })
    }

    fn point_of(&self, c: &Cell) -> POINT {
        let (w, h) = self.cell(c.screen);
        let r = self.works[c.screen];
        POINT {
            x: r.left - self.origin.x + c.column * w + c.within[0],
            y: r.top - self.origin.y + c.row * h + c.within[1],
        }
    }

    /// Where `cells` go on this grid. One that fell off it (fewer rows
    /// than it had) takes the nearest free cell.
    fn places(&self, cells: &[Cell]) -> Vec<Icon> {
        let fits = |c: &Cell| {
            let (columns, rows) = self.size(c.screen);
            c.column < columns && c.row < rows
        };
        let mut taken: Vec<(usize, i32, i32)> =
            cells.iter().filter(|c| fits(c)).map(|c| (c.screen, c.column, c.row)).collect();
        cells
            .iter()
            .map(|c| {
                let mut c = c.clone();
                if !fits(&c) {
                    let (columns, rows) = self.size(c.screen);
                    let free = (0..columns)
                        .flat_map(|x| (0..rows).map(move |y| (x, y)))
                        .filter(|&(x, y)| !taken.contains(&(c.screen, x, y)))
                        .min_by_key(|&(x, y)| ((x - c.column).pow(2) + (y - c.row).pow(2), x, y));
                    if let Some((x, y)) = free {
                        (c.column, c.row) = (x, y);
                        taken.push((c.screen, x, y));
                    }
                }
                Icon { name: c.name.clone(), at: self.point_of(&c) }
            })
            .collect()
    }

    /// Whether two places are the same one, to a few pixels: the grid's
    /// cells stretch a little with the work area.
    fn same(&self, a: POINT, b: POINT) -> bool {
        (a.x - b.x).abs() as f32 <= self.cell.0 / 3.0 && (a.y - b.y).abs() as f32 <= self.cell.1 / 3.0
    }

    /// Whether an icon at `at` is where `cell` has it: there, or where it
    /// makes room (`place`).
    fn holds(&self, cell: &Cell, place: &Icon, at: POINT) -> bool {
        self.same(place.at, at) || self.same(self.point_of(cell), at)
    }

    /// The icons of `shown` that are not where `cells` has them, where
    /// they go.
    fn astray(&self, cells: &[Cell], shown: &[Icon]) -> Vec<Icon> {
        let places = self.places(cells);
        cells
            .iter()
            .zip(places)
            .filter(|(c, place)| shown.iter().any(|i| i.name == c.name && !self.holds(c, place, i.at)))
            .map(|(_, place)| place)
            .collect()
    }

    /// `cells`, brought up to date with what is shown: icons moved, added
    /// and removed. One that only made room on a smaller grid keeps the
    /// cell it came from.
    fn updated(&self, cells: &[Cell], shown: &[Icon]) -> Vec<Cell> {
        let places = self.places(cells);
        shown
            .iter()
            .filter_map(|icon| {
                let kept = cells
                    .iter()
                    .zip(&places)
                    .find(|(c, p)| c.name == icon.name && self.holds(c, p, icon.at))
                    .map(|(c, _)| c.clone());
                kept.or_else(|| self.cell_of(icon))
            })
            .collect()
    }
}

/// Explorer's view of the desktop, in its process.
fn view() -> Result<IFolderView2> {
    unsafe {
        let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL)?;
        let mut hwnd = 0;
        let desktop = windows.FindWindowSW(
            &VARIANT::from(CSIDL_DESKTOP as i32),
            &VARIANT::default(),
            SWC_DESKTOP,
            &mut hwnd,
            SWFO_NEEDDISPATCH,
        )?;
        let browser: IShellBrowser = desktop.cast::<IServiceProvider>()?.QueryService(&SID_STopLevelBrowser)?;
        browser.QueryActiveShellView()?.cast()
    }
}

struct Pidl(*mut ITEMIDLIST);

impl Drop for Pidl {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(Some(self.0 as _)) };
    }
}

fn items(view: &IFolderView2) -> Result<Vec<Held>> {
    unsafe {
        let folder: IShellFolder = view.GetFolder()?;
        let mut out = Vec::new();
        for i in 0..view.ItemCount(SVGIO_ALLVIEW)? {
            let Ok(pidl) = view.Item(i).map(Pidl) else { continue };
            let Ok(at) = view.GetItemPosition(pidl.0) else { continue };
            let mut name = STRRET::default();
            let kind = SHGDNF(SHGDN_INFOLDER.0 | SHGDN_FORPARSING.0);
            if folder.GetDisplayNameOf(pidl.0, kind, &mut name).is_err() {
                continue;
            }
            let mut text = PWSTR::null();
            if StrRetToStrW(&mut name, Some(pidl.0), &mut text).is_err() {
                continue;
            }
            let name = text.to_string().unwrap_or_default();
            CoTaskMemFree(Some(text.0 as _));
            out.push((pidl, Icon { name, at }));
        }
        Ok(out)
    }
}

/// An icon with the shell's name for it, to move it by.
type Held = (Pidl, Icon);

/// The grid and the icons on it. None when Explorer arranges them itself.
fn read(view: &IFolderView2) -> Result<Option<(Grid, Vec<Held>)>> {
    unsafe {
        if view.GetCurrentFolderFlags()? & FWF_AUTOARRANGE.0 as u32 != 0 {
            return Ok(None);
        }
        let monitors = win::monitors();
        let main = monitors.iter().find(|m| m.primary).ok_or_else(|| Error::from(E_FAIL))?;
        let mut spacing = POINT::default();
        view.GetSpacing(&mut spacing)?;
        let grid = Grid {
            screens: monitors
                .iter()
                .map(|m| Screen {
                    name: m.name.clone(),
                    rect: [m.rect.left, m.rect.top, m.rect.right, m.rect.bottom],
                    scale: m.scale,
                })
                .collect(),
            works: monitors.iter().map(|m| m.work).collect(),
            origin: POINT {
                x: GetSystemMetrics(SM_XVIRTUALSCREEN),
                y: GetSystemMetrics(SM_YVIRTUALSCREEN),
            },
            cell: (spacing.x as f32 / main.scale, spacing.y as f32 / main.scale),
        };
        Ok(Some((grid, items(view)?)))
    }
}

/// Puts icons at `targets`, in one call.
fn place(view: &IFolderView2, held: &[Held], targets: &[Icon]) -> Result<()> {
    let mut pidls: Vec<*const ITEMIDLIST> = Vec::new();
    let mut points = Vec::new();
    for t in targets {
        if let Some((pidl, _)) = held.iter().find(|(_, i)| i.name == t.name) {
            pidls.push(pidl.0);
            points.push(t.at);
        }
    }
    if pidls.is_empty() {
        return Ok(());
    }
    unsafe {
        view.SelectAndPositionItems(
            pidls.len() as u32,
            pidls.as_ptr(),
            Some(points.as_ptr()),
            SVSI_POSITIONITEM.0 as u32,
        )
    }
}

fn saved_path() -> PathBuf {
    // A test run beside Taskless keeps its own.
    #[cfg(debug_assertions)]
    if std::env::var_os("TASKLESS_SHOT_STRIP").is_some() {
        return std::env::temp_dir().join("taskless-desktop-test.toml");
    }
    crate::config::state_dir().join("desktop.toml")
}

enum Ask {
    /// The user may have moved icons.
    Remember(Option<mpsc::Sender<()>>),
    /// The work areas changed.
    Check,
    /// Taskless is quitting: one last check, then the thread ends.
    HandBack,
}

pub struct Desktop {
    asks: mpsc::Sender<Ask>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Desktop {
    /// Reads where the icons are: call it before reserving any space.
    /// Waits for that, but not for an Explorer that does not answer.
    pub fn start() -> Self {
        let (asks, inbox) = mpsc::channel();
        let (ready, read) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("desktop icons".into())
            .spawn(move || {
                unsafe {
                    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                }
                let mut keeper = Keeper::new(saved_path());
                if let Err(e) = keeper.begin() {
                    crate::log!("desktop: icons not read ({e})");
                }
                let _ = ready.send(());
                keeper.follow(inbox);
            })
            .ok();
        let begun = Instant::now();
        if read.recv_timeout(Duration::from_millis(800)).is_err() {
            crate::log!("desktop: Explorer did not answer within {} ms", begun.elapsed().as_millis());
        }
        Self { asks, thread }
    }

    /// The user leaves the desktop, where they may have moved icons.
    pub fn remember(&self) {
        let _ = self.asks.send(Ask::Remember(None));
    }

    /// The same, done by the time it returns: the strips are about to go.
    pub fn remember_now(&self) {
        let (done, wait) = mpsc::channel();
        let _ = self.asks.send(Ask::Remember(Some(done)));
        let _ = wait.recv_timeout(Duration::from_millis(500));
    }

    pub fn check(&self) {
        let _ = self.asks.send(Ask::Check);
    }

    /// Puts the icons back where they were without Taskless's strips, then
    /// ends. Returns at once.
    pub fn hand_back(&self) {
        let _ = self.asks.send(Ask::HandBack);
    }

    /// Waits for `hand_back`, a few seconds at most.
    pub fn finish(&mut self) {
        let Some(thread) = self.thread.take() else { return };
        let until = Instant::now() + Duration::from_secs(5);
        while !thread.is_finished() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

struct Keeper {
    path: PathBuf,
    found: Layout,
    /// One per arrangement of the screens, the current one last.
    known: Vec<Layout>,
}

impl Keeper {
    fn new(path: PathBuf) -> Self {
        Self { path, found: Layout::default(), known: Vec::new() }
    }

    fn begin(&mut self) -> Result<()> {
        let Some((grid, held)) = read(&view()?)? else {
            crate::log!("desktop: Explorer arranges the icons itself");
            return Ok(());
        };
        let shown: Vec<Icon> = held.into_iter().map(|(_, i)| i).collect();
        let saved = std::fs::read_to_string(&self.path).ok().and_then(|t| toml::from_str::<Saved>(&t).ok());
        let resumed = self.set_out(&grid, &shown, saved);
        crate::log!("desktop: {} icons{}", shown.len(), if resumed { ", as the last run left them" } else { "" });
        self.save();
        Ok(())
    }

    /// Where the icons belong, at the start. Normally where they are. If
    /// the last run ended without putting them back (Windows was shut
    /// down), and Explorer shows what it showed before that run, then what
    /// was moved during it is still to be applied. True in that case.
    fn set_out(&mut self, grid: &Grid, shown: &[Icon], saved: Option<Saved>) -> bool {
        let now = Layout { screens: grid.screens.clone(), cells: grid.updated(&[], shown) };
        let resumed = saved.filter(|s| {
            s.last.screens == grid.screens
                && s.found.screens == grid.screens
                && grid.astray(&s.found.cells, shown).is_empty()
        });
        let resume = resumed.is_some();
        self.found = now.clone();
        self.known.push(match resumed {
            Some(s) => {
                // Icons that came since are kept where they are.
                let mut cells = s.last.cells;
                cells.retain(|c| shown.iter().any(|i| i.name == c.name));
                for c in &now.cells {
                    if !cells.iter().any(|k| k.name == c.name) {
                        cells.push(c.clone());
                    }
                }
                Layout { cells, ..s.last }
            }
            None => now,
        });
        resume
    }

    fn save(&self) {
        let saved = Saved {
            found: self.found.clone(),
            last: self.known.last().cloned().unwrap_or_default(),
        };
        if let Ok(text) = toml::to_string(&saved) {
            let tmp = self.path.with_extension("toml.tmp");
            if std::fs::write(&tmp, text).is_ok() {
                let _ = std::fs::rename(&tmp, &self.path);
            }
        }
    }

    fn follow(&mut self, inbox: mpsc::Receiver<Ask>) {
        let mut check: Option<(Instant, u32)> = None;
        let mut ending = false;
        loop {
            let ask = match check {
                None if ending => break,
                None => inbox.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected),
                Some((at, _)) => inbox.recv_timeout(at.saturating_duration_since(Instant::now())),
            };
            match ask {
                Ok(Ask::Check) => check = Some((Instant::now() + SETTLE, 1)),
                Ok(Ask::HandBack) => {
                    check = Some((Instant::now() + SETTLE, 1));
                    ending = true;
                }
                Ok(Ask::Remember(done)) => {
                    // Not what Explorer shows while it lays them out.
                    if check.is_none()
                        && let Err(e) = self.remember()
                    {
                        crate::log!("desktop: icons not read ({e})");
                    }
                    if let Some(done) = done {
                        let _ = done.send(());
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    let tries = check.map_or(1, |c| c.1);
                    check = match self.put_back() {
                        Ok(0) => None,
                        Ok(n) if tries < TRIES => {
                            crate::log!("desktop: {n} icons put back in their place");
                            Some((Instant::now() + CONFIRM, tries + 1))
                        }
                        Ok(n) => {
                            crate::log!("desktop: {n} icons would not go back");
                            None
                        }
                        Err(e) => {
                            crate::log!("desktop: icons not checked ({e})");
                            None
                        }
                    };
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
        }
        // Handed back: nothing for the next run to make up for.
        let _ = std::fs::remove_file(&self.path);
    }

    fn remember(&mut self) -> Result<()> {
        let Some((grid, held)) = read(&view()?)? else {
            self.known.clear();
            return Ok(());
        };
        // Read across a change of resolution: neither one's.
        if win::monitors().iter().map(|m| m.rect).ne(grid.screens.iter().map(|s| RECT {
            left: s.rect[0],
            top: s.rect[1],
            right: s.rect[2],
            bottom: s.rect[3],
        })) {
            return Ok(());
        }
        let shown: Vec<Icon> = held.into_iter().map(|(_, i)| i).collect();
        let before = self.known.iter().position(|l| l.screens == grid.screens).map(|i| self.known.remove(i));
        let cells = grid.updated(before.as_ref().map_or(&[], |l| &l.cells), &shown);
        let now = Layout { screens: grid.screens, cells };
        let changed = before.as_ref() != Some(&now);
        self.known.push(now);
        // A few arrangements at most (a game's, a dock's, a projector's).
        if self.known.len() > 8 {
            self.known.remove(0);
        }
        if changed {
            self.save();
        }
        Ok(())
    }

    /// Puts back the icons that left their place. Returns how many had.
    fn put_back(&mut self) -> Result<usize> {
        let view = view()?;
        let Some((grid, held)) = read(&view)? else {
            return Ok(0);
        };
        let Some(i) = self.known.iter().position(|l| l.screens == grid.screens) else {
            return Ok(0);
        };
        let layout = self.known.remove(i);
        let shown: Vec<Icon> = held.iter().map(|(_, i)| i.clone()).collect();
        let targets = grid.astray(&layout.cells, &shown);
        self.known.push(layout);
        place(&view, &held, &targets)?;
        Ok(targets.len())
    }
}

/// What Explorer's desktop view holds, read only
/// (`taskless --desktop-report`).
pub fn report() -> Result<Vec<String>> {
    let view = view()?;
    let mut lines = Vec::new();
    unsafe {
        let mut spacing = POINT::default();
        let _ = view.GetSpacing(&mut spacing);
        let flags = view.GetCurrentFolderFlags()?;
        lines.push(format!("grid {}x{}, flags {flags:#x}", spacing.x, spacing.y));
    }
    for (_, icon) in items(&view)? {
        lines.push(format!("{:>6} {:>6}  {}", icon.at.x, icon.at.y, icon.name));
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two screens as measured: 125 % on the right, 100 % on the left,
    /// `top` pixels reserved on the left one.
    fn grid(top: i32, cell: (f32, f32)) -> Grid {
        let screen = |name: &str, rect, scale| Screen { name: name.into(), rect, scale };
        Grid {
            screens: vec![screen("1", [0, 0, 2560, 1440], 1.25), screen("2", [-1920, 270, 0, 1350], 1.0)],
            works: vec![
                RECT { left: 0, top: 38, right: 2560, bottom: 1440 },
                RECT { left: -1920, top: 270 + top, right: 0, bottom: 1350 },
            ],
            origin: POINT { x: -1920, y: 0 },
            cell,
        }
    }

    fn icon(name: &str, x: i32, y: i32) -> Icon {
        Icon { name: name.into(), at: POINT { x, y } }
    }

    /// What Explorer reported without and with 60 pixels reserved: the
    /// rows' height went from 128 to 130 (102 to 104 on the other screen).
    fn before() -> (Grid, Vec<Icon>) {
        (grid(0, (74.4, 102.4)), vec![icon("a", 13, 272), icon("b", 87, 1088), icon("c", 1789, 1088), icon("d", 1936, 168)])
    }
    fn during() -> (Grid, Vec<Icon>) {
        (grid(60, (74.4, 104.0)), vec![icon("a", 13, 332), icon("b", 87, 1164), icon("c", 1789, 1164), icon("d", 1936, 170)])
    }

    #[test]
    fn a_cell_is_the_same_whatever_is_reserved() {
        let (g0, i0) = before();
        let (g1, i1) = during();
        let cells = g0.updated(&[], &i0);
        assert_eq!(cells.iter().map(|c| (c.screen, c.column, c.row)).collect::<Vec<_>>(), [(1, 0, 0), (1, 1, 8), (1, 24, 8), (0, 0, 1)]);
        assert_eq!(g1.updated(&[], &i1), cells);
        assert_eq!(g1.places(&cells), i1);
        assert!(g1.astray(&cells, &i1).is_empty());
        assert_eq!(g0.places(&cells), i0);
    }

    #[test]
    fn scrambled_icons_go_back_and_new_ones_are_left_alone() {
        let (g0, i0) = before();
        let (g1, i1) = during();
        let cells = g0.updated(&[], &i0);
        // Explorer sent two to the other screen; a file came meanwhile.
        let mut shown = i1.clone();
        shown[0].at = POINT { x: 1936, y: 415 };
        shown[2].at = POINT { x: 4168, y: 1165 };
        shown.push(icon("new", 161, 332));
        assert_eq!(g1.astray(&cells, &shown), [i1[0].clone(), i1[2].clone()]);
    }

    #[test]
    fn icons_without_a_row_make_room_and_come_back() {
        let (g0, i0) = before();
        // 330 pixels reserved: 7 rows left, the last two icons of the left
        // screen had their row below.
        let g = grid(330, (74.4, 100.0));
        assert_eq!(g.size(1), (25, 7));
        let cells = g0.updated(&[], &i0);
        let places = g.places(&cells);
        let rows = g.size(1).1;
        for p in &places {
            let c = g.cell_of(p).unwrap();
            assert!(c.screen == 0 || c.row < rows, "{p:?}");
        }
        let mut cells_taken: Vec<_> = places.iter().map(|p| (p.at.x, p.at.y)).collect();
        cells_taken.sort();
        cells_taken.dedup();
        assert_eq!(cells_taken.len(), places.len(), "two icons in one cell");
        // An icon Explorer does keep further down is not moved for that.
        let low: Vec<Icon> = cells.iter().map(|c| Icon { name: c.name.clone(), at: g.point_of(c) }).collect();
        assert!(g.astray(&cells, &low).is_empty());
        // Remembered there, they still belong where they came from...
        assert_eq!(g.updated(&cells, &places), cells);
        assert_eq!(g0.places(&g.updated(&cells, &places)), i0);
        // ...unless the user moved one.
        let mut moved = places.clone();
        moved[1].at = g.point_of(&Cell { column: 5, row: 2, ..cells[1].clone() });
        let now = g.updated(&cells, &moved);
        assert_eq!((now[1].column, now[1].row), (5, 2));
        assert_eq!(now[2], cells[2]);
    }

    #[test]
    fn a_run_cut_short_is_made_up_for_only_if_nothing_moved_since() {
        let (g0, i0) = before();
        let found = Layout { screens: g0.screens.clone(), cells: g0.updated(&[], &i0) };
        // Moved while Taskless ran, then Windows was shut down.
        let mut last = found.clone();
        last.cells[0].column = 7;
        let saved = || Saved { found: found.clone(), last: last.clone() };
        let mut k = Keeper::new(PathBuf::new());
        assert!(k.set_out(&g0, &i0, Some(saved())));
        assert_eq!(k.known[0], last);
        // Explorer shows something else: the user arranged it since.
        let mut later = i0.clone();
        later[3].at = POINT { x: 2029, y: 40 };
        let mut k = Keeper::new(PathBuf::new());
        assert!(!k.set_out(&g0, &later, Some(saved())));
        assert_eq!(k.known[0].cells, g0.updated(&[], &later));
        // Another arrangement of the screens, or nothing saved.
        let mut g2 = g0.clone();
        g2.screens[1].scale = 1.5;
        assert!(!Keeper::new(PathBuf::new()).set_out(&g2, &i0, Some(saved())));
        assert!(!Keeper::new(PathBuf::new()).set_out(&g0, &i0, None));
        // It survives the file.
        let text = toml::to_string(&saved()).unwrap();
        assert_eq!(toml::from_str::<Saved>(&text).unwrap(), saved());
    }
}
