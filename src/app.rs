//! The application: owns the bars, the dock and the data sources, and routes
//! window messages and system events to them. Everything runs on the UI
//! thread except hardware sampling and config watching, which post messages.

use crate::config::{self, Config};
use crate::motion::Motion;
use crate::dock::{self, Dock, IconCache};
use crate::dock_model::{self, Kind};
use crate::format::{self, Lang};
use crate::gfx::Gfx;
use crate::shell::apps::{self, AppInfo, Identity};
use crate::shell::taskbar;
use crate::shell::tracker::Tracker;
use crate::state::{RecentApp, State};
use crate::topbar::{self, TopBar, Zone};
use crate::win::{self, x_lparam, y_lparam};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;
use taskless_monitor::Snapshot;
use windows::Win32::Foundation::*;
use windows::Win32::Globalization::{GetDateFormatEx, GetTimeFormatEx, TIME_FORMAT_FLAGS};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
use windows::Win32::Storage::FileSystem::{
    FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FindFirstChangeNotificationW,
    FindNextChangeNotification,
};
use windows::Win32::System::Threading::{INFINITE, WaitForSingleObject};
use windows::Win32::UI::Accessibility::HWINEVENTHOOK;

use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

mod captions;
mod connections;
mod displays;
mod placement;
mod scaling;
mod search;

pub const HOST_CLASS: PCWSTR = w!("TasklessHost");
const SURFACE_CLASS: PCWSTR = w!("TasklessSurface");
const SETTINGS_CLASS: PCWSTR = w!("TasklessSettings");
const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_APP_STATS: u32 = WM_APP + 1;
const WM_APP_CONFIG: u32 = WM_APP + 2;
const WM_APP_APPBAR: u32 = WM_APP + 3;
const WM_APP_EVENTS: u32 = WM_APP + 4;
const WM_APP_HDR: u32 = WM_APP + 5;
/// A window dragged from a bar started or ended its move loop.
const WM_APP_DRAG: u32 = WM_APP + 6;
/// The tray host sent icon changes (or went away).
const WM_APP_TRAY: u32 = WM_APP + 7;
/// A menu of the app whose tray icon was right-clicked in the grid closed.
const WM_APP_TRAY_MENU_DONE: u32 = WM_APP + 8;
/// A flight's captured frame (lParam 0) or its end (lParam 1); wParam is
/// the flight (see fly.rs).
const WM_APP_FLIGHT: u32 = WM_APP + 9;
/// `taskless --settings`: open the settings window.
pub const WM_APP_SETTINGS: u32 = WM_APP + 10;
/// The admin helper is ready (wParam 1) or could not start (0).
const WM_APP_ADMIN: u32 = WM_APP + 11;
/// A launched window kept out of sight moved (wParam: the window).
const WM_APP_LAUNCH_MOVED: u32 = WM_APP + 12;
/// A window preview's still arrived (src/peek.rs); wParam: its id.
const WM_APP_PEEK: u32 = WM_APP + 13;
/// A still for the closing copy of the window in front (wparam: its id).
const WM_APP_GHOST: u32 = WM_APP + 14;
/// A dock launch returned from the shell (see `launch_in_background`);
/// wparam: 1 if it started, lparam: a boxed `Launched`.
const WM_APP_LAUNCHED: u32 = WM_APP + 15;
/// The Windows key was pressed alone (src/shell/winkey.rs): the Start panel.
const WM_APP_START: u32 = WM_APP + 16;
/// The Start panel's list of apps came (lparam: a boxed `Vec<StartApp>`),
/// then its icons (lparam: a boxed `Vec<(String, icon::Pixels)>`; wparam 1
/// with the last).
const WM_APP_START_APPS: u32 = WM_APP + 17;
const WM_APP_START_ICONS: u32 = WM_APP + 18;
/// A left button press or release, or Alt+F4 (src/shell/winkey.rs): a
/// close may be coming.
const WM_APP_INPUT: u32 = WM_APP + 19;
/// The Alt+Tab switcher's steps, from the keyboard hook (wParam: one of
/// `winkey::SW_*`).
const WM_APP_SWITCH: u32 = WM_APP + 20;
/// A still for the switcher is there (wParam: its id).
const WM_APP_SWITCH_STILL: u32 = WM_APP + 21;
/// The chosen window's copy for its opening was taken (wParam: its id).
const WM_APP_SWITCH_COPY: u32 = WM_APP + 22;
/// Files found for the Start panel's search (lParam: a boxed `FilesFound`).
const WM_APP_START_FILES: u32 = WM_APP + 23;
/// The sound output changed (wParam: `media::OUTPUT_LEVEL` or
/// `OUTPUT_DEVICE`).
const WM_APP_OUTPUT: u32 = WM_APP + 24;
/// The media session's state changed.
const WM_APP_MEDIA: u32 = WM_APP + 25;
/// A volume key (wParam: `winkey::VOLUME_UP`, `VOLUME_DOWN`,
/// `VOLUME_MUTE`).
const WM_APP_VOLUME_KEY: u32 = WM_APP + 26;
/// The apps' sound changed (wParam: `mixer::MIXER_LEVEL` or
/// `MIXER_SESSIONS`).
const WM_APP_MIXER: u32 = WM_APP + 27;
/// The radios changed (Wi-Fi, Bluetooth).
const WM_APP_RADIOS: u32 = WM_APP + 28;
/// The screens' brightness was read.
const WM_APP_BRIGHTNESS: u32 = WM_APP + 29;
const WM_APP_NEARBY: u32 = WM_APP + 30;
/// Asynchronous GitHub release check completed.
const WM_APP_UPDATE: u32 = WM_APP + 31;

/// Follow the pressed icon by key: another window can open or close
/// during a drag, shifting the indices on every screen.
struct DockDrag {
    dock: usize,
    key: String,
    kind: Kind,
    /// Uncommitted mixed order. Neither config nor state changes until drop.
    order: Option<Vec<String>>,
    /// Where it was pressed (dock window pixels).
    start: (i32, i32),
    /// Last pointer position observed during the press/drag (dock window pixels).
    last: (i32, i32),
    dragging: bool,
    /// A pin or a recent app pulled up off the dock.
    off: bool,
    /// The dock's leave came during the drag and was held back.
    left: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DragStep {
    /// True on the move that first crosses the 8-DIP drag threshold.
    started: bool,
    /// True once dragging is active (either already active or just started).
    active: bool,
    /// True when `off` changed on this move.
    off_changed: bool,
    /// Current pull-off removal state.
    off: bool,
}

impl DockDrag {
    fn step(&mut self, x: i32, y: i32, scale: f32, off_line: f32) -> DragStep {
        self.last = (x, y);
        let mut started = false;
        if !self.dragging {
            let moved = (x - self.start.0).abs().max((y - self.start.1).abs());
            if (moved as f32) < 8.0 * scale {
                return DragStep {
                    started: false,
                    active: false,
                    off_changed: false,
                    off: false,
                };
            }
            self.dragging = true;
            started = true;
        }
        let off = self.kind != Kind::Running && (y as f32) < off_line;
        let off_changed = off != self.off;
        self.off = off;
        DragStep {
            started,
            active: true,
            off_changed,
            off,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ExternalRelease {
    FinishDrag,
    DeferToWindow,
    CancelPress,
}

fn external_release_action(dragging: bool, over_dock: bool) -> ExternalRelease {
    if dragging {
        ExternalRelease::FinishDrag
    } else if over_dock {
        ExternalRelease::DeferToWindow
    } else {
        ExternalRelease::CancelPress
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RawMouseAction {
    Move,
    Release,
    Cancel,
}

fn raw_mouse_drag_action(flags: u32, swapped_buttons: bool, primary_held: bool) -> RawMouseAction {
    let primary_up = if swapped_buttons {
        RI_MOUSE_RIGHT_BUTTON_UP
    } else {
        RI_MOUSE_LEFT_BUTTON_UP
    };
    let secondary_down = if swapped_buttons {
        RI_MOUSE_LEFT_BUTTON_DOWN
    } else {
        RI_MOUSE_RIGHT_BUTTON_DOWN
    };
    if (flags & secondary_down) != 0 {
        RawMouseAction::Cancel
    } else if (flags & primary_up) != 0 || !primary_held {
        RawMouseAction::Release
    } else {
        RawMouseAction::Move
    }
}

fn raw_key_cancels_drag(vkey: u16, flags: u16) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
    vkey == VK_ESCAPE.0 && (flags as u32 & RI_KEY_BREAK) == 0
}

fn should_leave_after_drag(held_back_leave: bool, pointer_outside_hover: bool) -> bool {
    held_back_leave || pointer_outside_hover
}

fn defer_start_destroy(drag_active: bool) -> bool {
    drag_active
}

/// What a launch that returned reports back to the UI thread.
struct Launched {
    name: String,
    key: String,
    target: String,
}
/// How long a launched app gets to show a window before another click
/// launches it again.
const LAUNCH_GRACE: Duration = Duration::from_secs(8);
const TIMER_CLOCK: usize = 1;
const TIMER_REBUILD: usize = 2;
const TIMER_CONFIG: usize = 3;
const TIMER_APPBAR: usize = 4;
const TIMER_REHIDE: usize = 5;
const TIMER_DODGE: usize = 6;
const TIMER_BAR_COLOR: usize = 7;
const TIMER_WORKAREA: usize = 8;
const TIMER_MENU_GONE: usize = 9;
/// Window previews on dock hover (src/peek.rs): the pause before they
/// open, their thumbnails once faded in, the grace to cross from the icon
/// to them, and their windows' end once faded out.
const TIMER_PEEK: usize = 40;
const TIMER_PEEK_SHOW: usize = 41;
const TIMER_PEEK_CLOSE: usize = 42;
const TIMER_PEEK_GONE: usize = 43;
/// The closing copies that have faded go; the copy of the window in
/// front is taken again.
const TIMER_GHOST_DONE: usize = 44;
const TIMER_GHOST_RETAKE: usize = 45;
/// The Start panel's closing fade is over.
const TIMER_START_GONE: usize = 46;
/// A while after start: the Start panel's apps and icons are read, so that
/// its first opening shows them at once.
const TIMER_START_PRELOAD: usize = 48;
/// The closing still shown at the close click, its window still there: it
/// hides again.
const TIMER_GHOST_EARLY: usize = 49;
/// The minimize copy shown at the minimize click, its window still there:
/// it hides again.
const TIMER_HOLD_EARLY: usize = 50;
/// Windows hidden during a launch before their app was known: known now?
const TIMER_LAUNCH_CONFIRM: usize = 51;
/// Alt+Tab held this long shows the switcher; released sooner, it only
/// switches to the previous window, as Windows does.
const TIMER_SWITCH_SHOW: usize = 61;
const SWITCH_SHOW_MS: u32 = 120;
/// The switchers fading out are destroyed.
const TIMER_SWITCH_GONE: usize = 62;
/// Debug builds, `TASKLESS_DEMO_ALTTAB=<style>[,<steps>[,front]]`: the
/// switcher opens 3 s after start in that style, steps forward, then
/// cancels (`front`: chooses the window already in front, to see the
/// opening without changing the front window; 0 steps: open 4 s).
#[cfg(debug_assertions)]
const TIMER_DEMO_ALTTAB: usize = 63;
/// The chosen window's still reached it: the window comes forward.
const TIMER_SWITCH_LAND: usize = 66;
/// Stage only: steps the carousel while the pointer rests past the centre window.
const TIMER_SWITCH_TURN: usize = 67;
/// The Start panel's search settled: its files are looked for.
const TIMER_START_FILES: usize = 68;
/// The Control Center has faded out: destroyed.
const TIMER_CONTROL_GONE: usize = 70;
/// The volume indicator goes after the last change, then is hidden.
const TIMER_OSD_HIDE: usize = 72;
const TIMER_OSD_GONE: usize = 73;
/// While the Control Center is open and something plays, its times move
/// on each second (only then: an open panel with music going).
const TIMER_CONTROL_TICK: usize = 74;
/// The Control Center's sound meters, read while it is open.
const TIMER_METERS: usize = 75;
/// A Bluetooth device asked to connect (or disconnect) that did not in
/// time; then the failure's note, shown a moment.
const TIMER_BT: usize = 76;
const TIMER_WORKAREA_SETTLED: usize = 77;
const TIMER_SCALING: usize = 78;
const TIMER_PLACEMENT: usize = 79;
/// The hardware detail panel has faded out: destroyed.
const TIMER_HARDWARE_GONE: usize = 80;
/// The clock & calendar panel has faded out: destroyed.
const TIMER_CALENDAR_GONE: usize = 81;
/// One-shot automatic update check after startup.
const TIMER_UPDATE_CHECK: usize = 82;
const UPDATE_CHECK_DELAY_MS: u32 = 10_000;
/// How long a Bluetooth device has to connect or disconnect.
const BT_ANSWER: std::time::Duration = std::time::Duration::from_secs(15);
/// How long the failure stays said in its row.
const BT_FAILED_SHOWN: std::time::Duration = std::time::Duration::from_secs(10);
/// Debug builds, `TASKLESS_DEMO_CONTROL=1`: the Control Center opens 3 s
/// after start (to see it without a click); `TASKLESS_DEMO_OSD=1`: the
/// volume indicator shows instead.
#[cfg(debug_assertions)]
const TIMER_DEMO_CONTROL: usize = 71;
const START_FILES_MS: u32 = 120;
/// Stills of the windows that have none yet are taken one at a time, this
/// often (each holds Taskless's thread a few ms), starting this long
/// after Taskless starts, and again for an open switcher.
const TIMER_SWITCH_WARM: usize = 64;
const SWITCH_WARM_MS: u32 = 40;
const TIMER_SWITCH_WARMUP: usize = 65;
const SWITCH_WARMUP_MS: u32 = 6000;
/// A new still of the window in front: at most this often, and this
/// long after its title or size last changed.
const GHOST_RETAKE_EVERY: Duration = Duration::from_millis(1000);
const GHOST_RETAKE_WAIT_MS: u32 = 400;
/// Capture the preview stills during the hover delay.
const PEEK_PAUSE_MS: u32 = 250;
const PEEK_GRACE_MS: u32 = 300;
const TIMER_DRAG: usize = 10;
const TIMER_TRAY_RAISE: usize = 11;
/// Looks again at windows that appeared after a tray right click (a menu
/// is announced before it is placed and shown).
const TIMER_TRAY_POPUP: usize = 12;
/// Looks at the full-screen windows once their moves settle.
const TIMER_FULLSCREEN_MOVED: usize = 13;
/// Turns the front window's transitions off once more, once it is
/// fully shown (set while it is being shown, it may not hold).
const TIMER_FRONT_AGAIN: usize = 16;
/// Looks again at a full-screen start announced during a flight.
const TIMER_FULLSCREEN_RETRY: usize = 17;
/// Lets the docks that came up for a flight go again.
const TIMER_RECEIVED: usize = 18;
/// A launched window has had time to draw itself: it comes out of the dock.
const TIMER_LAUNCH: usize = 19;
/// Debug builds: opens the demo flight's window from the dock.
#[cfg(debug_assertions)]
const TIMER_DEMO_OPEN: usize = 14;
#[cfg(debug_assertions)]
const TIMER_DEMO_FRONT: usize = 15;
/// Debug builds: launches the demo app as a dock click would.
#[cfg(debug_assertions)]
const TIMER_DEMO_LAUNCH: usize = 20;
/// In debug builds, `TASKLESS_DEMO_CLICKS=<app name>` launches, minimizes,
/// restores and closes the app at 3 s intervals for animation recordings.
#[cfg(debug_assertions)]
const TIMER_DEMO_CLICKS: usize = 21;
/// Debug builds, `TASKLESS_DEMO_START=1`: the Start panel opens 3 s after
/// start without taking the focus (posted keys and moves drive it).
#[cfg(debug_assertions)]
const TIMER_DEMO_START: usize = 47;

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    /// Window events not yet applied. Shell calls made while handling one
    /// event (icons, app names) pump messages, so the next event can arrive
    /// while the app is busy: it waits here instead of being lost.
    static PENDING: RefCell<std::collections::VecDeque<(u32, HWND, i32, i32)>> =
        const { RefCell::new(std::collections::VecDeque::new()) };
    static HOST: std::cell::Cell<isize> = const { std::cell::Cell::new(0) };
    /// Launched windows kept out of sight, whose moves are listened to.
    static LAUNCH_WATCHED: RefCell<Vec<isize>> = const { RefCell::new(Vec::new()) };
    static DRAIN_POSTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The last windows that showed or uncloaked, with the event's time
    /// (tick count): how long a launched window was in sight before
    /// Taskless heard of it.
    static SHOWN: RefCell<Vec<(isize, u32)>> = const { RefCell::new(Vec::new()) };
    /// The last window restored from minimized, with the event's time.
    static RESTORED: std::cell::Cell<(isize, u32)> = const { std::cell::Cell::new((0, 0)) };
    static APP_DEFERRED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// The foreground window whose moves can cover or uncover the dock.
    static WATCHED: std::cell::Cell<isize> = const { std::cell::Cell::new(0) };
    static LOCATION_EVENTS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// The full-screen windows, for their location hook.
    static FULLSCREEN_WINDOWS: RefCell<Vec<isize>> = const { RefCell::new(Vec::new()) };
    /// Debug builds: the demo flight's window (see `demo_flight`).
    static DEMO: std::cell::Cell<isize> = const { std::cell::Cell::new(0) };
    /// How long after it happened the last minimize was heard (ms).
    static MINIMIZE_HEARD: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Whether `launch` is waiting for `window`. Match File Explorer
/// immediately by window class because its app ID may arrive after the
/// window becomes visible.
fn launched_by(launch: &Launch, window: HWND, identity: &apps::Identity) -> bool {
    if dock_model::is_launched(&launch.app, &launch.known, window, identity) {
        return true;
    }
    let explorer = apps::explorer_identity().aumid.unwrap_or_default();
    launch
        .app
        .aumid
        .as_deref()
        .is_some_and(|a| a.eq_ignore_ascii_case(&explorer))
        && !launch.known.contains(&window)
        && taskbar::class_of(window) == "CabinetWClass"
}

/// `window`'s visible frame as Windows has it now (not minimized).
fn current_frame(window: HWND) -> Option<RECT> {
    let mut r = RECT::default();
    unsafe {
        if IsIconic(window).as_bool() {
            return None;
        }
        windows::Win32::Graphics::Dwm::DwmGetWindowAttribute(
            window,
            windows::Win32::Graphics::Dwm::DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut r as *mut RECT).cast(),
            size_of::<RECT>() as u32,
        )
        .ok()?;
    }
    (r.right > r.left && r.bottom > r.top).then_some(r)
}

/// `window` showed, uncloaked or came back from minimized less than `ms`
/// ago: Windows may still be animating it.
fn shown_lately(window: HWND, ms: u32) -> bool {
    let now = unsafe { windows::Win32::System::SystemInformation::GetTickCount() };
    let raw = window.0 as isize;
    let recent = |at: u32| now.wrapping_sub(at) < ms;
    SHOWN.with(|s| s.borrow().iter().any(|&(w, at)| w == raw && recent(at)))
        || RESTORED.with(|r| {
            let (w, at) = r.get();
            w == raw && recent(at)
        })
}

/// An app launched from the dock, waiting for its new window.
struct Launch {
    at: std::time::Instant,
    app: apps::Identity,
    /// The windows it had already (File Explorer always has some).
    known: Vec<HWND>,
    /// The dock clicked (None: the debug builds' launch demo).
    dock: Option<usize>,
    /// The item it comes out of, when not the one holding its window (the
    /// Recycle Bin).
    item: Option<String>,
    /// The clicked item's key: no longer "starting" once its window came.
    key: Option<String>,
}

impl Launch {
    /// How long its window is waited for. File Explorer opens the Recycle
    /// Bin within a second; waiting as long as for a slow app would catch
    /// an Explorer window the user opens next.
    fn waiting(&self) -> bool {
        let grace = if self.item.is_some() {
            Duration::from_secs(3)
        } else {
            LAUNCH_GRACE
        };
        self.at.elapsed() < grace
    }
}

/// A launched window kept out of sight while it draws.
struct Pending {
    window: HWND,
    /// Its rectangle and visible frame where it opened.
    rect: RECT,
    visible: RECT,
    dock: Option<usize>,
    item: Option<String>,
    at: std::time::Instant,
}

/// Moves a window that just showed out of sight, straight below the screens
/// (so its nearest screen and scale stay the same), with Windows' own
/// opening animation off. Returns its rectangle and visible frame where it
/// opened.
fn hide_launched(window: HWND) -> Option<(RECT, RECT)> {
    let (rect, visible) = window_rects(window)?;
    crate::fly::set_transitions(window, false);
    send_below(window, rect.left);
    Some((rect, visible))
}

/// A window's rectangle and its visible frame.
fn window_rects(window: HWND) -> Option<(RECT, RECT)> {
    let mut rect = RECT::default();
    let mut visible = RECT::default();
    unsafe {
        GetWindowRect(window, &mut rect).ok()?;
        windows::Win32::Graphics::Dwm::DwmGetWindowAttribute(
            window,
            windows::Win32::Graphics::Dwm::DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut visible as *mut RECT).cast(),
            size_of::<RECT>() as u32,
        )
        .ok()?;
    }
    Some((rect, visible))
}

fn shifted(r: RECT, dx: i32, dy: i32) -> RECT {
    RECT {
        left: r.left + dx,
        top: r.top + dy,
        right: r.right + dx,
        bottom: r.bottom + dy,
    }
}

/// Below every screen: where a launched window waits out of sight.
fn below_screens() -> i32 {
    unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) + GetSystemMetrics(SM_CYVIRTUALSCREEN) + 200 }
}

/// Moves a window out of sight, below the screens.
fn send_below(window: HWND, left: i32) {
    let below = below_screens();
    // Asynchronous: moving another app's window waits for its thread,
    // busy starting at this moment; Taskless must not wait with it.
    let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
    if !(apps::is_elevated(window)
        && crate::shell::elevated::move_window(window, left, below, 0, 0, flags))
    {
        unsafe {
            let _ = SetWindowPos(window, None, left, below, 0, 0, flags);
        }
    }
}

/// Puts a launched window back where it belongs, no longer watched (its
/// move into sight is Taskless's own), and visible if it was faded.
fn back_in_place(window: HWND, rect: RECT) {
    let raw = window.0 as isize;
    LAUNCH_WATCHED.with(|w| w.borrow_mut().retain(|&x| x != raw));
    crate::fly::put_back(window, rect);
    crate::fade::restore(window);
}

/// A flight out of the dock landed (or could not fly): the window shows.
fn arrive(arrival: crate::fly::Arrival) {
    let window = match arrival {
        crate::fly::Arrival::Restore(window) => {
            // Disable native transitions before restoring the window. An
            // interrupted Windows restore can leave the window scaled and
            // blurry after the genie lands.
            crate::fly::set_transitions(window, false);
            restore_from_dock(window);
            crate::fade::restore(window);
            window
        }
        crate::fly::Arrival::PutBack(window, rect) => {
            back_in_place(window, rect);
            window
        }
    };
    // Shown synchronously, an always-on-top window is above its copy now.
    crate::fly::raise_landed(window);
}

/// Restore and activate the window after its flight. Debug demo windows use
/// SW_SHOWNOACTIVATE to preserve the current focus.
fn restore_from_dock(window: HWND) {
    if cfg!(debug_assertions) && DEMO.with(|d| d.get()) == window.0 as isize {
        unsafe {
            let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
        }
        return;
    }
    apps::activate(window);
}

static TASKBAR_HIDDEN: AtomicBool = AtomicBool::new(false);
static AUTOHIDE_BEFORE: AtomicBool = AtomicBool::new(false);

/// Puts the Windows taskbar back if Taskless hid it. Safe to call from a
/// panic hook.
pub fn restore_taskbar_if_hidden() {
    if TASKBAR_HIDDEN.swap(false, Ordering::SeqCst) {
        taskbar::restore(AUTOHIDE_BEFORE.load(Ordering::SeqCst));
        let mut s = State::load();
        s.taskbar_hidden = false;
        s.save();
    }
}

enum Outcome {
    Done(LRESULT),
}

#[derive(Clone)]
enum MenuContext {
    /// (dock, item key): another window may close while the menu is up.
    DockItem(usize, String, Option<HWND>, Vec<displays::Command>),
    Bar,
    /// The tray icons kept out of the bar; item `id` is index + 1.
    Tray(Vec<crate::tray::Key>),
    /// The Start panel's power button.
    Power,
    /// An app of the Start panel (its target).
    StartApp(String),
    /// A file or folder found by the Start panel's search (its path).
    StartFile(String),
    /// Wi-Fi and Bluetooth lists: what item `id` does, at `id - 1`.
    Radio(Vec<RadioChoice>),
    /// A status icon's right-click menu: what item `id` does, at `id - 1`.
    Status(Vec<StatusChoice>),
}

/// An item of a status icon's menu.
#[derive(Clone, Debug)]
enum StatusChoice {
    /// A settings page or a control panel, by the shell.
    Open(&'static str),
    /// Taskless's own settings, at a section.
    Settings(crate::settings_model::Section),
    /// Windows's quick settings (Win+A).
    QuickSettings,
}

/// A row of a radio's list.
#[derive(Clone, Debug)]
struct RadioEntry {
    group: crate::control::LinkGroup,
    glyph: char,
    label: String,
    on: bool,
    secured: bool,
    ghost: Option<char>,
    choice: RadioChoice,
    /// A known network's profile, which can be forgotten.
    forget: Option<String>,
    /// Shown when the row is held under the pointer.
    detail: String,
    /// Said in the row instead of its check (see `LinkRow::note`).
    note: String,
    busy: bool,
    /// A failure, in red.
    alert: bool,
}

/// A Bluetooth device asked to connect or disconnect, until Windows says
/// it did, or the time is up (then said failed a moment).
#[derive(Clone, Debug)]
struct BtPending {
    name: String,
    connect: bool,
    since: std::time::Instant,
    failed: bool,
}

/// An item of the Wi-Fi and Bluetooth lists.
#[derive(Clone, Debug)]
enum RadioChoice {
    /// Forget the network Windows keeps this profile for.
    Forget(String),
    Toggle(crate::shell::radios::Kind),
    /// Join the network Windows keeps this profile for.
    Join(String),
    Leave,
    /// Connect (true) or disconnect a Bluetooth audio device, by name.
    Audio(String, bool),
    /// Ask Windows to show its pairing UI. Never pair by display name.
    Pair,
    /// Open a settings page or Windows's own network list.
    Open(&'static str),
}

/// The shell's items as Taskless's menu items, with a glyph where their
/// verb has one.
fn shell_items(items: &[crate::shell::context::ShellItem]) -> Vec<crate::menu::Item> {
    items
        .iter()
        .map(|i| {
            if i.id == 0 {
                return crate::menu::Item::separator();
            }
            let item = crate::menu::Item::new(CMD_SHELL + i.id, &i.label);
            // Taskless's glyph for the common ones, else the picture its
            // app gives it.
            match (crate::shell::context::glyph(&i.verb), &i.image) {
                (Some(g), _) => item.with_icon(g),
                (None, Some((side, px))) => item.with_image(*side, px.clone()),
                (None, None) => item,
            }
        })
        .collect()
}

/// Items of the shell's own context menu (`shell::context`) take ids from
/// here.
const CMD_SHELL: u32 = 10_000;
/// The Start panel's menu: the rest of the shell's items; the found
/// file's folder, the file selected.
const CMD_MORE: u32 = 30;
const CMD_LOCATION: u32 = 31;
const CMD_UPDATE: u32 = 32;

const CMD_OPEN: u32 = 1;
const CMD_PIN: u32 = 2;
const CMD_UNPIN: u32 = 3;
const CMD_CLOSE: u32 = 4;
const CMD_FORGET: u32 = 5;
const CMD_SCALING: u32 = 6;
const CMD_GATHER: u32 = 7;
const CMD_SEARCH: u32 = 8;
const CMD_DISPLAY: u32 = 100;
const CMD_CONFIG: u32 = 10;
const CMD_TASKMGR: u32 = 11;
const CMD_QUIT: u32 = 12;
const CMD_SLEEP: u32 = 20;
const CMD_RESTART: u32 = 21;
const CMD_SHUTDOWN: u32 = 22;
const CMD_SIGN_OUT: u32 = 23;
const CMD_START_PIN: u32 = 24;
const CMD_START_UNPIN: u32 = 25;

// Segoe Fluent Icons glyphs for menu rows.
const ICON_OPEN: char = '\u{E8A7}';
const ICON_PIN: char = '\u{E718}';
const ICON_UNPIN: char = '\u{E77A}';
const ICON_FORGET: char = '\u{E74D}';
const ICON_CLOSE: char = '\u{E711}';
const ICON_TASKMGR: char = '\u{E9D9}';
const ICON_CONFIG: char = '\u{E713}';
const ICON_UPDATE: char = '\u{E896}';
const ICON_QUIT: char = '\u{E7E8}';

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Rebuild {
    Displays,
    Explorer,
}

struct App {
    config: Config,
    config_path: std::path::PathBuf,
    /// The config file's error while it does not parse.
    config_error: Option<String>,
    settings: Option<crate::settings::Settings>,
    /// The config before a slider's previews, until its value is written.
    previewed_from: Option<Config>,
    lang: Lang,
    locale: String,
    state: State,
    gfx: Gfx,
    host: HWND,
    bars: Vec<TopBar>,
    docks: Vec<Dock>,
    /// Icon bitmaps shared by every dock.
    icons: IconCache,
    tracker: Tracker,
    /// Raw pinned entries (from config, or imported from the taskbar).
    pinned_source: Vec<String>,
    /// Resolved pinned apps, with their index in pinned_source.
    pinned: Vec<(usize, AppInfo)>,
    describe_cache: HashMap<String, AppInfo>,
    running_before: HashMap<String, AppInfo>,
    active_app: String,
    snapshot: Snapshot,
    history: taskless_monitor::History,
    stats: Receiver<Snapshot>,
    monitor: Option<taskless_monitor::Monitor>,
    taskbar_created: u32,
    /// Full-screen apps by screen (monitor handle): those screens' bar
    /// and dock are away. Per screen: a video can stay full screen on the
    /// second screen while the first is in use.
    fullscreen: HashMap<isize, HWND>,
    /// Location hooks on the full-screen windows' processes.
    fullscreen_hooks: Vec<(u32, HWINEVENTHOOK)>,
    /// The "SHELLHOOK" message the host window receives as a shell hook
    /// window (minimize targets, windows asking for attention).
    shell_hook: u32,
    /// Windows that flashed to ask for attention, until they come to
    /// the front.
    attention: std::collections::HashSet<isize>,
    /// Windows' taskbar overlay icons (size, pixels) and progress (state,
    /// fraction), from the taskbar list (see the tray host).
    overlays: HashMap<isize, (u32, Vec<u8>)>,
    progress: HashMap<isize, (u32, f32)>,
    /// Windows whose error progress was seen (their app came to the
    /// front): it stays hidden until the app reports another state.
    progress_seen: std::collections::HashSet<isize>,
    /// Windows that were full screen (newest last, a few), to recognize
    /// them coming back (see `check_fullscreen`).
    fullscreen_known: Vec<isize>,
    /// The window in front when a "full screen started" was last ignored.
    fullscreen_ignored: isize,
    counters: Counters,
    /// Dock item keys launched recently, to ignore impatient repeat clicks.
    launching: HashMap<String, std::time::Instant>,
    /// Apps launched from the dock, waiting for their new window to bring
    /// it out of the dock.
    launches: Vec<Launch>,
    /// Launched windows kept out of sight, waiting to have drawn before
    /// they come out of the dock.
    launch_pending: Vec<Pending>,
    /// Location hooks on launched windows' processes (see `watch_launched`).
    launch_hooks: Vec<(u32, HWINEVENTHOOK)>,
    /// Launched apps' windows taken out of sight as they were created,
    /// before they showed, and their places then (see `pre_hide`).
    pre_hidden: HashMap<isize, RECT>,
    /// The item a flight aims at when it is not the one holding its window
    /// (the Recycle Bin's Explorer window), by flight.
    flight_aims: HashMap<usize, String>,
    /// Move/resize events of the foreground window's process, to re-check
    /// whether it covers a dock: (process id, hook).
    location_hook: Option<(u32, HWINEVENTHOOK)>,
    /// The open context menu and what it was opened for.
    menu: Option<(crate::menu::Menu, MenuContext)>,
    /// The shell's context menu read for the Start panel's menu, kept
    /// until one of its items is chosen.
    shell_menu: Option<crate::shell::context::ShellMenu>,
    /// Where the menu just chosen from lay, for one replacing it.
    menu_anchor: Option<POINT>,
    /// A press on the Start panel closed its menu: that click is not the
    /// panel's (it would launch what is under it).
    start_click_eaten: bool,
    /// When the hidden tray icons' grid last closed: the arrow's click
    /// that closed it (by its press) does not open it again.
    tray_grid_closed: Option<std::time::Instant>,
    /// Menus fading out, destroyed when their animation ends.
    closing_menus: Vec<crate::menu::Menu>,
    /// The window previews open over a dock icon, those fading out, and
    /// the icon (dock, item key) waited on before they open.
    peek: Option<crate::peek::Peek>,
    closing_peeks: Vec<crate::peek::Peek>,
    /// The Alt+Tab switcher, the windows it will show before it shows (a
    /// quick Alt+Tab never shows it) and when Alt+Tab came, those fading
    /// out, and the stills of the windows it keeps ready.
    switcher: Option<crate::switcher::Switcher>,
    pending_switch: Option<PendingSwitch>,
    closing_switchers: Vec<crate::switcher::Switcher>,
    stills: crate::switcher_stills::Stills,
    /// Windows waiting for their first still.
    still_queue: Vec<HWND>,
    /// Debug demo of the switcher: its style and the steps left.
    demo_alttab: Option<(String, u32)>,
    /// The window chosen in the switcher, brought forward once its still
    /// has grown to it.
    switch_landing: Option<HWND>,
    /// The chosen window's copy being taken (id, capture, its frame).
    switch_copy: Option<(usize, crate::snapshot::Snapshot, RECT)>,
    switch_copy_id: usize,
    #[cfg(debug_assertions)]
    demo_alttab_front: bool,
    /// The pointer's last place over the previews' icon (screen pixels):
    /// from there, its way up to them may cross other icons.
    peek_from: Option<(f32, f32)>,
    /// The Start panel, those fading out, and what it shows: Windows's
    /// "All apps" and their icons, kept between openings, and whether a
    /// thread is reading them.
    start: Option<crate::start::StartPanel>,
    closing_starts: Vec<crate::start::StartPanel>,
    /// Start finished fading while a dock drag was in progress; destroy it
    /// once the drag ends so foreground capture stays intact mid-drag.
    closing_starts_deferred: bool,
    search: Option<crate::search::Panel>,
    closing_searches: Vec<crate::search::Panel>,
    search_hotkey: bool,
    /// The Control Center, and those fading out.
    control: Option<crate::control::ControlCenter>,
    closing_controls: Vec<crate::control::ControlCenter>,
    /// The hardware detail panel, and those fading out.
    hardware: Option<crate::hardware::HardwarePanel>,
    closing_hardware: Vec<crate::hardware::HardwarePanel>,
    /// The clock & calendar panel, and those fading out.
    calendar: Option<crate::calendar::CalendarPanel>,
    closing_calendar: Vec<crate::calendar::CalendarPanel>,
    /// Built-in GitHub release update check state and delivery channel.
    update_status: crate::updater::UpdateStatus,
    update_tx: Sender<crate::updater::CheckResult>,
    update_rx: Receiver<crate::updater::CheckResult>,
    /// The default sound output and the media session (for the Control
    /// Center and the bar's sound icon).
    output: Option<crate::shell::media::Output>,
    media: Option<crate::shell::media::Media>,
    /// Wi-Fi and Bluetooth, followed for the Control Center, and what they
    /// are now.
    radios: Option<crate::shell::radios::Radios>,
    links: crate::shell::radios::Links,
    /// Only while the Bluetooth list is open.
    bt_search: Option<connections::Search>,
    radio_entries_shown: Vec<RadioEntry>,
    /// The Bluetooth device being connected or disconnected.
    bt_pending: Option<BtPending>,

    /// A press on the Control Center closed a menu over it: that click
    /// is not the Control Center's.
    control_click_eaten: bool,
    /// The screens' brightness, read and set on a thread of its own.
    brightness: Option<crate::shell::brightness::Brightness>,
    screens: Vec<crate::shell::brightness::Screen>,
    /// Old bar coordinates must not be applied to a new monitor layout.
    /// Where the desktop's icons belong.
    desktop: crate::shell::desktop::Desktop,
    /// The desktop has the focus: the user may be moving its icons.
    on_desktop: bool,
    /// Quitting, with the icons still to be put back.
    handing_back: bool,
    pending_rebuild: Option<Rebuild>,
    scaling: Option<scaling::Refresh>,
    displays: displays::Workspace,
    now_playing: Option<crate::shell::media::NowPlaying>,
    /// The sound icon the bars show.
    shown_sound_glyph: char,
    /// The volume indicator, made at its first showing.
    osd: Option<crate::osd::VolumeOsd>,
    /// The apps' sound, followed while the Control Center is open, and
    /// their icons (by program).
    mixer: Option<crate::shell::mixer::Mixer>,
    sound_icons: HashMap<String, Option<crate::icon::IconImage>>,
    start_apps: Vec<crate::shell::apps::StartApp>,
    start_icons: HashMap<String, crate::icon::IconImage>,
    start_loading: bool,
    /// The search the Start panel's files were last looked for.
    start_files_query: String,
    /// A file search runs (one at a time: run together, each keystroke's
    /// took 1 to 4 s and came after the next); another is due after it.
    start_files_busy: bool,
    start_files_again: bool,
    /// The Start panel stays open behind its power menu.
    start_hold: bool,
    /// The dock opened alongside the Start panel.
    start_dock: Option<usize>,
    /// The dock whose context menu is opening (keeps a full-screen dock up
    /// while `Menu::open` synchronously dismisses Start).
    dock_menu_opening: Option<usize>,
    /// The front window's close button pressed (window, point, when); and
    /// when its still was shown ahead of the close.
    close_press: Option<(isize, POINT, std::time::Instant, u32, bool)>,
    /// Windows made out of sight during a launch before their app was
    /// known, shown since, waiting to be known (or put back).
    unconfirmed: Vec<isize>,
    dock_drag: Option<DockDrag>,
    /// Where a dock was last pressed (dock, point, item): a release away
    /// from it is no click.
    dock_press: Option<(usize, i32, i32, Option<usize>)>,
    /// A dock with a right- or middle-button press on an item in progress.
    dock_button: Option<usize>,
    /// When the minimize copy was shown ahead of the minimize.
    hold_early: Option<std::time::Instant>,
    ghost_early: Option<std::time::Instant>,
    /// Follow-up color checks left after a window change: windows animate
    /// in for ~250 ms, so the first sample can see the old one.
    bar_color_checks: u8,
    /// When each app was last measured on an HDR screen, and whether that
    /// try succeeded, to space tries out. What was learned lives in
    /// `state.hdr_seen`.
    hdr_tried: HashMap<String, (std::time::Instant, bool)>,
    /// Recheck the app's color on each stats tick. Apps drawing HDR content
    /// can change modes without a window event.
    bar_over_varying: bool,
    /// (app, GDI color) pairs measured during this run.
    hdr_confirmed: Vec<(String, [u8; 3])>,
    hdr_results: (
        std::sync::mpsc::Sender<crate::hdr::Measured>,
        Receiver<crate::hdr::Measured>,
    ),
    /// The last plain click on an empty part of a top bar, to spot a
    /// double-click there.
    last_bar_click: Option<(std::time::Instant, POINT)>,
    /// A window being dragged from a top bar.
    drag: Option<Drag>,
    /// Tray icons, in the order they first came.
    tray_icons: Vec<crate::tray::Icon>,
    /// The tray host helper process, while it runs.
    tray_host: Option<HANDLE>,
    /// Explorer's taskbar recently sat ahead of the tray host (e.g. in a
    /// shell band while a flyout was open).
    tray_displaced: bool,
    /// Icon changes read from the helper's pipe (None: the pipe closed).
    tray_updates: (
        std::sync::mpsc::Sender<Option<crate::tray::Update>>,
        Receiver<Option<crate::tray::Update>>,
    ),
    /// Explorer's taskbar window, to tell its restarts from the tray
    /// host's own "TaskbarCreated" broadcast.
    explorer_tray: Option<HWND>,
    /// The last left click on a tray icon, to spot a double-click.
    last_tray_click: Option<(std::time::Instant, crate::tray::Key)>,
    /// Which tray icons Windows shows on its taskbar (the user's choice).
    tray_settings: Vec<crate::shell::notifysettings::Setting>,
    /// While an app's menu, opened by a right click in the tray grid, is
    /// up, the grid stays open behind it, as on Windows: (the app's
    /// process, the hook that sees its menus end).
    tray_hold: Option<(u32, HWINEVENTHOOK)>,
    /// Menus of that app open now (submenus count too).
    tray_hold_depth: i32,
    /// The tray area last told to the tray host.
    tray_area_sent: Option<RECT>,
    /// After a right click on a tray icon, to move the menu its app opens
    /// under the bar (see `place_tray_popup`).
    tray_popup_watch: Option<PopupWatch>,
    /// Windows seen meanwhile, looked at again shortly (see
    /// `TIMER_TRAY_POPUP`), and how many looks are left.
    tray_popup_candidates: (Vec<isize>, u8),
    /// Draws minimizing windows flying into the dock (made on first use).
    /// Windows pouring into the dock or out of it (see fly.rs).
    flights: Option<crate::fly::Flights>,
    /// The window in front, whose own transitions are off so a minimize
    /// shows only the flight (see fly.rs).
    no_transitions: Option<isize>,
    /// The window that had them off before it, and when it left the
    /// front: its minimize event may be handled after the next window's
    /// coming forward.
    recent_front: Option<(isize, std::time::Instant)>,
    /// The visible frame of windows seen in front, kept for their genie:
    /// a snapped window's place is not in its placement.
    frames: HashMap<isize, RECT>,
    /// The copy of the window in front, prepared for its minimize.
    hold: Option<crate::fly::Hold>,
    /// The still of the window in front, ready for its close, those
    /// fading, and when a still was last asked for.
    ghost: Option<crate::ghost::Ghost>,
    fading_ghosts: Vec<crate::ghost::Ghost>,
    ghost_taken: Option<std::time::Instant>,
    /// The dock to bring up once the genie has started (bringing it up
    /// may restart its glass, 100 ms on this thread).
    receive_after: Option<usize>,
    /// The dock each flight in the air meets (by flight).
    flight_docks: HashMap<usize, usize>,
    /// A full-screen start Windows announced during a flight, looked at
    /// again once the flights are over.
    fullscreen_deferred: bool,
    /// The window last flown and when: the minimize event can come twice.
    last_flight: Option<(isize, std::time::Instant)>,
}

/// A window dragged from a top bar (see `App::grab_window`).
enum Drag {
    /// Taskless moves it: the pointer's offset from its top-left corner.
    Own {
        bar: usize,
        window: HWND,
        snap_on_release: bool,
        dx: i32,
        dy: i32,
    },
    /// Its own move loop runs, with the bar's input attached to its thread.
    System {
        thread: u32,
        attached: bool,
        hook: HWINEVENTHOOK,
        since: std::time::Instant,
        started: bool,
    },
}

/// Activity counts written to the log on exit, to spot idle work.
/// A right click on a tray icon whose app's menu is awaited.
#[derive(Clone, Copy)]
struct PopupWatch {
    pid: u32,
    /// The icon's place, down to the bar's bottom edge.
    anchor: RECT,
    /// Where the pointer was, where apps usually open their menu.
    cursor: POINT,
    /// Where Taskless asked for the menu (version 4 icons are told).
    asked: POINT,
    since: std::time::Instant,
}

/// Room between the bar (or the icon) and a tray icon's menu, in pixels.
const TRAY_MENU_GAP: i32 = 5;

#[derive(Default, Debug)]
struct Counters {
    win_events: u64,
    /// Events that arrived while the app was busy and were applied later.
    win_events_deferred: u64,
    /// Times the hidden taskbar's strip was given back to windows.
    work_area_reclaims: u64,
    /// Move/resize events received from the foreground app (all objects).
    location_events: u64,
    taskbar_rehides: u64,
    dock_refreshes: u64,
    dock_rebinds: u64,
    bar_renders: u64,
    /// Times the pointer came near a hidden dock's hint, and raw mouse
    /// inputs read meanwhile.
    hint_approaches: u64,
    hint_raw_inputs: u64,
    /// Minimize animations aimed at a dock icon.
    minimize_targets: u64,
    /// Minimizing windows flown into the dock.
    flights: u64,
    /// Taskbar overlay icon and progress changes received.
    overlays: u64,
    progress: u64,
    /// Refracting docks: frames drawn, skipped, and redrawn once settled.
    refraction: (u64, u64, u64),
    /// Stills taken of the window in front for its close, and closes
    /// animated with them.
    ghost_stills: u64,
    ghost_closes: u64,
    /// Windows in front that hid before their still was ready.
    ghost_unready: u64,
    /// Alt+Tab switchers shown, and quick Alt+Tabs that only switched.
    switch_openings: u64,
    switch_quick: u64,
    started: Option<std::time::Instant>,
}

pub fn run() -> Result<()> {
    let mut state = State::load();
    if state.taskbar_hidden {
        // Recover after a crash even if the user cancels setup.
        taskbar::restore(state.taskbar_autohide_before);
        state.taskbar_hidden = false;
        state.save();
    }
    if !crate::welcome::first_run(&config::config_path(), true)? {
        return Ok(());
    }
    win::register_class(HOST_CLASS, Some(wndproc))?;
    win::register_class(SURFACE_CLASS, Some(wndproc))?;
    win::register_class(SETTINGS_CLASS, Some(settings_wndproc))?;
    win::memory_mark("before the app");
    // Before any strip is reserved or given back.
    let desktop = crate::shell::desktop::Desktop::start();
    let app = App::new(state, desktop)?;
    win::memory_mark("app made (graphics, bars, docks)");
    APP.with(|c| *c.borrow_mut() = Some(app));
    APP.with(|c| {
        if let Some(app) = c.borrow_mut().as_mut() {
            app.start();
        }
    });
    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        // A normal quit logs counters before reaching this point. An
        // external WM_QUIT skips those counters, and forced termination
        // skips both logs.
        crate::log!("message loop ended (WM_QUIT {})", msg.wParam.0);
    }
    let app = APP.with(|c| c.borrow_mut().take());
    if let Some(mut app) = app
        && app.handing_back
    {
        app.desktop.finish();
    }
    Ok(())
}

impl App {
    fn new(state: State, desktop: crate::shell::desktop::Desktop) -> Result<Self> {
        let config_path = config::config_path();
        let (config, error) = config::load(&config_path);
        if let Some(e) = error {
            crate::log!("config error, using defaults: {e}");
        }
        let locale = effective_locale(&config.general.locale);
        let gfx = Gfx::new(config.general.renderer == "gpu")?;
        let host = win::create_host_window(HOST_CLASS)?;
        HOST.with(|h| h.set(host.0 as isize));
        let (tx, stats) = channel();
        let (update_tx, update_rx) = channel();
        let host_raw = host.0 as isize;
        let monitor = taskless_monitor::spawn(
            Duration::from_millis(config.topbar.stats_interval_ms),
            move |s| {
                if tx.send(s).is_ok() {
                    unsafe {
                        let _ = PostMessageW(
                            Some(HWND(host_raw as _)),
                            WM_APP_STATS,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
            },
        );
        watch_config(host_raw);
        let mut app = Self {
            lang: Lang::from_locale(&locale),
            locale,
            config,
            config_path,
            config_error: None,
            settings: None,
            previewed_from: None,
            state,
            gfx,
            host,
            bars: Vec::new(),
            docks: Vec::new(),
            icons: IconCache::new(),
            tracker: Tracker::new(),
            pinned_source: Vec::new(),
            pinned: Vec::new(),
            describe_cache: HashMap::new(),
            running_before: HashMap::new(),
            active_app: String::new(),
            snapshot: Snapshot::default(),
            history: taskless_monitor::History::new(),
            stats,
            monitor: Some(monitor),
            taskbar_created: unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) },
            fullscreen: HashMap::new(),
            fullscreen_hooks: Vec::new(),
            fullscreen_known: Vec::new(),
            fullscreen_ignored: 0,
            shell_hook: 0,
            attention: std::collections::HashSet::new(),
            overlays: HashMap::new(),
            progress: HashMap::new(),
            progress_seen: std::collections::HashSet::new(),
            launching: HashMap::new(),
            launches: Vec::new(),
            launch_pending: Vec::new(),
            launch_hooks: Vec::new(),
            pre_hidden: HashMap::new(),
            flight_aims: HashMap::new(),
            location_hook: None,
            menu: None,
            shell_menu: None,
            menu_anchor: None,
            start_click_eaten: false,
            tray_grid_closed: None,
            closing_menus: Vec::new(),
            peek: None,
            closing_peeks: Vec::new(),
            switcher: None,
            pending_switch: None,
            closing_switchers: Vec::new(),
            stills: crate::switcher_stills::Stills::new(crate::switcher_stills::CAP),
            still_queue: Vec::new(),
            demo_alttab: None,
            switch_landing: None,
            switch_copy: None,
            switch_copy_id: 0,
            #[cfg(debug_assertions)]
            demo_alttab_front: false,
            peek_from: None,
            start: None,
            closing_starts: Vec::new(),
            closing_starts_deferred: false,
            search: None,
            closing_searches: Vec::new(),
            search_hotkey: false,
            control: None,
            closing_controls: Vec::new(),
            hardware: None,
            closing_hardware: Vec::new(),
            calendar: None,
            closing_calendar: Vec::new(),
            update_status: crate::updater::UpdateStatus::Idle,
            update_tx,
            update_rx,
            output: None,
            media: None,
            radios: None,
            links: Default::default(),
            bt_search: None,
            radio_entries_shown: Vec::new(),
            bt_pending: None,

            control_click_eaten: false,
            brightness: None,
            screens: Vec::new(),
            desktop,
            on_desktop: false,
            handing_back: false,
            pending_rebuild: None,
            scaling: None,
            displays: displays::Workspace::default(),
            now_playing: None,
            shown_sound_glyph: '\u{E767}',
            osd: None,
            mixer: None,
            sound_icons: HashMap::new(),
            start_apps: Vec::new(),
            start_icons: HashMap::new(),
            start_loading: false,
            start_files_query: String::new(),
            start_files_busy: false,
            start_files_again: false,
            start_hold: false,
            start_dock: None,
            dock_menu_opening: None,
            close_press: None,
            unconfirmed: Vec::new(),
            dock_drag: None,
            dock_press: None,
            dock_button: None,
            hold_early: None,
            ghost_early: None,
            bar_color_checks: 0,
            hdr_tried: HashMap::new(),
            bar_over_varying: false,
            hdr_confirmed: Vec::new(),
            hdr_results: channel(),
            last_bar_click: None,
            drag: None,
            tray_icons: Vec::new(),
            tray_host: None,
            tray_displaced: false,
            tray_updates: channel(),
            explorer_tray: taskbar::explorer_tray(),
            last_tray_click: None,
            tray_settings: crate::shell::notifysettings::read(),
            tray_hold: None,
            tray_hold_depth: 0,
            tray_area_sent: None,
            tray_popup_watch: None,
            tray_popup_candidates: (Vec::new(), 0),
            flights: None,
            last_flight: None,
            no_transitions: None,
            recent_front: None,
            frames: HashMap::new(),
            hold: None,
            ghost: None,
            fading_ghosts: Vec::new(),
            ghost_taken: None,
            receive_after: None,
            flight_docks: HashMap::new(),
            fullscreen_deferred: false,
            counters: Counters {
                started: Some(std::time::Instant::now()),
                ..Default::default()
            },
        };
        app.apply_taskbar_setting();
        // Hear what the taskbar hears: where a minimized window goes, and
        // which windows flash for attention.
        unsafe {
            app.shell_hook = RegisterWindowMessageW(w!("SHELLHOOK"));
            if !RegisterShellHookWindow(app.host).as_bool() {
                crate::log!("shell hook: could not register");
            }
        }
        crate::shell::autostart::sync(app.config.general.start_at_login);
        app.resolve_pinned();
        app.build_ui()?;
        app.start_tray();
        Ok(app)
    }

    fn start(&mut self) {
        self.init_placements();
        self.tracker.install_hooks(Some(win_event));
        if TASKBAR_HIDDEN.load(Ordering::SeqCst) {
            // Switching auto-hide makes Explorer re-show its taskbars a moment
            // later, possibly before the event hook existed: hide them again.
            taskbar::hide_windows();
            unsafe {
                SetTimer(Some(self.host), TIMER_REHIDE, 1500, None);
            }
        }
        unsafe { SetTimer(Some(self.host), TIMER_WORKAREA, 300, None) };
        self.update_active_app();
        self.refresh_dock();
        win::memory_mark("dock filled");
        self.render_bars();
        win::memory_mark("bars drawn");
        self.schedule_clock();
        self.apply_animation_settings();
        self.detect_fullscreen();
        self.ensure_flights();
        self.apply_admin_setting(false);
        self.set_search_shortcut(self.config.general.search_shortcut);
        self.size_stills();
        win::memory_mark("started");
        crate::shell::winkey::set(
            self.host,
            WM_APP_START,
            WM_APP_INPUT,
            self.config.general.own_start_menu,
        );
        crate::shell::winkey::set_alt_tab(WM_APP_SWITCH, self.config.alt_tab.taskless());
        unsafe { SetTimer(Some(self.host), TIMER_SWITCH_WARMUP, SWITCH_WARMUP_MS, None) };
        self.output = crate::shell::media::Output::open(self.host, WM_APP_OUTPUT);
        if self.output.is_none() {
            crate::log!("sound: no output");
        }
        self.media = Some(crate::shell::media::Media::start(self.host, WM_APP_MEDIA));
        self.radios = Some(crate::shell::radios::Radios::start(self.host, WM_APP_RADIOS));
        self.brightness = Some(crate::shell::brightness::Brightness::start(self.host, WM_APP_BRIGHTNESS));
        crate::shell::winkey::set_volume_keys(if self.config.general.own_volume_osd { WM_APP_VOLUME_KEY } else { 0 });
        #[cfg(debug_assertions)]
        if std::env::var("TASKLESS_DEMO_CONTROL").is_ok() || std::env::var("TASKLESS_DEMO_OSD").is_ok() {
            unsafe { SetTimer(Some(self.host), TIMER_DEMO_CONTROL, 3000, None) };
        }
        #[cfg(debug_assertions)]
        if let Ok(v) = std::env::var("TASKLESS_DEMO_ALTTAB") {
            let mut parts = v.split(',');
            let style = parts.next().unwrap_or("cards").trim().to_string();
            let steps = parts.next().and_then(|n| n.trim().parse().ok()).unwrap_or(3);
            self.demo_alttab_front = parts.next().is_some_and(|f| f.trim() == "front");
            self.demo_alttab = Some((style, steps));
            unsafe { SetTimer(Some(self.host), TIMER_DEMO_ALTTAB, 3000, None) };
        }
        if self.config.general.own_start_menu || self.search_hotkey {
            unsafe { SetTimer(Some(self.host), TIMER_START_PRELOAD, 8000, None) };
        }
        if self.config.general.check_updates
            && crate::updater::should_auto_check(
                self.state.last_update_check,
                crate::updater::now_unix(),
            )
        {
            unsafe { SetTimer(Some(self.host), TIMER_UPDATE_CHECK, UPDATE_CHECK_DELAY_MS, None) };
        }
        // Debug builds, TASKLESS_DEMO_LAUNCH=<exe>: that app is launched
        // 3 s after start as by a dock click, to see its window come out
        // of the dock without touching the dock.
        #[cfg(debug_assertions)]
        if std::env::var("TASKLESS_DEMO_LAUNCH").is_ok() {
            unsafe { SetTimer(Some(self.host), TIMER_DEMO_LAUNCH, 3000, None) };
        }
        #[cfg(debug_assertions)]
        if std::env::var("TASKLESS_DEMO_START").is_ok() {
            unsafe { SetTimer(Some(self.host), TIMER_DEMO_START, 3000, None) };
        }
        #[cfg(debug_assertions)]
        if std::env::var("TASKLESS_DEMO_CLICKS").is_ok() {
            unsafe { SetTimer(Some(self.host), TIMER_DEMO_CLICKS, 3000, None) };
        }
        // Debug builds, TASKLESS_DEMO_SETTINGS=<section>: the settings
        // window opens without taking the focus, for screenshots.
        #[cfg(debug_assertions)]
        if let Ok(v) = std::env::var("TASKLESS_DEMO_SETTINGS")
            && let Some(section) = crate::settings_model::Section::parse(&v)
        {
            self.open_settings(section, false);
        }
        let fg = unsafe { GetForegroundWindow() };
        self.watch_foreground(fg);
        schedule_dodge();
        #[cfg(debug_assertions)]
        if let Ok(v) = std::env::var("TASKLESS_DEMO_HOVER")
            && let Some(d) = self.docks.first_mut()
        {
            let mut parts = v.split(',');
            let index = parts
                .next()
                .and_then(|p| p.trim().parse().ok())
                .unwrap_or(0);
            let offset = parts
                .next()
                .and_then(|p| p.trim().parse().ok())
                .unwrap_or(0.0);
            if let Err(e) = d.demo_hover(&self.gfx, index, offset) {
                crate::log!("demo hover: {e}");
            }
        }
    }

    fn resolve_pinned(&mut self) {
        self.pinned_source = if self.config.dock.pinned.is_empty() {
            apps::taskbar_pins()
        } else {
            self.config.dock.pinned.clone()
        };
        self.pinned = self
            .pinned_source
            .iter()
            .enumerate()
            .filter_map(|(i, e)| match apps::resolve_entry(e) {
                Some(a) => Some((i, a)),
                None => {
                    crate::log!("pinned entry not found: {e}");
                    None
                }
            })
            .collect();
    }

    fn build_ui(&mut self) -> Result<()> {
        self.update_bars(None);
        self.build_docks(None);
        Ok(())
    }

    /// The screens that get a top bar.
    fn bar_monitors(&self) -> Vec<win::Monitor> {
        if !self.config.topbar.enabled {
            return Vec::new();
        }
        self.config.topbar.monitors.select(win::monitors())
    }

    /// The screens that get a dock.
    fn dock_monitors(&self) -> Vec<win::Monitor> {
        if !self.config.dock.enabled {
            return Vec::new();
        }
        self.config.dock.monitors.select(win::monitors())
    }

    /// Keep a surviving screen's appbar registered. Removing it even
    /// briefly maximizes apps into the space we are about to reserve.
    /// An Explorer restart invalidates every registration.
    fn update_bars(&mut self, reason: Option<Rebuild>) -> bool {
        self.end_system_drag("rebuilding bars");
        if matches!(self.drag, Some(Drag::Own { .. })) {
            self.drag = None;
            unsafe {
                let _ = windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
            }
        }
        let monitors = self.bar_monitors();
        let mut old = std::mem::take(&mut self.bars);
        let mut changed = false;
        // Release obsolete registrations before claiming a strip on
        // another monitor that might now occupy the same coordinates.
        old.retain_mut(|bar| {
            if reason != Some(Rebuild::Explorer) && bar.registered() && monitors.iter().any(|m| {
                m.handle == bar.monitor.handle && m.name == bar.monitor.name
                    && m.scale == bar.scale() && m.rect == bar.monitor.rect
            }) {
                return true;
            }
            bar.destroy();
            changed = true;
            false
        });
        for m in monitors {
            if let Some(i) = old.iter().position(|b| b.monitor.name == m.name) {
                let mut bar = old.remove(i);
                if reason == Some(Rebuild::Displays) {
                    bar.monitor = m;
                    bar.reposition();
                    self.bars.push(bar);
                    continue;
                }
                match bar.restyle(&self.gfx, &m, &self.config) {
                    Ok(true) => {
                        self.bars.push(bar);
                        continue;
                    }
                    Ok(false) => {}
                    Err(e) => crate::log!("bar restyle: {e}"),
                }
                bar.destroy();
            }
            changed = true;
            match TopBar::new(&self.gfx, SURFACE_CLASS, &m, &self.config, WM_APP_APPBAR) {
                Ok(bar) => self.bars.push(bar),
                Err(e) => crate::log!("top bar on {}: {e}", m.name),
            }
        }
        changed
    }

    /// The docks, one per screen chosen. After a display change, a dock
    /// whose screen is unchanged is kept: a game switching to exclusive
    /// full screen sends one, and a new topmost window shown over it took
    /// it out of full screen, which minimized it (BeamNG).
    fn build_docks(&mut self, reason: Option<Rebuild>) {
        self.cancel_dock_drag();
        self.dock_press = None;
        self.dock_button = None;
        self.start_dock = None;
        let mut old = std::mem::take(&mut self.docks);
        for m in self.dock_monitors() {
            if reason == Some(Rebuild::Displays)
                && let Some(i) = old.iter().position(|d| {
                    d.monitor.handle == m.handle && d.monitor.name == m.name && d.monitor.rect == m.rect && d.monitor.scale == m.scale
                })
            {
                let mut dock = old.remove(i);
                match dock.restyle(&self.gfx, &m, &self.config, self.lang, true) {
                    Ok(true) => {
                        self.docks.push(dock);
                        continue;
                    }
                    Ok(false) => {}
                    Err(e) => crate::log!("dock restyle: {e}"),
                }
                dock.destroy();
            }
            match Dock::new(
                &self.gfx,
                SURFACE_CLASS,
                &m,
                &self.config,
                WM_APP_APPBAR,
                self.lang,
            ) {
                Ok(d) => self.docks.push(d),
                Err(e) => crate::log!("dock on {}: {e}", m.name),
            }
        }
        for mut d in old {
            d.destroy();
        }
    }

    fn destroy_ui(&mut self) {
        for mut b in self.bars.drain(..) {
            b.destroy();
        }
        for mut d in self.docks.drain(..) {
            d.destroy();
        }
    }

    fn apply_taskbar_setting(&mut self) {
        let want = self.config.general.hide_native_taskbar;
        let hidden = TASKBAR_HIDDEN.load(Ordering::SeqCst);
        if want && !hidden {
            let before = taskbar::hide();
            AUTOHIDE_BEFORE.store(before, Ordering::SeqCst);
            TASKBAR_HIDDEN.store(true, Ordering::SeqCst);
            self.state.taskbar_hidden = true;
            self.state.taskbar_autohide_before = before;
            self.state.save();
        } else if !want && hidden {
            restore_taskbar_if_hidden();
            self.state = State::load();
        }
    }

    fn describe(&mut self, identity: &Identity) -> AppInfo {
        let key = identity.key();
        self.describe_cache
            .entry(key)
            .or_insert_with(|| apps::describe(identity))
            .clone()
    }

    fn refresh_dock(&mut self) {
        if self.docks.is_empty() {
            return;
        }
        self.refresh_dock_items();
        self.refresh_peek();
        // The window in front at startup, or one that just opened, may
        // only now be a dock item: its transitions go off now.
        let front = unsafe { GetForegroundWindow() };
        if !front.is_invalid() && !self.is_own_window(front) {
            self.front_transitions(front);
            self.remember_frame(front);
        }
    }

    fn refresh_dock_items(&mut self) {
        self.counters.dock_refreshes += 1;
        let options = dock_model::Options {
            start_button: self.config.dock.start_button,
            show_recent: self.config.dock.show_recent,
            recent_max: self.config.dock.recent_max,
            show_trash: self.config.dock.show_trash,
        };
        let pinned: Vec<AppInfo> = self.pinned.iter().map(|(_, a)| a.clone()).collect();
        let windows = self.tracker.windows.clone();
        let foreground = self.tracker.foreground;
        let recent = self.state.recent.clone();
        let mut cache = std::mem::take(&mut self.describe_cache);
        let items = dock_model::build(&pinned, &windows, foreground, &recent, &options, &mut |w| {
            describe_window(&mut cache, w)
        });
        self.describe_cache = cache;

        // Unpinned apps whose last window closed become recent apps.
        let running: HashMap<String, AppInfo> = items
            .iter()
            .filter(|i| i.kind == Kind::Running)
            .filter_map(|i| Some((i.key.trim_start_matches("run:").to_string(), i.app.clone()?)))
            .collect();
        let closed: Vec<(String, AppInfo)> = self
            .running_before
            .iter()
            .filter(|(k, _)| !running.contains_key(*k))
            .map(|(k, a)| (k.clone(), a.clone()))
            .collect();
        let mut recent_changed = false;
        for (key, app) in closed {
            // Pinning a running app changes its key, not its open state.
            if app.launch.is_empty() || pinned.iter().any(|p| p.identity.same_app(&app.identity)) {
                continue;
            }
            self.state.push_recent(
                RecentApp {
                    key,
                    name: app.name.clone(),
                    launch: app.launch.clone(),
                    icon: app.icon.clone(),
                },
                self.config.dock.recent_max,
            );
            recent_changed = true;
        }
        self.running_before = running;
        let mut items = if recent_changed {
            self.state.save();
            let recent = self.state.recent.clone();
            let mut cache = std::mem::take(&mut self.describe_cache);
            let items =
                dock_model::build(&pinned, &windows, foreground, &recent, &options, &mut |w| {
                    describe_window(&mut cache, w)
                });
            self.describe_cache = cache;
            items
        } else {
            items
        };
        if self.dock_drag.as_ref().is_some_and(|g| !items.iter().any(|i| i.key == g.key)) {
            self.cancel_dock_drag();
        }
        let preview = self.dock_drag.as_ref().and_then(|g| g.order.as_deref());
        dock_model::apply_order(&mut items, &self.state.dock_order, preview);
        self.launching.retain(|key, at| {
            at.elapsed() < LAUNCH_GRACE && !items.iter().any(|i| &i.key == key && i.running())
        });
        self.launches.retain(|l| {
            let waiting = l.waiting();
            if !waiting {
                crate::log!("launch: no new window of {} came", l.app.key());
            }
            waiting
        });
        if self.launches.is_empty() && !self.pre_hidden.is_empty() {
            self.release_pre_hidden();
        }
        for dock in &mut self.docks {
            match dock.set_items(&self.gfx, items.clone(), &mut self.icons) {
                Ok(true) => self.counters.dock_rebinds += 1,
                Ok(false) => {}
                Err(e) => crate::log!("dock update: {e}"),
            }
        }
        // A launched window whose showing was missed (it became an app
        // window some other way): caught now.
        if !self.launches.is_empty() {
            let windows: Vec<(HWND, apps::Identity)> = self
                .tracker
                .windows
                .iter()
                .map(|t| (t.hwnd, t.identity.clone()))
                .collect();
            for (w, identity) in windows {
                self.catch_launched(w, &identity, "as the dock listed it");
            }
        }
        self.update_attention();
    }

    /// A shell hook message (see `shell_hook`).
    fn on_shell_hook(&mut self, code: u32, lp: LPARAM) -> Option<Outcome> {
        const HSHELL_GETMINRECT: u32 = 5;
        const HSHELL_FLASH: u32 = 0x8006;
        match code {
            // A window minimizes or restores: Windows aims its animation
            // at its taskbar button; give it the app's dock icon.
            HSHELL_GETMINRECT => {
                #[repr(C)]
                struct ShellHookInfo {
                    hwnd: HWND,
                    rc: RECT,
                }
                let info = lp.0 as *mut ShellHookInfo;
                if info.is_null() {
                    return None;
                }
                let window = unsafe { (*info).hwnd };
                let monitor = unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) };
                let rect = self
                    .docks
                    .iter()
                    .find(|d| d.monitor.handle == monitor)
                    .or(self.docks.first())
                    .and_then(|d| d.icon_screen_rect(window));
                crate::log!("minimize target for {}: {rect:?}", window_label(window));
                unsafe { (*info).rc = rect? };
                self.counters.minimize_targets += 1;
                Some(Outcome::Done(LRESULT(1)))
            }
            // A window flashes to ask for attention (a message, a call):
            // a dot on its app's icon, which bounces, until it comes to
            // the front.
            HSHELL_FLASH => {
                let window = HWND(lp.0 as _);
                if unsafe { GetForegroundWindow() } != window
                    && self.attention.insert(window.0 as isize)
                {
                    crate::log!("attention: {}", window_label(window));
                    self.update_attention();
                }
                None
            }
            _ => None,
        }
    }

    /// Hides the error progress of `front`'s app (any of its windows), until
    /// the app reports another state. True if one was shown.
    fn see_progress_errors(&mut self, front: HWND) -> bool {
        let identity = self
            .tracker
            .windows
            .iter()
            .find(|w| w.hwnd == front)
            .map(|w| w.identity.clone());
        let errors: Vec<isize> = self
            .progress
            .iter()
            .filter(|(w, (state, _))| {
                *state == TBPF_ERROR
                    && (**w == front.0 as isize
                        || identity.as_ref().is_some_and(|id| {
                            self.tracker
                                .windows
                                .iter()
                                .any(|t| t.hwnd.0 as isize == **w && t.identity.same_app(id))
                        }))
            })
            .map(|(w, _)| *w)
            .collect();
        for w in &errors {
            self.progress.remove(w);
            self.progress_seen.insert(*w);
            crate::log!("progress: error of {} seen", window_label(HWND(*w as _)));
        }
        !errors.is_empty()
    }

    /// Shows on each dock item what its windows asked for: the attention
    /// dot, their overlay icon (an unread count), their progress.
    fn update_attention(&mut self) {
        let alive = |w: &isize| unsafe { IsWindow(Some(HWND(*w as _))) }.as_bool();
        self.attention.retain(alive);
        self.overlays.retain(|w, _| alive(w));
        self.progress.retain(|w, _| alive(w));
        self.progress_seen.retain(alive);
        for dock in &mut self.docks {
            let mut keys = std::collections::HashSet::new();
            let mut overlays = HashMap::new();
            let mut progress = HashMap::new();
            for item in &dock.items {
                for w in &item.windows {
                    let w = w.0 as isize;
                    if self.attention.contains(&w) {
                        keys.insert(item.key.clone());
                    }
                    if let Some(o) = self.overlays.get(&w) {
                        overlays.entry(item.key.clone()).or_insert_with(|| o.clone());
                    }
                    if let Some(p) = self.progress.get(&w) {
                        progress.entry(item.key.clone()).or_insert(*p);
                    }
                }
            }
            dock.set_attention(&self.gfx, &keys);
            dock.set_badges(&self.gfx, &overlays, &progress);
        }
    }

    fn update_active_app(&mut self) {
        let mut fg = unsafe { GetForegroundWindow() };
        if fg.is_invalid() || self.is_own_window(fg) || taskbar::is_taskbar(fg) {
            // Fall back to stacking order when focus is unknown. All
            // windows have the same `last_active` at startup.
            if !self.active_app.is_empty() {
                return;
            }
            match self.topmost_app_window() {
                Some(w) => fg = w,
                None => return,
            }
        }
        let mut buf = [0u16; 64];
        let len = unsafe { GetClassNameW(fg, &mut buf) } as usize;
        let class = String::from_utf16_lossy(&buf[..len]);
        self.active_app = match class.as_str() {
            "Progman" | "WorkerW" => {
                if self.lang == Lang::Fr {
                    "Bureau".into()
                } else {
                    "Desktop".into()
                }
            }
            "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" => return,
            _ => {
                let id = apps::window_identity(fg);
                let name = self.describe(&id).name;
                apps::better_name(&name, &apps::window_title(fg))
            }
        };
    }

    /// Turns the native transitions off for the window coming to the front
    /// (an app window the dock shows) and back on for the previous one.
    fn front_transitions(&mut self, front: HWND) {
        if !self.flights_on() {
            return;
        }
        let raw = front.0 as isize;
        if self.no_transitions == Some(raw) {
            return;
        }
        if let Some(previous) = self.no_transitions.take() {
            crate::fly::set_transitions(HWND(previous as _), true);
            self.recent_front = Some((previous, std::time::Instant::now()));
        }
        self.hold = None;
        self.ghost = None;
        let in_dock = self
            .docks
            .iter()
            .any(|d| d.items.iter().any(|i| i.windows.contains(&front)));
        // An elevated window keeps its own animations whatever Taskless
        // asks (unless the admin helper turns them off), so it does not
        // fly: a genie would come on top of them. One that Windows keeps
        // above Taskless keeps them too (turned back on, a flight may have
        // left them off).
        if in_dock && apps::keeps_own_animations(front) {
            if !apps::is_restricted(front) {
                crate::fly::set_transitions(front, true);
            }
        } else if in_dock {
            crate::fly::set_transitions(front, false);
            self.no_transitions = Some(raw);
            unsafe { SetTimer(Some(self.host), TIMER_FRONT_AGAIN, 400, None) };
        }
    }

    /// Keeps the visible frame of `window` (shown, not minimized) for
    /// its genie.
    fn remember_frame(&mut self, window: HWND) {
        if window.is_invalid() || self.is_own_window(window) {
            return;
        }
        let mut r = RECT::default();
        let ok = unsafe {
            IsWindowVisible(window).as_bool()
                && !IsIconic(window).as_bool()
                && windows::Win32::Graphics::Dwm::DwmGetWindowAttribute(
                    window,
                    windows::Win32::Graphics::Dwm::DWMWA_EXTENDED_FRAME_BOUNDS,
                    (&mut r as *mut RECT).cast(),
                    size_of::<RECT>() as u32,
                )
                .is_ok()
        };
        if ok && r.right > r.left && r.bottom > r.top {
            if self.frames.len() > 64 {
                self.frames
                    .retain(|w, _| unsafe { IsWindow(Some(HWND(*w as _))).as_bool() });
            }
            self.frames.insert(window.0 as isize, r);
            // The prepared copy follows the window's moves.
            if let Some(h) = self.hold.as_mut().filter(|h| h.window == window)
                && h.frame != r
            {
                h.place(r);
            }
            if let Some(g) = self.ghost.as_mut().filter(|g| g.window == window)
                && g.frame != r
            {
                let size = |f: RECT| (f.right - f.left, f.bottom - f.top);
                if size(g.frame) == size(r) {
                    g.place(r);
                } else {
                    // Its still no longer fits: none until the new one.
                    g.disarm();
                    self.retake_ghost_soon();
                }
            }
        }
    }

    /// Keeps a copy of the window in front ready over its frame, to show
    /// the moment it minimizes. Made a moment after it came forward: while
    /// Windows still animates it, a thumbnail of it takes 100 ms to come.
    fn prepare_hold(&mut self) {
        let Some(window) = self.no_transitions.map(|w| HWND(w as _)) else {
            return;
        };
        self.remember_frame(window);
        let Some(frame) = self.frames.get(&(window.0 as isize)).copied() else {
            return;
        };
        if self.hold.as_ref().is_some_and(|h| h.window == window) {
            return;
        }
        self.ensure_flights();
        if self.flights.is_none() {
            return;
        }
        let start = std::time::Instant::now();
        crate::fly::set_floor(self.shell_floor());
        self.hold = match crate::fly::Hold::new(window, frame) {
            Ok(h) => Some(h),
            Err(e) => {
                crate::log!("fly: no copy prepared ({e})");
                None
            }
        };
        let ms = start.elapsed().as_millis();
        if ms > 20 {
            crate::log!("fly: preparing the copy of {} took {ms} ms", window_label(window));
        }
        self.prepare_ghost(window, frame, "in front", false);
    }

    /// Asks for a still of the window in front, for its close (see
    /// ghost.rs). Not for a full-screen window (a game): no full-size
    /// capture each time it comes forward.
    fn prepare_ghost(&mut self, window: HWND, frame: RECT, why: &str, again: bool) {
        #[cfg(debug_assertions)]
        if std::env::var("TASKLESS_NO_GHOST").is_ok() {
            return;
        }
        if self.fullscreen.values().any(|w| *w == window) {
            self.ghost = None;
            return;
        }
        // Skip Store app frames. DWM can crash if a still is visible while
        // the app cloaks its frame on close.
        if taskbar::class_of(window) == "ApplicationFrameWindow" {
            self.ghost = None;
            return;
        }
        // Where the window is now: the frame remembered from its last move
        // can be off (a window that placed itself after it opened), and
        // the still then showed it grown or shifted at the swap.
        let frame = current_frame(window).unwrap_or(frame);
        if !again && self.ghost.as_ref().is_some_and(|g| g.window == window && g.covers(frame)) {
            return;
        }
        let start = std::time::Instant::now();
        let made = match self.ghost.as_mut().filter(|g| g.window == window) {
            Some(g) => {
                let size = |f: RECT| (f.right - f.left, f.bottom - f.top);
                if size(g.frame) == size(frame) && g.frame != frame {
                    g.place(frame);
                }
                g.retake(&self.gfx, frame, self.host, WM_APP_GHOST)
            }
            None => {
                self.ghost = None;
                crate::ghost::Ghost::new(
                    &self.gfx,
                    window,
                    window_label(window),
                    frame,
                    self.host,
                    WM_APP_GHOST,
                )
                    .map(|g| self.ghost = Some(g))
            }
        };
        self.ghost_taken = Some(start);
        if let Err(e) = made {
            crate::log!("ghost: no still of {} ({e})", window_label(window));
            self.ghost = None;
            return;
        }
        self.counters.ghost_stills += 1;
        let ms = start.elapsed().as_millis();
        if ms <= 20 && !cfg!(debug_assertions) {
            return;
        }
        crate::log!(
            "ghost: still of {} asked for ({why}, {}x{}, {ms} ms)",
            window_label(window),
            frame.right - frame.left,
            frame.bottom - frame.top
        );
    }

    /// Refresh the front window's still on a close-button press. Show it on
    /// release or Alt+F4 before the window disappears to avoid flashing the
    /// background. Hide it again if a confirmation dialog delays the close.
    fn on_close_input(&mut self, what: usize, pt: POINT) {
        use crate::shell::winkey::{ALT_F4, PRESS, RELEASE};
        if what == RELEASE {
            if self.dock_drag.is_some() {
                self.on_dock_drag_external_release(pt);
            } else if let Some((pd, ..)) = self.dock_press {
                let over_dock = self.docks.get(pd).is_some_and(|dock| {
                    unsafe { GetAncestor(WindowFromPoint(pt), GA_ROOT) == dock.hwnd }
                });
                if !over_dock {
                    self.dock_press = None;
                    self.sync_dock_menu_open();
                }
            }
        }
        if what == PRESS
            && let Some(d) = self.dock_drag.as_ref().map(|g| g.dock)
        {
            let over_dock = self.docks.get(d).is_some_and(|dock| {
                unsafe { GetAncestor(WindowFromPoint(pt), GA_ROOT) == dock.hwnd }
            });
            if !over_dock {
                self.abort_dock_drag();
            }
        }
        // Outside presses must dismiss Start and Control Center even when
        // Windows denies focus. Exclude their toggle buttons and Start's
        // own menu. If a click in Control Center dismisses a radio menu,
        // consume the click so it cannot activate the control beneath it.
        if what == PRESS
            && let Some((m, MenuContext::Radio(_))) = &self.menu
        {
            let inside = |h: HWND| {
                let mut r = RECT::default();
                unsafe { GetWindowRect(h, &mut r) }.is_ok()
                    && pt.x >= r.left
                    && pt.x < r.right
                    && pt.y >= r.top
                    && pt.y < r.bottom
            };
            if !inside(m.hwnd) {
                self.control_click_eaten = self.control.as_ref().is_some_and(|c| inside(c.hwnd));
                self.close_menu(false);
            }
        }
        if what == PRESS && self.control.is_some() {
            let on_menu = self.menu.as_ref().is_some_and(|(m, _)| {
                let mut r = RECT::default();
                unsafe { GetWindowRect(m.hwnd, &mut r) }.is_ok()
                    && pt.x >= r.left
                    && pt.x < r.right
                    && pt.y >= r.top
                    && pt.y < r.bottom
            });
            let on_ours = on_menu || self.control.as_ref().is_some_and(|c| {
                let mut r = RECT::default();
                unsafe { GetWindowRect(c.hwnd, &mut r) }.is_ok()
                    && pt.x >= r.left
                    && pt.x < r.right
                    && pt.y >= r.top
                    && pt.y < r.bottom
            }) || self.bars.iter().any(|b| {
                let mut c = pt;
                let mut r = RECT::default();
                unsafe { GetWindowRect(b.hwnd, &mut r) }.is_ok()
                    && pt.x >= r.left
                    && pt.x < r.right
                    && pt.y >= r.top
                    && pt.y < r.bottom
                    && unsafe { windows::Win32::Graphics::Gdi::ScreenToClient(b.hwnd, &mut c) }.as_bool()
                    && matches!(b.zone_at(c.x, c.y), Some(Zone::Control | Zone::Sound))
            });
            if !on_ours {
                self.close_control();
            }
        }
        if what == PRESS && self.hardware.is_some() {
            let on_ours = self.hardware.as_ref().is_some_and(|h| {
                let mut r = RECT::default();
                unsafe { GetWindowRect(h.hwnd, &mut r) }.is_ok()
                    && pt.x >= r.left
                    && pt.x < r.right
                    && pt.y >= r.top
                    && pt.y < r.bottom
            }) || self.bars.iter().any(|b| {
                let mut c = pt;
                let mut r = RECT::default();
                unsafe { GetWindowRect(b.hwnd, &mut r) }.is_ok()
                    && pt.x >= r.left
                    && pt.x < r.right
                    && pt.y >= r.top
                    && pt.y < r.bottom
                    && unsafe { windows::Win32::Graphics::Gdi::ScreenToClient(b.hwnd, &mut c) }.as_bool()
                    && matches!(b.zone_at(c.x, c.y), Some(Zone::Stat(_)))
            });
            if !on_ours {
                self.close_hardware(false);
            }
        }
        if what == PRESS && self.calendar.is_some() {
            let on_ours = self.calendar.as_ref().is_some_and(|c| {
                let mut r = RECT::default();
                unsafe { GetWindowRect(c.hwnd, &mut r) }.is_ok()
                    && pt.x >= r.left
                    && pt.x < r.right
                    && pt.y >= r.top
                    && pt.y < r.bottom
            }) || self.bars.iter().any(|b| {
                let mut c = pt;
                let mut r = RECT::default();
                unsafe { GetWindowRect(b.hwnd, &mut r) }.is_ok()
                    && pt.x >= r.left
                    && pt.x < r.right
                    && pt.y >= r.top
                    && pt.y < r.bottom
                    && unsafe { windows::Win32::Graphics::Gdi::ScreenToClient(b.hwnd, &mut c) }.as_bool()
                    && b.zone_at(c.x, c.y) == Some(Zone::Clock)
            });
            if !on_ours {
                self.close_calendar(false);
            }
        }
        // Start does not take focus from its submenus. Dismiss them on an
        // outside press and consume that press on the panel. A visible dock
        // icon under the press handles dismissing Start and its submenus on
        // button up or drag so a full-screen dock stays up until the click
        // lands.
        if what == PRESS
            && let Some((m, context)) = &self.menu
            && matches!(context, MenuContext::StartApp(_) | MenuContext::StartFile(_) | MenuContext::Power)
        {
            let mut r = RECT::default();
            let on_menu = unsafe { GetWindowRect(m.hwnd, &mut r) }.is_ok()
                && pt.x >= r.left
                && pt.x < r.right
                && pt.y >= r.top
                && pt.y < r.bottom;
            if !on_menu && !self.dock_item_at(pt) {
                let on_panel = self.start.as_ref().is_some_and(|p| {
                    let mut r = RECT::default();
                    unsafe { GetWindowRect(p.hwnd, &mut r) }.is_ok()
                        && pt.x >= r.left
                        && pt.x < r.right
                        && pt.y >= r.top
                        && pt.y < r.bottom
                });
                self.start_click_eaten = on_panel;
                self.close_menu(on_panel);
            }
        }
        if what == PRESS && self.search.as_ref().is_some_and(|p| !p.contains(pt)) {
            self.close_search(false);
        }
        if what == PRESS && self.start.is_some() {
            let inside = |h: HWND| {
                let mut r = RECT::default();
                unsafe { GetWindowRect(h, &mut r) }.is_ok()
                    && pt.x >= r.left
                    && pt.x < r.right
                    && pt.y >= r.top
                    && pt.y < r.bottom
            };
            let on_ours = self.start.as_ref().is_some_and(|p| inside(p.hwnd))
                || self.menu.as_ref().is_some_and(|(m, _)| inside(m.hwnd))
                || self.peek.as_ref().is_some_and(|p| p.revealed && inside(p.hwnd))
                || self.dock_item_at(pt)
                || self.bars.iter().any(|b| {
                    let mut c = pt;
                    inside(b.hwnd)
                        && unsafe { windows::Win32::Graphics::Gdi::ScreenToClient(b.hwnd, &mut c) }.as_bool()
                        && matches!(b.zone_at(c.x, c.y), Some(Zone::Start))
                });
            if !on_ours {
                self.close_menu(false);
                self.close_start(false);
            }
        }
        let Some(front) = self.no_transitions.map(|w| HWND(w as _)) else {
            self.close_press = None;
            return;
        };
        // Debug demo flight: the test window, never in front, counts.
        let demo = cfg!(debug_assertions) && std::env::var("TASKLESS_DEMO_FLIGHT").is_ok();
        let in_front = demo || unsafe { GetForegroundWindow() } == front;
        let ready = self.ghost.as_ref().is_some_and(|g| g.window == front) && in_front;
        // Prepare the minimize copy early. The minimize event can arrive a
        // frame after the window disappears.
        let hold_ready = self.hold.as_ref().is_some_and(|h| h.window == front) && in_front;
        match what {
            PRESS => {
                self.close_press = None;
                let Some(frame) = self.frames.get(&(front.0 as isize)).copied() else {
                    return;
                };
                let s = unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(front) }.max(96) as f32 / 96.0;
                // Caption buttons sit at the top right: only a press there
                // asks the window what is under it.
                let near = pt.y >= frame.top - 2
                    && pt.y < frame.top + (64.0 * s) as i32
                    && pt.x < frame.right + 2
                    && pt.x > frame.right - (220.0 * s) as i32;
                if !near {
                    return;
                }
                // Ignore clicks on a window covering the caption buttons,
                // such as Control Center over a maximized window.
                let under = unsafe { GetAncestor(WindowFromPoint(pt), GA_ROOT) };
                if under != front {
                    return;
                }
                if !(ready || hold_ready) {
                    crate::log!(
                        "input: press on {} near its caption buttons, nothing ready (in front {in_front})",
                        window_label(front)
                    );
                    return;
                }
                let lp = LPARAM((pt.x as i16 as u16 as isize) | ((pt.y as i16 as u16 as isize) << 16));
                let mut hit = 0usize;
                let answered = unsafe {
                    SendMessageTimeoutW(
                        front,
                        WM_NCHITTEST,
                        WPARAM(0),
                        lp,
                        SMTO_ABORTIFHUNG,
                        30,
                        Some(&mut hit),
                    )
                };
                // Custom title bars may report caption buttons as client
                // area. Estimate the close, maximize and minimize targets
                // from the standard 46-DIP button width at the top right.
                // Hide the copy promptly if the window stays open.
                let mut guessed = false;
                if answered.0 != 0
                    && hit == HTCLIENT as usize
                    && pt.y < frame.top + (40.0 * s) as i32
                {
                    let from_right = (frame.right - pt.x) as f32 / s;
                    let slot = match (from_right / 46.0) as i32 {
                        0 => HTCLOSE as usize,
                        1 => HTMAXBUTTON as usize,
                        2 => HTMINBUTTON as usize,
                        _ => hit,
                    };
                    guessed = slot != hit;
                    hit = slot;
                }
                // Said, to see which apps answer what (File Explorer's
                // minimize still flashed).
                crate::log!(
                    "input: press on {} near its caption buttons ({:.0}, {:.0} DIPs from its top right): hit {} ({}){}{}",
                    window_label(front),
                    (frame.right - pt.x) as f32 / s,
                    (pt.y - frame.top) as f32 / s,
                    hit,
                    if answered.0 != 0 { "answered" } else { "no answer" },
                    if ready { ", still ready" } else { "" },
                    if hold_ready { ", copy ready" } else { "" }
                );
                let wanted = (hit == HTCLOSE as usize && ready) || (hit == HTMINBUTTON as usize && hold_ready);
                if answered.0 != 0 && wanted {
                    self.close_press =
                        Some((front.0 as isize, pt, std::time::Instant::now(), hit as u32, guessed));
                    // What the window shows now: the still taken when it
                    // came forward may be old, and the swap to it showed.
                    if hit == HTCLOSE as usize {
                        self.prepare_ghost(front, frame, "close pressed", true);
                    }
                }
            }
            RELEASE => {
                let Some((w, at, when, hit, guessed)) = self.close_press.take() else {
                    return;
                };
                // A guessed button: back at once if nothing happens.
                let wait = if guessed { 400 } else { 1500 };
                let still_there = (pt.x - at.x).abs() < 24 && (pt.y - at.y).abs() < 24;
                if w != front.0 as isize || !still_there || when.elapsed() > Duration::from_secs(5) {
                    return;
                }
                if hit == HTCLOSE && ready {
                    self.show_ghost_early("its close button released", wait);
                } else if hit == HTMINBUTTON && hold_ready {
                    crate::fly::show_prepared(front);
                    self.hold_early = Some(std::time::Instant::now());
                    unsafe { SetTimer(Some(self.host), TIMER_HOLD_EARLY, wait, None) };
                    crate::log!("fly: copy of {} shown ahead of its minimize", window_label(front));
                }
            }
            ALT_F4 if ready => self.show_ghost_early("Alt+F4", 1500),
            _ => {}
        }
    }

    fn show_ghost_early(&mut self, why: &str, wait: u32) {
        let Some(g) = self.ghost.as_ref() else {
            return;
        };
        if g.show_now() {
            self.ghost_early = Some(std::time::Instant::now());
            unsafe { SetTimer(Some(self.host), TIMER_GHOST_EARLY, wait, None) };
            if cfg!(debug_assertions) {
                crate::log!("ghost: {} shown ahead, {why}", g.label);
            }
        }
    }

    /// A window already on the screen comes to the front (a click on it,
    /// on its close button perhaps): its still at once, rather than with
    /// its minimize copy a moment later. Not for a window just shown or
    /// restored: Windows may still be animating it.
    fn early_ghost(&mut self, window: HWND) {
        // Just after a close, the window coming forward waits for its
        // copy (taken with the minimize one, 400 ms later): taking it now
        // holds this thread up to 50 ms, and the closed window's fade
        // with it.
        if !self.fading_ghosts.is_empty()
            || self.no_transitions != Some(window.0 as isize)
            || unsafe { IsIconic(window) }.as_bool()
            || !unsafe { IsWindowVisible(window) }.as_bool()
            || shown_lately(window, 600)
        {
            return;
        }
        self.ensure_flights();
        if self.flights.is_none() {
            return;
        }
        if let Some(frame) = self.frames.get(&(window.0 as isize)).copied() {
            crate::fly::set_floor(self.shell_floor());
            self.prepare_ghost(window, frame, "activated", false);
        }
    }

    /// The window in front changed size or title: a new still of it, a
    /// moment later, and not too often (some titles tick).
    fn retake_ghost_soon(&mut self) {
        if self.ghost.is_some() {
            unsafe { SetTimer(Some(self.host), TIMER_GHOST_RETAKE, GHOST_RETAKE_WAIT_MS, None) };
        }
    }

    fn on_ghost_retake(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.host), TIMER_GHOST_RETAKE);
        }
        let Some(window) = self.ghost.as_ref().map(|g| g.window) else {
            return;
        };
        if let Some(left) = self
            .ghost_taken
            .map(|t| GHOST_RETAKE_EVERY.saturating_sub(t.elapsed()))
            .filter(|d| !d.is_zero())
        {
            unsafe {
                SetTimer(Some(self.host), TIMER_GHOST_RETAKE, left.as_millis() as u32 + 1, None)
            };
            return;
        }
        if unsafe { IsIconic(window) }.as_bool() || !unsafe { IsWindowVisible(window) }.as_bool() {
            return;
        }
        self.remember_frame(window);
        if let Some(frame) = self.frames.get(&(window.0 as isize)).copied() {
            self.prepare_ghost(window, frame, "changed", true);
        }
    }

    /// The window `hwnd` hid, was destroyed or cloaked, or showed again.
    fn ghost_event(&mut self, event: u32, hwnd: HWND) {
        match event {
            EVENT_OBJECT_HIDE | EVENT_OBJECT_DESTROY | EVENT_OBJECT_CLOAKED => {
                if !self.ghost.as_ref().is_some_and(|g| g.window == hwnd) {
                    // The window in front closed with no still at all:
                    // said, as the closes that were not animated were not.
                    let closed = match event {
                        EVENT_OBJECT_HIDE => !unsafe { IsIconic(hwnd) }.as_bool(),
                        EVENT_OBJECT_CLOAKED => {
                            crate::ghost::cloak_of(hwnd)
                                == Some(windows::Win32::Graphics::Dwm::DWM_CLOAKED_APP)
                        }
                        _ => false,
                    };
                    if closed && self.no_transitions == Some(hwnd.0 as isize) {
                        self.counters.ghost_unready += 1;
                        crate::log!("ghost: {} closed with no still", window_label(hwnd));
                    }
                    return;
                }
                let shown = self.ghost.as_ref().is_some_and(|g| g.is_shown());
                if shown && let Some(mut g) = self.ghost.take() {
                    if let Some(at) = self.ghost_early.take() {
                        crate::log!(
                            "ghost: {} went {} ms after its still was shown",
                            g.label,
                            at.elapsed().as_millis()
                        );
                    }
                    // Shown by the event callback already.
                    match g.play(self.host, WM_APP_GHOST) {
                        Ok(()) => {
                            self.counters.ghost_closes += 1;
                            crate::log!(
                                "ghost: {} {}, its still fades",
                                g.label,
                                if event == EVENT_OBJECT_CLOAKED { "cloaked by its app" } else { "closed" }
                            );
                        }
                        Err(e) => crate::log!("ghost: no fade ({e})"),
                    }
                    self.fading_ghosts.push(g);
                    // Dropped once the compositor says its fade is over;
                    // this timer only if it never does.
                    let wait = Motion::Windows.wait(crate::ghost::FADE.as_millis() as u64)
                        + crate::ghost::FADE_SAFETY.as_millis() as u32
                        + 30;
                    unsafe { SetTimer(Some(self.host), TIMER_GHOST_DONE, wait, None) };
                } else if event == EVENT_OBJECT_DESTROY {
                    self.ghost = None;
                } else if event == EVENT_OBJECT_HIDE
                    && !unsafe { IsIconic(hwnd) }.as_bool()
                    && self.ghost.as_ref().is_some_and(|g| !g.is_armed())
                {
                    self.counters.ghost_unready += 1;
                    crate::log!("ghost: {} hid before its still was ready", window_label(hwnd));
                }
            }
            EVENT_OBJECT_SHOW | EVENT_OBJECT_UNCLOAKED => {
                // Shown ahead of a close, and the app asks something first
                // (a "save?" window of its own): the still goes.
                if self.ghost_early.is_some()
                    && let Some(g) = self.ghost.as_ref().filter(|g| g.window != hwnd && g.is_shown())
                {
                    let pid = |w: HWND| {
                        let mut p = 0;
                        unsafe { GetWindowThreadProcessId(w, Some(&mut p)) };
                        p
                    };
                    if pid(hwnd) == pid(g.window) && pid(hwnd) != 0 {
                        crate::log!("ghost: {} asks before closing, its still hidden again", g.label);
                        g.hide_again();
                        self.ghost_early = None;
                    }
                }
                // Back at once (hidden for a moment, not closed).
                let before = self.fading_ghosts.len();
                self.fading_ghosts.retain(|g| g.window != hwnd);
                if self.fading_ghosts.len() != before {
                    crate::log!("ghost: {} came back, its still dropped", window_label(hwnd));
                }
                if let Some(g) = self.ghost.as_ref().filter(|g| g.window == hwnd) {
                    g.arm();
                }
            }
            EVENT_SYSTEM_MINIMIZESTART => {
                // Taken again once it comes back to the front.
                if self.ghost.as_ref().is_some_and(|g| g.window == hwnd) {
                    self.ghost = None;
                }
            }
            EVENT_OBJECT_NAMECHANGE if self.ghost.as_ref().is_some_and(|g| g.window == hwnd) => {
                self.retake_ghost_soon();
            }
            _ => {}
        }
    }

    /// A window starts minimizing: its native animation off at once, and
    /// a copy of it flies into its dock icon (see fly.rs).
    fn fly_to_dock(&mut self, window: HWND) {
        // Shown already by the event callback; dropped (hidden) below if
        // the window does not fly.
        let hold = self
            .hold
            .take_if(|h| h.window == window)
            .map(crate::fly::Hold::taken);
        if self
            .last_flight
            .is_some_and(|(w, at)| w == window.0 as isize && at.elapsed() < Duration::from_millis(600))
        {
            return;
        }
        let Some(dock) = self.flight_dock(window) else {
            return;
        };
        let Some(to) = self.docks[dock].icon_screen_rect(window) else {
            return;
        };
        // Its own animation must have been off beforehand (the window in
        // front): if not, Windows is already playing it, and a genie
        // after it would show the window twice (and the thumbnail takes
        // 100 ms to come while it plays, measured).
        let raw = window.0 as isize;
        let why = if self.no_transitions == Some(raw) {
            "the window in front"
        } else if self
            .recent_front
            .is_some_and(|(w, at)| w == raw && at.elapsed() < Duration::from_millis(500))
        {
            "the window in front a moment ago"
        } else if cfg!(debug_assertions) && DEMO.with(|d| d.get()) == raw {
            "the demo window"
        } else {
            crate::log!(
                "fly: {} minimizing with its own animation on, left to it",
                window_label(window)
            );
            return;
        };
        let open = self.docks[dock].is_open();
        crate::log!(
            "fly: {} minimizing, {why}, into dock {dock} ({}), heard {} ms after, copy {}",
            window_label(window),
            if open { "open" } else { "brought up" },
            MINIMIZE_HEARD.with(|m| m.get()),
            if hold.is_some() { "prepared" } else { "made now" }
        );
        crate::fly::set_transitions(window, false);
        if let Some(id) = self.start_flight(window, to, hold, false) {
            self.flight_docks.insert(id, dock);
            if open {
                self.receive(dock);
            } else {
                self.receive_after = Some(dock);
            }
            self.last_flight = Some((raw, std::time::Instant::now()));
            // The flight turns them back on when it lands; coming back to
            // the front, the window has them turned off again.
            if self.no_transitions == Some(raw) {
                self.no_transitions = None;
            }
        } else {
            crate::fly::set_transitions(window, true);
        }
    }

    fn ensure_flights(&mut self) {
        if self.flights.is_none() && self.flights_on() {
            match crate::fly::Flights::new(self.host, WM_APP_FLIGHT) {
                Ok(f) => {
                    f.warm();
                    self.flights = Some(f);
                }
                Err(e) => crate::log!("fly: {e}"),
            }
        }
    }

    fn start_flight(
        &mut self,
        window: HWND,
        icon: RECT,
        hold: Option<crate::fly::Hold>,
        opening: bool,
    ) -> Option<usize> {
        self.ensure_flights();
        crate::fly::set_floor(self.shell_floor());
        let flights = self.flights.as_mut()?;
        // The prepared copy's frame, read when it was placed, over the one
        // remembered from the window's last move.
        let frame = hold
            .as_ref()
            .map(|h| h.frame)
            .or_else(|| self.frames.get(&(window.0 as isize)).copied());
        let started = flights.start(&self.gfx, window, icon, frame, hold, opening, None);
        if started.is_some() {
            self.counters.flights += 1;
        }
        started
    }

    /// Debug builds, `TASKLESS_DEMO_FLIGHT=<window class>`: a window of
    /// that class is treated as the window in front (its transitions
    /// turned off by Taskless, as for the real one), and once minimized
    /// it is opened from the dock 1.5 s later, as by a click. Lets a test
    /// window show both flights without taking the focus.
    #[cfg(debug_assertions)]
    fn demo_flight(&mut self, event: u32, hwnd: HWND, object: i32, child: i32) {
        if object != OBJID_WINDOW.0 || child != CHILDID_SELF as i32 {
            return;
        }
        let Ok(class) = std::env::var("TASKLESS_DEMO_FLIGHT") else {
            return;
        };
        if event > 1 && taskbar::class_of(hwnd) != class {
            return;
        }
        if event == EVENT_OBJECT_SHOW {
            // Again once it is fully shown, as for a window coming to the
            // front (set while it is being shown, it may not hold).
            DEMO.with(|d| d.set(hwnd.0 as isize));
            unsafe { SetTimer(Some(self.host), TIMER_DEMO_FRONT, 400, None) };
        } else if event == 1 {
            let window = HWND(DEMO.with(|d| d.get()) as _);
            crate::log!("demo flight: {} treated as in front", window_label(window));
            // As for the window in front: transitions off, a copy
            // prepared (it may not be a dock item yet).
            let raw = window.0 as isize;
            if let Some(previous) = self.no_transitions.replace(raw)
                && previous != raw
            {
                crate::fly::set_transitions(HWND(previous as _), true);
            }
            crate::fly::set_transitions(window, false);
            self.hold = None;
            self.prepare_hold();
        } else if event == EVENT_SYSTEM_MINIMIZESTART {
            DEMO.with(|d| d.set(hwnd.0 as isize));
            let wait = (1500.0 * crate::fly::time_scale()) as u32;
            unsafe { SetTimer(Some(self.host), TIMER_DEMO_OPEN, wait, None) };
        } else if event == 0 {
            // The timer.
            let window = HWND(DEMO.with(|d| d.get()) as _);
            let dock = self
                .docks
                .iter()
                .position(|d| d.items.iter().any(|i| i.windows.contains(&window)));
            crate::log!("demo flight: opening {} from dock {dock:?}", window_label(window));
            if !dock.is_some_and(|d| self.open_from_dock(d, window)) {
                restore_from_dock(window);
            }
        }
    }

    /// Once the last flight is over, a full-screen start announced during
    /// it is looked at again.
    fn after_flight(&mut self) {
        self.displays.schedule(self.host);
        if let Some(dock) = self.receive_after.take() {
            self.receive(dock);
        }
        if self.flying() {
            return;
        }
        if self.launch_pending.is_empty() {
            self.unwatch_launched();
        }
        self.flight_docks.clear();
        self.flight_aims.clear();
        if self.fullscreen_deferred {
            unsafe { SetTimer(Some(self.host), TIMER_FULLSCREEN_RETRY, 150, None) };
        }
        // The docks that came up may go again, a moment after the landing.
        unsafe { SetTimer(Some(self.host), TIMER_RECEIVED, Motion::Windows.wait(600), None) };
    }

    /// A dock click on a minimized window: it comes out of its icon, and
    /// is restored when the genie lands. False if it cannot fly.
    fn open_from_dock(&mut self, dock: usize, window: HWND) -> bool {
        if !self.flights_on() {
            return false;
        }
        if self.flights.as_ref().is_some_and(|f| f.opening(window)) {
            return true;
        }
        let Some(icon) = self.docks.get(dock).and_then(|d| d.icon_screen_rect(window)) else {
            return false;
        };
        crate::fly::set_transitions(window, false);
        if let Some(id) = self.start_flight(window, icon, None, true) {
            self.flight_docks.insert(id, dock);
            if let Err(e) = self.docks[dock].brace(&self.gfx, &crate::dock::Aim::Window(window)) {
                crate::log!("dock: {e}");
            }
            self.receive(dock);
            self.last_flight = Some((window.0 as isize, std::time::Instant::now()));
            true
        } else {
            false
        }
    }

    /// Launch `target` or a new File Explorer window on a worker thread.
    /// Opening a shortcut can block for 200 to 500 ms. The UI thread must
    /// capture the new window before it appears in place. Report the result
    /// with `WM_APP_LAUNCHED`.
    fn launch_in_background(&self, name: String, key: String, target: String, explorer_window: bool) {
        let host = self.host.0 as isize;
        let spawned = std::thread::Builder::new()
            .name("launch".into())
            .spawn(move || {
                use windows::Win32::System::Com::*;
                unsafe {
                    let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
                }
                let ok = if explorer_window {
                    apps::new_explorer_window()
                } else {
                    apps::try_launch(&target)
                };
                unsafe { CoUninitialize() };
                let back = Box::into_raw(Box::new(Launched { name, key, target }));
                let posted = unsafe {
                    PostMessageW(
                        Some(HWND(host as _)),
                        WM_APP_LAUNCHED,
                        WPARAM(ok as usize),
                        LPARAM(back as isize),
                    )
                };
                if posted.is_err() {
                    drop(unsafe { Box::from_raw(back) });
                }
            });
        if let Err(e) = spawned {
            crate::log!("launch: no thread ({e})");
        }
    }

    /// A launch returned: logged; refused, nothing is waited for.
    fn on_launched(&mut self, ok: bool, launched: Launched) {
        crate::log!(
            "click: {}: launch {:?} -> {}",
            launched.name,
            launched.target,
            if ok { "ok" } else { "refused" }
        );
        if !ok {
            self.launching.remove(&launched.key);
            self.launches
                .retain(|l| l.key.as_deref() != Some(launched.key.as_str()));
        }
    }

    /// Track the window launched by clicking `item` so it can animate from
    /// the dock.
    fn expect_launch(&mut self, dock: usize, item: &dock_model::Item) -> bool {
        if !self.flights_on() {
            return false;
        }
        let Some(app) = dock_model::launch_identity(item) else {
            crate::log!("launch: {}: no app to wait for", item.key);
            return false;
        };
        let known: Vec<HWND> = self
            .tracker
            .windows
            .iter()
            .filter(|t| app.same_app(&t.identity))
            .map(|t| t.hwnd)
            .collect();
        crate::log!(
            "launch: waiting for a new window of {} ({} open already)",
            app.key(),
            known.len()
        );
        self.launches.retain(|l| !l.app.same_app(&app));
        self.launches.push(Launch {
            at: std::time::Instant::now(),
            app,
            known,
            dock: Some(dock),
            item: (item.kind == Kind::Trash).then(|| item.key.clone()),
            key: Some(item.key.clone()),
        });
        self.pre_hide_in_background();
        true
    }

    /// Some apps reuse a hidden or cloaked window without a creation event.
    /// Move candidate windows out of view before launch to avoid a flash.
    /// Restore unused windows once all pending launches finish (see
    /// `release_pre_hidden`).
    fn pre_hide_in_background(&mut self) {
        unsafe extern "system" fn each(hwnd: HWND, data: LPARAM) -> BOOL {
            unsafe { (*(data.0 as *mut Vec<HWND>)).push(hwnd) };
            TRUE
        }
        let mut all: Vec<HWND> = Vec::new();
        unsafe {
            let _ = EnumWindows(Some(each), LPARAM(&mut all as *mut _ as isize));
        }
        let own = std::process::id();
        for hwnd in all {
            // Cloaked by the shell: on another virtual desktop, not hidden.
            let cloak = crate::ghost::cloak_of(hwnd).unwrap_or(0);
            if cloak != 0 && cloak != windows::Win32::Graphics::Dwm::DWM_CLOAKED_APP {
                continue;
            }
            let shown = unsafe { IsWindowVisible(hwnd) }.as_bool() && cloak == 0;
            if shown
                || unsafe { IsIconic(hwnd) }.as_bool()
                || !crate::shell::tracker::could_be_app_window(hwnd, own)
            {
                continue;
            }
            self.pre_hide(hwnd, true);
        }
    }

    /// If `window` (identified as `identity`) is the new window of an app
    /// launched from the dock: out of sight at once (moved below the
    /// screens, Windows' own opening animation off) until it has drawn,
    /// then it comes out of the dock and is put back.
    fn catch_launched(&mut self, window: HWND, identity: &apps::Identity, how: &str) {
        if self.launch_pending.iter().any(|p| p.window == window) {
            return;
        }
        let Some(i) = self.launches.iter().position(|l| {
            l.waiting() && launched_by(l, window, identity)
        }) else {
            return;
        };
        let launch = self.launches.remove(i);
        // Its window came: a click on its item may launch it again (once
        // this window is closed) instead of waiting for it.
        if let Some(key) = &launch.key {
            self.launching.remove(key);
        }
        if unsafe { IsIconic(window).as_bool() } {
            crate::log!("fly: {} launched minimized", window_label(window));
            return;
        }
        if apps::keeps_own_animations(window) {
            // It opens as Windows shows it: it cannot be moved out of
            // sight, or nothing of Taskless's can come above it.
            if let Some(rect) = self.pre_hidden.remove(&(window.0 as isize)) {
                back_in_place(window, rect);
                crate::fly::set_transitions(window, true);
            }
            crate::log!(
                "fly: {} launched, it keeps its own animations: no flight",
                window_label(window)
            );
            return;
        }
        let caught = match self.pre_hidden.remove(&(window.0 as isize)) {
            // Out of sight since it was created: its place is the one it
            // had then (or the one its app gave it since).
            Some(place) => window_rects(window).map(|(now, visible)| {
                if now.top >= below_screens() - 1 {
                    let (dx, dy) = (place.left - now.left, place.top - now.top);
                    (place, shifted(visible, dx, dy))
                } else {
                    send_below(window, now.left);
                    (now, visible)
                }
            }),
            None => hide_launched(window),
        };
        let Some((rect, visible)) = caught else {
            crate::log!("fly: {} launched, but its place is unknown", window_label(window));
            return;
        };
        let (rect, visible) = self.launch_frame(window, rect, visible);
        self.watch_launched(window);
        // How long it was in sight before Taskless heard of it (the move
        // itself is asynchronous: it happens when the app's thread gets to
        // it).
        let heard = SHOWN
            .with(|s| s.borrow().iter().rev().find(|e| e.0 == window.0 as isize).copied())
            .map(|(_, at)| {
                let now = unsafe { windows::Win32::System::SystemInformation::GetTickCount() };
                format!(", {} ms after it showed", now.wrapping_sub(at))
            })
            .unwrap_or_default();
        crate::log!(
            "fly: {} launched{}, seen {} {} ms after the click{}, moved out of sight",
            window_label(window),
            launch
                .item
                .as_deref()
                .map(|k| format!(" from {k}"))
                .unwrap_or_default(),
            how,
            launch.at.elapsed().as_millis(),
            heard
        );
        self.launch_pending.push(Pending {
            window,
            rect,
            visible,
            dock: launch.dock,
            item: launch.item,
            at: std::time::Instant::now(),
        });
        unsafe { SetTimer(Some(self.host), TIMER_LAUNCH, 150, None) };
    }

    /// The launched windows have drawn: they come out of the dock clicked
    /// (or, if it does not show their item, the one a minimize would use).
    fn launch_pending_flights(&mut self) {
        // A window still cloaked has not drawn: it waits to uncloak (2 s at
        // most).
        let (waiting, ready): (Vec<Pending>, Vec<Pending>) = std::mem::take(&mut self.launch_pending)
            .into_iter()
            .partition(|p| {
                crate::shell::tracker::is_cloaked(p.window)
                    && p.at.elapsed() < Duration::from_secs(2)
            });
        self.launch_pending = waiting;
        if !self.launch_pending.is_empty() {
            // Looked at again even if their uncloaking is missed.
            unsafe { SetTimer(Some(self.host), TIMER_LAUNCH, 250, None) };
        }
        for p in ready {
            // The move is asynchronous: an app busy starting may not have
            // made it yet, and then its window shows in place.
            let mut now = RECT::default();
            if unsafe { GetWindowRect(p.window, &mut now) }.is_ok() && now.top == p.rect.top {
                crate::log!(
                    "fly: {} still in place {} ms after it was caught: its app has not moved it yet",
                    window_label(p.window),
                    p.at.elapsed().as_millis()
                );
            }
            if crate::shell::tracker::is_cloaked(p.window) {
                crate::log!("fly: {} launched, but stayed cloaked", window_label(p.window));
                back_in_place(p.window, p.rect);
                continue;
            }
            let aim = match &p.item {
                Some(key) => crate::dock::Aim::Item(key.clone()),
                None => crate::dock::Aim::Window(p.window),
            };
            let shows = |d: usize| {
                self.docks
                    .get(d)
                    .is_some_and(|d| d.icon_screen_rect_at(&aim).is_some())
            };
            let dock = p
                .dock
                .filter(|&d| shows(d))
                .or_else(|| self.flight_dock(p.window).filter(|&d| shows(d)));
            let icon = dock.and_then(|d| self.docks[d].icon_screen_rect_at(&aim));
            let started = icon.and_then(|icon| {
                self.start_flight_launch(p.window, icon, p.rect, p.visible)
            });
            match (started, dock) {
                (Some(id), Some(dock)) => {
                    self.flight_docks.insert(id, dock);
                    if let Some(key) = p.item {
                        self.flight_aims.insert(id, key);
                    }
                    if let Err(e) = self.docks[dock].brace(&self.gfx, &aim) {
                        crate::log!("dock: {e}");
                    }
                    self.receive(dock);
                    self.last_flight = Some((p.window.0 as isize, std::time::Instant::now()));
                }
                _ => {
                    crate::log!(
                        "fly: {} launched, but could not come out of the dock",
                        window_label(p.window)
                    );
                    back_in_place(p.window, p.rect);
                }
            }
        }
    }

    /// Track moves while the launched window is hidden. Apps may reposition
    /// themselves after showing, exposing the window alongside its animated
    /// copy.
    fn watch_launched(&mut self, window: HWND) {
        LAUNCH_WATCHED.with(|w| w.borrow_mut().push(window.0 as isize));
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
        if pid == 0 || self.launch_hooks.iter().any(|(p, _)| *p == pid) {
            return;
        }
        let hook = unsafe {
            windows::Win32::UI::Accessibility::SetWinEventHook(
                EVENT_OBJECT_LOCATIONCHANGE,
                EVENT_OBJECT_LOCATIONCHANGE,
                None,
                Some(launch_location_event),
                pid,
                0,
                WINEVENT_OUTOFCONTEXT,
            )
        };
        if !hook.is_invalid() {
            self.launch_hooks.push((pid, hook));
        }
    }

    fn unwatch_launched(&mut self) {
        LAUNCH_WATCHED.with(|w| w.borrow_mut().clear());
        for (_, hook) in self.launch_hooks.drain(..) {
            unsafe {
                let _ = windows::Win32::UI::Accessibility::UnhookWinEvent(hook);
            }
        }
    }

    /// A launched app's window, just created: out of sight before it
    /// shows, its place kept. Caught as launched when it shows.
    fn pre_hide(&mut self, window: HWND, only_known: bool) {
        let raw = window.0 as isize;
        if self.pre_hidden.contains_key(&raw) {
            return;
        }
        // A frame or a title bar: a window to show. Apps also make plenty
        // of hidden helper windows (Task Manager about ten: OLE, XAML,
        // tray messages), which stay where they are.
        let style = unsafe { GetWindowLongW(window, GWL_STYLE) } as u32;
        if style & (WS_CAPTION.0 | WS_THICKFRAME.0) == 0 {
            return;
        }
        // An elevated app's window cannot be moved without the admin
        // helper, and one always on top stays above the genie: it then
        // opens as Windows shows it.
        if apps::keeps_own_animations(window) {
            return;
        }
        let identity = apps::window_identity(window);
        let known = self
            .launches
            .iter()
            .any(|l| l.waiting() && launched_by(l, window, &identity));
        // During launch, briefly hide new windows whose app ID is still
        // pending. Restore unrelated windows as soon as their identity is
        // known (see `confirm_launched`).
        let early = self
            .launches
            .iter()
            .any(|l| l.waiting() && l.at.elapsed() < Duration::from_secs(4));
        if !known && (only_known || !early) {
            return;
        }
        let mut rect = RECT::default();
        if unsafe { GetWindowRect(window, &mut rect) }.is_err() {
            return;
        }
        crate::fly::set_transitions(window, false);
        send_below(window, rect.left);
        // Transparent too: its app may show it in place before it can be
        // taken out of sight again (File Explorer, see fade.rs).
        if known {
            crate::fade::fade(window);
        }
        self.pre_hidden.insert(raw, rect);
        self.watch_launched(window);
        crate::log!(
            "fly: {} created, out of sight before it shows{}",
            window_label(window),
            if known { "" } else { " (its app not known yet)" }
        );
    }

    /// Windows out of sight since their creation that showed without
    /// being known as the launched app: known now, they come out of the
    /// dock; else they were another app's, and go back where they were.
    fn confirm_launched(&mut self) {
        for raw in std::mem::take(&mut self.unconfirmed) {
            let window = HWND(raw as _);
            if !self.pre_hidden.contains_key(&raw) || self.launch_pending.iter().any(|p| p.window == window) {
                continue;
            }
            if !unsafe { IsWindow(Some(window)) }.as_bool() {
                self.pre_hidden.remove(&raw);
                continue;
            }
            let identity = apps::window_identity(window);
            self.catch_launched(window, &identity, "known a moment after it showed");
            if self.launch_pending.iter().any(|p| p.window == window) {
                continue;
            }
            if let Some(rect) = self.pre_hidden.remove(&raw) {
                back_in_place(window, rect);
                crate::fly::set_transitions(window, true);
                crate::log!("fly: {} was not the launched app: back in place", window_label(window));
            }
        }
    }

    /// Windows taken out of sight at creation that never showed as
    /// launched (no launch waits any more): back where they were.
    fn release_pre_hidden(&mut self) {
        for (w, rect) in std::mem::take(&mut self.pre_hidden) {
            let window = HWND(w as _);
            if unsafe { IsWindow(Some(window)) }.as_bool() {
                back_in_place(window, rect);
                crate::fly::set_transitions(window, true);
            }
        }
    }

    /// A launched window moved. Back in sight while it should wait below
    /// the screens: its app placed it. It goes below again, and lands
    /// where its app put it.
    fn launched_moved(&mut self, window: HWND) {
        let Some((rect, visible)) = window_rects(window) else {
            return;
        };
        if rect.top >= below_screens() - 1 {
            // Taskless's own move out of sight.
            return;
        }
        let (rect, visible) = self.launch_frame(window, rect, visible);
        let raw = window.0 as isize;
        let pending = self.launch_pending.iter_mut().find(|p| p.window == window);
        let moved = match pending {
            Some(p) => {
                p.rect = rect;
                p.visible = visible;
                true
            }
            None if self.pre_hidden.contains_key(&raw) => {
                self.pre_hidden.insert(raw, rect);
                true
            }
            None => self
                .flights
                .as_mut()
                .is_some_and(|f| f.retarget(&self.gfx, window, rect, visible)),
        };
        if moved {
            let started = std::time::Instant::now();
            send_below(window, rect.left);
            crate::log!(
                "fly: {} placed by its app at ({}, {}) while out of sight: back below in {} µs, \
                 it lands there",
                window_label(window),
                rect.left,
                rect.top,
                started.elapsed().as_micros()
            );
        }
    }

    fn start_flight_launch(
        &mut self,
        window: HWND,
        icon: RECT,
        rect: RECT,
        visible: RECT,
    ) -> Option<usize> {
        self.ensure_flights();
        crate::fly::set_floor(self.shell_floor());
        // Opaque again for the genie's capture, out of sight still.
        crate::fade::show(window);
        let flights = self.flights.as_mut()?;
        let started = flights.start(
            &self.gfx,
            window,
            icon,
            None,
            None,
            true,
            Some((rect, visible)),
        );
        if started.is_some() {
            self.counters.flights += 1;
        }
        started
    }

    /// Prefer the visible dock on the window's display for minimizing.
    /// Otherwise use another visible dock showing the app, or reveal the
    /// local dock.
    fn flight_dock(&self, window: HWND) -> Option<usize> {
        let monitor = unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) };
        let shows = |d: &Dock| d.icon_screen_rect(window).is_some();
        let own = self
            .docks
            .iter()
            .position(|d| d.monitor.handle == monitor && shows(d));
        own.filter(|&i| self.docks[i].is_open())
            .or_else(|| self.docks.iter().position(|d| d.is_open() && shows(d)))
            .or(own)
            .or_else(|| self.docks.iter().position(shows))
    }

    /// Keeps dock `dock` up while a window pours into it or out of it.
    fn receive(&mut self, dock: usize) {
        if let Some(d) = self.docks.get_mut(dock)
            && let Err(e) = d.set_receiving(&self.gfx, true)
        {
            crate::log!("dock: {e}");
        }
    }

    /// The highest app window in the stacking order (the one last used),
    /// among the tracked ones, not minimized.
    fn topmost_app_window(&self) -> Option<HWND> {
        unsafe {
            let mut w = GetTopWindow(None).ok()?;
            loop {
                if self.tracker.windows.iter().any(|t| t.hwnd == w)
                    && IsWindowVisible(w).as_bool()
                    && !IsIconic(w).as_bool()
                {
                    return Some(w);
                }
                w = GetWindow(w, GW_HWNDNEXT).ok()?;
            }
        }
    }

    /// Windows fly into the dock and out of it: on, and animations not
    /// turned off.
    fn flights_on(&self) -> bool {
        let own = self.config.animations.windows;
        self.config.dock.minimize_into_dock && own.or(self.config.general.animation_speed) > 0.0
    }

    /// Puts the animation settings into effect.
    fn apply_animation_settings(&self) {
        match self.gfx.set_animation_speed(self.config.general.animation_speed) {
            Ok(rate) => crate::motion::apply(&self.config, rate),
            Err(e) => crate::log!("animation speed: {e}"),
        }
        crate::fly::set_straight(self.config.dock.minimize_effect == "scale");
    }

    /// The lowest of the bars and docks among the windows kept on top.
    fn shell_floor(&self) -> Option<HWND> {
        let mut lowest = None;
        unsafe {
            let mut w = GetTopWindow(None).ok()?;
            loop {
                if GetWindowLongW(w, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 == 0 {
                    break;
                }
                if self.bars.iter().any(|b| b.hwnd == w) || self.docks.iter().any(|d| d.hwnd == w)
                {
                    lowest = Some(w);
                }
                match GetWindow(w, GW_HWNDNEXT) {
                    Ok(next) => w = next,
                    Err(_) => break,
                }
            }
        }
        lowest
    }

    fn is_own_window(&self, hwnd: HWND) -> bool {
        hwnd == self.host
            || self.bars.iter().any(|b| b.hwnd == hwnd)
            || self.docks.iter().any(|d| d.hwnd == hwnd)
            || self.menu.as_ref().is_some_and(|(m, _)| m.hwnd == hwnd)
            || self.start.as_ref().is_some_and(|p| p.hwnd == hwnd)
            || self.closing_starts.iter().any(|p| p.hwnd == hwnd)
            || self.search.as_ref().is_some_and(|p| p.hwnd == hwnd)
            || self.control.as_ref().is_some_and(|c| c.hwnd == hwnd)
            || self.hardware.as_ref().is_some_and(|h| h.hwnd == hwnd)
            || self.closing_hardware.iter().any(|h| h.hwnd == hwnd)
            || self.calendar.as_ref().is_some_and(|c| c.hwnd == hwnd)
            || self.closing_calendar.iter().any(|c| c.hwnd == hwnd)
            || self.osd.as_ref().is_some_and(|o| o.hwnd == hwnd)
            || self.settings.as_ref().is_some_and(|s| s.hwnd == hwnd)
            || self.switcher.as_ref().is_some_and(|s| s.hwnd == hwnd)
            || self.closing_switchers.iter().any(|s| s.hwnd == hwnd)
    }

    fn clock_text(&self) -> String {
        clock_text(&self.locale, &self.config.topbar.date_format, &self.config.topbar.time_format)
    }

    fn render_bars(&mut self) {
        for i in 0..self.bars.len() {
            self.render_bar(i);
        }
    }

    fn render_bar(&mut self, i: usize) {
        if i >= self.bars.len() {
            return;
        }
        self.counters.bar_renders += 1;
        let modules = self
            .config
            .topbar
            .modules
            .iter()
            .filter_map(|m| Some((m.clone(), format::module(m, &self.snapshot, self.lang)?)))
            .collect();
        let content = topbar::Content {
            app: if self.config.topbar.show_active_app {
                self.active_app.clone()
            } else {
                String::new()
            },
            modules,
            clock: self.clock_text(),
            network_glyph: '\u{E839}',
            sound_glyph: self.sound_glyph(),
            lang: self.lang,
            tray: if i == self.tray_bar() {
                self.tray_shown()
                    .0
                    .into_iter()
                    .map(|t| topbar::TrayGlyph {
                        key: t.key(),
                        size: t.size,
                        pixels: t.pixels.clone(),
                    })
                    .collect()
            } else {
                Vec::new()
            },
            tray_more: i == self.tray_bar() && !self.tray_shown().1.is_empty(),
        };
        if let Err(e) = self.bars[i].render(&self.gfx, &content) {
            crate::log!("top bar render: {e}");
        }
    }

    fn schedule_clock(&self) {
        let seconds = self.config.topbar.time_format.contains('s');
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        let period = if seconds { 1000 } else { 60_000 };
        let wait = period - (now.as_millis() % period as u128) as u32 + 20;
        unsafe {
            SetTimer(Some(self.host), TIMER_CLOCK, wait, None);
        }
    }

    fn reload_config(&mut self) {
        let (config, error) = config::load(&self.config_path);
        if let Some(e) = error {
            crate::log!("config error, keeping the previous settings: {e}");
            self.config_error = Some(e);
            self.sync_settings();
            return;
        }
        self.config_error = None;
        // After a slider's previews, its value is now in the file: apply it
        // from where the drag started, so what the previews left undone
        // (the items drawn at their new size) is done.
        if let Some(before) = self.previewed_from.take() {
            self.config = before;
            if config == self.config {
                // Dragged back to where it started: only the previews'
                // shortcuts are left to undo.
                self.restyle(true, true, false);
            }
        }
        if config != self.config {
            self.apply_config(config);
        }
        self.sync_settings();
    }

    /// Switches to `config`, redoing only what its changes need: the
    /// docks and bars are restyled in place, their windows kept.
    fn apply_config(&mut self, config: Config) {
        self.apply_config_as(config, false);
    }

    /// `quick`: a slider is being dragged; the docks keep their item
    /// images, stretched, until the value is written.
    fn apply_config_as(&mut self, config: Config, quick: bool) {
        let old = std::mem::replace(&mut self.config, config);
        if old.general.search_shortcut != self.config.general.search_shortcut {
            self.set_search_shortcut(self.config.general.search_shortcut);
        }
        let new = &self.config;
        let changes = config::changes(&old, new);
        let interval_changed = old.topbar.stats_interval_ms != new.topbar.stats_interval_ms;
        let dodge_changed = old.dock.auto_hide != new.dock.auto_hide;
        let pins_changed = old.dock.pinned != new.dock.pinned;
        let tray_changed = old.topbar.tray != new.topbar.tray;
        let flights_changed = old.dock.minimize_into_dock != new.dock.minimize_into_dock
            || old.general.animation_speed != new.general.animation_speed
            || old.animations.windows != new.animations.windows;
        let login_changed = old.general.start_at_login != new.general.start_at_login;
        let admin_changed =
            old.general.manage_admin_windows != new.general.manage_admin_windows;
        crate::shell::winkey::set(self.host, WM_APP_START, WM_APP_INPUT, new.general.own_start_menu);
        crate::shell::winkey::set_volume_keys(if new.general.own_volume_osd { WM_APP_VOLUME_KEY } else { 0 });
        crate::shell::winkey::set_alt_tab(WM_APP_SWITCH, new.alt_tab.taskless());
        if !new.alt_tab.taskless() {
            self.stills.clear();
            self.still_queue.clear();
        }
        if old.alt_tab.taskless() != new.alt_tab.taskless() {
            // Remembered even without a helper now, sent to it when it
            // comes.
            let message = if new.alt_tab.taskless() { WM_APP_SWITCH } else { 0 };
            crate::shell::elevated::alt_tab(self.host.0 as isize, message);
            if !new.alt_tab.taskless() {
                // Its session ended with the setting: nothing will close it.
                self.pending_switch = None;
                self.close_switcher(true);
            }
        }
        if !quick {
            crate::log!("config: {changes:?}");
        }
        self.size_stills();
        self.apply_animation_settings();
        self.locale = effective_locale(&self.config.general.locale);
        self.lang = Lang::from_locale(&self.locale);
        if interval_changed {
            if let Some(m) = &self.monitor {
                m.set_interval(Duration::from_millis(self.config.topbar.stats_interval_ms));
            }
            if let Some(hw) = self.hardware.as_mut() {
                hw.set_interval_ms(self.config.topbar.stats_interval_ms);
            }
        }
        if !self.config.topbar.own_clock_panel {
            self.close_calendar(false);
        } else if self.calendar.is_some()
            && (old.topbar.world_clocks != self.config.topbar.world_clocks
                || old.topbar.time_format != self.config.topbar.time_format
                || old.general.locale != self.config.general.locale)
        {
            self.refresh_calendar();
        }
        self.apply_taskbar_setting();
        if login_changed {
            crate::shell::autostart::sync(self.config.general.start_at_login);
        }
        if admin_changed {
            self.apply_admin_setting(true);
        }
        if flights_changed {
            self.ensure_flights();
        }
        if pins_changed {
            self.resolve_pinned();
        }
        if changes.any_ui() {
            self.restyle(changes.docks, changes.bars, quick);
        } else {
            if changes.items || pins_changed {
                self.refresh_dock();
            }
            if changes.bar_content {
                self.render_bars();
                self.schedule_clock();
            }
            if dodge_changed {
                self.update_dodge();
            }
        }
        if tray_changed {
            if self.config.topbar.tray != "off" {
                self.start_tray();
            } else {
                self.stop_tray();
            }
            self.render_bars();
        }
    }

    /// The docks and/or bars follow a new config. In place where they can
    /// (same window, state kept); a screen that gains one gets a new one,
    /// a screen that loses one has it destroyed, and only a dock or bar
    /// whose reserved space was switched is built anew.
    fn restyle(&mut self, docks: bool, bars: bool, quick: bool) {
        let mut changed = bars && self.update_bars(None);
        if docks {
            self.cancel_dock_drag();
            let monitors = self.dock_monitors();
            let mut old = std::mem::take(&mut self.docks);
            let mut docks_changed = false;
            for m in &monitors {
                if let Some(i) = old.iter().position(|d| d.monitor.name == m.name) {
                    let mut dock = old.remove(i);
                    match dock.restyle(&self.gfx, m, &self.config, self.lang, quick) {
                        Ok(true) => {
                            self.docks.push(dock);
                            continue;
                        }
                        Ok(false) => {}
                        Err(e) => crate::log!("dock restyle: {e}"),
                    }
                    dock.destroy();
                }
                docks_changed = true;
                match Dock::new(
                    &self.gfx,
                    SURFACE_CLASS,
                    m,
                    &self.config,
                    WM_APP_APPBAR,
                    self.lang,
                ) {
                    Ok(d) => self.docks.push(d),
                    Err(e) => crate::log!("dock on {}: {e}", m.name),
                }
            }
            for mut dock in old {
                docks_changed = true;
                dock.destroy();
            }
            if docks_changed {
                // Flights and overlay holds aim at docks by index.
                self.flight_docks.clear();
                self.flight_aims.clear();
                self.dock_press = None;
                self.dock_button = None;
                self.start_dock = None;
                changed = true;
            }
        }
        if changed {
            crate::log!("config: some docks or bars built anew or removed");
            self.recheck_fullscreen();
            let keys: Vec<isize> = self.fullscreen.keys().copied().collect();
            for key in keys {
                self.apply_fullscreen(key);
            }
            unsafe { SetTimer(Some(self.host), TIMER_WORKAREA, 300, None) };
            self.tray_area_sent = None;
            self.send_tray_area();
        }
        if bars {
            self.match_bars(false);
            self.render_bars();
        }
        if docks && !quick {
            // The same items, drawn at their new size.
            self.refresh_dock();
        }
        schedule_dodge();
    }

    fn rebuild(&mut self, reason: Rebuild) {
        self.close_search(true);
        self.close_hardware(false);
        self.close_calendar(false);
        if reason == Rebuild::Displays {
            self.close_switcher(true);
            self.stills.clear();
            self.still_queue.clear();
            self.size_stills();
            if self.config.alt_tab.taskless() {
                let windows: Vec<HWND> = self.tracker.windows.iter().map(|w| w.hwnd).collect();
                self.queue_stills(windows);
            }
        }
        self.update_bars(Some(reason));
        let before: Vec<isize> = self.docks.iter().map(|d| d.hwnd.0 as isize).collect();
        self.build_docks(Some(reason));
        let kept = self.docks.iter().filter(|d| before.contains(&(d.hwnd.0 as isize))).count();
        crate::log!("rebuild ({reason:?}): {kept} of {} docks kept", self.docks.len());
        self.displays.changed(self.host);
        if let Some(settings) = &mut self.settings {
            settings.refresh_displays(&self.gfx);
        }
        if let Some(b) = &self.brightness {
            b.read();
        }
        // New bars and docks start shown; screens may have changed.
        self.recheck_fullscreen();
        let kept: Vec<isize> = self.fullscreen.keys().copied().collect();
        self.detect_fullscreen();
        let foreground = unsafe { GetForegroundWindow() };
        self.check_fullscreen(foreground);
        for key in kept {
            if self.fullscreen.contains_key(&key) {
                self.apply_fullscreen(key);
            }
        }
        unsafe {
            SetTimer(Some(self.host), TIMER_WORKAREA, 300, None);
            // Explorer may reset rcWork while DWM is still reporting the
            // previous geometry. Give the final frames one separate check.
            SetTimer(Some(self.host), TIMER_WORKAREA_SETTLED, 1250, None);
        }
        schedule_dodge();
        self.refresh_dock();
        self.match_bars(false);
        self.render_bars();
        self.tray_area_sent = None;
        self.send_tray_area();
    }

    /// Windows Taskless holds away (launched windows below the screens,
    /// openings under way) go back: Taskless is quitting.
    fn release_windows(&mut self) {
        self.finish_scaling();
        self.release_pre_hidden();
        for p in std::mem::take(&mut self.launch_pending) {
            back_in_place(p.window, p.rect);
        }
        if let Some(flights) = self.flights.as_mut() {
            for arrival in flights.abandon() {
                arrive(arrival);
            }
        }
    }

    /// `ending`: with the Windows session, which does not wait.
    fn shutdown(&mut self, ending: bool) {
        self.cancel_dock_drag();
        self.set_search_shortcut(false);
        self.search = None;
        self.closing_searches.clear();
        if let Some(mut h) = self.hardware.take() {
            h.destroy();
        }
        for mut h in self.closing_hardware.drain(..) {
            h.destroy();
        }
        if let Some(mut c) = self.calendar.take() {
            c.destroy();
        }
        for mut c in self.closing_calendar.drain(..) {
            c.destroy();
        }
        if let Some(m) = &self.monitor {
            m.set_details(false);
        }
        self.displays.unregister(self.host);
        self.close_settings();
        crate::shell::elevated::quit();
        self.release_windows();
        self.ghost = None;
        self.fading_ghosts.clear();
        self.flights = None;
        if let Some(w) = self.no_transitions.take() {
            crate::fly::set_transitions(HWND(w as _), true);
        }
        let secs = self
            .counters
            .started
            .map(|t| t.elapsed().as_secs())
            .unwrap_or(0);
        self.counters.win_events_deferred = APP_DEFERRED.with(|n| n.get());
        self.counters.location_events = LOCATION_EVENTS.with(|n| n.get());
        for dock in &self.docks {
            let (approaches, inputs) = dock.approach_counts();
            self.counters.hint_approaches += approaches;
            self.counters.hint_raw_inputs += inputs;
            let (drawn, skipped, settled) = dock.refraction_counts();
            self.counters.refraction.0 += drawn;
            self.counters.refraction.1 += skipped;
            self.counters.refraction.2 += settled;
        }
        if let Some((_, hook)) = self.location_hook.take() {
            unsafe {
                let _ = windows::Win32::UI::Accessibility::UnhookWinEvent(hook);
            }
        }
        for (_, hook) in self.fullscreen_hooks.drain(..) {
            unsafe {
                let _ = windows::Win32::UI::Accessibility::UnhookWinEvent(hook);
            }
        }
        crate::log!("activity over {secs} s: {:?}", self.counters);
        self.stop_tray();
        if !ending {
            self.desktop.remember_now();
        }
        self.destroy_ui();
        restore_taskbar_if_hidden();
        if !ending {
            self.desktop.hand_back();
            self.handing_back = true;
        }
        self.state.taskbar_hidden = false;
        self.state.save();
        self.monitor = None;
        unsafe {
            let _ = DestroyWindow(self.host);
            PostQuitMessage(0);
        }
    }

    /// Follows moves and resizes of the foreground window (maximize, snap,
    /// drag), which fire no other event, by hooking its process only. Other
    /// windows rarely move while in the background.
    fn watch_foreground(&mut self, hwnd: HWND) {
        WATCHED.with(|w| w.set(hwnd.0 as isize));
        if self.is_own_window(hwnd) {
            return;
        }
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if pid == 0 || self.location_hook.is_some_and(|(p, _)| p == pid) {
            return;
        }
        if let Some((_, old)) = self.location_hook.take() {
            unsafe {
                let _ = windows::Win32::UI::Accessibility::UnhookWinEvent(old);
            }
        }
        let hook = unsafe {
            windows::Win32::UI::Accessibility::SetWinEventHook(
                EVENT_OBJECT_LOCATIONCHANGE,
                EVENT_OBJECT_LOCATIONCHANGE,
                None,
                Some(location_event),
                pid,
                0,
                WINEVENT_OUTOFCONTEXT,
            )
        };
        if !hook.is_invalid() {
            self.location_hook = Some((pid, hook));
        }
    }

    /// Coalesce the display, DPI and Explorer notifications. Rebuilding
    /// schedules a fresh work-area pass after registering the new bars.
    fn schedule_rebuild(&mut self, reason: Rebuild, delay: u32) {
        if self.pending_rebuild == Some(Rebuild::Explorer) && reason == Rebuild::Displays {
            return;
        }
        self.pending_rebuild = Some(reason);
        if unsafe { SetTimer(Some(self.host), TIMER_REBUILD, delay, None) } == 0 {
            self.pending_rebuild = None;
        }
    }

    fn reclaim_work_areas(&mut self) {
        if self.pending_rebuild.is_some() {
            return;
        }
        let hidden = TASKBAR_HIDDEN.load(Ordering::SeqCst);
        let monitors = win::monitors();
        let tops: Vec<_> = self.bars.iter()
            .filter(|bar| monitors.iter().any(|m| {
                m.name == bar.monitor.name && m.rect == bar.monitor.rect && m.scale == bar.scale()
            }))
            .filter_map(TopBar::reserved_strip)
            .collect();
        if !hidden && tops.is_empty() {
            return;
        }
        let docks: Vec<RECT> = self.docks.iter().filter_map(|d| d.reserved_strip()).collect();
        let n = taskbar::reclaim_work_areas(&monitors, &docks, &tops, hidden);
        if n > 0 {
            self.counters.work_area_reclaims += n as u64;
            schedule_dodge();
        }
    }

    /// Lets each top bar take the color of the window below it. `settled`:
    /// the window has had time to finish animating in and recoloring its
    /// frame, so an HDR measurement of it can be trusted.
    fn match_bars(&mut self, settled: bool) {
        let mut varying = false;
        for i in 0..self.bars.len() {
            let below = self.bars[i].window_below();
            let app = below.and_then(window_app);
            let white = below.and_then(|_| crate::hdr::sdr_white(&self.bars[i].monitor.name));
            let seen = &self.state.hdr_seen;
            // The gain learned for the color GDI reads now; else the app's
            // latest; else an ordinary app's (the display brightens it like
            // the bar).
            let tone = |color: crate::config::Color| {
                let white = white?;
                let app = app.as_deref().unwrap_or_default();
                let gain = crate::hdr::lookup(seen, app, [color.r, color.g, color.b])
                    .or_else(|| crate::hdr::latest(seen, app))
                    .unwrap_or(white);
                Some(crate::hdr::Tone { gain, white })
            };
            match self.bars[i].match_window_below(&self.gfx, below, tone) {
                Ok(true) => self.render_bar(i),
                Ok(false) => {}
                Err(e) => crate::log!("top bar color: {e}"),
            }
            if let (Some(window), Some(app), Some(white)) = (below, app, white) {
                varying |= crate::hdr::varies(&self.state.hdr_seen, &app, white);
                if settled {
                    self.measure_hdr(i, window, app, white);
                }
            }
        }
        self.bar_over_varying = varying;
    }

    /// Measure the displayed HDR color in the background for each new app
    /// and GDI color pair (see hdr.rs). An app can change rendering mode
    /// without a window event, so a change in GDI color triggers a new
    /// measurement. Wait 5 s between attempts or a minute after a failure.
    fn measure_hdr(&mut self, bar: usize, window: HWND, app: String, white: f32) {
        if !self.fullscreen.is_empty() {
            return;
        }
        // A near-black window cannot be measured, and needs no conversion
        // anyway (black stays black): wait until it shows some color.
        let Some(c) = self.bars[bar].raw_background() else {
            return;
        };
        if (c.r as u32 + c.g as u32 + c.b as u32) < 6 {
            return;
        }
        // A color learned in an earlier run is a first guess, measured once
        // more in this one: a reading taken mid-switch must not stick.
        let color = [c.r, c.g, c.b];
        if crate::hdr::lookup(&self.state.hdr_seen, &app, color).is_some()
            && self.hdr_confirmed.iter().any(|(a, k)| {
                *a == app && k.iter().zip(color).map(|(x, y)| x.abs_diff(y) as u32).sum::<u32>() <= 6
            })
        {
            return;
        }
        let spacing = match self.hdr_tried.get(&app) {
            Some((_, true)) => 5,
            Some((_, false)) => 60,
            None => 0,
        };
        if self
            .hdr_tried
            .get(&app)
            .is_some_and(|(t, _)| t.elapsed() < Duration::from_secs(spacing))
        {
            return;
        }
        self.hdr_tried
            .insert(app.clone(), (std::time::Instant::now(), true));
        let monitor = &self.bars[bar].monitor;
        crate::log!(
            "hdr: measuring {app} on {} (GDI reads ({}, {}, {}))",
            monitor.name,
            c.r,
            c.g,
            c.b
        );
        let host = self.host.0 as isize;
        crate::hdr::measure(
            monitor.name.clone(),
            white,
            self.bars[bar].sample_rect(),
            window,
            app,
            self.hdr_results.0.clone(),
            move || unsafe {
                let _ = PostMessageW(Some(HWND(host as _)), WM_APP_HDR, WPARAM(0), LPARAM(0));
            },
        );
    }

    /// Slides each dock away while it would cover a window on its screen,
    /// and back once nothing is under it.
    fn update_dodge(&mut self) {
        // Moves of the window in front (maximize, snap, drag) land here.
        let fg = unsafe { GetForegroundWindow() };
        self.remember_frame(fg);
        self.observe_foreground();
        self.check_fullscreen(fg);
        // The same window changes can change what sits under the top bar:
        // check now, and again once opening animations have finished.
        self.match_bars(false);
        self.bar_color_checks = 3;
        unsafe { SetTimer(Some(self.host), TIMER_BAR_COLOR, 250, None) };
        let mode = self.config.dock.auto_hide.clone();
        let windows: Vec<RECT> = if mode == "dodge" {
            self.tracker
                .windows
                .iter()
                .filter_map(|w| self.covering_rect(w.hwnd))
                .collect()
        } else {
            Vec::new()
        };
        for dock in &mut self.docks {
            let shelf = dock.shelf_screen_rect();
            let covered = !self.config.dock.reserve_space
                && match mode.as_str() {
                    "always" => true,
                    "never" => false,
                    _ => windows.iter().any(|r| intersects(r, &shelf)),
                };
            if let Err(e) = dock.set_covered(&self.gfx, covered) {
                crate::log!("dock auto-hide: {e}");
            }
        }
    }

    /// The visible bounds of `hwnd` if it is a shown app window (not
    /// minimized, not the desktop, not Taskless itself).
    fn covering_rect(&self, hwnd: HWND) -> Option<RECT> {
        if hwnd.is_invalid() || self.is_own_window(hwnd) || !self.tracker.is_live(hwnd) {
            return None;
        }
        if unsafe { IsIconic(hwnd).as_bool() } {
            return None;
        }
        let mut r = RECT::default();
        unsafe {
            windows::Win32::Graphics::Dwm::DwmGetWindowAttribute(
                hwnd,
                windows::Win32::Graphics::Dwm::DWMWA_EXTENDED_FRAME_BOUNDS,
                &mut r as *mut _ as _,
                size_of::<RECT>() as u32,
            )
            .ok()?;
        }
        Some(r)
    }

    /// Applies every queued window event, including any that arrive while
    /// these are being applied.
    fn drain_events(&mut self) {
        while let Some((event, hwnd, object, child)) = PENDING.with(|q| q.borrow_mut().pop_front())
        {
            self.on_win_event(event, hwnd, object, child);
        }
    }

    fn on_win_event(&mut self, event: u32, hwnd: HWND, object: i32, child: i32) {
        self.counters.win_events += 1;
        // A window launched from the dock is caught the moment it shows,
        // before anything else: the dock catches up a few milliseconds
        // later, and it showed in place for two frames. (Some apps, as
        // Windows Terminal may, show their window cloaked first.)
        if event == EVENT_OBJECT_UNCLOAKED
            && self.launch_pending.iter().any(|p| p.window == hwnd)
        {
            // Shown cloaked, caught then: drawn now.
            unsafe { SetTimer(Some(self.host), TIMER_LAUNCH, 150, None) };
        }
        // Earlier still: a launched app's window just created, not shown
        // yet, goes out of sight at once (Task Manager showed itself in
        // place for a frame or two before the show was heard).
        if event == EVENT_OBJECT_CREATE
            && object == OBJID_WINDOW.0
            && child == CHILDID_SELF as i32
            && !self.launches.is_empty()
            && crate::shell::tracker::could_be_app_window(hwnd, std::process::id())
        {
            self.pre_hide(hwnd, false);
        }
        if (event == EVENT_OBJECT_SHOW || event == EVENT_OBJECT_UNCLOAKED)
            && object == OBJID_WINDOW.0
            && child == CHILDID_SELF as i32
            && !self.launches.is_empty()
            && crate::shell::tracker::is_app_window_maybe_cloaked(hwnd, std::process::id())
        {
            let identity = apps::window_identity(hwnd);
            let how = match (event, crate::shell::tracker::is_cloaked(hwnd)) {
                (EVENT_OBJECT_SHOW, true) => "showing cloaked",
                (EVENT_OBJECT_SHOW, false) => "showing",
                _ => "uncloaking",
            };
            self.catch_launched(hwnd, &identity, how);
            // Out of sight before its app was known, and not known yet:
            // a moment to say who it is.
            let raw = hwnd.0 as isize;
            if self.pre_hidden.contains_key(&raw)
                && !self.launch_pending.iter().any(|p| p.window == hwnd)
                && !self.unconfirmed.contains(&raw)
            {
                self.unconfirmed.push(raw);
                unsafe { SetTimer(Some(self.host), TIMER_LAUNCH_CONFIRM, 150, None) };
            }
        }
        #[cfg(debug_assertions)]
        self.demo_flight(event, hwnd, object, child);
        if event == EVENT_SYSTEM_MINIMIZESTART
            && object == OBJID_WINDOW.0
            && child == CHILDID_SELF as i32
        {
            if self.flights_on() && !self.is_own_window(hwnd) && self.switcher.is_none() {
                self.fly_to_dock(hwnd);
            } else if self.hold.as_ref().is_some_and(|h| h.window == hwnd) {
                // Shown by the callback, and no flight to take it down.
                self.hold = None;
            }
        }
        if TASKBAR_HIDDEN.load(Ordering::SeqCst)
            && event == EVENT_OBJECT_SHOW
            && object == OBJID_WINDOW.0
            && child == CHILDID_SELF as i32
            && taskbar::is_taskbar(hwnd)
        {
            // Explorer shows the taskbar again on some events; keep it hidden.
            self.counters.taskbar_rehides += 1;
            if self.counters.taskbar_rehides <= 5 {
                crate::log!(
                    "taskbar re-shown by Explorer ({}), hiding it again",
                    taskbar::class_of(hwnd)
                );
            }
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            raise_tray_host();
            return;
        }
        if self.tray_popup_watch.is_some()
            && (event == EVENT_SYSTEM_MENUPOPUPSTART
                || (matches!(event, EVENT_OBJECT_SHOW | EVENT_SYSTEM_FOREGROUND)
                    && object == OBJID_WINDOW.0
                    && child == CHILDID_SELF as i32))
        {
            self.place_tray_popup(hwnd, false);
            // A menu is announced before it is placed and shown: look
            // again in a moment, and once more a little later.
            let (list, looks) = &mut self.tray_popup_candidates;
            if !list.contains(&(hwnd.0 as isize)) {
                list.push(hwnd.0 as isize);
            }
            *looks = 2;
            unsafe { SetTimer(Some(self.host), TIMER_TRAY_POPUP, 20, None) };
        }
        if self.is_own_window(hwnd) {
            return;
        }
        if matches!(
            event,
            EVENT_SYSTEM_MINIMIZESTART
                | EVENT_OBJECT_HIDE
                | EVENT_OBJECT_DESTROY
                | EVENT_OBJECT_CLOAKED
        ) && object == OBJID_WINDOW.0
            && child == CHILDID_SELF as i32
            && self.fullscreen.values().any(|w| *w == hwnd)
        {
            self.recheck_fullscreen();
        }
        if object == OBJID_WINDOW.0 && child == CHILDID_SELF as i32 {
            self.switch_event(event, hwnd);
            self.ghost_event(event, hwnd);
        }
        if event == EVENT_OBJECT_DESTROY && object == OBJID_WINDOW.0 {
            self.frames.remove(&(hwnd.0 as isize));
            self.displays.forget(hwnd);
        }
        if event == EVENT_SYSTEM_FOREGROUND {
            if self.dock_drag.is_some() && !hwnd.is_invalid() && !self.is_own_window(hwnd) {
                self.abort_dock_drag();
            }
            self.check_fullscreen(hwnd);
            self.front_transitions(hwnd);
            self.remember_frame(hwnd);
            self.early_ghost(hwnd);
            // The window that asked for attention got it.
            let mut seen = self.attention.remove(&(hwnd.0 as isize));
            // An app's error progress (a failed download) is seen once the
            // app comes to the front: apps tend to leave it set for good.
            seen |= self.see_progress_errors(hwnd);
            if seen {
                self.update_attention();
            }
        }
        // Keep windows that minimize to the notification area in the dock.
        // Restore them through their tray icon so clicking the dock cannot
        // launch a duplicate instance.
        if event == EVENT_OBJECT_HIDE
            && object == OBJID_WINDOW.0
            && child == CHILDID_SELF as i32
            && unsafe { IsIconic(hwnd) }.as_bool()
            && !self.tracker.is_parked(hwnd)
            && self.tracker.windows.iter().any(|w| w.hwnd == hwnd)
            && self.tray_icon_of(hwnd).is_some()
        {
            self.tracker.park(hwnd);
            crate::log!(
                "track: {} went to the notification area once minimized: kept in the dock",
                window_label(hwnd)
            );
        }
        let changed = self.tracker.on_event(event, hwnd, object, child);
        if changed || matches!(event, EVENT_SYSTEM_MOVESIZESTART | EVENT_SYSTEM_MOVESIZEEND | EVENT_SYSTEM_MINIMIZEEND) {
            self.placement_event(hwnd, event);
        }
        if matches!(
            event,
            EVENT_SYSTEM_FOREGROUND
                | EVENT_SYSTEM_MINIMIZESTART
                | EVENT_SYSTEM_MINIMIZEEND
                | EVENT_OBJECT_SHOW
                | EVENT_OBJECT_HIDE
                | EVENT_OBJECT_DESTROY
                | EVENT_OBJECT_CLOAKED
                | EVENT_OBJECT_UNCLOAKED
        ) {
            if event == EVENT_SYSTEM_FOREGROUND {
                self.watch_foreground(hwnd);
            }
            schedule_dodge();
        }
        if event == EVENT_SYSTEM_FOREGROUND {
            let on_desktop = matches!(class_name(hwnd).as_str(), "Progman" | "WorkerW");
            if std::mem::replace(&mut self.on_desktop, on_desktop) && !on_desktop {
                self.desktop.remember();
            }
        }
        if event == EVENT_SYSTEM_FOREGROUND
            && let Some((pid, _)) = self.tray_hold
        {
            let mut now = 0;
            unsafe { GetWindowThreadProcessId(hwnd, Some(&mut now)) };
            // Neither the app (its menu, a window it opened) nor the grid:
            // the user went elsewhere.
            if now != pid && !same_app(pid, now) && !self.is_own_window(hwnd) {
                self.close_menu(false);
            }
        }
        if event == EVENT_OBJECT_UNCLOAKED
            && object == OBJID_WINDOW.0
            && child == CHILDID_SELF as i32
            && self.tray_host.is_some()
            && tray_host_displaced()
        {
            self.tray_displaced = true;
        }
        if event == EVENT_OBJECT_CLOAKED
            && object == OBJID_WINDOW.0
            && child == CHILDID_SELF as i32
            && self.tray_host.is_some()
            && (self.tray_displaced || tray_host_displaced())
        {
            // Shell flyouts (Start, Search, Quick Settings) raise Explorer's
            // taskbar into a higher z-order band while uncloaked and drop it
            // back to ZBID_DESKTOP on cloak, sometimes without a separate
            // foreground change.
            self.tray_displaced = tray_host_displaced();
            unsafe { SetTimer(Some(self.host), TIMER_TRAY_RAISE, 150, None) };
        }
        if event == EVENT_SYSTEM_FOREGROUND {
            // Leaving Start or another shell panel, Explorer puts its
            // taskbar back in front of the tray host's window (seen with
            // examples/tray_order.rs): have it take its place back once
            // the switch has settled.
            if self.tray_host.is_some() {
                unsafe { SetTimer(Some(self.host), TIMER_TRAY_RAISE, 300, None) };
            }
            let before = self.active_app.clone();
            self.update_active_app();
            if before != self.active_app {
                self.render_bars();
            }
        }
        if changed {
            self.refresh_dock();
        }
    }

    /// Save a mixed order without turning running apps into pins or
    /// replacing automatic taskbar import when the pins didn't move.
    fn save_dock_order(&mut self, pins: Vec<String>, order: Vec<String>) -> bool {
        if pins != self.pinned_source {
            if let Err(e) = config::set_pinned(&self.config_path, &pins) {
                crate::log!("saving pinned apps: {e}");
                return false;
            }
            // Apply just the pin edit now. The config watcher's echo must
            // not restyle the whole dock and interrupt the drop animation.
            self.config.dock.pinned = pins;
            self.resolve_pinned();
        }
        if self.state.dock_order != order {
            self.state.dock_order = order;
            self.state.save();
        }
        true
    }

    fn handle(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<Outcome> {
        let done = |r: isize| Some(Outcome::Done(LRESULT(r)));
        if hwnd == self.host && msg == self.shell_hook && msg != 0 {
            return self.on_shell_hook(wp.0 as u32, lp);
        }
        if hwnd == self.host {
            return match msg {
                WM_INPUT => {
                    self.on_drag_raw_input(lp);
                    // Let DefWindowProc free the raw input buffer.
                    None
                }
                WM_HOTKEY if wp.0 == search::HOTKEY && self.search_hotkey => {
                    self.abort_dock_drag();
                    self.toggle_search();
                    done(0)
                }
                WM_HOTKEY if wp.0 == displays::GATHER_HOTKEY && self.displays.hotkey => {
                    self.gather_windows();
                    done(0)
                }
                WM_APP_STATS => {
                    let mut latest = None;
                    for s in self.stats.try_iter() {
                        self.history.push(&s);
                        latest = Some(s);
                    }
                    if let Some(s) = latest {
                        self.snapshot = s;
                        if self.hardware.is_some() {
                            let data = self.hardware_data();
                            if let Some(hw) = self.hardware.as_mut()
                                && let Err(e) = hw.update(&self.gfx, &data)
                            {
                                crate::log!("hardware panel: {e}");
                                self.close_hardware(false);
                            }
                        }
                        // An 8-row read, well under a millisecond, and only
                        // while such an app is below a bar.
                        if self.bar_over_varying && self.bar_color_checks == 0 {
                            self.match_bars(true);
                        }
                        self.render_bars();
                    }
                    done(0)
                }
                WM_APP_TRAY_MENU_DONE => {
                    if self.tray_hold.is_some() {
                        let event = wp.0 as u32;
                        if matches!(event, EVENT_SYSTEM_MENUSTART | EVENT_SYSTEM_MENUPOPUPSTART) {
                            self.tray_hold_depth += 1;
                        } else {
                            self.tray_hold_depth -= 1;
                            // The whole menu has closed, submenus included.
                            if self.tray_hold_depth <= 0 {
                                self.close_menu(false);
                            }
                        }
                    }
                    done(0)
                }
                WM_APP_TRAY => {
                    self.apply_tray_updates();
                    done(0)
                }
                WM_APP_DRAG => {
                    let started = wp.0 as u32 == EVENT_SYSTEM_MOVESIZESTART;
                    if let Some(Drag::System { since, started: s, .. }) = &mut self.drag {
                        crate::log!(
                            "top bar: move loop {} after {} ms",
                            if started { "started" } else { "ended" },
                            since.elapsed().as_millis()
                        );
                        if started {
                            *s = true;
                            // Safety net if the end is never reported.
                            unsafe { SetTimer(Some(self.host), TIMER_DRAG, 60_000, None) };
                        } else {
                            self.end_system_drag("move loop ended");
                        }
                    }
                    done(0)
                }
                WM_APP_HDR => {
                    let results: Vec<_> = self.hdr_results.1.try_iter().collect();
                    let mut changed = false;
                    for m in results {
                        match m.seen {
                            Some((color, gain)) => {
                                crate::log!("hdr: {} shows {color:?} at {gain:.2}x", m.app);
                                self.hdr_confirmed.push((m.app.clone(), color));
                                changed |=
                                    crate::hdr::record(&mut self.state.hdr_seen, &m.app, color, gain);
                            }
                            None => {
                                crate::log!("hdr: no measurement for {}", m.app);
                                if let Some(t) = self.hdr_tried.get_mut(&m.app) {
                                    t.1 = false;
                                }
                            }
                        }
                    }
                    // Cache measurements across restarts for apps with
                    // multiple rendering modes.
                    if changed {
                        self.state.save();
                    }
                    for b in &mut self.bars {
                        b.forget_shown();
                    }
                    self.match_bars(false);
                    done(0)
                }
                WM_APP_LAUNCH_MOVED => {
                    self.launched_moved(HWND(wp.0 as _));
                    done(0)
                }
                WM_APP_PEEK => {
                    if let Some(p) = self.peek.as_mut() {
                        p.on_still(&self.gfx, wp.0);
                    }
                    done(0)
                }
                WM_APP_GHOST if lp.0 == 1 => {
                    // A fade is over. Logged when it ended late: this
                    // thread was busy as it should have started.
                    let expected = Motion::Windows.wait(crate::ghost::FADE.as_millis() as u64) as u128;
                    for g in self.fading_ghosts.iter().filter(|g| g.done()) {
                        let took = g.played.map_or(0, |t| t.elapsed().as_millis());
                        if took > expected + 80 || cfg!(debug_assertions) {
                            crate::log!("ghost: {} faded in {took} ms ({expected} ms expected)", g.label);
                        }
                    }
                    self.fading_ghosts.retain(|g| !g.done());
                    // The window in front now gets its still at once: the
                    // next close may come before the minimize copy's.
                    if self.fading_ghosts.is_empty()
                        && let Some(front) = self.no_transitions
                    {
                        self.early_ghost(HWND(front as _));
                    }
                    done(0)
                }
                WM_APP_GHOST => {
                    if let Some(g) = self.ghost.as_mut() {
                        let start = std::time::Instant::now();
                        match g.on_still(&self.gfx, wp.0) {
                            Ok(Some(waited)) => {
                                let ms = start.elapsed().as_millis();
                                if waited > Duration::from_millis(60) || ms > 8 || cfg!(debug_assertions) {
                                    crate::log!(
                                        "ghost: still of {} ready {} ms after it was asked for \
                                         ({ms} ms to show it)",
                                        window_label(g.window),
                                        waited.as_millis()
                                    );
                                }
                            }
                            Ok(None) => {}
                            Err(e) => {
                                crate::log!("ghost: still not shown ({e})");
                                self.ghost = None;
                            }
                        }
                    }
                    done(0)
                }
                WM_APP_INPUT => {
                    self.on_close_input(wp.0, crate::shell::winkey::point(lp));
                    done(0)
                }
                WM_APP_SWITCH => {
                    self.on_switch(wp.0);
                    done(0)
                }
                WM_APP_SWITCH_STILL => {
                    self.on_switch_still(wp.0);
                    done(0)
                }
                WM_APP_SWITCH_COPY => {
                    self.on_switch_copy(wp.0);
                    done(0)
                }
                WM_APP_START => {
                    if self.config.general.own_start_menu {
                        self.toggle_start(None);
                    }
                    done(0)
                }
                WM_APP_START_APPS => {
                    let list = unsafe { Box::from_raw(lp.0 as *mut Vec<crate::shell::apps::StartApp>) };
                    self.start_apps = *list;
                    let (pinned, recent) = (self.start_pinned(), self.start_recent());
                    if let Some(p) = self.search.as_mut() {
                        let _ = p.set_apps(&self.gfx, recent.into_iter().chain(pinned).collect(), &self.start_apps);
                    } else if let Some(p) = self.start.as_mut()
                        && let Err(e) = p.set_apps(&self.gfx, pinned, recent, self.start_apps.clone())
                    {
                        crate::log!("start: {e}");
                    }
                    done(0)
                }
                WM_APP_MIXER => {
                    if wp.0 == crate::shell::mixer::MIXER_SESSIONS
                        && let Some(m) = self.mixer.as_mut()
                    {
                        m.refresh();
                    }
                    self.show_apps();
                    done(0)
                }
                WM_APP_VOLUME_KEY => {
                    self.on_volume_key(wp.0);
                    done(0)
                }
                WM_APP_OUTPUT => {
                    self.on_output(wp.0);
                    done(0)
                }
                WM_APP_BRIGHTNESS => {
                    if let Some(screens) = self.brightness.as_ref().and_then(|b| b.latest()) {
                        if let Some(c) = self.control.as_mut()
                            && let Err(e) = c.set_screens(&self.gfx, &self.config, &screens)
                        {
                            // Never leave stale slider indices on screen.
                            crate::log!("brightness: could not refresh controls: {e}");
                            self.close_control();
                        }
                        self.screens = screens;
                    }
                    done(0)
                }
                WM_APP_RADIOS => {
                    if let Some(links) = self.radios.as_ref().and_then(|r| r.latest()) {
                        use crate::shell::radios::Kind;
                        let shown = self.control.as_ref().and_then(|c| c.list_kind());
                        // Scan completion can change the visible networks
                        // without changing the radio or joined network.
                        if self.links == links {
                            if shown == Some(Kind::Wifi) {
                                self.show_radio_list(shown);
                            }
                            return done(0);
                        }
                        if shown == Some(Kind::Wifi) && self.links.wifi != Some(true)
                            && links.wifi == Some(true)
                        {
                            crate::shell::radios::scan();
                        }
                        if self.bt_search.is_some() && self.links.devices != links.devices
                            && links.bluetooth == Some(true) && let Some(r) = &self.radios
                        {
                            r.refresh_paired();
                        }
                        self.links = links.clone();
                        let _ = self.settle_bluetooth();
                        if let Some(c) = self.control.as_mut() {
                            let _ = c.set_links(&self.gfx, links);
                        }
                        // Its list follows (a device connected, a network
                        // joined, the radio turned on).
                        if shown.is_some() {
                            self.show_radio_list(shown);
                        }
                    }
                    done(0)
                }
                WM_APP_NEARBY => {
                    if let Some(search) = &mut self.bt_search
                        && let Some(nearby) = search.discovery.latest()
                    {
                        search.nearby = nearby;
                        self.draw_radio_list(Some(crate::shell::radios::Kind::Bluetooth));
                    }
                    done(0)
                }
                WM_APP_UPDATE => {
                    if let Some(result) = self.update_rx.try_iter().last() {
                        self.finish_update_check(result);
                    }
                    done(0)
                }
                WM_APP_MEDIA => {
                    if let Some(state) = self.media.as_ref().and_then(|m| m.latest()) {
                        self.now_playing = state;
                        if let Some(c) = self.control.as_mut() {
                            let _ = c.set_playing(&self.gfx, self.now_playing.clone());
                        }
                        self.control_tick_timer();
                    }
                    done(0)
                }
                WM_APP_START_FILES => {
                    let found = unsafe { Box::from_raw(lp.0 as *mut FilesFound) };
                    self.start_files_busy = false;
                    // Typed on meanwhile: that search now.
                    if std::mem::take(&mut self.start_files_again)
                        && self.file_request().is_some_and(|(q, _)| q != found.query)
                    {
                        self.find_start_files();
                    }
                    let images: Vec<(String, crate::icon::IconImage)> = found
                        .icons
                        .iter()
                        .filter_map(|(t, px)| Some((t.clone(), crate::icon::from_pixels(&self.gfx, px).ok()?)))
                        .collect();
                    if let Some(p) = self.search.as_mut() {
                        let _ = p.set_files(&self.gfx, &found.query, found.files, &images);
                    } else if let Some(p) = self.start.as_mut() {
                        if let Err(e) = p.set_files(&self.gfx, &found.query, found.files) {
                            crate::log!("start: {e}");
                        }
                        let _ = p.add_icons(&self.gfx, &images);
                    }
                    done(0)
                }
                WM_APP_START_ICONS => {
                    let batch = unsafe { Box::from_raw(lp.0 as *mut Vec<(String, crate::icon::Pixels)>) };
                    let images: Vec<(String, crate::icon::IconImage)> = batch
                        .iter()
                        .filter_map(|(t, px)| Some((t.clone(), crate::icon::from_pixels(&self.gfx, px).ok()?)))
                        .collect();
                    for (t, image) in &images {
                        self.start_icons.insert(t.clone(), image.clone());
                    }
                    if let Some(p) = self.search.as_mut() {
                        let _ = p.add_icons(&self.gfx, &images);
                    }
                    if let Some(p) = self.start.as_mut()
                        && let Err(e) = p.add_icons(&self.gfx, &images)
                    {
                        crate::log!("start: {e}");
                    }
                    if wp.0 == 1 {
                        self.start_loading = false;
                        win::memory_mark(&format!("Start menu's apps and {} icons read", self.start_icons.len()));
                    }
                    done(0)
                }
                WM_APP_LAUNCHED => {
                    let launched = unsafe { Box::from_raw(lp.0 as *mut Launched) };
                    self.on_launched(wp.0 == 1, *launched);
                    done(0)
                }
                WM_APP_ADMIN => {
                    use crate::shell::elevated::{ABSENT, STARTED};
                    match wp.0 {
                        STARTED => {
                            crate::log!("admin helper: ready");
                            if self.config.alt_tab.taskless() {
                                crate::shell::elevated::alt_tab(self.host.0 as isize, WM_APP_SWITCH);
                            }
                        }
                        // Declined or not installed: the setting says so.
                        ABSENT if self.config.general.manage_admin_windows => {
                            self.write_settings(&[(
                                "general",
                                "manage_admin_windows",
                                false.into(),
                            )]);
                        }
                        _ => {}
                    }
                    done(0)
                }
                WM_APP_SETTINGS => {
                    self.open_settings(crate::settings_model::Section::General, true);
                    done(0)
                }
                WM_APP_FLIGHT => {
                    if let Some(flights) = self.flights.as_mut() {
                        if lp.0 == 0 {
                            let landing = flights.on_frame(&self.gfx, wp.0);
                            if let Some(dock) = self.receive_after.take() {
                                self.receive(dock);
                            }
                            if let Some(l) = landing
                                && let aim = match self.flight_aims.get(&l.id) {
                                    Some(key) => crate::dock::Aim::Item(key.clone()),
                                    None => crate::dock::Aim::Window(l.window),
                                }
                                && let Some(d) = self
                                    .flight_docks
                                    .get(&l.id)
                                    .and_then(|&d| self.docks.get_mut(d))
                                && let Err(e) =
                                    d.splash(&self.gfx, &aim, l.head, l.end, l.opening)
                            {
                                crate::log!("dock: {e}");
                            }
                        } else if let Some(arrival) = flights.on_done(&self.gfx, wp.0) {
                            arrive(arrival);
                        }
                    }
                    self.after_flight();
                    done(0)
                }
                WM_APP_EVENTS => {
                    DRAIN_POSTED.with(|p| p.set(false));
                    self.drain_events();
                    done(0)
                }
                WM_APP_CONFIG => {
                    unsafe { SetTimer(Some(self.host), TIMER_CONFIG, 250, None) };
                    done(0)
                }
                WM_TIMER => {
                    match wp.0 {
                        TIMER_CLOCK => {
                            self.match_bars(true);
                            self.render_bars();
                            self.refresh_calendar();
                            self.schedule_clock();
                        }
                        TIMER_REBUILD => {
                            unsafe {
                                let _ = KillTimer(Some(self.host), TIMER_REBUILD);
                            }
                            if let Some(reason) = self.pending_rebuild.take() {
                                self.rebuild(reason);
                            }
                        }
                        TIMER_CONFIG => {
                            unsafe {
                                let _ = KillTimer(Some(self.host), TIMER_CONFIG);
                            }
                            self.reload_config();
                        }
                        TIMER_LAUNCH_CONFIRM => {
                            unsafe {
                                let _ = KillTimer(Some(self.host), TIMER_LAUNCH_CONFIRM);
                            }
                            self.confirm_launched();
                            self.displays.schedule(self.host);
                        }
                        TIMER_HOLD_EARLY => {
                            unsafe {
                                let _ = KillTimer(Some(self.host), TIMER_HOLD_EARLY);
                            }
                            if self.hold_early.take().is_some()
                                && let Some(h) = self.hold.as_ref()
                                && !unsafe { IsIconic(h.window) }.as_bool()
                            {
                                crate::log!("fly: {} stayed after its minimize click, its copy hidden again", window_label(h.window));
                                crate::fly::hide_prepared(h.window);
                            }
                        }
                        TIMER_GHOST_EARLY => {
                            unsafe {
                                let _ = KillTimer(Some(self.host), TIMER_GHOST_EARLY);
                            }
                            if self.ghost_early.take().is_some()
                                && let Some(g) = self.ghost.as_ref().filter(|g| g.is_shown())
                            {
                                crate::log!("ghost: {} stayed after its close, its still hidden again", g.label);
                                g.hide_again();
                            }
                        }
                        TIMER_START_PRELOAD => {
                            unsafe {
                                let _ = KillTimer(Some(self.host), TIMER_START_PRELOAD);
                            }
                            if self.start_apps.is_empty() {
                                let at = self.start_anchor().1;
                                self.load_start_apps(at);
                            }
                        }
                        TIMER_OSD_HIDE => {
                            unsafe {
                                let _ = KillTimer(Some(self.host), TIMER_OSD_HIDE);
                                SetTimer(Some(self.host), TIMER_OSD_GONE, Motion::Panels.wait(crate::osd::HIDE_MS as u64) + 30, None);
                            }
                            if let Some(o) = self.osd.as_mut() {
                                let _ = o.hide(&self.gfx);
                            }
                        }
                        TIMER_OSD_GONE => {
                            unsafe {
                                let _ = KillTimer(Some(self.host), TIMER_OSD_GONE);
                            }
                            if let Some(o) = &self.osd {
                                o.gone();
                            }
                        }
                        TIMER_BT => {
                            unsafe {
                                let _ = KillTimer(Some(self.host), TIMER_BT);
                            }
                            // Done meanwhile without Bluetooth saying so, or not.
                            if !self.settle_bluetooth() {
                                match self.bt_pending.as_mut() {
                                    // No answer in time: said failed a moment.
                                    Some(p) if !p.failed => {
                                        crate::log!(
                                            "bluetooth: {} did not {} within {} s",
                                            p.name,
                                            if p.connect { "connect" } else { "disconnect" },
                                            BT_ANSWER.as_secs()
                                        );
                                        p.failed = true;
                                        unsafe {
                                            SetTimer(Some(self.host), TIMER_BT, BT_FAILED_SHOWN.as_millis() as u32, None);
                                        }
                                    }
                                    _ => self.bt_pending = None,
                                }
                            }
                            self.refresh_bluetooth_list();
                        }
                        TIMER_METERS => {
                            if let Some(c) = &self.control {
                                let output = self.output.as_ref().map(|o| o.peak()).unwrap_or(0.0);
                                let apps = self.mixer.as_ref().map(|m| m.peaks()).unwrap_or_default();
                                let _ = c.set_peaks(output, &apps);
                            } else {
                                unsafe {
                                    let _ = KillTimer(Some(self.host), TIMER_METERS);
                                }
                            }
                        }
                        TIMER_CONTROL_TICK => {
                            if let Some(c) = &self.control {
                                let _ = c.tick(&self.gfx);
                            }
                            self.control_tick_timer();
                        }
                        TIMER_CONTROL_GONE => {
                            unsafe {
                                let _ = KillTimer(Some(self.host), TIMER_CONTROL_GONE);
                            }
                            for c in self.closing_controls.drain(..) {
                                c.destroy();
                            }
                        }
                        TIMER_HARDWARE_GONE => {
                            unsafe {
                                let _ = KillTimer(Some(self.host), TIMER_HARDWARE_GONE);
                            }
                            for mut h in self.closing_hardware.drain(..) {
                                h.destroy();
                            }
                        }
                        TIMER_CALENDAR_GONE => {
                            unsafe {
                                let _ = KillTimer(Some(self.host), TIMER_CALENDAR_GONE);
                            }
                            for mut c in self.closing_calendar.drain(..) {
                                c.destroy();
                            }
                        }
                        TIMER_UPDATE_CHECK => {
                            unsafe {
                                let _ = KillTimer(Some(self.host), TIMER_UPDATE_CHECK);
                            }
                            if self.config.general.check_updates
                                && crate::updater::should_auto_check(
                                    self.state.last_update_check,
                                    crate::updater::now_unix(),
                                )
                            {
                                self.start_update_check(false);
                            }
                        }
                        #[cfg(debug_assertions)]
                        TIMER_DEMO_CONTROL => {
                            unsafe {
                                let _ = KillTimer(Some(self.host), TIMER_DEMO_CONTROL);
                            }
                            // TASKLESS_DEMO_OSD: the volume indicator, at
                            // the current level (nothing changed).
                            if std::env::var("TASKLESS_DEMO_OSD").is_ok() {
                                self.show_osd();
                            } else if std::env::var("TASKLESS_DEMO_CONTROL").is_ok_and(|v| v == "open") {
                                // `TASKLESS_DEMO_CONTROL=open`: the sound block open.
                                self.open_control(0, Zone::Sound);
                            } else {
                                self.open_control(0, Zone::Control);
                            }
                        }
                        TIMER_START_GONE => {
                            self.closing_searches.clear();
                            unsafe {
                                let _ = KillTimer(Some(self.host), TIMER_START_GONE);
                            }
                            if defer_start_destroy(self.dock_drag.is_some()) {
                                self.closing_starts_deferred = true;
                            } else {
                                self.closing_starts_deferred = false;
                                for p in self.closing_starts.drain(..) {
                                    p.destroy();
                                }
                            }
                        }
                        TIMER_MENU_GONE => {
                            unsafe {
                                let _ = KillTimer(Some(self.host), TIMER_MENU_GONE);
                            }
                            for m in self.closing_menus.drain(..) {
                                m.destroy();
                            }
                        }
                        TIMER_PEEK | TIMER_PEEK_SHOW | TIMER_PEEK_CLOSE | TIMER_PEEK_GONE => {
                            unsafe {
                                let _ = KillTimer(Some(self.host), wp.0);
                            }
                            self.on_peek_timer(wp.0);
                        }
                        TIMER_GHOST_DONE => {
                            self.fading_ghosts.retain(|g| !g.done());
                            if self.fading_ghosts.is_empty() {
                                unsafe {
                                    let _ = KillTimer(Some(self.host), TIMER_GHOST_DONE);
                                }
                            }
                        }
                        TIMER_GHOST_RETAKE => self.on_ghost_retake(),
                        TIMER_SWITCH_SHOW => {
                            unsafe {
                                let _ = KillTimer(Some(self.host), TIMER_SWITCH_SHOW);
                            }
                            self.show_switcher();
                        }
                        TIMER_SWITCH_GONE => {
                            unsafe {
                                let _ = KillTimer(Some(self.host), TIMER_SWITCH_GONE);
                            }
                            for mut s in self.closing_switchers.drain(..) {
                                s.destroy();
                            }
                        }
                        TIMER_SWITCH_LAND => self.land_switch(),
                        TIMER_SWITCH_TURN => self.on_switch_turn(),
                        TIMER_START_FILES => {
                            unsafe {
                                let _ = KillTimer(Some(self.host), TIMER_START_FILES);
                            }
                            self.find_start_files();
                        }
                        #[cfg(debug_assertions)]
                        TIMER_DEMO_ALTTAB => self.on_demo_alttab(),
                        TIMER_SWITCH_WARMUP => {
                            unsafe {
                                let _ = KillTimer(Some(self.host), TIMER_SWITCH_WARMUP);
                            }
                            let windows: Vec<HWND> = self.tracker.windows.iter().map(|w| w.hwnd).collect();
                            self.queue_stills(windows);
                        }
                        TIMER_SWITCH_WARM => self.take_queued_still(),
                        TIMER_TRAY_POPUP => {
                            let (list, looks) = &mut self.tray_popup_candidates;
                            *looks = looks.saturating_sub(1);
                            let last = *looks == 0;
                            let windows = if last { std::mem::take(list) } else { list.clone() };
                            for w in windows {
                                self.place_tray_popup(HWND(w as _), last);
                            }
                            unsafe {
                                if last {
                                    let _ = KillTimer(Some(self.host), TIMER_TRAY_POPUP);
                                } else {
                                    SetTimer(Some(self.host), TIMER_TRAY_POPUP, 130, None);
                                }
                            }
                        }
                        crate::fly::TIMER_WAIT
                        | crate::fly::TIMER_HANDOVER
                        | crate::fly::TIMER_LANDED => {
                            let restore = self
                                .flights
                                .as_mut()
                                .map(|f| f.on_timer(wp.0))
                                .unwrap_or_default();
                            for arrival in restore {
                                arrive(arrival);
                            }
                            self.after_flight();
                        }
                        TIMER_FRONT_AGAIN => {
                            unsafe {
                                let _ = KillTimer(Some(self.host), TIMER_FRONT_AGAIN);
                            }
                            if let Some(w) = self.no_transitions {
                                crate::fly::set_transitions(HWND(w as _), false);
                            }
                            self.prepare_hold();
                        }
                        TIMER_LAUNCH => {
                            unsafe {
                                let _ = KillTimer(Some(self.host), TIMER_LAUNCH);
                            }
                            self.launch_pending_flights();
                            self.displays.schedule(self.host);
                        }
                        TIMER_RECEIVED => {
                            unsafe {
                                let _ = KillTimer(Some(self.host), TIMER_RECEIVED);
                            }
                            if !self.flying() {
                                for d in &mut self.docks {
                                    if let Err(e) = d.set_receiving(&self.gfx, false) {
                                        crate::log!("dock: {e}");
                                    }
                                }
                            }
                        }
                        TIMER_FULLSCREEN_RETRY => {
                            unsafe {
                                let _ = KillTimer(Some(self.host), TIMER_FULLSCREEN_RETRY);
                            }
                            if self.fullscreen_deferred && !self.flying() {
                                self.fullscreen_deferred = false;
                                self.fullscreen_started();
                            }
                        }
                        #[cfg(debug_assertions)]
                        TIMER_DEMO_OPEN => {
                            unsafe {
                                let _ = KillTimer(Some(self.host), TIMER_DEMO_OPEN);
                            }
                            self.demo_flight(0, HWND::default(), OBJID_WINDOW.0, CHILDID_SELF as i32);
                        }
                        #[cfg(debug_assertions)]
                        TIMER_DEMO_CLICKS => {
                            self.demo_click();
                        }
                        #[cfg(debug_assertions)]
                        TIMER_DEMO_START => {
                            unsafe {
                                let _ = KillTimer(Some(self.host), TIMER_DEMO_START);
                            }
                            crate::log!("demo start: the Start panel opens");
                            self.toggle_start(None);
                        }
                        #[cfg(debug_assertions)]
                        TIMER_DEMO_LAUNCH => {
                            unsafe {
                                let _ = KillTimer(Some(self.host), TIMER_DEMO_LAUNCH);
                            }
                            if let Ok(exe) = std::env::var("TASKLESS_DEMO_LAUNCH") {
                                crate::log!("demo launch: {exe}");
                                // The test window counts as Taskless's own app
                                // (examples\ is below Taskless's folder: see
                                // apps::window_identity).
                                let app = apps::Identity {
                                    aumid: None,
                                    exe: std::env::current_exe()
                                        .ok()
                                        .map(|p| p.to_string_lossy().into_owned()),
                                };
                                self.launches.push(Launch {
                                    at: std::time::Instant::now(),
                                    app,
                                    known: Vec::new(),
                                    dock: None,
                                    item: None,
                                    key: None,
                                });
                                // As a dock click does it.
                                self.launch_in_background("demo".into(), String::new(), exe, false);
                            }
                        }
                        #[cfg(debug_assertions)]
                        TIMER_DEMO_FRONT => {
                            unsafe {
                                let _ = KillTimer(Some(self.host), TIMER_DEMO_FRONT);
                            }
                            self.demo_flight(1, HWND::default(), OBJID_WINDOW.0, CHILDID_SELF as i32);
                        }
                        TIMER_FULLSCREEN_MOVED => {
                            unsafe {
                                let _ = KillTimer(Some(self.host), TIMER_FULLSCREEN_MOVED);
                            }
                            self.recheck_fullscreen();
                        }
                        TIMER_TRAY_RAISE => {
                            unsafe {
                                let _ = KillTimer(Some(self.host), TIMER_TRAY_RAISE);
                            }
                            raise_tray_host();
                        }
                        TIMER_DRAG => {
                            let started =
                                matches!(self.drag, Some(Drag::System { started: true, .. }));
                            self.end_system_drag(if started {
                                "no end reported"
                            } else {
                                "the move loop never started"
                            });
                        }
                        TIMER_SCALING => self.finish_scaling(),
                        TIMER_PLACEMENT => {
                            unsafe { let _ = KillTimer(Some(self.host), wp.0); }
                            self.place_pending();
                        }
                        TIMER_WORKAREA | TIMER_WORKAREA_SETTLED => {
                            unsafe {
                                let _ = KillTimer(Some(self.host), wp.0);
                            }
                            self.reclaim_work_areas();
                            self.desktop.check();
                            self.displays.update_work_areas();
                            if self.displays.changed_layout() && self.pending_rebuild.is_none() {
                                self.settle_placements();
                            }
                        }
                        TIMER_BAR_COLOR => {
                            unsafe {
                                let _ = KillTimer(Some(self.host), TIMER_BAR_COLOR);
                            }
                            self.bar_color_checks = self.bar_color_checks.saturating_sub(1);
                            self.match_bars(self.bar_color_checks == 0);
                            if self.bar_color_checks > 0 {
                                // 250 ms, then 650 ms, then 1.3 s after the change:
                                // apps also recolor their frame on activation.
                                let wait = if self.bar_color_checks == 1 { 650 } else { 400 };
                                unsafe { SetTimer(Some(self.host), TIMER_BAR_COLOR, wait, None) };
                            }
                        }
                        TIMER_DODGE => {
                            unsafe {
                                let _ = KillTimer(Some(self.host), TIMER_DODGE);
                            }
                            self.update_dodge();
                        }
                        TIMER_REHIDE => {
                            unsafe {
                                let _ = KillTimer(Some(self.host), TIMER_REHIDE);
                            }
                            if TASKBAR_HIDDEN.load(Ordering::SeqCst) {
                                taskbar::hide_windows();
                            }
                        }
                        TIMER_APPBAR => {
                            unsafe {
                                let _ = KillTimer(Some(self.host), TIMER_APPBAR);
                            }
                            if self.pending_rebuild.is_none() {
                                for b in &self.bars {
                                    b.reposition();
                                }
                                self.reclaim_work_areas();
                            }
                        }
                        _ => {}
                    }
                    done(0)
                }
                // Explorer (or an app bar) changed a work area and told
                // everyone: give the hidden taskbar's strip back. Our own
                // reclaim is silent, so this cannot loop.
                WM_SETTINGCHANGE if wp.0 as u32 == SPI_SETWORKAREA.0 => {
                    unsafe { SetTimer(Some(self.host), TIMER_WORKAREA, 120, None) };
                    done(0)
                }
                WM_DISPLAYCHANGE => {
                    self.displays.note_disconnect();
                    self.schedule_rebuild(Rebuild::Displays, 600);
                    done(0)
                }
                WM_CLOSE | WM_ENDSESSION => {
                    self.shutdown(msg == WM_ENDSESSION);
                    done(0)
                }
                m if m == self.taskbar_created
                    && m != 0
                    && self.explorer_tray.is_some()
                    && taskbar::explorer_tray() == self.explorer_tray =>
                {
                    // The tray host asking apps for their icons, not an
                    // Explorer restart: nothing to redo.
                    done(0)
                }
                m if m == self.taskbar_created && m != 0 => {
                    // Explorer restarted: hide its new taskbar, re-register bars.
                    self.explorer_tray = taskbar::explorer_tray();
                    if TASKBAR_HIDDEN.load(Ordering::SeqCst) {
                        taskbar::hide();
                        unsafe { SetTimer(Some(self.host), TIMER_REHIDE, 1500, None) };
                    }
                    self.schedule_rebuild(Rebuild::Explorer, 1000);
                    done(0)
                }
                _ => None,
            };
        }

        if self.settings.as_ref().is_some_and(|s| s.hwnd == hwnd) {
            return self.handle_settings(msg, wp, lp);
        }
        if self.menu.as_ref().is_some_and(|(m, _)| m.hwnd == hwnd) {
            return self.handle_menu(msg, wp, lp);
        }
        if self.search.as_ref().is_some_and(|p| p.hwnd == hwnd) {
            return self.handle_search(msg, wp, lp);
        }
        if self.start.as_ref().is_some_and(|p| p.hwnd == hwnd) {
            return self.handle_start(msg, wp, lp);
        }
        if self.control.as_ref().is_some_and(|c| c.hwnd == hwnd) {
            return self.handle_control(msg, wp, lp);
        }
        if self.hardware.as_ref().is_some_and(|h| h.hwnd == hwnd) {
            return self.handle_hardware(msg, wp, lp);
        }
        if self.calendar.as_ref().is_some_and(|c| c.hwnd == hwnd) {
            return self.handle_calendar(msg, wp, lp);
        }
        if self.peek.as_ref().is_some_and(|p| p.hwnd == hwnd) {
            return self.handle_peek(msg, lp);
        }
        if self.switcher.as_ref().is_some_and(|p| p.hwnd == hwnd) {
            return self.handle_switcher(msg, wp, lp);
        }
        if self.closing_switchers.iter().any(|p| p.hwnd == hwnd) {
            return match msg {
                WM_NCHITTEST => done(HTTRANSPARENT as isize),
                WM_MENUCHAR => done((MNC_CLOSE << 16) as isize),
                WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP | WM_CHAR | WM_SYSCHAR => {
                    done(0)
                }
                _ => None,
            };
        }
        // A press on the bar closes an open menu (bars never take the focus).
        // Docks close open menus inside `handle_dock` after recording the
        // pressed item so a full-screen dock stays open until release.
        if matches!(msg, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN)
            && self.menu.is_some()
            && !self.docks.iter().any(|d| d.hwnd == hwnd)
        {
            self.close_menu(false);
        }
        if matches!(msg, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN)
            && self.switcher.is_some()
        {
            crate::shell::winkey::end_session();
            self.pending_switch = None;
            self.close_switcher(false);
        }
        match msg {
            WM_MOUSEACTIVATE => return done(MA_NOACTIVATE as isize),
            WM_DPICHANGED => {
                self.schedule_rebuild(Rebuild::Displays, 300);
                return done(0);
            }
            WM_WINDOWPOSCHANGED => {
                if let Some(b) = self.bars.iter().find(|b| b.hwnd == hwnd) {
                    b.on_appbar_moved();
                }
                if let Some(d) = self.docks.iter().find(|d| d.hwnd == hwnd) {
                    d.on_appbar_moved();
                }
                return None;
            }
            WM_APP_APPBAR => {
                match wp.0 as u32 {
                    windows::Win32::UI::Shell::ABN_FULLSCREENAPP => {
                        if lp.0 != 0 {
                            self.fullscreen_started();
                        } else {
                            self.fullscreen_ended();
                        }
                    }
                    // The work area moved (another app bar, the taskbar hiding):
                    // re-reserve, once the burst of notifications has settled.
                    windows::Win32::UI::Shell::ABN_POSCHANGED => unsafe {
                        SetTimer(Some(self.host), TIMER_APPBAR, 200, None);
                    },
                    _ => {}
                }
                return done(0);
            }
            _ => {}
        }

        if let Some(i) = self.bars.iter().position(|b| b.hwnd == hwnd) {
            return self.handle_bar(i, msg, wp, lp);
        }
        if let Some(i) = self.docks.iter().position(|d| d.hwnd == hwnd) {
            return self.handle_dock(i, msg, wp, lp);
        }
        None
    }

    /// Windows reports full-screen starts to every app bar, including those
    /// triggered by splash screens and animation windows. Check that the
    /// foreground window itself covers its display.
    fn fullscreen_started(&mut self) {
        let front = unsafe { GetForegroundWindow() };
        if front.is_invalid() || self.is_own_window(front) {
            return;
        }
        let monitor = unsafe { MonitorFromWindow(front, MONITOR_DEFAULTTONEAREST) };
        if self.fullscreen.get(&(monitor.0 as isize)) == Some(&front) {
            return;
        }
        // Every app bar hears it: say why it is ignored once.
        let first = std::mem::replace(&mut self.fullscreen_ignored, front.0 as isize)
            != front.0 as isize;
        if self.flying() {
            // Maybe the flight's stage, maybe a real one (a video
            // uncovered by the minimize): looked at again after.
            if first {
                crate::log!(
                    "full screen deferred: a window is flying to the dock ({} in front)",
                    window_label(front)
                );
            }
            self.fullscreen_deferred = true;
            return;
        }
        let (front, monitor) = if fills_monitor(front, monitor) {
            (front, monitor)
        } else if let Some(sibling) = full_screen_sibling(front) {
            // PowerPoint's slide show: full screen on one screen while its
            // presenter view, in front, sits maximized on the other.
            let m = unsafe { MonitorFromWindow(sibling, MONITOR_DEFAULTTONEAREST) };
            if self.fullscreen.get(&(m.0 as isize)) == Some(&sibling) {
                return;
            }
            (sibling, m)
        } else {
            if first {
                crate::log!(
                    "full screen ignored: {} is in front without covering its screen",
                    window_label(front)
                );
            }
            return;
        };
        self.fullscreen_ignored = 0;
        self.remember_fullscreen(front);
        self.enter_fullscreen(monitor, front, "started");
    }

    fn remember_fullscreen(&mut self, window: HWND) {
        let raw = window.0 as isize;
        self.fullscreen_known.retain(|w| *w != raw);
        self.fullscreen_known.push(raw);
        if self.fullscreen_known.len() > 8 {
            self.fullscreen_known.remove(0);
        }
    }

    /// Finds borderless full-screen windows already covering a display when
    /// Taskless starts or rebuilds (Windows does not replay `ABN_FULLSCREENAPP`
    /// for apps that were already full screen). Only the topmost visible,
    /// unminimized app window on each display is considered.
    fn detect_fullscreen(&mut self) {
        let own_pid = std::process::id();
        let mut seen = std::collections::HashSet::new();
        let mut found = Vec::new();
        let click_through = WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0;
        unsafe {
            let Ok(mut w) = GetTopWindow(None) else {
                return;
            };
            loop {
                if !self.is_own_window(w)
                    && crate::shell::tracker::is_app_window(w, own_pid)
                    && !IsIconic(w).as_bool()
                {
                    let ex = GetWindowLongW(w, GWL_EXSTYLE) as u32;
                    if (ex & click_through) != click_through {
                        let monitor = MonitorFromWindow(w, MONITOR_DEFAULTTONEAREST);
                        let key = monitor.0 as isize;
                        if seen.insert(key)
                            && !self.fullscreen.contains_key(&key)
                            && is_borderless_fullscreen(w, monitor, own_pid)
                        {
                            found.push((monitor, w));
                        }
                    }
                }
                let Ok(next) = GetWindow(w, GW_HWNDNEXT) else {
                    break;
                };
                if next.is_invalid() {
                    break;
                }
                w = next;
            }
        }
        for (monitor, w) in found {
            self.remember_fullscreen(w);
            self.enter_fullscreen(monitor, w, "already running");
        }
    }

    /// Windows says full screen ended: on each screen, the app stays
    /// full screen if it still covers its screen and either is in front
    /// or the window in front is on another screen (a video left full
    /// screen on the second screen while working on the first: Windows
    /// says "ended" as the focus leaves it, yet it is still there).
    fn fullscreen_ended(&mut self) {
        self.fullscreen_ignored = 0;
        let front = unsafe { GetForegroundWindow() };
        let front_monitor = (!front.is_invalid())
            .then(|| unsafe { MonitorFromWindow(front, MONITOR_DEFAULTTONEAREST) }.0 as isize);
        let over: Vec<isize> = self
            .fullscreen
            .iter()
            .filter(|&(&m, &w)| {
                let still = still_covers(w, m)
                    && (w == front || front_monitor.is_none_or(|f| f != m));
                !still
            })
            .map(|(&m, _)| m)
            .collect();
        for m in over {
            self.leave_fullscreen(m, "ended");
        }
    }

    /// A full-screen window moved, resized, hid or went away: Windows does
    /// not always say full screen ended (a video leaving full screen with
    /// Esc, the window still in front).
    fn recheck_fullscreen(&mut self) {
        let over: Vec<isize> = self
            .fullscreen
            .iter()
            .filter(|&(&m, &w)| !still_covers(w, m))
            .map(|(&m, _)| m)
            .collect();
        for m in over {
            self.leave_fullscreen(m, "its window no longer covers the screen");
        }
    }

    fn enter_fullscreen(
        &mut self,
        monitor: windows::Win32::Graphics::Gdi::HMONITOR,
        window: HWND,
        why: &str,
    ) {
        self.close_hardware(false);
        self.close_calendar(false);
        let key = monitor.0 as isize;
        let was_away = self.fullscreen.contains_key(&key);
        self.fullscreen.insert(key, window);
        crate::log!(
            "full screen {why}: {} ({} screen{} full screen)",
            window_label(window),
            self.fullscreen.len(),
            if self.fullscreen.len() > 1 { "s" } else { "" }
        );
        if !was_away {
            self.apply_fullscreen(key);
        }
        self.sync_fullscreen_hooks();
    }

    fn leave_fullscreen(&mut self, key: isize, why: &str) {
        let Some(window) = self.fullscreen.remove(&key) else {
            return;
        };
        crate::log!("full screen over ({why}): {}", window_label(window));
        self.apply_fullscreen(key);
        self.sync_fullscreen_hooks();
    }

    /// Slides the bar and dock of one screen away or back.
    fn apply_fullscreen(&mut self, key: isize) {
        let away = self.fullscreen.contains_key(&key);
        for b in &self.bars {
            if b.monitor.handle.0 as isize == key
                && let Err(e) = b.slide(&self.gfx, !away)
            {
                crate::log!("top bar slide: {e}");
            }
        }
        for d in &mut self.docks {
            if d.monitor.handle.0 as isize == key
                && let Err(e) = d.set_fullscreen(&self.gfx, away)
            {
                crate::log!("dock full screen: {e}");
            }
        }
    }

    /// Listens to the moves of the full-screen windows' processes (only
    /// theirs, while they are full screen), to see them leave it.
    fn sync_fullscreen_hooks(&mut self) {
        let windows: Vec<isize> = self.fullscreen.values().map(|w| w.0 as isize).collect();
        let pids: Vec<u32> = windows
            .iter()
            .map(|&w| {
                let mut pid = 0u32;
                unsafe { GetWindowThreadProcessId(HWND(w as _), Some(&mut pid)) };
                pid
            })
            .filter(|&p| p != 0)
            .collect();
        FULLSCREEN_WINDOWS.with(|f| *f.borrow_mut() = windows);
        self.fullscreen_hooks.retain(|&(pid, hook)| {
            let keep = pids.contains(&pid);
            if !keep {
                unsafe {
                    let _ = windows::Win32::UI::Accessibility::UnhookWinEvent(hook);
                }
            }
            keep
        });
        for pid in pids {
            if self.fullscreen_hooks.iter().any(|&(p, _)| p == pid) {
                continue;
            }
            let hook = unsafe {
                windows::Win32::UI::Accessibility::SetWinEventHook(
                    EVENT_OBJECT_LOCATIONCHANGE,
                    EVENT_OBJECT_LOCATIONCHANGE,
                    None,
                    Some(fullscreen_location_event),
                    pid,
                    0,
                    WINEVENT_OUTOFCONTEXT,
                )
            };
            if !hook.is_invalid() {
                self.fullscreen_hooks.push((pid, hook));
            }
        }
    }

    /// A window is flying to the dock or out of it: its stage window,
    /// topmost over the flight's path, may cover a screen, which Windows
    /// takes for a full-screen app.
    fn flying(&self) -> bool {
        self.flights.as_ref().is_some_and(|f| f.busy())
    }

    /// Windows can omit full-screen notifications when focus changes. Leave
    /// full screen if a new foreground window on the same display no longer
    /// covers it.
    ///
    /// Remember known full-screen windows so they can re-enter full screen
    /// when focus returns. On a display without a top bar a maximized
    /// window may also cover the display, so coverage alone is
    /// insufficient.
    fn check_fullscreen(&mut self, foreground: HWND) {
        if foreground.is_invalid() || self.is_own_window(foreground) {
            return;
        }
        let monitor = unsafe { MonitorFromWindow(foreground, MONITOR_DEFAULTTONEAREST) };
        let key = monitor.0 as isize;
        match self.fullscreen.get(&key).copied() {
            Some(w) if w != foreground => {
                if !fills_monitor(foreground, monitor) {
                    let why = format!(
                        "{} came to the front without covering the screen",
                        window_label(foreground)
                    );
                    self.leave_fullscreen(key, &why);
                } else if self.fullscreen_known.contains(&(foreground.0 as isize))
                    || is_borderless_fullscreen(foreground, monitor, std::process::id())
                {
                    self.remember_fullscreen(foreground);
                    self.enter_fullscreen(monitor, foreground, "switched");
                }
            }
            Some(_) => {}
            None => {
                let known = self.fullscreen_known.contains(&(foreground.0 as isize))
                    && fills_monitor(foreground, monitor);
                if known || is_borderless_fullscreen(foreground, monitor, std::process::id()) {
                    self.remember_fullscreen(foreground);
                    let why = if known {
                        "again, back in front"
                    } else {
                        "borderless full screen"
                    };
                    self.enter_fullscreen(monitor, foreground, why);
                }
            }
        }
    }

    fn handle_bar(&mut self, i: usize, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<Outcome> {
        let (x, y) = (x_lparam(lp), y_lparam(lp));
        match msg {
            WM_TIMER if wp.0 == topbar::TIMER_HIDE => self.bars[i].on_timer(wp.0),
            // While Taskless moves a window, the bar has the capture.
            WM_MOUSEMOVE if matches!(self.drag, Some(Drag::Own { .. })) => {
                self.follow_own_drag();
            }
            WM_LBUTTONUP if matches!(self.drag, Some(Drag::Own { .. })) => {
                self.end_own_drag(true);
            }
            WM_CAPTURECHANGED if matches!(self.drag, Some(Drag::Own { .. })) => {
                self.end_own_drag(false);
            }
            WM_MOUSEMOVE => {
                if self.bars[i].on_mouse_move(x, y) {
                    // Entering a tray icon: its app may refresh its tooltip.
                    if let Some(Zone::Tray(k)) = self.bars[i].hovered()
                        && let Some(icon) = self.tray_icon(i, k)
                    {
                        let mut at = POINT::default();
                        unsafe {
                            let _ = GetCursorPos(&mut at);
                        }
                        crate::tray::hover(icon, at);
                    }
                    self.render_bar(i);
                }
            }
            WM_MOUSELEAVE => {
                if self.bars[i].on_mouse_leave() {
                    self.render_bar(i);
                }
            }
            WM_LBUTTONDOWN => {
                let target = match self.bars[i].zone_at(x, y) {
                    Some(Zone::App) => self.active_on_bar(i),
                    None => self.bars[i].window_at_press(x),
                    _ => None,
                };
                if let Some(window) = target {
                    self.grab_window(i, window);
                }
            }
            WM_LBUTTONUP => {
                let zone = self.bars[i].zone_at(x, y);
                crate::log!("click: top bar {zone:?}");
                if let Some(Zone::Tray(k)) = zone {
                    self.click_tray(i, k, false);
                } else if zone == Some(Zone::TrayMore) {
                    // The press may already have dismissed the grid. Avoid
                    // reopening it on release.
                    let open = matches!(self.menu, Some((_, MenuContext::Tray(_))));
                    let just_closed = self
                        .tray_grid_closed
                        .is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(400));
                    if open {
                        self.close_menu(false);
                    } else if !just_closed {
                        self.open_tray_menu(i);
                    }
                } else if let Some(Zone::Stat(kind)) = zone {
                    let anchor = self.bars[i]
                        .pill_anchor(x)
                        .unwrap_or_else(|| self.bars[i].zone_centre(Zone::Stat(kind)));
                    self.toggle_hardware(stat_kind_to_hardware(kind), anchor);
                } else if zone == Some(Zone::Clock) && self.config.topbar.own_clock_panel {
                    let anchor = self.bars[i].zone_centre(Zone::Clock);
                    self.toggle_calendar(anchor);
                } else {
                    self.click_bar_zone(zone);
                }
            }
            WM_RBUTTONUP if matches!(self.bars[i].zone_at(x, y), Some(Zone::Tray(_))) => {
                if let Some(Zone::Tray(k)) = self.bars[i].zone_at(x, y) {
                    self.click_tray(i, k, true);
                }
            }
            WM_RBUTTONUP => match self.bars[i].zone_at(x, y) {
                Some(Zone::Start) => {
                    let at = self.bars[i].zone_point(Zone::Start);
                    let items = self.bar_menu();
                    self.open_menu(items, at, crate::menu::Placement::Below, MenuContext::Bar);
                }
                // Each status icon has its own context menu.
                Some(zone @ (Zone::Network | Zone::Sound | Zone::Control | Zone::Clock | Zone::TrayMore)) => {
                    let (items, choices) = self.status_menu(zone);
                    let mut at = self.bars[i].zone_point(zone);
                    at.x += (10.0 * self.bars[i].scale()) as i32;
                    self.close_control();
                    self.close_calendar(false);
                    self.open_menu(items, at, crate::menu::Placement::BelowCentre, MenuContext::Status(choices));
                }
                _ => {}
            },
            _ => return None,
        }
        Some(Outcome::Done(LRESULT(0)))
    }

    /// Follows pointer movement during a dock press/drag, whether delivered by
    /// `WM_MOUSEMOVE` inside the dock window or by raw input after the pointer
    /// leaves the dock window over another app or a full-screen window.
    fn follow_dock_drag(&mut self, d: usize, x: i32, y: i32) {
        let Some((kind, key, dragging)) = self
            .dock_drag
            .as_ref()
            .filter(|g| g.dock == d)
            .map(|g| (g.kind, g.key.clone(), g.dragging))
        else {
            return;
        };
        let (hx, hy) = {
            let dock = &self.docks[d];
            if dragging && kind == Kind::Recent {
                let cx = dock.item_center_x(&key).unwrap_or(x);
                dock.drag_hover_point(cx, y)
            } else {
                dock.drag_hover_point(x, y)
            }
        };
        let _ = self.docks[d].on_mouse_move(&self.gfx, hx, hy);
        self.drag_dock_icon(d, x, y);
    }

    /// Drag either kind of app across the whole row. A recent app only
    /// lifts, and can be pulled away vertically.
    fn drag_dock_icon(&mut self, d: usize, x: i32, pointer_y: i32) {
        let (scale, off_line) = {
            let dock = &self.docks[d];
            (dock.scale(), dock.drag_off_line())
        };
        let Some((step, key, kind, y)) = self.dock_drag.as_mut().map(|drag| {
            let step = drag.step(x, pointer_y, scale, off_line);
            (step, drag.key.clone(), drag.kind, drag.start.1)
        }) else {
            return;
        };
        if !step.active {
            return;
        }
        if step.started {
            let _ = self.docks[d].lift(&self.gfx, &key, true);
            self.close_peek();
            self.close_start(false);
        }
        let Some(drag) = self.dock_drag.as_mut() else {
            return;
        };
        let dock = &mut self.docks[d];
        if step.off_changed {
            let _ = dock.set_removing(&self.gfx, step.off.then_some(drag.key.as_str()));
        }
        if step.off || kind == Kind::Recent {
            return;
        }
        if let Some(hit) = dock.hit(x, y)
            && let Some(order) = dock_model::drag_order(&dock.items, &drag.key, hit)
        {
            drag.order = Some(order);
            self.refresh_dock_items();
        }
    }

    fn stop_drag_raw_input(&self) {
        dock::set_drag_raw_input(None);
        for d in &self.docks {
            if d.is_near() {
                d.on_raw_input();
                if d.is_near() {
                    d.rebind_near_raw_input();
                    break;
                }
            }
        }
    }

    fn finish_deferred_start_close(&mut self) {
        if self.closing_starts_deferred {
            self.closing_starts_deferred = false;
            for p in self.closing_starts.drain(..) {
                p.destroy();
            }
        }
    }

    fn release_dock_drag_hooks(&mut self, hwnd: Option<HWND>) {
        use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture};
        self.stop_drag_raw_input();
        if let Some(hwnd) = hwnd {
            unsafe {
                if GetCapture() == hwnd {
                    let _ = ReleaseCapture();
                }
            }
        }
        self.finish_deferred_start_close();
    }

    /// Raw mouse and keyboard input registered on `self.host` while a dock
    /// press/drag is active. Tracks pointer movement, button release and
    /// Escape even when the non-activating dock is not on the foreground
    /// thread and the cursor moves above it over another window.
    fn on_drag_raw_input(&mut self, lp: LPARAM) {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON,
        };
        use windows::Win32::UI::Input::{
            GetRawInputData, HRAWINPUT, RAWINPUT, RAWINPUTHEADER, RID_INPUT, RIM_TYPEKEYBOARD,
            RIM_TYPEMOUSE,
        };
        let Some(d) = self.dock_drag.as_ref().map(|g| g.dock) else {
            return;
        };
        let mut raw = RAWINPUT::default();
        let mut size = size_of::<RAWINPUT>() as u32;
        let got = unsafe {
            GetRawInputData(
                HRAWINPUT(lp.0 as _),
                RID_INPUT,
                Some(&mut raw as *mut _ as *mut _),
                &mut size,
                size_of::<RAWINPUTHEADER>() as u32,
            )
        };
        if got == u32::MAX {
            return;
        }
        match raw.header.dwType {
            t if t == RIM_TYPEKEYBOARD.0 => {
                let kb = unsafe { raw.data.keyboard };
                if raw_key_cancels_drag(kb.VKey, kb.Flags) {
                    self.abort_dock_drag();
                }
            }
            t if t == RIM_TYPEMOUSE.0 => {
                let flags = unsafe { raw.data.mouse.Anonymous.Anonymous.usButtonFlags } as u32;
                let swapped = unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0;
                let primary_vk = if swapped { VK_RBUTTON } else { VK_LBUTTON };
                let primary_held = unsafe { GetAsyncKeyState(primary_vk.0 as i32) } < 0;
                match raw_mouse_drag_action(flags, swapped, primary_held) {
                    RawMouseAction::Cancel => self.abort_dock_drag(),
                    RawMouseAction::Release => {
                        let mut screen = POINT::default();
                        if unsafe { GetCursorPos(&mut screen) }.is_ok() {
                            self.on_dock_drag_external_release(screen);
                        } else if self.dock_drag.as_ref().is_some_and(|g| g.dragging) {
                            self.end_dock_drag();
                        } else {
                            self.abort_dock_drag();
                        }
                    }
                    RawMouseAction::Move => {
                        let mut screen = POINT::default();
                        if unsafe { GetCursorPos(&mut screen) }.is_ok()
                            && let Some(dock) = self.docks.get(d)
                        {
                            let mut client = screen;
                            if unsafe {
                                windows::Win32::Graphics::Gdi::ScreenToClient(
                                    dock.hwnd,
                                    &mut client,
                                )
                            }
                            .as_bool()
                            {
                                self.follow_dock_drag(d, client.x, client.y);
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// Handles a left-button release reported by raw input or the low-level
    /// mouse hook when `dock.hwnd` may never receive `WM_LBUTTONUP` (pointer
    /// released above the dock over a full-screen window or desktop app).
    fn on_dock_drag_external_release(&mut self, screen: POINT) {
        let Some((d, dragging)) = self.dock_drag.as_ref().map(|g| (g.dock, g.dragging)) else {
            return;
        };
        let Some(hwnd) = self.docks.get(d).map(|dock| dock.hwnd) else {
            self.abort_dock_drag();
            return;
        };
        if dragging {
            let mut client = screen;
            if unsafe { windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut client) }.as_bool()
            {
                self.follow_dock_drag(d, client.x, client.y);
            }
        }
        let dragging = self.dock_drag.as_ref().is_some_and(|g| g.dragging);
        let over_dock = unsafe { GetAncestor(WindowFromPoint(screen), GA_ROOT) } == hwnd;
        match external_release_action(dragging, over_dock) {
            ExternalRelease::FinishDrag => self.end_dock_drag(),
            ExternalRelease::DeferToWindow => {}
            ExternalRelease::CancelPress => self.abort_dock_drag(),
        }
    }

    /// The leave held back during a drag is played now so the dock tracks
    /// the next one. Never release a capture another window has taken.
    fn take_dock_drag(&mut self, dropped: bool) -> Option<DockDrag> {
        let drag = self.dock_drag.take()?;
        self.dock_press = None;
        let hwnd = self.docks.get(drag.dock).map(|d| d.hwnd);
        if let Some(dock) = self.docks.get_mut(drag.dock)
            && drag.dragging
        {
            let outside = dock.is_outside_hover(drag.last.0, drag.last.1);
            if should_leave_after_drag(drag.left, outside) {
                let _ = dock.on_mouse_leave(&self.gfx);
            }
            if dropped && drag.off {
                let _ = dock.clear_removing();
            } else {
                let _ = dock.set_removing(&self.gfx, None);
                let _ = dock.lift(&self.gfx, &drag.key, false);
            }
        }
        self.release_dock_drag_hooks(hwnd);
        Some(drag)
    }

    /// Called while rebuilding the dock or when the pressed item is gone.
    /// The next model refresh restores the last committed order.
    fn cancel_dock_drag(&mut self) {
        if self.take_dock_drag(false).is_some() {
            self.sync_dock_menu_open();
        }
    }

    /// Cancels an active press/drag on Escape, capture loss, focus shift or
    /// outside click, reverting any uncommitted reorder preview too.
    fn abort_dock_drag(&mut self) {
        let Some(drag) = self.take_dock_drag(false) else {
            return;
        };
        if drag.order.is_some() {
            self.refresh_dock_items();
        }
        self.sync_dock_menu_open();
    }

    fn forget_recent(&mut self, dock: usize, key: &str, dragged: bool) {
        self.docks[dock].forget_recent(key, dragged);
        self.state.forget_recent(key.trim_start_matches("recent:"));
        self.state.save();
        self.refresh_dock();
    }

    fn end_dock_drag(&mut self) {
        let Some(drag) = self.take_dock_drag(true) else {
            return;
        };
        let dock = &self.docks[drag.dock];
        let Some(at) = dock.items.iter().position(|i| i.key == drag.key) else {
            self.refresh_dock_items();
            self.sync_dock_menu_open();
            return;
        };
        let item = &dock.items[at];
        let name = item.app.as_ref().map(|a| a.name.as_str()).unwrap_or_default();
        if drag.off && item.kind == Kind::Recent {
            crate::log!("dock: {name} taken out of the recent apps by pulling it off the dock");
            self.forget_recent(drag.dock, &drag.key, true);
        } else if drag.off && item.kind == Kind::Pinned {
            let running = item.running();
            let edit = dock_model::toggle_pin(
                &dock.items, at, &self.pinned_source, &self.pinned, &self.tracker.windows,
            );
            let name = name.to_string();
            let saved = edit.is_some_and(|(pins, keys)| self.save_dock_order(pins, keys));
            if saved {
                crate::log!("dock: {name} unpinned by pulling it off the dock");
            }
            let dock = &mut self.docks[drag.dock];
            if saved && !running {
                let _ = dock.puff(&self.gfx, &drag.key);
            } else {
                let _ = dock.lift(&self.gfx, &drag.key, false);
            }
            self.refresh_dock_items();
        } else if drag.off {
            let _ = self.docks[drag.dock].lift(&self.gfx, &drag.key, false);
        } else if drag.order.is_some() {
            let order = dock_model::app_order(&dock.items);
            let pins = dock_model::ordered_pins(&dock.items, &self.pinned_source, &self.pinned);
            let place = order.iter().position(|k| k == &drag.key).map(|p| p + 1);
            if let (Some(pins), Some(place)) = (pins, place) {
                crate::log!("dock: {name} moved to place {place}");
                self.save_dock_order(pins, order);
            }
            // Also revert the preview if saving a changed pin list failed.
            self.refresh_dock_items();
        }
        self.sync_dock_menu_open();
    }

    fn handle_dock(&mut self, d: usize, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<Outcome> {
        let (x, y) = (x_lparam(lp), y_lparam(lp));
        let dock = &mut self.docks[d];
        match msg {
            WM_LBUTTONDOWN => {
                if self.dock_drag.is_some() {
                    self.abort_dock_drag();
                }
                let dock = &mut self.docks[d];
                let hit = dock.hit(x, y);
                let hit_is_start = hit.is_some_and(|i| dock.items[i].kind == Kind::Start);
                self.dock_press = Some((d, x, y, hit));
                // Recents can be pulled away but never enter the app row.
                let draggable = |it: &dock_model::Item| {
                    matches!(it.kind, Kind::Pinned | Kind::Running | Kind::Recent) && it.app.is_some()
                };
                if let Some(i) = hit.filter(|&i| draggable(&dock.items[i])) {
                    let item = &dock.items[i];
                    let n = dock.items[..i].iter().filter(|it| it.kind == Kind::Pinned).count();
                    if cfg!(debug_assertions) {
                        crate::log!("dock: pressed {} (pinned before it: {n}) at x {x}", item.key);
                    }
                    self.dock_drag = Some(DockDrag {
                        dock: d,
                        key: item.key.clone(),
                        kind: item.kind,
                        order: None,
                        start: (x, y),
                        last: (x, y),
                        dragging: false,
                        off: false,
                        left: false,
                    });
                    let hwnd = dock.hwnd;
                    unsafe {
                        let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetCapture(hwnd);
                    }
                    dock::set_drag_raw_input(Some(self.host));
                }
                if self.menu.is_some() {
                    if self.start_hold && hit_is_start {
                        self.start_hold = false;
                    }
                    self.close_menu(false);
                }
                return Some(Outcome::Done(LRESULT(0)));
            }
            WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
                if dock.hit(x, y).is_some() {
                    self.dock_button = Some(d);
                }
                if self.menu.is_some() {
                    self.close_menu(false);
                }
                return Some(Outcome::Done(LRESULT(0)));
            }
            WM_CAPTURECHANGED if self.dock_drag.as_ref().is_some_and(|g| g.dock == d) => {
                self.abort_dock_drag();
                return Some(Outcome::Done(LRESULT(0)));
            }
            WM_MOUSEMOVE if self.dock_drag.as_ref().is_some_and(|g| g.dock == d) => {
                // Pulled above the dock, it stays as if pointed at (its
                // label shows over the magnified icon).
                self.follow_dock_drag(d, x, y);
            }
            WM_MOUSEMOVE => {
                if let Err(e) = dock.on_mouse_move(&self.gfx, x, y) {
                    crate::log!("dock hover: {e}");
                }
                // On screen, from the message: posted moves (tests) count.
                let mut at = POINT { x, y };
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::ClientToScreen(dock.hwnd, &mut at);
                }
                self.follow_peek(d, Some((at.x as f32, at.y as f32)));
            }
            // Pulled off the dock, the icon keeps it pointed at (its label
            // shows); the leave is played once let go (`end_dock_drag`).
            WM_MOUSELEAVE if self.dock_drag.as_ref().is_some_and(|g| g.dock == d && g.dragging) => {
                if let Some(g) = self.dock_drag.as_mut() {
                    g.left = true;
                }
            }
            WM_MOUSELEAVE => {
                let _ = dock.on_mouse_leave(&self.gfx);
                let mut sync = false;
                if self.dock_button == Some(d) {
                    self.dock_button = None;
                    sync = true;
                }
                if self.dock_drag.is_none() && self.dock_press.is_some_and(|(pd, ..)| pd == d) {
                    self.dock_press = None;
                    sync = true;
                }
                if sync {
                    self.sync_dock_menu_open();
                }
                // Not shown yet: they go at once; shown: the pointer may be
                // on its way up to them.
                match &self.peek {
                    Some(p) if p.revealed => unsafe {
                        SetTimer(Some(self.host), TIMER_PEEK_CLOSE, PEEK_GRACE_MS, None);
                    },
                    Some(_) => self.close_peek(),
                    None => {}
                }
            }
            WM_INPUT => {
                dock.on_raw_input();
                // The default handling frees the input.
                return None;
            }
            WM_TIMER
                if wp.0 == dock::TIMER_SHRINK
                    || wp.0 == dock::TIMER_AUTOHIDE
                    || wp.0 == dock::TIMER_FULLSCREEN
                    || wp.0 == dock::TIMER_RELEASE
                    || wp.0 == dock::TIMER_LEAVING
                    || wp.0 == dock::TIMER_NUDGE
                    || wp.0 == dock::TIMER_PUFF =>
            {
                dock.on_timer(&self.gfx, wp.0)
            }
            WM_LBUTTONUP => {
                // A drag ends here: its order kept, no click.
                if let Some(drag_dock) =
                    self.dock_drag.as_ref().filter(|g| g.dragging).map(|g| g.dock)
                {
                    if drag_dock == d {
                        self.follow_dock_drag(d, x, y);
                    }
                    self.end_dock_drag();
                    return Some(Outcome::Done(LRESULT(0)));
                }
                let mut drag_matched = true;
                if let Some(press) = self.dock_drag.take() {
                    if press.dock != d
                        || dock.hit(x, y).is_none_or(|i| dock.items[i].key != press.key)
                    {
                        drag_matched = false;
                    }
                    let hwnd = self.docks.get(press.dock).map(|dk| dk.hwnd);
                    self.release_dock_drag_hooks(hwnd);
                }
                // A click must end on the same item near the press point.
                // Moving a recent app beyond the drag threshold cancels the
                // click. Keep `dock_press` set through `click_item` so a
                // full-screen dock stays open while closing Peek or starting
                // a flight from the clicked icon.
                let press = self.dock_press;
                let dock = &mut self.docks[d];
                let s = dock.scale();
                let hit = dock.hit(x, y);
                let held_still = drag_matched
                    && press.is_some_and(|(pd, px, py, pi)| {
                        pd == d
                            && ((x - px).abs() as f32) < 8.0 * s
                            && ((y - py).abs() as f32) < 8.0 * s
                            && pi == hit
                    });
                if held_still && let Some(i) = hit {
                    self.close_peek();
                    self.click_item(d, i, false);
                } else {
                    let pressed_start = press
                        .and_then(|(pd, _, _, pi)| pi.and_then(|i| self.docks.get(pd)?.items.get(i)))
                        .is_some_and(|it| it.kind == Kind::Start);
                    if !pressed_start {
                        self.close_start(false);
                    }
                }
                self.dock_press = None;
                self.sync_dock_menu_open();
            }
            WM_MBUTTONUP => {
                if let Some(i) = dock.hit(x, y) {
                    self.close_peek();
                    self.click_item(d, i, true);
                }
                if self.dock_button == Some(d) {
                    self.dock_button = None;
                    self.sync_dock_menu_open();
                }
            }
            WM_RBUTTONUP => {
                if let Some(i) = dock.hit(x, y) {
                    let key = dock.items[i].key.clone();
                    #[cfg(debug_assertions)]
                    crate::log!(
                        "dock: menu {} hwnd {:?}",
                        key,
                        dock.items[i].windows.iter().map(|w| w.0 as isize).collect::<Vec<_>>()
                    );
                    let at = dock.menu_anchor(i);
                    let window = dock.items[i].windows.first().copied();
                    if let Some((items, commands)) = self.dock_menu(d, i) {
                        self.open_menu(
                            items,
                            at,
                            crate::menu::Placement::Above,
                            MenuContext::DockItem(d, key, window, commands),
                        );
                    }
                }
                if self.dock_button == Some(d) {
                    self.dock_button = None;
                    self.sync_dock_menu_open();
                }
            }
            _ => return None,
        }
        Some(Outcome::Done(LRESULT(0)))
    }

    /// A press on an empty part of a top bar acts on the window below as
    /// its own title bar would, since the bar now looks like part of it:
    /// dragging moves the window (a maximized one comes down to its normal
    /// size under the pointer), a click brings it to the front, a
    /// double-click maximizes or restores it. `topbar.drag_window` picks
    /// who moves it: the window's own system move loop ("system", with
    /// Snap) or Taskless itself ("taskless").
    fn grab_window(&mut self, bar: usize, window: HWND) {
        use windows::Win32::UI::Input::KeyboardAndMouse::{DragDetect, GetDoubleClickTime};
        let method = self.config.topbar.drag_window.clone();
        if method == "off" {
            return;
        }
        self.end_system_drag("new press");
        let mut at = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut at);
            let _ = SetForegroundWindow(window);
        }
        let what = window_label(window);
        // Waits (briefly, in a modal loop) for the press to become either a
        // drag or a click.
        if unsafe { DragDetect(self.bars[bar].hwnd, at) }.as_bool() {
            self.last_bar_click = None;
            // During a display change the title may still be under our
            // strip. Some custom frames reject a synthetic caption drag
            // there. Restore under the pointer and move it ourselves.
            let sample = self.bars[bar].sample_rect();
            let frame = window_rects(window).map(|(_, frame)| frame);
            let covered = self.bars[bar].reserved_strip().zip(frame)
                .is_some_and(|(strip, frame)| frame.top < strip.bottom);
            let detached = frame.is_some_and(|r| {
                r.top > sample.top || at.x < r.left || at.x >= r.right
            });
            if method == "taskless" || covered || detached {
                self.start_own_drag(bar, window, at, &what, !detached);
            } else {
                self.start_system_drag(window, at, &what);
            }
            return;
        }
        let now = std::time::Instant::now();
        let double = self.last_bar_click.is_some_and(|(t, p)| unsafe {
            now.duration_since(t) <= Duration::from_millis(GetDoubleClickTime() as u64)
                && (p.x - at.x).abs() <= GetSystemMetrics(SM_CXDOUBLECLK) / 2
                && (p.y - at.y).abs() <= GetSystemMetrics(SM_CYDOUBLECLK) / 2
        });
        if double {
            self.last_bar_click = None;
            let command = if unsafe { IsZoomed(window) }.as_bool() {
                SC_RESTORE
            } else {
                SC_MAXIMIZE
            };
            let posted = unsafe {
                PostMessageW(
                    Some(window),
                    WM_SYSCOMMAND,
                    WPARAM(command as usize),
                    LPARAM(0),
                )
            };
            crate::log!("top bar: double-click on {what}: maximize/restore, posted {posted:?}");
        } else {
            self.last_bar_click = Some((now, at));
            crate::log!("top bar: click, {what} to the front");
        }
    }

    /// Hands the drag to the window's own move loop, as a press on its
    /// caption would. That loop runs on the window's thread, which never saw
    /// the button go down (the bar got the press), so the bar's thread
    /// shares its input state with it until the loop ends.
    fn start_system_drag(&mut self, window: HWND, at: POINT, what: &str) {
        use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            GetAsyncKeyState, VK_LBUTTON,
        };
        let mut pid = 0;
        let thread = unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
        let me = unsafe { GetCurrentThreadId() };
        let hook = unsafe {
            windows::Win32::UI::Accessibility::SetWinEventHook(
                EVENT_SYSTEM_MOVESIZESTART,
                EVENT_SYSTEM_MOVESIZEEND,
                None,
                Some(movesize_event),
                pid,
                thread,
                WINEVENT_OUTOFCONTEXT,
            )
        };
        let attached = unsafe { AttachThreadInput(me, thread, true) }.as_bool();
        let foreground = unsafe { GetForegroundWindow() } == window;
        let button = unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } < 0;
        let posted = unsafe {
            let _ = windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
            let lp = (at.x as i16 as u16 as u32) | ((at.y as i16 as u16 as u32) << 16);
            PostMessageW(
                Some(window),
                WM_NCLBUTTONDOWN,
                WPARAM(HTCAPTION as usize),
                LPARAM(lp as i32 as isize),
            )
        };
        crate::log!(
            "top bar: drag {what} with its move loop: input attached {attached}, \
             foreground {foreground}, button down {button}, posted {posted:?}"
        );
        self.drag = Some(Drag::System {
            thread,
            attached,
            hook,
            since: std::time::Instant::now(),
            started: false,
        });
        // If the loop has not started by then, it never will.
        unsafe { SetTimer(Some(self.host), TIMER_DRAG, 1500, None) };
    }

    /// Taskless moves the window itself, following the pointer while the
    /// bar holds the mouse capture. Works for any window, without Snap.
    fn start_own_drag(&mut self, bar: usize, window: HWND, at: POINT, what: &str, snap_on_release: bool) {
        unsafe {
            let mut r = RECT::default();
            let _ = GetWindowRect(window, &mut r);
            if IsZoomed(window).as_bool() {
                // Come down to the normal size, keeping the pointer at the
                // same fraction of the width, the top just under the bar.
                let ratio = (at.x - r.left) as f32 / (r.right - r.left).max(1) as f32;
                let _ = ShowWindow(window, SW_RESTORE);
                let _ = GetWindowRect(window, &mut r);
                let w = r.right - r.left;
                let left = at.x - (ratio * w as f32) as i32;
                let top = self.bars[bar].sample_rect().top;
                let _ = SetWindowPos(
                    window,
                    None,
                    left,
                    top,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
                r = RECT {
                    left,
                    top,
                    right: left + w,
                    bottom: top + (r.bottom - r.top),
                };
            }
            windows::Win32::UI::Input::KeyboardAndMouse::SetCapture(self.bars[bar].hwnd);
            crate::log!("top bar: drag {what}, moved by Taskless");
            self.drag = Some(Drag::Own {
                bar,
                window,
                snap_on_release,
                dx: at.x - r.left,
                dy: at.y - r.top,
            });
        }
    }

    /// Follows the pointer during a drag moved by Taskless.
    fn follow_own_drag(&mut self) {
        if let Some(Drag::Own { window, dx, dy, .. }) = self.drag {
            let mut p = POINT::default();
            unsafe {
                let _ = GetCursorPos(&mut p);
                let _ = SetWindowPos(
                    window,
                    None,
                    p.x - dx,
                    p.y - dy,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
                );
            }
        }
    }

    /// Ends a drag moved by Taskless. Let go over the bar, the window is
    /// maximized again, like dropping it on the top edge of the screen.
    fn end_own_drag(&mut self, released: bool) {
        let Some(Drag::Own { bar, window, snap_on_release, .. }) = self.drag else {
            return;
        };
        self.drag = None;
        if released {
            self.placement_event(window, EVENT_SYSTEM_MOVESIZEEND);
        }
        unsafe {
            let _ = windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
        }
        let mut p = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut p);
        }
        let strip = self.bars.get(bar).map(|b| b.sample_rect());
        if released && snap_on_release && strip.is_some_and(|s| p.x >= s.left && p.x < s.right && p.y < s.top) {
            unsafe {
                let _ = ShowWindow(window, SW_MAXIMIZE);
            }
            crate::log!("top bar: drag ended on the bar, maximized again");
        } else {
            crate::log!("top bar: drag ended at ({}, {})", p.x, p.y);
        }
    }

    /// Ends a drag run by the window's move loop: separate the input
    /// states again.
    fn end_system_drag(&mut self, why: &str) {
        use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
        let Some(Drag::System {
            thread,
            attached,
            hook,
            since,
            ..
        }) = self.drag
        else {
            return;
        };
        self.drag = None;
        unsafe {
            let _ = KillTimer(Some(self.host), TIMER_DRAG);
            if attached {
                let _ = AttachThreadInput(GetCurrentThreadId(), thread, false);
            }
            if !hook.is_invalid() {
                let _ = windows::Win32::UI::Accessibility::UnhookWinEvent(hook);
            }
        }
        crate::log!(
            "top bar: drag over ({why}) after {} ms",
            since.elapsed().as_millis()
        );
    }

    /// The bar that shows the tray icons: the primary screen's.
    fn tray_bar(&self) -> usize {
        self.bars
            .iter()
            .position(|b| b.monitor.primary)
            .unwrap_or(0)
    }

    /// A new notification icon: the windows its app hid there once
    /// minimized, before Taskless saw them go (it was not running), join
    /// the dock as if just minimized there. True if any did.
    fn park_hidden_windows(&mut self, owner: HWND) -> bool {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(owner, Some(&mut pid)) };
        if pid == 0 {
            return false;
        }
        unsafe extern "system" fn each(hwnd: HWND, data: LPARAM) -> BOOL {
            unsafe { (*(data.0 as *mut Vec<HWND>)).push(hwnd) };
            TRUE
        }
        let mut all: Vec<HWND> = Vec::new();
        unsafe {
            let _ = EnumWindows(Some(each), LPARAM(&mut all as *mut _ as isize));
        }
        let own = std::process::id();
        let mut added = false;
        for hwnd in all {
            let mut p = 0;
            unsafe { GetWindowThreadProcessId(hwnd, Some(&mut p)) };
            if p == pid
                && unsafe { !IsWindowVisible(hwnd).as_bool() && IsIconic(hwnd).as_bool() }
                && crate::shell::tracker::could_be_app_window(hwnd, own)
                && self.tracker.add_parked(hwnd)
            {
                crate::log!(
                    "track: {} is in the notification area, minimized: in the dock",
                    window_label(hwnd)
                );
                added = true;
            }
        }
        added
    }

    /// The notification icon of `window`'s app, if it has one.
    fn tray_icon_of(&self, window: HWND) -> Option<&crate::tray::Icon> {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
        self.tray_icons.iter().find(|t| {
            let mut owner = 0;
            unsafe { GetWindowThreadProcessId(HWND(t.owner as usize as _), Some(&mut owner)) };
            pid != 0 && owner == pid
        })
    }

    /// Simulate a double-click on the tray icon so the app updates its own
    /// hidden state. Fall back to a normal Windows restore if the icon is
    /// gone.
    fn unpark(&mut self, window: HWND) {
        let Some(icon) = self.tray_icon_of(window).cloned() else {
            crate::log!("click: no notification icon left for {}", window_label(window));
            apps::activate(window);
            return;
        };
        let mut at = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut at);
        }
        let sent = crate::tray::click(&icon, crate::tray::Click::Left, at)
            && crate::tray::click(&icon, crate::tray::Click::Double, at);
        crate::log!(
            "click: {} back from the notification area by its icon \"{}\": {}",
            window_label(window),
            icon.tip,
            if sent { "sent" } else { "refused" }
        );
    }

    fn tray_icon(&self, bar: usize, k: usize) -> Option<&crate::tray::Icon> {
        let key = self.bars.get(bar)?.tray_key(k)?;
        self.tray_icons.iter().find(|t| t.key() == key)
    }

    /// A click on a tray icon in the bar goes to its app.
    fn click_tray(&mut self, bar: usize, k: usize, right: bool) {
        if let Some(key) = self.bars.get(bar).and_then(|b| b.tray_key(k)) {
            // The icon's place, down to the bar's bottom edge: menus open
            // below that.
            let rect = self.bars[bar].zone_screen_rect(Zone::Tray(k)).map(|mut r| {
                let mut bar_rect = RECT::default();
                unsafe {
                    let _ = GetWindowRect(self.bars[bar].hwnd, &mut bar_rect);
                }
                r.bottom = r.bottom.max(bar_rect.bottom);
                r
            });
            self.click_tray_key(key, right, rect);
        }
    }

    /// Tells the tray host where the tray icons sit in the bar, its answer
    /// to apps asking where their icon is outside of a click.
    fn send_tray_area(&mut self) {
        let bar = self.tray_bar();
        let Some(area) = self.bars.get(bar).and_then(|b| b.tray_screen_rect()) else {
            return;
        };
        if self.tray_area_sent == Some(area) {
            return;
        }
        self.tray_area_sent = Some(area);
        if let Some(w) = tray_host_window() {
            let (wp, lp) = crate::shell::trayhost::pack(area);
            unsafe {
                let _ = SendMessageTimeoutW(
                    w,
                    crate::shell::trayhost::WM_TRAY_AREA,
                    wp,
                    lp,
                    SMTO_ABORTIFHUNG,
                    500,
                    None,
                );
            }
        }
    }

    /// The tray icons to show, split into those in the bar and those
    /// behind the arrow (`topbar.tray`: "windows" follows the user's
    /// Windows choice, "all" shows every one). Explorer's own legacy icons
    /// (its volume icon) are left out: the bar has its own status icons.
    fn tray_shown(&self) -> (Vec<&crate::tray::Icon>, Vec<&crate::tray::Icon>) {
        let shell = shell_process();
        let all = self.config.topbar.tray == "all";
        self.tray_icons
            .iter()
            .filter(|t| {
                let owner = HWND(t.owner as usize as _);
                let mut pid = 0;
                unsafe { GetWindowThreadProcessId(owner, Some(&mut pid)) };
                !t.hidden
                    && !t.pixels.is_empty()
                    && pid != shell
                    && unsafe { IsWindow(Some(owner)) }.as_bool()
            })
            .partition(|t| {
                all || window_app(HWND(t.owner as usize as _)).is_some_and(|exe| {
                    crate::shell::notifysettings::promoted(&self.tray_settings, &exe, t.uid)
                })
            })
    }

    /// Shows the tray icons kept out of the bar in a small grid below the
    /// arrow, images only, as Windows does (a list with names was too much).
    fn open_tray_menu(&mut self, bar: usize) {
        // The user may have changed the choice in Settings meanwhile.
        self.tray_settings = crate::shell::notifysettings::read();
        let hidden: Vec<crate::tray::Icon> =
            self.tray_shown().1.into_iter().cloned().collect();
        if hidden.is_empty() {
            return;
        }
        let items = hidden
            .iter()
            .enumerate()
            .map(|(n, t)| crate::menu::Item::new(n as u32 + 1, "").with_image(t.size, t.pixels.clone()))
            .collect();
        let at = self.bars[bar].zone_centre(Zone::TrayMore);
        let keys = hidden.iter().map(|t| t.key()).collect();
        self.open_menu(items, at, crate::menu::Placement::BelowCentre, MenuContext::Tray(keys));
        if matches!(self.menu, Some((_, MenuContext::Tray(_)))) {
            self.bars[bar].set_tray_open(true);
        }
    }

    /// Align the tray icon's context menu just below the bar. For two
    /// seconds after the click, consider only menu-sized windows from the
    /// icon's app. Check for a corner near the pointer, the requested
    /// anchor or the screen's top left, or a menu covering the icon. Set
    /// `report` on the last check to log why a window was skipped.
    fn place_tray_popup(&mut self, hwnd: HWND, report: bool) {
        let Some(watch) = self.tray_popup_watch else {
            return;
        };
        let (pid, icon) = (watch.pid, watch.anchor);
        if watch.since.elapsed() > Duration::from_secs(2) {
            self.tray_popup_watch = None;
            return;
        }
        let skip = |why: &str| {
            if report {
                crate::log!("tray: left {} alone ({why})", window_label(hwnd));
            }
        };
        let mut owner = 0;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut owner)) };
        if owner != pid {
            return;
        }
        if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
            return skip("not visible");
        }
        // Some WinUI menus lack WS_POPUP. Accept borderless windows without
        // a resizing frame, while excluding normal application windows.
        let style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) } as u32;
        let framed = style & WS_CAPTION.0 == WS_CAPTION.0;
        let menu_like =
            style & WS_POPUP.0 != 0 || (!framed && style & WS_THICKFRAME.0 == 0);
        if !menu_like || framed || unsafe { IsZoomed(hwnd) }.as_bool() {
            return skip(&format!("style {style:#x}"));
        }
        let mut r = RECT::default();
        use windows::Win32::Graphics::Gdi::{
            GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect,
        };
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        unsafe {
            let _ = GetWindowRect(hwnd, &mut r);
            let monitor = MonitorFromRect(&icon, MONITOR_DEFAULTTONEAREST);
            let _ = GetMonitorInfoW(monitor, &mut info);
        }
        let (screen, work) = (info.rcMonitor, info.rcWork);
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        // Menu-sized: not a tooltip, not a window covering half the screen.
        let area = (work.right - work.left) as i64 * (work.bottom - work.top) as i64;
        if w < 60 || h < 30 || (w as i64 * h as i64) * 2 > area {
            return skip(&format!("{w}x{h}"));
        }
        let cornered = |x: i32, y: i32| (r.left - x).abs() <= 4 && (r.top - y).abs() <= 4;
        let at_point = |p: POINT| {
            [(r.left, r.top), (r.right, r.top), (r.left, r.bottom), (r.right, r.bottom)]
                .iter()
                .any(|&(x, y)| (x - p.x).abs() <= 12 && (y - p.y).abs() <= 12)
        };
        // Some menus open directly over their tray icon.
        let over_icon =
            r.left < icon.right && r.right > icon.left && r.top < icon.bottom && r.bottom > icon.top;
        if !cornered(screen.left, screen.top)
            && !cornered(work.left, work.top)
            && !at_point(watch.cursor)
            && !at_point(watch.asked)
            && !over_icon
        {
            return skip(&format!(
                "at {r:?}, pointer at ({}, {})",
                watch.cursor.x, watch.cursor.y
            ));
        }
        // Below the icon, left-aligned with it (right-aligned if it would
        // run off the screen), kept on screen.
        let mut x = icon.left;
        if x + w > work.right {
            x = icon.right - w;
        }
        let x = x.min(work.right - w).max(work.left);
        let y = (icon.bottom + TRAY_MENU_GAP).max(work.top);
        if (r.left, r.top) == (x, y) {
            self.tray_popup_watch = None;
            return;
        }
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                None,
                x,
                y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        crate::log!(
            "tray: moved a popup (style {style:#x}) from {:?} to ({x}, {y})",
            r
        );
        self.tray_popup_watch = None;
    }

    /// Keeps the tray grid open while the icon's app shows its menu, and
    /// watches that app's menus to close the grid when the menu ends.
    fn hold_tray_grid(&mut self, key: crate::tray::Key) {
        self.release_tray_hold();
        let Some(icon) = self.tray_icons.iter().find(|t| t.key() == key) else {
            return;
        };
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(HWND(icon.owner as usize as _), Some(&mut pid)) };
        let hook = unsafe {
            windows::Win32::UI::Accessibility::SetWinEventHook(
                EVENT_SYSTEM_MENUSTART,
                EVENT_SYSTEM_MENUPOPUPEND,
                None,
                Some(tray_menu_event),
                pid,
                0,
                WINEVENT_OUTOFCONTEXT,
            )
        };
        self.tray_hold = Some((pid, hook));
        self.tray_hold_depth = 0;
    }

    fn release_tray_hold(&mut self) {
        if let Some((_, hook)) = self.tray_hold.take()
            && !hook.is_invalid()
        {
            unsafe {
                let _ = windows::Win32::UI::Accessibility::UnhookWinEvent(hook);
            }
        }
    }

    /// A click on a tray icon goes to its app, as from Explorer's tray.
    /// `rect`: where the icon is on screen, which the tray host gives the
    /// app if it asks (to put its menu next to the icon).
    fn click_tray_key(&mut self, key: crate::tray::Key, right: bool, rect: Option<RECT>) {
        let Some(icon) = self.tray_icons.iter().find(|t| t.key() == key).cloned() else {
            return;
        };
        let mut cursor = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut cursor);
        }
        // After a right click, the app's menu goes under the bar: version 4
        // icons are told where (they get a position with the click), and
        // menus others open at the pointer are moved there.
        let mut at = cursor;
        if let (Some(r), true) = (rect, right) {
            let mut pid = 0;
            unsafe { GetWindowThreadProcessId(HWND(icon.owner as usize as _), Some(&mut pid)) };
            if icon.version >= 4 {
                at = POINT {
                    x: r.left,
                    y: r.bottom + TRAY_MENU_GAP,
                };
            }
            self.tray_popup_watch = Some(PopupWatch {
                pid,
                anchor: r,
                cursor,
                asked: at,
                since: std::time::Instant::now(),
            });
        }
        // Synchronous, so the host knows before the app can ask.
        if let (Some(r), Some(w)) = (rect, tray_host_window()) {
            let (wp, lp) = crate::shell::trayhost::pack(r);
            unsafe {
                let _ = SendMessageTimeoutW(
                    w,
                    crate::shell::trayhost::WM_ICON_RECT,
                    wp,
                    lp,
                    SMTO_ABORTIFHUNG,
                    500,
                    None,
                );
            }
        }
        let now = std::time::Instant::now();
        let kind = if right {
            crate::tray::Click::Right
        } else if self.last_tray_click.is_some_and(|(t, key)| {
            key == icon.key()
                && now.duration_since(t)
                    <= Duration::from_millis(unsafe {
                        windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime()
                    } as u64)
        }) {
            crate::tray::Click::Double
        } else {
            crate::tray::Click::Left
        };
        self.last_tray_click = match kind {
            crate::tray::Click::Left => Some((now, icon.key())),
            _ => None,
        };
        let sent = crate::tray::click(&icon, kind, at);
        crate::log!(
            "click: tray icon {:?} ({kind:?}, version {}): {}",
            icon.tip,
            icon.version,
            if sent { "sent" } else { "not sent" }
        );
    }

    /// Starts the tray host helper (see `shell::trayhost`), which feeds
    /// icon changes through a pipe read on a thread of its own.
    fn start_tray(&mut self) {
        use windows::Win32::Storage::FileSystem::ReadFile;
        use windows::Win32::System::Pipes::CreatePipe;
        use windows::Win32::System::Threading::*;
        if self.config.topbar.tray == "off" || self.tray_host.is_some() || self.bars.is_empty() {
            return;
        }
        let scale = self.bars[self.tray_bar()].monitor.scale;
        let px = (topbar::TRAY_ICON * scale).round() as u32;
        let (mut read, mut write) = (HANDLE::default(), HANDLE::default());
        let inherit = windows::Win32::Security::SECURITY_ATTRIBUTES {
            nLength: size_of::<windows::Win32::Security::SECURITY_ATTRIBUTES>() as u32,
            bInheritHandle: TRUE,
            ..Default::default()
        };
        unsafe {
            if CreatePipe(&mut read, &mut write, Some(&inherit), 1 << 16).is_err() {
                crate::log!("tray: could not create the pipe");
                return;
            }
            let _ = SetHandleInformation(read, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0));
        }
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let line = format!(
            "\"{}\" --tray-host {} {} {px}",
            exe.display(),
            write.0 as isize,
            std::process::id()
        );
        let mut line: Vec<u16> = line.encode_utf16().chain(Some(0)).collect();
        let startup = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            ..Default::default()
        };
        let mut info = PROCESS_INFORMATION::default();
        let started = unsafe {
            CreateProcessW(
                None,
                Some(PWSTR(line.as_mut_ptr())),
                None,
                None,
                true,
                PROCESS_CREATION_FLAGS(0),
                None,
                None,
                &startup,
                &mut info,
            )
        };
        unsafe {
            let _ = CloseHandle(write);
        }
        if started.is_err() {
            crate::log!("tray: could not start the tray host");
            unsafe {
                let _ = CloseHandle(read);
            }
            return;
        }
        unsafe {
            let _ = CloseHandle(info.hThread);
        }
        self.tray_host = Some(info.hProcess);
        self.tray_area_sent = None;
        crate::log!("tray: host started (pid {}, icons {px} px)", info.dwProcessId);
        let tx = self.tray_updates.0.clone();
        let host = self.host.0 as isize;
        let pipe = read.0 as isize;
        std::thread::spawn(move || {
            let pipe = HANDLE(pipe as _);
            let read_exact = |buf: &mut [u8]| -> bool {
                let mut at = 0;
                while at < buf.len() {
                    let mut n = 0;
                    if unsafe { ReadFile(pipe, Some(&mut buf[at..]), Some(&mut n), None) }.is_err()
                        || n == 0
                    {
                        return false;
                    }
                    at += n as usize;
                }
                true
            };
            loop {
                let mut len = [0u8; 4];
                let mut body = Vec::new();
                let ok = read_exact(&mut len) && {
                    body.resize(u32::from_le_bytes(len) as usize, 0);
                    read_exact(&mut body)
                };
                let update = if ok { crate::tray::decode(&body) } else { None };
                let gone = !ok;
                if (update.is_some() || gone) && tx.send(update).is_err() {
                    break;
                }
                unsafe {
                    let _ = PostMessageW(Some(HWND(host as _)), WM_APP_TRAY, WPARAM(0), LPARAM(0));
                }
                if gone {
                    break;
                }
            }
            unsafe {
                let _ = CloseHandle(pipe);
            }
        });
    }

    /// Stops the tray host. Explorer, which got every icon call too, still
    /// has all the icons.
    fn stop_tray(&mut self) {
        use windows::Win32::System::Threading::*;
        let Some(process) = self.tray_host.take() else {
            return;
        };
        unsafe {
            if let Some(w) = tray_host_window() {
                let _ = PostMessageW(Some(w), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            if WaitForSingleObject(process, 2000) != WAIT_OBJECT_0 {
                let _ = TerminateProcess(process, 0);
            }
            let _ = CloseHandle(process);
        }
        self.tray_icons.clear();
        crate::log!("tray: host stopped");
    }

    fn apply_tray_updates(&mut self) {
        use crate::tray::Update;
        let updates: Vec<_> = self.tray_updates.1.try_iter().collect();
        let mut badges = false;
        let mut tray = false;
        for u in updates {
            match u {
                Some(Update::Upsert(icon)) => {
                    tray = true;
                    match self.tray_icons.iter_mut().find(|t| t.key() == icon.key()) {
                        Some(t) => *t = icon,
                        None => {
                            self.tray_settings = crate::shell::notifysettings::read();
                            crate::log!(
                                "tray: new icon {:?} from {} (version {})",
                                icon.tip,
                                window_app(HWND(icon.owner as usize as _))
                                    .unwrap_or_else(|| "a process Taskless cannot open".into()),
                                icon.version
                            );
                            let owner = HWND(icon.owner as usize as _);
                            self.tray_icons.push(icon);
                            if self.park_hidden_windows(owner) {
                                self.refresh_dock();
                            }
                        }
                    }
                }
                Some(Update::Remove(key)) => {
                    tray = true;
                    self.tray_icons.retain(|t| t.key() != key)
                }
                Some(Update::Overlay {
                    window,
                    size,
                    pixels,
                }) => {
                    let w = window as isize;
                    if pixels.is_empty() {
                        self.overlays.remove(&w);
                    } else {
                        self.overlays.insert(w, (size, pixels));
                    }
                    self.counters.overlays += 1;
                    badges = true;
                }
                Some(Update::Progress {
                    window,
                    state,
                    value,
                }) => {
                    let w = window as isize;
                    let before = self.progress.get(&w).map(|p| p.0).unwrap_or(0);
                    if state != before {
                        crate::log!(
                            "progress: {} {} ({:.0} %)",
                            window_label(HWND(w as _)),
                            progress_state_name(state),
                            value as f32 / 655.35
                        );
                    }
                    if state != TBPF_ERROR {
                        self.progress_seen.remove(&w);
                    }
                    if state == 0 || (state == TBPF_ERROR && self.progress_seen.contains(&w)) {
                        self.progress.remove(&w);
                    } else {
                        self.progress.insert(w, (state, value as f32 / 65535.0));
                    }
                    self.counters.progress += 1;
                    badges = true;
                }
                None => {
                    tray = true;
                    crate::log!("tray: the host went away");
                    if let Some(p) = self.tray_host.take() {
                        unsafe {
                            let _ = CloseHandle(p);
                        }
                    }
                    self.tray_icons.clear();
                }
            }
        }
        if badges {
            self.update_attention();
        }
        // Overlays and progress alone do not touch the bar.
        if !tray {
            return;
        }
        // Apps that quit without removing their icon.
        self.tray_icons
            .retain(|t| unsafe { IsWindow(Some(HWND(t.owner as usize as _))) }.as_bool());
        let bar = self.tray_bar();
        self.render_bar(bar);
        self.send_tray_area();
    }

    fn click_bar_zone(&mut self, zone: Option<Zone>) {
        use windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY;
        match zone {
            // Anchor the Start panel below the top bar's Start button.
            Some(Zone::Start) if self.config.general.own_start_menu => {
                let mut at = POINT::default();
                unsafe {
                    let _ = GetCursorPos(&mut at);
                }
                for b in &self.bars {
                    let mut r = RECT::default();
                    if unsafe { GetWindowRect(b.hwnd, &mut r) }.is_ok()
                        && at.x >= r.left
                        && at.x < r.right
                        && at.y >= r.top
                        && at.y < r.bottom
                    {
                        at.y = r.bottom;
                    }
                }
                self.open_start(None, at, true);
            }
            Some(Zone::Start) => apps::win_shortcut(None),
            Some(z @ (Zone::Sound | Zone::Control | Zone::Network)) if self.config.general.own_control_center => {
                let mut at = POINT::default();
                unsafe {
                    let _ = GetCursorPos(&mut at);
                }
                let bar = self.bars.iter().position(|b| {
                    let mut r = RECT::default();
                    unsafe { GetWindowRect(b.hwnd, &mut r) }.is_ok() && at.x >= r.left && at.x < r.right
                });
                if self.control.is_some() {
                    self.close_control();
                } else {
                    self.open_control(bar.unwrap_or(0), z);
                }
            }
            Some(Zone::Sound | Zone::Network | Zone::Control) => {
                apps::win_shortcut(Some(VIRTUAL_KEY(b'A' as u16)))
            }
            Some(Zone::Clock) => apps::win_shortcut(Some(VIRTUAL_KEY(b'N' as u16))),
            _ => {}
        }
    }

    /// See TIMER_DEMO_CLICKS.
    #[cfg(debug_assertions)]
    fn demo_click(&mut self) {
        thread_local! {
            static STEP: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
        }
        let step = STEP.with(|s| {
            let v = s.get();
            s.set(v + 1);
            v
        });
        let name = std::env::var("TASKLESS_DEMO_CLICKS").unwrap_or_default();
        let found = self.docks.first().and_then(|d| {
            d.items
                .iter()
                .position(|i| i.app.as_ref().is_some_and(|a| a.name == name))
                .map(|i| (i, d.items[i].windows.first().copied()))
        });
        let Some((index, window)) = found else {
            crate::log!("demo clicks: no {name:?} in the first dock");
            return;
        };
        if step == 1
            && let Some(w) = window
        {
            // Minimized as by its own button, the window in front.
            crate::log!("demo clicks: minimizing {name}");
            self.remember_frame(w);
            if let Some(previous) = self.no_transitions.replace(w.0 as isize)
                && previous != w.0 as isize
            {
                crate::fly::set_transitions(HWND(previous as _), true);
            }
            crate::fly::set_transitions(w, false);
            self.hold = None;
            self.prepare_hold();
            apps::minimize(w);
        } else if step < 3 {
            crate::log!("demo clicks: click {} on {name}", step + 1);
            self.click_item(0, index, false);
        } else {
            crate::log!("demo clicks: closing {name}");
            if let Some(w) = window {
                apps::close(w);
            }
        }
        if step < 3 {
            unsafe { SetTimer(Some(self.host), TIMER_DEMO_CLICKS, 3000, None) };
        } else {
            unsafe {
                let _ = KillTimer(Some(self.host), TIMER_DEMO_CLICKS);
            }
        }
    }

    fn click_item(&mut self, dock: usize, index: usize, new_instance: bool) {
        let Some(item) = self
            .docks
            .get(dock)
            .and_then(|d| d.items.get(index))
            .cloned()
        else {
            return;
        };
        let name = item
            .app
            .as_ref()
            .map(|a| a.name.as_str())
            .unwrap_or(item.key.as_str())
            .to_string();
        match item.kind {
            Kind::Start => {
                crate::log!("click: Start");
                if self.config.general.own_start_menu {
                    self.toggle_start(Some((dock, index)));
                } else {
                    apps::win_shortcut(None);
                }
                return;
            }
            Kind::Trash => {
                crate::log!("click: Recycle Bin");
                self.expect_launch(dock, &item);
                apps::launch("shell:RecycleBinFolder");
            }
            Kind::Separator => {}
            _ => {
                // Never trust the dock's list blindly: a window may have
                // closed without its event reaching us.
                let live: Vec<HWND> = item
                    .windows
                    .iter()
                    .copied()
                    .filter(|w| self.tracker.is_live(*w))
                    .collect();
                if live.len() != item.windows.len() {
                    crate::log!(
                        "click: {name}: {} of {} windows were already closed, refreshing",
                        item.windows.len() - live.len(),
                        item.windows.len()
                    );
                    self.tracker.rescan();
                    self.refresh_dock();
                }
                let fg = unsafe { GetForegroundWindow() };
                if live.is_empty() || new_instance {
                    if let Some(app) = &item.app {
                        let starting = self
                            .launching
                            .get(&item.key)
                            .is_some_and(|t| t.elapsed() < LAUNCH_GRACE);
                        if starting && !new_instance {
                            crate::log!("click: {name}: still starting, not launching again");
                        } else {
                            // Waited for before launching: its window may show
                            // before ShellExecute returns.
                            self.expect_launch(dock, &item);
                            let explorer = app.identity.aumid.as_deref()
                                == apps::explorer_identity().aumid.as_deref();
                            self.launching
                                .insert(item.key.clone(), std::time::Instant::now());
                            self.launch_in_background(
                                name.to_string(),
                                item.key.clone(),
                                app.launch.clone(),
                                new_instance && explorer && !live.is_empty(),
                            );
                        }
                        if let Some(d) = self.docks.get(dock) {
                            let _ = d.bounce(&self.gfx, index);
                        }
                    }
                } else if self.config.dock.click_minimizes
                    && live.len() == 1
                    && live[0] == fg
                    && !unsafe { IsIconic(fg).as_bool() }
                {
                    crate::log!("click: {name}: minimize");
                    apps::minimize(fg);
                } else if let Some(w) = dock_model::next_window(&live, Some(fg)) {
                    crate::log!(
                        "click: {name}: activate window {:?} ({} open)",
                        w.0,
                        live.len()
                    );
                    // An elevated window cannot be restored by a flight's end:
                    // it comes back as Windows shows it.
                    self.bring_back(dock, w);
                }
            }
        }
        // Dismiss Start after activating or launching so `SetForegroundWindow`
        // runs while Start still owns the foreground.
        self.close_start(false);
    }

    fn dock_menu(&self, dock: usize, index: usize) -> Option<(Vec<crate::menu::Item>, Vec<displays::Command>)> {
        use crate::menu::Item;
        let item = self.docks.get(dock)?.items.get(index)?;
        let t = |k| self.lang.t(k);
        let mut items = Vec::new();
        let mut commands = Vec::new();
        match item.kind {
            Kind::Start => items = self.bar_menu(),
            Kind::Trash => items.push(Item::new(CMD_OPEN, t("open")).with_icon(ICON_OPEN)),
            Kind::Pinned | Kind::Running | Kind::Recent => {
                let open = if item.running() {
                    t("new_window")
                } else {
                    t("open")
                };
                items.push(Item::new(CMD_OPEN, open).with_icon(ICON_OPEN));
                items.push(Item::separator());
                match item.kind {
                    Kind::Pinned => {
                        items.push(Item::new(CMD_UNPIN, t("unpin")).with_icon(ICON_UNPIN))
                    }
                    Kind::Recent => {
                        items.push(Item::new(CMD_PIN, t("keep")).with_icon(ICON_PIN));
                        items.push(Item::new(CMD_FORGET, t("forget")).with_icon(ICON_FORGET));
                    }
                    _ => items.push(Item::new(CMD_PIN, t("keep")).with_icon(ICON_PIN)),
                }
                if item.running() {
                    items.push(Item::separator());
                    commands = self.display_menu(item, &mut items);
                    if self.scaling.is_none() && scaling::Refresh::plan(&item.windows).is_some() {
                        items.push(Item::new(CMD_SCALING, t("refresh_scaling")).with_icon('\u{E72C}'));
                    }
                    let close = if item.windows.len() > 1 {
                        t("close_all")
                    } else {
                        t("close")
                    };
                    items.push(Item::new(CMD_CLOSE, close).with_icon(ICON_CLOSE));
                }
            }
            Kind::Separator => return None,
        }
        Some((items, commands))
    }

    /// A status icon's right-click menu: its settings, as Windows's.
    fn status_menu(&self, zone: Zone) -> (Vec<crate::menu::Item>, Vec<StatusChoice>) {
        use crate::settings_model::Section;
        let fr = self.lang == crate::format::Lang::Fr;
        let t = |f: &'static str, e: &'static str| if fr { f } else { e };
        let entries: Vec<(char, &str, StatusChoice)> = match zone {
            Zone::Network => vec![
                ('\u{E774}', t("Paramètres réseau et Internet", "Network and Internet settings"), StatusChoice::Open("ms-settings:network-status")),
                ('\u{E701}', t("Paramètres Wi-Fi", "Wi-Fi settings"), StatusChoice::Open("ms-settings:network-wifi")),
                ('\u{E702}', t("Paramètres Bluetooth", "Bluetooth settings"), StatusChoice::Open("ms-settings:bluetooth")),
                ('\u{E839}', t("Connexions réseau", "Network connections"), StatusChoice::Open("ncpa.cpl")),
                ('\u{E90F}', t("Résoudre les problèmes", "Troubleshoot problems"), StatusChoice::Open("ms-settings:troubleshoot")),
            ],
            Zone::Sound => vec![
                ('\u{E767}', t("Paramètres son", "Sound settings"), StatusChoice::Open("ms-settings:sound")),
                ('\u{E9E9}', t("Mélangeur de volume", "Volume mixer"), StatusChoice::Open("ms-settings:apps-volume")),
                ('\u{E7F5}', t("Périphériques audio", "Sound devices"), StatusChoice::Open("mmsys.cpl")),
                ('\u{E90F}', t("Résoudre les problèmes de son", "Troubleshoot sound problems"), StatusChoice::Open("ms-settings:troubleshoot")),
            ],
            Zone::Control => vec![
                ('\u{E713}', t("Réglages du centre de contrôle", "Control Center settings"), StatusChoice::Settings(Section::ControlCenter)),
                ('\u{E8A7}', t("Paramètres rapides de Windows", "Windows quick settings"), StatusChoice::QuickSettings),
            ],
            Zone::Clock => vec![
                ('\u{E787}', t("Ajuster la date et l'heure", "Adjust date and time"), StatusChoice::Open("ms-settings:dateandtime")),
                ('\u{E7E7}', t("Paramètres des notifications", "Notification settings"), StatusChoice::Open("ms-settings:notifications")),
                ('\u{E713}', t("Réglages de la barre", "Bar settings"), StatusChoice::Settings(Section::Bar)),
            ],
            _ => vec![('\u{E713}', t("Réglages de la barre", "Bar settings"), StatusChoice::Settings(Section::Bar))],
        };
        let mut items = Vec::new();
        let mut choices = Vec::new();
        for (glyph, label, choice) in entries {
            choices.push(choice);
            items.push(crate::menu::Item::new(choices.len() as u32, label).with_icon(glyph));
        }
        (items, choices)
    }

    fn bar_menu(&self) -> Vec<crate::menu::Item> {
        use crate::menu::Item;
        let t = |k| self.lang.t(k);
        let mut search = Item::new(CMD_SEARCH, "Taskless Search").with_icon('\u{E721}');
        if self.search_hotkey {
            search = search.with_shortcut(if self.lang == Lang::Fr {
                "Alt+Espace"
            } else {
                "Alt+Space"
            });
        }
        let mut items = vec![
            search,
            Item::new(CMD_TASKMGR, t("taskmgr")).with_icon(ICON_TASKMGR),
        ];
        if let Some(gather) = self.gather_menu() {
            items.push(gather);
        }
        items.push(Item::new(CMD_CONFIG, t("config")).with_icon(ICON_CONFIG));
        if let crate::updater::UpdateStatus::Available(info) = &self.update_status {
            let label = bar_menu_update_label(&info.version, self.lang);
            items.push(Item::new(CMD_UPDATE, &label).with_icon(ICON_UPDATE));
        }
        items.extend([
            Item::separator(),
            Item::new(CMD_QUIT, t("quit")).with_icon(ICON_QUIT),
        ]);
        items
    }

    /// Brings back one of a dock item's windows: out of its icon if it is
    /// minimized (as Windows shows it if it keeps its own animations), by
    /// its notification icon if its app hid it there.
    fn bring_back(&mut self, dock: usize, w: HWND) {
        if self.tracker.is_parked(w) {
            self.unpark(w);
        } else if !(unsafe { IsIconic(w).as_bool() }
            && !apps::keeps_own_animations(w)
            && self.open_from_dock(dock, w))
        {
            apps::activate(w);
        }
    }

    /// The windows a dock item's previews show: those DWM can draw (not
    /// hidden in the notification area).
    fn peek_windows(&self, item: &dock_model::Item) -> Vec<HWND> {
        item.windows
            .iter()
            .copied()
            .filter(|w| self.tracker.is_live(*w) && !self.tracker.is_parked(*w))
            .collect()
    }

    /// The dock item under the pointer, with the windows its previews
    /// would show, if two or more.
    fn peek_target(&self, d: usize) -> Option<(String, Vec<HWND>)> {
        let dock = self.docks.get(d)?;
        let item = dock.items.get(dock.hovered()?)?;
        let windows = self.peek_windows(item);
        (windows.len() >= 2).then(|| (item.key.clone(), windows))
    }

    /// Capture previews immediately for apps with at least two windows.
    /// Delay the initial reveal, switch between eligible groups immediately
    /// and dismiss the cards over apps with fewer windows.
    fn follow_peek(&mut self, d: usize, at: Option<(f32, f32)>) {
        let target = self.peek_target(d);
        let hovering = self.docks.get(d).and_then(|dock| dock.hovered()).is_some();
        let at = at.unwrap_or_else(|| {
            let mut p = POINT::default();
            unsafe {
                let _ = GetCursorPos(&mut p);
            }
            (p.x as f32, p.y as f32)
        });
        match (&self.peek, target) {
            (Some(p), Some((key, _))) if p.dock == d && p.key == key => {
                self.peek_from = Some(at);
                unsafe {
                    let _ = KillTimer(Some(self.host), TIMER_PEEK_CLOSE);
                }
            }
            // Shown, and the pointer crossing another icon on its way up
            // to them: the grace decides, as off the dock.
            (Some(p), _) if p.revealed && hovering && self.on_the_way_to_peek(at) => unsafe {
                SetTimer(Some(self.host), TIMER_PEEK_CLOSE, PEEK_GRACE_MS, None);
            },
            (Some(p), Some((key, _))) => {
                let shown = p.revealed;
                self.open_peek(d, &key);
                self.peek_from = Some(at);
                if shown {
                    self.reveal_peek();
                } else {
                    unsafe { SetTimer(Some(self.host), TIMER_PEEK, PEEK_PAUSE_MS, None) };
                }
            }
            (Some(_), None) => {
                // Between two icons, or on the way up to the cards: the
                // grace decides. Over another icon: they go.
                if hovering {
                    self.close_peek();
                }
            }
            (None, Some((key, _))) => {
                self.open_peek(d, &key);
                self.peek_from = Some(at);
                unsafe { SetTimer(Some(self.host), TIMER_PEEK, PEEK_PAUSE_MS, None) };
            }
            (None, None) => {}
        }
    }

    /// The pointer at `at` is within the triangle from its last place
    /// over the previews' icon to the previews' bottom edge.
    fn on_the_way_to_peek(&self, at: (f32, f32)) -> bool {
        let (Some(p), Some(from)) = (&self.peek, self.peek_from) else {
            return false;
        };
        let mut r = RECT::default();
        if unsafe { GetWindowRect(p.hwnd, &mut r) }.is_err() {
            return false;
        }
        let bottom = r.bottom as f32;
        crate::peek::on_the_way(from, (r.left as f32, bottom), (r.right as f32, bottom), at)
    }

    /// The pause is over: the cards show, the dock stays up meanwhile.
    fn reveal_peek(&mut self) {
        let Some(p) = self.peek.as_mut() else {
            return;
        };
        if p.revealed {
            return;
        }
        p.reveal(&self.gfx);
        let d = p.dock;
        if let Some(dock) = self.docks.get(d) {
            let _ = dock.hide_label();
        }
        self.sync_dock_menu_open();
        // Cards whose still is late show without it.
        unsafe {
            SetTimer(Some(self.host), TIMER_PEEK_SHOW, crate::peek::STILL_WAIT_MS, None);
        }
    }

    fn open_peek(&mut self, d: usize, key: &str) {
        let Some(dock) = self.docks.get(d) else {
            return;
        };
        let Some(i) = dock.items.iter().position(|it| it.key == key) else {
            return;
        };
        let item = dock.items[i].clone();
        let windows = self.peek_windows(&item);
        if windows.len() < 2 {
            return;
        }
        let anchor = dock.menu_anchor(i);
        let titles = windows
            .iter()
            .map(|w| (*w, apps::window_title(*w)))
            .collect();
        let icon = item
            .app
            .as_ref()
            .and_then(|a| crate::icon::load(&self.gfx, &a.icon));
        // Switching apps: the last cards go at once.
        if let Some(mut p) = self.peek.take() {
            p.destroy();
            if p.revealed {
                self.sync_dock_menu_open();
            }
        }
        match crate::peek::Peek::open(
            &self.gfx,
            SURFACE_CLASS,
            &self.config,
            d,
            key.to_string(),
            titles,
            icon,
            anchor,
            self.host,
            WM_APP_PEEK,
        ) {
            Ok(p) => {
                crate::log!("peek: {} windows of {}", p.windows().len(), key);
                self.peek = Some(p);
            }
            Err(e) => crate::log!("peek: {e}"),
        }
    }

    /// The switcher's style: the config's, or the debug demo's.
    fn switch_style(&self) -> Option<crate::switcher_model::Style> {
        let style = self
            .demo_alttab
            .as_ref()
            .map(|(s, _)| s.as_str())
            .unwrap_or(self.config.alt_tab.style.as_str());
        crate::switcher_model::Style::parse(style)
    }

    /// The app windows Alt+Tab lists, most recently used first, and their
    /// apps' icons.
    fn switch_entries(&mut self) -> (Vec<crate::switcher_model::Entry>, Vec<Option<crate::icon::IconImage>>) {
        let mut windows: Vec<(HWND, String, u64)> = self
            .tracker
            .windows
            .iter()
            .filter(|w| self.tracker.is_live(w.hwnd) && !self.tracker.is_parked(w.hwnd))
            .map(|w| (w.hwnd, w.key.clone(), w.last_active))
            .collect();
        windows.retain(|(w, _, _)| !self.is_own_window(*w));
        windows.sort_by_key(|w| std::cmp::Reverse(w.2));
        // Taskless's settings window, out of the tracker (and the dock),
        // is a window to switch to like any app's: first if in front,
        // else just after the one in front.
        if let Some(st) = &self.settings
            && unsafe { IsWindowVisible(st.hwnd) }.as_bool()
        {
            let front = unsafe { GetForegroundWindow() } == st.hwnd;
            let at = if front { 0 } else { windows.len().min(1) };
            windows.insert(at, (st.hwnd, "taskless".into(), 0));
        }
        let mut entries = Vec::with_capacity(windows.len());
        let mut icons = Vec::with_capacity(windows.len());
        for (w, key, _) in windows {
            let source = self
                .docks
                .iter()
                .flat_map(|d| d.items.iter())
                .find(|it| it.windows.contains(&w))
                .and_then(|it| it.app.as_ref())
                .map(|a| a.icon.clone());
            let icon = source.and_then(|src| {
                let gfx = &self.gfx;
                self.icons
                    .entry(src.clone())
                    .or_insert_with(|| crate::icon::load(gfx, &src))
                    .clone()
            });
            let aspect = self
                .stills
                .get(w.0 as isize)
                .map(|s| s.aspect)
                .unwrap_or_else(|| window_aspect(w));
            entries.push(crate::switcher_model::Entry {
                hwnd: w.0 as isize,
                app: key,
                title: apps::window_title(w),
                aspect,
            });
            icons.push(icon);
        }
        (entries, icons)
    }

    /// A step of an Alt+Tab session (src/shell/winkey.rs).
    fn on_switch(&mut self, step: usize) {
        use crate::shell::winkey::*;
        if !self.config.alt_tab.taskless() && self.demo_alttab.is_none() && self.switcher.is_none() {
            // Turned off since (a helper still posting, a step in flight).
            self.pending_switch = None;
            return;
        }
        match step {
            SW_OPEN | SW_OPEN_BACK if self.switcher.is_none() && self.pending_switch.is_none() => {
                self.abort_dock_drag();
                // Still flying to the last one chosen: it comes forward now.
                self.land_switch();
                let Some(style) = self.switch_style() else {
                    return;
                };
                let (entries, icons) = self.switch_entries();
                if entries.len() < 2 {
                    crate::log!("switch: {} window(s), nothing to switch to", entries.len());
                    return;
                }
                let icons = entries.iter().map(|e| e.hwnd).zip(icons).collect();
                let front_hwnd = unsafe { GetForegroundWindow() };
                let previous = (!front_hwnd.is_invalid()
                    && (!self.is_own_window(front_hwnd)
                        || self.settings.as_ref().is_some_and(|s| s.hwnd == front_hwnd)))
                    .then_some(front_hwnd);
                let front = front_hwnd.0 as isize;
                let in_front = entries[0].hwnd == front;
                let mut model = crate::switcher_model::Model::new(entries, style);
                if step == SW_OPEN_BACK {
                    model.select(model.entries.len() - 1);
                } else if !in_front {
                    // No app window in front (the desktop, Taskless): the
                    // most recent one is the one to go back to.
                    model.select(0);
                }
                self.pending_switch = Some(PendingSwitch {
                    model,
                    icons,
                    since: std::time::Instant::now(),
                    previous,
                });
                unsafe { SetTimer(Some(self.host), TIMER_SWITCH_SHOW, SWITCH_SHOW_MS, None) };
            }
            SW_OPEN | SW_NEXT | SW_OPEN_BACK | SW_PREV => {
                let forward = matches!(step, SW_OPEN | SW_NEXT);
                if self.switcher.is_some() {
                    self.set_switch_turn(crate::switcher::TurnTimer::Stop);
                }
                if let Some(s) = self.switcher.as_mut() {
                    if let Err(e) = s.step(&self.gfx, forward) {
                        crate::log!("switch: {e}");
                    }
                    self.take_missing_still();
                } else if let Some(pending) = self.pending_switch.as_mut() {
                    // Tabbing on before it showed: show it now.
                    pending.model.step(forward);
                    unsafe {
                        let _ = KillTimer(Some(self.host), TIMER_SWITCH_SHOW);
                    }
                    self.show_switcher();
                }
            }
            SW_COMMIT => {
                unsafe {
                    let _ = KillTimer(Some(self.host), TIMER_SWITCH_SHOW);
                }
                let target = match (&self.switcher, &self.pending_switch) {
                    (Some(s), _) => s.selected(),
                    (None, Some(pending)) => {
                        self.counters.switch_quick += 1;
                        pending.model.selected_entry().map(|e| HWND(e.hwnd as _))
                    }
                    _ => None,
                };
                self.pending_switch = None;
                self.choose_switch(target);
            }
            SW_CANCEL => {
                unsafe {
                    let _ = KillTimer(Some(self.host), TIMER_SWITCH_SHOW);
                }
                self.pending_switch = None;
                self.close_switcher(true);
            }
            _ => {}
        }
    }

    /// Stills taken at the size the switcher's style shows them, on the
    /// densest screen.
    fn size_stills(&mut self) {
        let monitors = win::monitors();
        let scale = monitors.iter().map(|m| m.scale).fold(1.0, f32::max);
        let work = monitors.iter().fold((0.0f32, 0.0f32), |(w, h), m| {
            (
                w.max((m.work.right - m.work.left) as f32),
                h.max((m.work.bottom - m.work.top) as f32),
            )
        });
        let need = match self.switch_style() {
            Some(style) => crate::switcher_stills::needed(style, scale, work),
            None => crate::switcher_stills::Need::NONE,
        };
        if self.stills.set_need(need) && need.w > 0 {
            let windows: Vec<HWND> = self.tracker.windows.iter().map(|w| w.hwnd).collect();
            self.queue_stills(windows);
        }
    }

    /// Shows the switcher with the windows Alt+Tab gathered.
    fn show_switcher(&mut self) {
        let Some(PendingSwitch {
            model,
            icons: icons_by_window,
            since,
            previous,
        }) = self.pending_switch.take()
        else {
            return;
        };
        self.close_hardware(false);
        self.close_calendar(false);
        // The icons in the model's order (the icons style groups an app's
        // windows).
        let icons = model
            .entries
            .iter()
            .map(|e| icons_by_window.get(&e.hwnd).cloned().flatten())
            .collect();
        let style = model.style;
        let count = model.entries.len();
        let activate = self.demo_alttab.is_none();
        let monitor = unsafe {
            use windows::Win32::Graphics::Gdi::*;
            if self.demo_alttab.is_some() {
                // The demo shows on the primary screen, where recordings look.
                MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY)
            } else {
                // Open the switcher on the display under the pointer.
                let mut at = POINT::default();
                let _ = GetCursorPos(&mut at);
                MonitorFromPoint(at, MONITOR_DEFAULTTOPRIMARY)
            }
        };
        let built = std::time::Instant::now();
        match crate::switcher::Switcher::open(
            &self.gfx,
            SURFACE_CLASS,
            &self.config,
            model,
            icons,
            &self.stills,
            monitor,
            previous,
            activate,
        ) {
            Ok(s) => {
                crate::log!(
                    "switch: {count} windows, {style:?}, shown {} ms after Alt+Tab, built in {:.1} ms",
                    since.elapsed().as_millis(),
                    built.elapsed().as_secs_f32() * 1000.0
                );
                self.counters.switch_openings += 1;
                // Refresh the selected window and the one we just left; then
                // capture any windows that have no still yet.
                if !self.capture_busy() {
                    if let Some(w) = s.selected() {
                        self.stills.take(&self.gfx, w, self.host, WM_APP_SWITCH_STILL);
                    }
                    if let Some(prev) = previous
                        && Some(prev) != s.selected()
                        && s.windows().contains(&(prev.0 as isize))
                    {
                        self.stills.take(&self.gfx, prev, self.host, WM_APP_SWITCH_STILL);
                    }
                }
                let windows: Vec<HWND> = s.windows().into_iter().map(|h| HWND(h as _)).collect();
                self.switcher = Some(s);
                if activate {
                    self.activate_switcher();
                }
                self.queue_stills(windows);
            }
            Err(e) => crate::log!("switch: {e}"),
        }
    }

    /// Gives the open switcher foreground focus so games and raw-input apps
    /// release the pointer and stop reacting behind it.
    fn activate_switcher(&mut self) {
        let Some((hwnd, previous)) = self.switcher.as_ref().map(|s| (s.hwnd, s.previous)) else {
            return;
        };
        unsafe {
            let _ = SetForegroundWindow(hwnd);
            if GetForegroundWindow() != hwnd {
                if previous.is_some_and(apps::is_elevated)
                    && crate::shell::elevated::bring_forward(hwnd)
                {
                    // Taken from the elevated window via the admin helper.
                } else {
                    crate::shell::winkey::nudge();
                    let _ = SetForegroundWindow(hwnd);
                }
            }
            if GetForegroundWindow() == hwnd {
                let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(hwnd));
                if let Some(s) = self.switcher.as_mut() {
                    s.activated = true;
                }
            }
        }
    }

    /// A genie or a closing still is on: no still is taken meanwhile.
    fn capture_busy(&self) -> bool {
        self.flights.as_ref().is_some_and(|f| f.busy()) || !self.fading_ghosts.is_empty()
    }

    /// Queues a first still of each of `windows` that has none.
    fn queue_stills(&mut self, windows: Vec<HWND>) {
        if !self.config.alt_tab.taskless() && self.demo_alttab.is_none() {
            return;
        }
        for w in windows {
            if self.stills.get(w.0 as isize).is_none() && !self.still_queue.contains(&w) {
                self.still_queue.push(w);
            }
        }
        if !self.still_queue.is_empty() {
            unsafe { SetTimer(Some(self.host), TIMER_SWITCH_WARM, SWITCH_WARM_MS, None) };
        }
    }

    /// Takes the next queued still, unless a genie or a closing still is
    /// on (then later).
    fn take_queued_still(&mut self) {
        if self.capture_busy() {
            return;
        }
        while !self.still_queue.is_empty() {
            let w = self.still_queue.remove(0);
            if self.tracker.is_live(w) && self.stills.get(w.0 as isize).is_none() {
                self.stills.take(&self.gfx, w, self.host, WM_APP_SWITCH_STILL);
                break;
            }
        }
        if self.still_queue.is_empty() {
            unsafe {
                let _ = KillTimer(Some(self.host), TIMER_SWITCH_WARM);
            }
            win::memory_mark("Alt+Tab stills taken");
        }
    }

    /// The selected window has no still yet: take one.
    fn take_missing_still(&mut self) {
        let Some(w) = self.switcher.as_ref().and_then(|s| s.selected()) else {
            return;
        };
        if self.stills.get(w.0 as isize).is_none() && !self.capture_busy() {
            self.stills.take(&self.gfx, w, self.host, WM_APP_SWITCH_STILL);
        }
    }

    fn on_switch_still(&mut self, id: usize) {
        let Some(hwnd) = self.stills.on_ready(&self.gfx, id) else {
            return;
        };
        if let (Some(s), Some(still)) = (self.switcher.as_mut(), self.stills.get(hwnd))
            && let Err(e) = s.set_still(&self.gfx, hwnd, still)
        {
            crate::log!("switch: {e}");
        }
    }

    fn close_switcher(&mut self, restore_focus: bool) {
        self.set_switch_turn(crate::switcher::TurnTimer::Stop);
        let Some(mut s) = self.switcher.take() else {
            return;
        };
        if restore_focus
            && s.activated
            && let Some(prev) = s.previous
            && unsafe { GetForegroundWindow() == s.hwnd && IsWindow(Some(prev)).as_bool() }
            && (unsafe { IsIconic(prev).as_bool() }
                || !unsafe { SetForegroundWindow(prev).as_bool() })
        {
            apps::activate(prev);
        }
        if s.begin_close(&self.gfx).is_err() {
            s.destroy();
            return;
        }
        self.closing_switchers.push(s);
        unsafe {
            SetTimer(
                Some(self.host),
                TIMER_SWITCH_GONE,
                Motion::AltTab.wait(crate::switcher::CLOSE_MS as u64 * 3 / 2),
                None,
            );
        }
    }

    /// Closes the switcher on `chosen` (none: nothing chosen). For a window
    /// in place the others part and the panel closes in on it, while a copy
    /// of it is taken: once there, the copy opens in place (see
    /// `on_switch_copy`). The window comes forward at TIMER_SWITCH_LAND. A
    /// minimized one comes out of the dock at once.
    fn choose_switch(&mut self, chosen: Option<HWND>) {
        self.set_switch_turn(crate::switcher::TurnTimer::Stop);
        let Some(w) = chosen else {
            self.close_switcher(true);
            return;
        };
        let previous = self
            .switcher
            .as_ref()
            .and_then(|s| s.previous)
            .unwrap_or_else(|| unsafe { GetForegroundWindow() });
        // Selecting the window that was already in front dismisses the
        // switcher and restores focus to it without an activation animation.
        #[cfg(debug_assertions)]
        let front_ok = self.demo_alttab_front;
        #[cfg(not(debug_assertions))]
        let front_ok = false;
        if w == previous && !front_ok {
            self.close_switcher(true);
            return;
        }
        // An admin window still in front (switcher could not take focus from
        // it): the admin helper brings the choice forward at once.
        let front = unsafe { GetForegroundWindow() };
        let elevated = apps::is_elevated(front);
        let minimized = unsafe { IsIconic(w) }.as_bool();
        if self.switcher.is_some() {
            if elevated {
                crate::log!("switch: no opening into 0x{:x}: an admin window in front", w.0 as usize);
            } else if minimized {
                crate::log!("switch: no opening into 0x{:x}: minimized", w.0 as usize);
            }
        }
        // Taken only when it may open: a switcher dropped here would leave
        // its window over the screen, taking every click.
        if !elevated
            && !minimized
            && let Some(mut s) = self.switcher.take()
        {
            match s.begin_open(&self.gfx) {
                Ok(Ok(())) => {
                    crate::log!("switch: opening into 0x{:x}", w.0 as usize);
                    self.take_switch_copy(&s, w);
                    self.closing_switchers.push(s);
                    self.switch_landing = Some(w);
                    let land = crate::switcher::LAND_MS as u64;
                    let gone = land + crate::switcher::REVEAL_MS as u64 + 80;
                    unsafe {
                        SetTimer(Some(self.host), TIMER_SWITCH_LAND, Motion::AltTab.wait(land), None);
                        SetTimer(Some(self.host), TIMER_SWITCH_GONE, Motion::AltTab.wait(gone), None);
                    }
                    return;
                }
                Ok(Err(why)) => {
                    crate::log!("switch: no opening into 0x{:x}: {why}", w.0 as usize);
                    self.switcher = Some(s);
                }
                Err(e) => {
                    crate::log!("switch: {e}");
                    self.switcher = Some(s);
                }
            }
        }
        // Hand focus directly to the chosen window before disabling the
        // switcher so Windows does not bounce focus back to the previous app.
        let closing = self.switcher.take();
        // No capture may run as the window comes forward (a genie
        // captures it too).
        self.stills.cancel_taking();
        self.switch_to(w);
        if let Some(mut s) = closing {
            if s.begin_close(&self.gfx).is_err() {
                s.destroy();
            } else {
                self.closing_switchers.push(s);
                unsafe {
                    SetTimer(
                        Some(self.host),
                        TIMER_SWITCH_GONE,
                        Motion::AltTab.wait(crate::switcher::CLOSE_MS as u64 * 3 / 2),
                        None,
                    );
                }
            }
        }
    }

    /// Starts taking the chosen window's copy, full size, for its opening
    /// (on the switcher's screen only: elsewhere it would not show).
    fn take_switch_copy(&mut self, s: &crate::switcher::Switcher, w: HWND) {
        self.switch_copy = None;
        let Some(frame) = current_frame(w).filter(|f| s.covers(*f)) else {
            return;
        };
        let Some(size) = crate::fly::source_size(self.host, w).filter(|z| z.cx > 0 && z.cy > 0) else {
            return;
        };
        self.switch_copy_id = self.switch_copy_id.wrapping_add(1);
        match crate::snapshot::Snapshot::start(&self.gfx, w, size, self.host, WM_APP_SWITCH_COPY, self.switch_copy_id) {
            // Where the thumbnail sits in the frame (File Explorer's is
            // smaller than its frame).
            Ok(shot) => self.switch_copy = Some((self.switch_copy_id, shot, crate::fly::centred_in(frame, size))),
            Err(e) => crate::log!("switch: no copy of 0x{:x} ({e})", w.0 as usize),
        }
    }

    /// The chosen window's copy came: it opens in place, and the window
    /// comes forward under it once open.
    fn on_switch_copy(&mut self, id: usize) {
        let Some((at, shot, frame)) = self.switch_copy.take() else {
            return;
        };
        if at != id || self.switch_landing.is_none() {
            return;
        }
        let Some(s) = self.closing_switchers.last_mut() else {
            return;
        };
        let maximized = self.switch_landing.is_some_and(|w| unsafe { IsZoomed(w) }.as_bool());
        let radius = if maximized { 0.0 } else { 8.0 * s.scale() };
        match shot.surface(&self.gfx, 1.0, radius) {
            Ok(Some(surface)) => {
                if let Err(e) = s.show_copy(&self.gfx, &surface, frame) {
                    crate::log!("switch: {e}");
                    return;
                }
                let open = crate::switcher::COPY_MS as u64;
                let gone = open + crate::switcher::COPY_FADE_MS as u64 + 80;
                unsafe {
                    SetTimer(Some(self.host), TIMER_SWITCH_LAND, Motion::AltTab.wait(open), None);
                    SetTimer(Some(self.host), TIMER_SWITCH_GONE, Motion::AltTab.wait(gone), None);
                }
            }
            // Not there yet after all: the next frame.
            Ok(None) => self.switch_copy = Some((at, shot, frame)),
            Err(e) => crate::log!("switch: copy: {e}"),
        }
    }

    /// The chosen window's copy has opened (or another Alt+Tab came): the
    /// window comes forward, and the copy over it goes.
    fn land_switch(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.host), TIMER_SWITCH_LAND);
        }
        self.switch_copy = None;
        if let Some(w) = self.switch_landing.take() {
            self.stills.cancel_taking();
            self.switch_to(w);
            if let Some(s) = self.closing_switchers.last_mut() {
                s.disable();
                if let Err(e) = s.drop_copy(&self.gfx) {
                    crate::log!("switch: {e}");
                }
            }
        }
    }

    /// Brings the chosen window forward: out of the dock if it is
    /// minimized there, as a dock click does.
    fn switch_to(&mut self, w: HWND) {
        // An elevated window in front: Taskless cannot take the front
        // from it, the admin helper can.
        if apps::is_elevated(unsafe { GetForegroundWindow() })
            && crate::shell::elevated::bring_forward(w)
        {
            return;
        }
        let dock = self
            .docks
            .iter()
            .position(|d| d.items.iter().any(|it| it.windows.contains(&w)));
        match dock {
            Some(d) => self.bring_back(d, w),
            None => apps::activate(w),
        }
    }

    /// Window events the switcher's stills follow: the window that leaves
    /// the front gets a fresh still; one that goes loses its still (and
    /// its place in an open switcher).
    fn switch_event(&mut self, event: u32, hwnd: HWND) {
        if !self.config.alt_tab.taskless() && self.demo_alttab.is_none() {
            return;
        }
        match event {
            EVENT_SYSTEM_FOREGROUND => {
                if let Some(previous) = self.tracker.foreground
                    && previous != hwnd
                    && self.tracker.windows.iter().any(|w| w.hwnd == previous)
                    && !self.capture_busy()
                {
                    self.stills.take(&self.gfx, previous, self.host, WM_APP_SWITCH_STILL);
                }
            }
            EVENT_OBJECT_HIDE | EVENT_OBJECT_DESTROY | EVENT_OBJECT_CLOAKED => {
                self.stills.drop_window(hwnd.0 as isize);
                self.still_queue.retain(|w| *w != hwnd);
                if let Some(s) = self.switcher.as_mut()
                    && s.windows().contains(&(hwnd.0 as isize))
                {
                    let left = s.len();
                    if left <= 1 {
                        self.close_switcher(true);
                    } else if let Err(e) = s.remove(&self.gfx, &self.stills, hwnd) {
                        crate::log!("switch: {e}");
                    }
                }
                if let Some(pending) = self.pending_switch.as_mut() {
                    pending.model.remove(hwnd.0 as isize);
                }
            }
            _ => {}
        }
    }

    /// The switcher's window: the pointer selects, a click chooses.
    fn handle_switcher(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<Outcome> {
        let (x, y) = (x_lparam(lp), y_lparam(lp));
        match msg {
            WM_MOUSEACTIVATE => {
                let mode = if self.demo_alttab.is_some() {
                    MA_NOACTIVATE
                } else {
                    MA_ACTIVATE
                };
                return Some(Outcome::Done(LRESULT(mode as isize)));
            }
            WM_ACTIVATE if wp.0 & 0xFFFF == WA_INACTIVE as usize => {
                if self.switcher.as_ref().is_some_and(|s| s.activated) {
                    crate::shell::winkey::end_session();
                    self.pending_switch = None;
                    self.close_switcher(false);
                }
            }
            // Swallow keys while focused so stray presses never reach a game
            // behind the switcher and Alt+key never triggers Windows's beep.
            WM_MENUCHAR => return Some(Outcome::Done(LRESULT((MNC_CLOSE << 16) as isize))),
            WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP | WM_CHAR | WM_SYSCHAR => {}
            WM_MOUSEMOVE => {
                let timer = self
                    .switcher
                    .as_mut()
                    .and_then(|s| s.select_at(&self.gfx, x, y).ok())
                    .unwrap_or(crate::switcher::TurnTimer::Keep);
                self.set_switch_turn(timer);
                if timer != crate::switcher::TurnTimer::Keep {
                    self.take_missing_still();
                }
            }
            WM_MOUSELEAVE => {
                let timer = self
                    .switcher
                    .as_mut()
                    .map(|s| s.on_mouse_leave())
                    .unwrap_or(crate::switcher::TurnTimer::Stop);
                self.set_switch_turn(timer);
            }
            WM_MOUSEWHEEL => {
                self.set_switch_turn(crate::switcher::TurnTimer::Stop);
                if let Some(s) = self.switcher.as_mut() {
                    let _ = s.on_wheel(&self.gfx, (wp.0 >> 16) as i16);
                    self.take_missing_still();
                }
            }
            WM_LBUTTONUP => {
                self.set_switch_turn(crate::switcher::TurnTimer::Stop);
                // The stage: a window beside the middle comes to it; the
                // one in the middle is chosen.
                if let Some(s) = self.switcher.as_mut()
                    && s.style() == crate::switcher_model::Style::Stage
                    && let Some(e) = s.entry_at(x, y)
                    && Some(e) != s.selected_entry()
                {
                    let _ = s.select(&self.gfx, e);
                    self.take_missing_still();
                    return Some(Outcome::Done(LRESULT(0)));
                }
                let chosen = self.switcher.as_mut().and_then(|s| {
                    let e = s.entry_at(x, y)?;
                    let _ = s.select(&self.gfx, e);
                    s.selected()
                });
                crate::shell::winkey::end_session();
                self.pending_switch = None;
                // A click beside the windows closes it without switching.
                self.choose_switch(chosen);
            }
            _ => return None,
        }
        Some(Outcome::Done(LRESULT(0)))
    }

    fn set_switch_turn(&self, timer: crate::switcher::TurnTimer) {
        use crate::switcher::TurnTimer;
        unsafe {
            match timer {
                TurnTimer::Keep => {}
                TurnTimer::Set(ms) => {
                    SetTimer(Some(self.host), TIMER_SWITCH_TURN, ms, None);
                }
                TurnTimer::Stop => {
                    let _ = KillTimer(Some(self.host), TIMER_SWITCH_TURN);
                }
            }
        }
    }

    fn on_switch_turn(&mut self) {
        use crate::switcher::TurnTimer;
        let timer = match self.switcher.as_mut() {
            Some(s) => s.on_turn_tick(&self.gfx).unwrap_or(TurnTimer::Stop),
            None => TurnTimer::Stop,
        };
        self.set_switch_turn(timer);
        if self.switcher.is_some() {
            self.take_missing_still();
        }
    }

    /// Debug demo: opens, steps forward every 600 ms, then cancels; it
    /// never switches.
    #[cfg(debug_assertions)]
    fn on_demo_alttab(&mut self) {
        use crate::shell::winkey::*;
        let Some((_, left)) = self.demo_alttab.as_mut() else {
            unsafe {
                let _ = KillTimer(Some(self.host), TIMER_DEMO_ALTTAB);
            }
            return;
        };
        if self.switcher.is_none() && self.pending_switch.is_none() {
            crate::log!("demo alt+tab: opens");
            self.on_switch(SW_OPEN);
            self.on_switch(SW_NEXT);
            self.on_switch(SW_PREV);
            // No steps: left open 4 s, for posted mouse input.
            let wait = if self.demo_alttab.as_ref().is_some_and(|d| d.1 == 0) { 4000 } else { 900 };
            unsafe { SetTimer(Some(self.host), TIMER_DEMO_ALTTAB, wait, None) };
        } else if *left > 0 {
            *left -= 1;
            self.on_switch(SW_NEXT);
            unsafe { SetTimer(Some(self.host), TIMER_DEMO_ALTTAB, 600, None) };
        } else if self.demo_alttab_front
            && let Some(s) = self.switcher.as_mut()
            && let Some(i) = s.windows().iter().position(|&w| w == unsafe { GetForegroundWindow() }.0 as isize)
        {
            crate::log!("demo alt+tab: chooses the window in front");
            let _ = s.select(&self.gfx, i);
            self.on_switch(SW_COMMIT);
            unsafe {
                let _ = KillTimer(Some(self.host), TIMER_DEMO_ALTTAB);
            }
        } else {
            crate::log!("demo alt+tab: cancels");
            self.on_switch(SW_CANCEL);
            unsafe {
                let _ = KillTimer(Some(self.host), TIMER_DEMO_ALTTAB);
            }
        }
    }

    fn close_peek(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.host), TIMER_PEEK);
            let _ = KillTimer(Some(self.host), TIMER_PEEK_CLOSE);
            let _ = KillTimer(Some(self.host), TIMER_PEEK_SHOW);
        }
        let Some(mut p) = self.peek.take() else {
            return;
        };
        // Never shown: nothing to see go.
        if !p.revealed {
            p.destroy();
            return;
        }
        self.sync_dock_menu_open();
        if p.begin_close(&self.gfx).is_err() {
            p.destroy();
            return;
        }
        self.closing_peeks.push(p);
        unsafe {
            SetTimer(
                Some(self.host),
                TIMER_PEEK_GONE,
                Motion::Panels.wait(crate::peek::FADE_MS as u64) + 40,
                None,
            );
        }
    }

    /// The dock changed: the open previews follow their app's windows.
    fn refresh_peek(&mut self) {
        let Some(p) = &self.peek else {
            return;
        };
        let (d, key, shown, all) = (p.dock, p.key.clone(), p.windows(), p.all_windows());
        let windows = self
            .docks
            .get(d)
            .and_then(|dock| dock.items.iter().find(|it| it.key == key))
            .map(|item| self.peek_windows(item))
            .unwrap_or_default();
        if windows.len() < 2 {
            self.close_peek();
        } else if windows.iter().any(|w| !all.contains(w)) {
            // A new window: cards again, with its own.
            let shown = self.peek.as_ref().is_some_and(|p| p.revealed);
            self.open_peek(d, &key);
            if shown {
                self.reveal_peek();
            }
        } else if windows.iter().any(|w| !shown.contains(w)) {
            // A card closed, its window not gone yet: nothing to do.
        } else if windows.len() != shown.len()
            && let Some(p) = self.peek.as_mut()
        {
            // Windows gone: their cards go, the others slide together.
            let _ = p.keep_only(&self.gfx, &windows);
        }
    }

    fn on_peek_timer(&mut self, id: usize) {
        match id {
            TIMER_PEEK => {
                let Some((d, key)) = self.peek.as_ref().map(|p| (p.dock, p.key.clone())) else {
                    return;
                };
                if self.menu.is_none() && self.peek_target(d).is_some_and(|(k, _)| k == key) {
                    self.reveal_peek();
                } else {
                    self.close_peek();
                }
            }
            TIMER_PEEK_SHOW => {
                if let Some(p) = self.peek.as_mut() {
                    p.show_waiting(&self.gfx);
                }
            }
            TIMER_PEEK_CLOSE => {
                let d = self.peek.as_ref().map(|p| p.dock);
                self.close_peek();
                // Stopped over another app's icon on the way up: its own
                // previews, as for a hover.
                if let Some(d) = d {
                    self.follow_peek(d, None);
                }
            }
            TIMER_PEEK_GONE => {
                for mut p in self.closing_peeks.drain(..) {
                    p.destroy();
                }
            }
            _ => {}
        }
    }

    /// The previews' own window: hover, a click on a window to bring it
    /// back, on its cross (or a middle click) to close it.
    fn handle_peek(&mut self, msg: u32, lp: LPARAM) -> Option<Outcome> {
        let (x, y) = (x_lparam(lp), y_lparam(lp));
        match msg {
            WM_MOUSEACTIVATE => return Some(Outcome::Done(LRESULT(MA_NOACTIVATE as isize))),
            WM_MOUSEMOVE => {
                unsafe {
                    let _ = KillTimer(Some(self.host), TIMER_PEEK_CLOSE);
                }
                if let Some(p) = self.peek.as_mut() {
                    let _ = p.on_mouse_move(&self.gfx, x, y);
                }
            }
            WM_MOUSELEAVE => {
                if let Some(p) = self.peek.as_mut() {
                    let _ = p.on_mouse_leave(&self.gfx);
                }
                unsafe { SetTimer(Some(self.host), TIMER_PEEK_CLOSE, PEEK_GRACE_MS, None) };
            }
            WM_LBUTTONUP | WM_MBUTTONUP => {
                let Some(p) = &self.peek else {
                    return Some(Outcome::Done(LRESULT(0)));
                };
                let dock = p.dock;
                match (p.hit(x, y), msg) {
                    (Some(crate::peek::Hit::Close(w)), _)
                    | (Some(crate::peek::Hit::Window(w)), WM_MBUTTONUP) => {
                        crate::log!("peek: close {}", window_label(w));
                        let mut last = false;
                        if let Some(p) = self.peek.as_mut() {
                            let _ = p.close_card(&self.gfx, w);
                            last = p.windows().len() < 2;
                        }
                        apps::close(w);
                        // One card left: the previews are no use any more.
                        if last {
                            self.close_peek();
                        }
                    }
                    (Some(crate::peek::Hit::Window(w)), _) => {
                        crate::log!("peek: bring back {}", window_label(w));
                        self.bring_back(dock, w);
                        self.close_peek();
                        self.close_start(false);
                    }
                    (None, _) => {}
                }
            }
            _ => return None,
        }
        Some(Outcome::Done(LRESULT(0)))
    }

    /// Whether `pt` (screen pixels) lands directly on an unobstructed dock item.
    fn dock_item_at(&self, pt: POINT) -> bool {
        let under = unsafe { GetAncestor(WindowFromPoint(pt), GA_ROOT) };
        self.docks.iter().any(|d| {
            let mut c = pt;
            under == d.hwnd
                && unsafe { windows::Win32::Graphics::Gdi::ScreenToClient(d.hwnd, &mut c) }.as_bool()
                && d.hit(c.x, c.y).is_some()
        })
    }

    fn dock_hold(&self) -> DockHold {
        DockHold {
            start_dock: self.start.is_some().then_some(self.start_dock).flatten(),
            menu_dock: match &self.menu {
                Some((_, MenuContext::DockItem(d, ..))) => Some(*d),
                _ => None,
            },
            menu_opening: self.dock_menu_opening,
            peek_dock: self.peek.as_ref().filter(|p| p.revealed).map(|p| p.dock),
            press_dock: self.dock_press.and_then(|(d, _, _, hit)| hit.map(|_| d)),
            drag_dock: self.dock_drag.as_ref().map(|g| g.dock),
            button_dock: self.dock_button,
        }
    }

    fn sync_dock_menu_open(&mut self) {
        let hold = self.dock_hold();
        for (d, dock) in self.docks.iter_mut().enumerate() {
            let _ = dock.set_menu_open(&self.gfx, hold.holds(d));
        }
    }

    fn open_menu(
        &mut self,
        items: Vec<crate::menu::Item>,
        at: POINT,
        placement: crate::menu::Placement,
        context: MenuContext,
    ) {
        self.abort_dock_drag();
        self.dock_menu_opening = match &context {
            MenuContext::DockItem(d, ..) => Some(*d),
            _ => None,
        };
        self.close_menu(false);
        self.close_hardware(false);
        self.close_calendar(false);
        self.close_peek();
        // The hidden tray icons come as a small grid of images, as on
        // Windows; everything else is a list.
        let style = if matches!(context, MenuContext::Tray(_)) {
            crate::menu::Style::Grid
        } else {
            crate::menu::Style::List
        };
        let opened = crate::menu::Menu::open(
            &self.gfx,
            SURFACE_CLASS,
            &self.config,
            items,
            at,
            placement,
            style,
            true,
        );
        // `Menu::open` calls `SetForegroundWindow` re-entrantly while `App` is
        // borrowed, so Start's `WM_ACTIVATE(WA_INACTIVE)` is dropped; close
        // Start explicitly for menus that do not belong to it.
        if !matches!(
            context,
            MenuContext::Power | MenuContext::StartApp(_) | MenuContext::StartFile(_)
        ) {
            self.close_start(false);
        }
        self.dock_menu_opening = None;
        match opened {
            Ok(menu) => {
                #[cfg(debug_assertions)]
                let mut menu = menu;
                #[cfg(debug_assertions)]
                if let Some(row) = std::env::var("TASKLESS_DEMO_MENU_HOVER")
                    .ok()
                    .and_then(|v| v.parse().ok())
                {
                    let _ = menu.show_hover(row);
                }
                let focused = unsafe { GetForegroundWindow() } == menu.hwnd;
                crate::log!("menu opened (has focus: {focused})");
                self.menu = Some((menu, context));
            }
            Err(e) => crate::log!("menu: {e}"),
        }
        self.sync_dock_menu_open();
    }

    /// Closes the menu. `restore_focus` gives the focus back to the window
    /// that had it (when the menu was dismissed or a command chosen, not when
    /// the user clicked another window).
    fn close_menu(&mut self, restore_focus: bool) {
        self.release_tray_hold();
        let Some((menu, context)) = self.menu.take() else {
            return;
        };
        if matches!(context, MenuContext::Tray(_)) {
            self.tray_grid_closed = Some(std::time::Instant::now());
            for b in &mut self.bars {
                b.set_tray_open(false);
            }
        }
        if std::mem::take(&mut self.start_hold) {
            // The Start panel's power menu: Escape or a choice gives the
            // panel the focus back (a choice then closes it); a click on
            // the panel keeps it, elsewhere closes it.
            let start = self.start.as_ref().map(|p| p.hwnd);
            if restore_focus {
                if let Some(p) = &self.start {
                    p.refocus();
                }
            } else if start.is_some_and(|h| unsafe { GetForegroundWindow() } != h) {
                self.close_start(false);
            }
            if let Err(e) = menu.begin_close(&self.gfx) {
                crate::log!("menu: {e}");
                menu.destroy();
            } else {
                self.closing_menus.push(menu);
                unsafe {
                    SetTimer(
                        Some(self.host),
                        TIMER_MENU_GONE,
                        Motion::Panels.wait(crate::menu::CLOSE_MS as u64) + 30,
                        None,
                    );
                }
            }
            return;
        }
        if restore_focus && !menu.previous.is_invalid() {
            unsafe {
                let _ = SetForegroundWindow(menu.previous);
            }
        }
        match menu.begin_close(&self.gfx) {
            Ok(()) => {
                self.closing_menus.push(menu);
                unsafe {
                    SetTimer(
                        Some(self.host),
                        TIMER_MENU_GONE,
                        Motion::Panels.wait(crate::menu::CLOSE_MS as u64) + 30,
                        None,
                    );
                }
            }
            Err(_) => menu.destroy(),
        }
        self.sync_dock_menu_open();
    }

    /// The Start button or the Windows key: the Start panel opens above
    /// the Start button (`from`: the dock and item clicked), or closes.
    fn toggle_start(&mut self, from: Option<(usize, usize)>) {
        let (from, anchor) = match from {
            Some((d, i)) => match self.docks.get(d) {
                Some(dock) => (Some((d, i)), dock.menu_anchor(i)),
                None => self.start_anchor(),
            },
            None => self.start_anchor(),
        };
        self.open_start(from, anchor, false);
    }

    /// Opens the Start panel above `anchor` (below it if `below`: the top
    /// bar's Start), or closes it if open. `from`: the dock's Start
    /// button, kept up meanwhile.
    fn open_start(&mut self, from: Option<(usize, usize)>, anchor: POINT, below: bool) {
        self.abort_dock_drag();
        let search_previous = self.search.as_ref().map(|p| p.previous);
        self.close_search(false);
        if self.start.is_some() {
            self.close_start(true);
            return;
        }
        self.close_menu(false);
        self.close_hardware(false);
        self.close_calendar(false);
        self.close_peek();
        self.start_files_query.clear();
        match crate::start::StartPanel::open(
            &self.gfx,
            SURFACE_CLASS,
            &self.config,
            self.lang,
            anchor,
            self.start_pinned(),
            self.start_recent(),
            self.start_apps.clone(),
            self.start_icons.clone(),
            // Debug demo: shown without taking the focus.
            !(cfg!(debug_assertions) && std::env::var("TASKLESS_DEMO_START").is_ok()),
            below,
        ) {
            Ok(mut p) => {
                if let Some(previous) = search_previous {
                    p.previous = previous;
                }
                self.start = Some(p);
                self.start_dock = from.map(|(d, _)| d);
                self.sync_dock_menu_open();
                self.load_start_apps(anchor);
            }
            Err(e) => crate::log!("start: {e}"),
        }
    }

    /// The Start button (dock, item) of the dock on the pointer's screen
    /// (else the first dock's) and its top middle on screen; with no
    /// dock, the bottom left of the primary screen. That dock comes up
    /// with the panel, even over a full-screen app.
    fn start_anchor(&self) -> (Option<(usize, usize)>, POINT) {
        let here = unsafe {
            let mut at = POINT::default();
            let _ = GetCursorPos(&mut at);
            windows::Win32::Graphics::Gdi::MonitorFromPoint(at, windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTONEAREST)
        };
        let on_screen = |dock: &crate::dock::Dock| unsafe {
            windows::Win32::Graphics::Gdi::MonitorFromWindow(dock.hwnd, windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTONEAREST) == here
        };
        let start = |(d, dock): (usize, &crate::dock::Dock)| {
            let i = dock.items.iter().position(|it| it.kind == Kind::Start)?;
            Some((d, i))
        };
        let found = self
            .docks
            .iter()
            .enumerate()
            .filter(|(_, dock)| on_screen(dock))
            .find_map(start)
            .or_else(|| self.docks.iter().enumerate().find_map(start));
        match found {
            Some((d, i)) => (Some((d, i)), self.docks[d].menu_anchor(i)),
            None => {
                let h = unsafe { GetSystemMetrics(SM_CYSCREEN) };
                (None, POINT { x: 300, y: h - 80 })
            }
        }
    }

    /// Start maintains its own pins independently of the dock. Use names
    /// from All apps and omit entries missing from that list.
    fn start_pinned(&self) -> Vec<crate::shell::apps::StartApp> {
        self.config
            .general
            .start_pinned
            .iter()
            .filter_map(|t| {
                self.start_apps
                    .iter()
                    .find(|a| a.target.eq_ignore_ascii_case(t))
                    .cloned()
            })
            .collect()
    }

    /// The Start panel's recent apps: those last launched from it, then
    /// those last closed from the dock's recents; not the pinned ones, ten
    /// at most (two rows).
    fn start_recent(&self) -> Vec<crate::shell::apps::StartApp> {
        let pinned = &self.config.general.start_pinned;
        let mut out: Vec<crate::shell::apps::StartApp> = Vec::new();
        let launched = self.state.start_recent.iter().filter_map(|t| {
            self.start_apps
                .iter()
                .find(|a| a.target.eq_ignore_ascii_case(t))
                .cloned()
        });
        // Match recent executables to All apps entries to avoid duplicates
        // and preserve shortcuts that launch through another program.
        let closed = self.state.recent.iter().map(|r| {
            crate::start::same_in_list(&r.launch, &self.start_apps).unwrap_or_else(|| {
                crate::shell::apps::StartApp {
                    name: r.name.clone(),
                    target: r.launch.clone(),
                    icon: r.icon.clone(),
                }
            })
        });
        for app in launched.chain(closed) {
            if out.len() >= 10 {
                break;
            }
            let twin = out.iter().any(|a| a.name.eq_ignore_ascii_case(&app.name));
            let is_pinned = pinned.iter().any(|t| t.eq_ignore_ascii_case(&app.target));
            // Taskless itself (its own builds run as apps while tested).
            let own = app.target.to_lowercase().ends_with("taskless.exe");
            if !twin && !is_pinned && !own && !app.name.is_empty() {
                out.push(app);
            }
        }
        out
    }

    /// Pins `target` to the Start panel, or unpins it; the panel shows it
    /// at once.
    fn pin_to_start(&mut self, target: &str, pin: bool) {
        let mut list = self.config.general.start_pinned.clone();
        list.retain(|t| !t.eq_ignore_ascii_case(target));
        if pin {
            list.push(target.to_string());
        }
        let array: toml_edit::Array = list.iter().map(|t| t.as_str()).collect();
        self.write_settings(&[("general", "start_pinned", toml_edit::Value::Array(array))]);
        let (pinned, recent) = (self.start_pinned(), self.start_recent());
        if let Some(p) = self.start.as_mut()
            && let Err(e) = p.set_apps(&self.gfx, pinned, recent, self.start_apps.clone())
        {
            crate::log!("start: {e}");
        }
    }

    /// Reads Windows's "All apps", then the icons not read yet, on a
    /// thread of its own (some tens of milliseconds for the list, a few
    /// for each icon); they come back as messages.
    fn load_start_apps(&mut self, at: POINT) {
        if self.start_loading {
            return;
        }
        self.start_loading = true;
        let monitor = unsafe {
            windows::Win32::Graphics::Gdi::MonitorFromPoint(at, windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTONEAREST)
        };
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = unsafe {
            windows::Win32::UI::HiDpi::GetDpiForMonitor(monitor, windows::Win32::UI::HiDpi::MDT_EFFECTIVE_DPI, &mut dx, &mut dy)
        };
        let px = crate::start::icon_px(dx as f32 / 96.0);
        let known: std::collections::HashSet<String> = self.start_icons.keys().cloned().collect();
        let pinned: Vec<String> = self
            .start_pinned()
            .into_iter()
            .chain(self.start_recent())
            .map(|a| a.icon)
            .collect();
        let host = self.host.0 as isize;
        let spawned = std::thread::Builder::new().name("start apps".into()).spawn(move || {
            use windows::Win32::System::Com::*;
            unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
            }
            let post = |msg: u32, last: bool, data: isize| unsafe {
                PostMessageW(Some(HWND(host as _)), msg, WPARAM(last as usize), LPARAM(data)).is_ok()
            };
            let started = std::time::Instant::now();
            let list = crate::shell::apps::start_apps();
            let mut missing: Vec<String> = Vec::new();
            for icon in pinned.into_iter().chain(list.iter().map(|a| a.icon.clone())) {
                if !known.contains(&icon) && !missing.contains(&icon) {
                    missing.push(icon);
                }
            }
            crate::log!(
                "start: {} apps listed in {} ms, {} icons to read",
                list.len(),
                started.elapsed().as_millis(),
                missing.len()
            );
            let raw = Box::into_raw(Box::new(list));
            if !post(WM_APP_START_APPS, false, raw as isize) {
                drop(unsafe { Box::from_raw(raw) });
            }
            let mut batch = Vec::new();
            let count = missing.len();
            for (k, target) in missing.into_iter().enumerate() {
                if let Some(pixels) = crate::icon::pixels(&target, px) {
                    batch.push((target, pixels));
                }
                let last = k + 1 == count;
                if batch.len() >= 12 || last {
                    let raw = Box::into_raw(Box::new(std::mem::take(&mut batch)));
                    if !post(WM_APP_START_ICONS, last, raw as isize) {
                        drop(unsafe { Box::from_raw(raw) });
                    }
                }
            }
            if count == 0 {
                let raw = Box::into_raw(Box::new(Vec::<(String, crate::icon::Pixels)>::new()));
                if !post(WM_APP_START_ICONS, true, raw as isize) {
                    drop(unsafe { Box::from_raw(raw) });
                }
            }
            unsafe { CoUninitialize() };
        });
        if let Err(e) = spawned {
            crate::log!("start: no thread ({e})");
            self.start_loading = false;
        }
    }

    fn close_start(&mut self, restore_focus: bool) {
        let Some(p) = self.start.take() else {
            return;
        };
        self.start_dock = None;
        if restore_focus && !p.previous.is_invalid() {
            unsafe {
                let _ = SetForegroundWindow(p.previous);
            }
        }
        match p.begin_close(&self.gfx) {
            Ok(()) => {
                self.closing_starts_deferred = false;
                self.closing_starts.push(p);
                unsafe {
                    SetTimer(
                        Some(self.host),
                        TIMER_START_GONE,
                        Motion::Start.wait(crate::start::CLOSE_MS as u64) + 30,
                        None,
                    );
                }
            }
            Err(_) => p.destroy(),
        }
        self.sync_dock_menu_open();
    }

    // Both panels use the same debounced, single-flight Windows Search
    // worker. Only one panel can be open at a time.
    fn file_request(&self) -> Option<(&str, i32)> {
        self.search.as_ref().map(|p| p.file_request())
            .or_else(|| self.start.as_ref().map(|p| (p.query(), p.icon_px())))
    }

    fn search_start_files(&mut self) {
        let Some(mut query) = self.file_request().map(|(q, _)| q.trim().to_owned()) else {
            return;
        };
        // One letter matches too many names to be worth the wait.
        if query.chars().count() < 2 {
            query.clear();
        }
        if query == self.start_files_query {
            return;
        }
        self.start_files_query = query.clone();
        unsafe {
            if query.is_empty() {
                let _ = KillTimer(Some(self.host), TIMER_START_FILES);
            } else {
                SetTimer(Some(self.host), TIMER_START_FILES, START_FILES_MS, None);
            }
        }
    }

    /// Looks for the files of the Start panel's search in Windows's index,
    /// on a thread of its own, with their icons.
    fn find_start_files(&mut self) {
        let Some((query, px)) = self.file_request().map(|(q, px)| (q.to_owned(), px)) else {
            return;
        };
        if query.trim().chars().count() < 2 {
            return;
        }
        if self.start_files_busy {
            self.start_files_again = true;
            return;
        }
        self.start_files_busy = true;
        let host = self.host.0 as isize;
        let spawned = std::thread::Builder::new().name("start files".into()).spawn(move || {
            use windows::Win32::System::Com::*;
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            let started = std::time::Instant::now();
            let files = crate::shell::files::search(&query, crate::start::FILES_SHOWN);
            let icons = files
                .iter()
                .filter_map(|f| Some((f.path.clone(), crate::icon::pixels(&f.path, px)?)))
                .collect();
            crate::log!(
                "start: {} files in {} ms",
                files.len(),
                started.elapsed().as_millis()
            );
            unsafe { CoUninitialize() };
            let found = Box::into_raw(Box::new(FilesFound { query, files, icons }));
            if unsafe { PostMessageW(Some(HWND(host as _)), WM_APP_START_FILES, WPARAM(0), LPARAM(found as isize)) }
                .is_err()
            {
                drop(unsafe { Box::from_raw(found) });
            }
        });
        if let Err(e) = spawned {
            self.start_files_busy = false;
            crate::log!("start: no file search ({e})");
        }
    }

    fn start_action(&mut self, action: crate::start::Action) {
        use crate::start::Action;
        match action {
            Action::None => {}
            Action::Open(file) => {
                crate::log!("start: open {}", file.path);
                self.close_start(false);
                self.launch_in_background(file.name, String::new(), file.path, false);
            }
            Action::Close => self.close_start(true),
            Action::Launch(app) => {
                crate::log!("start: launch {}", app.name);
                let recent = &mut self.state.start_recent;
                recent.retain(|t| !t.eq_ignore_ascii_case(&app.target));
                recent.insert(0, app.target.clone());
                recent.truncate(20);
                self.state.save();
                self.close_start(false);
                self.launch_in_background(app.name, String::new(), app.target, false);
            }
            Action::Settings => {
                self.close_start(false);
                self.launch_in_background("Settings".into(), String::new(), "ms-settings:".into(), false);
            }
            Action::Power(at) => {
                // The panel stays behind its power menu.
                let t = |k| self.lang.t(k);
                let items = vec![
                    crate::menu::Item::new(CMD_SLEEP, t("sleep")).with_icon('\u{E708}'),
                    crate::menu::Item::new(CMD_RESTART, t("restart")).with_icon('\u{E777}'),
                    crate::menu::Item::new(CMD_SHUTDOWN, t("shutdown")).with_icon('\u{E7E8}'),
                    crate::menu::Item::separator(),
                    crate::menu::Item::new(CMD_SIGN_OUT, t("sign_out")).with_icon('\u{E748}'),
                ];
                self.open_menu(items, at, crate::menu::Placement::Above, MenuContext::Power);
                self.start_hold = self.menu.is_some();
            }
        }
    }

    /// The bar's sound icon: the volume's level, or muted.
    fn sound_glyph(&self) -> char {
        match &self.output {
            Some(o) => {
                let (level, muted) = o.level();
                crate::shell::media::glyph(level, muted)
            }
            None => '\u{E767}',
        }
    }

    /// The output's volume, mute or device changed: the Control Center
    /// and the bar's sound icon follow (the bar redrawn only if its icon
    /// changed).
    fn on_output(&mut self, what: usize) {
        if what == crate::shell::media::OUTPUT_DEVICE {
            self.output = None;
            self.output = crate::shell::media::Output::open(self.host, WM_APP_OUTPUT);
            crate::log!(
                "sound: output now {}",
                self.output.as_ref().map(|o| o.name.as_str()).unwrap_or("none")
            );
        }
        // A change made elsewhere (a headset's wheel, an app) shows the
        // indicator too, unless the Control Center shows the volume.
        if what == crate::shell::media::OUTPUT_LEVEL && self.control.is_none() && self.config.general.own_volume_osd {
            self.show_osd();
        }
        let output = self.output.as_ref().map(|o| o.level());
        let glyph = output.map_or('\u{E767}', |(level, muted)| crate::shell::media::glyph(level, muted));
        if let Some(c) = self.control.as_mut() {
            let (level, muted) = output.unwrap_or((0.0, false));
            let _ = c.set_level(&self.gfx, level, muted);
        }
        // Another output: its sessions are followed, the list shows it.
        if what == crate::shell::media::OUTPUT_DEVICE && self.control.is_some() {
            self.mixer = None;
            self.mixer = crate::shell::mixer::Mixer::open(self.host, WM_APP_MIXER);
            let devices = crate::shell::mixer::outputs();
            if let Some(c) = self.control.as_mut() {
                let _ = c.set_devices(&self.gfx, devices);
            }
            self.show_apps();
        }
        if glyph != self.shown_sound_glyph {
            self.shown_sound_glyph = glyph;
            self.render_bars();
        }
    }

    /// A volume key: a 2 % step (Windows's), or mute; turned up from
    /// muted, the sound comes back.
    fn on_volume_key(&mut self, key: usize) {
        use crate::shell::winkey::{VOLUME_DOWN, VOLUME_MUTE, VOLUME_UP};
        let injected = key & 0x100 != 0;
        let key = key & 0xff;
        let Some(o) = &self.output else {
            crate::log!("volume key {key}: no output");
            return;
        };
        let (level, muted) = o.level();
        crate::log!(
            "volume key {}{}",
            ["up", "down", "mute"].get(key).unwrap_or(&"?"),
            if injected { " (sent by software)" } else { "" }
        );
        let step = |up: bool| (((level * 50.0).round() + if up { 1.0 } else { -1.0 }) / 50.0).clamp(0.0, 1.0);
        match key {
            VOLUME_UP => {
                o.set_level(step(true));
                if muted {
                    o.set_muted(false);
                }
            }
            VOLUME_DOWN => o.set_level(step(false)),
            VOLUME_MUTE => o.set_muted(!muted),
            _ => return,
        }
        self.on_output(crate::shell::media::OUTPUT_LEVEL);
    }

    /// Shows the volume indicator under the bar of the pointer's screen,
    /// for `osd::HIDE_AFTER_MS` more.
    fn show_osd(&mut self) {
        let Some((level, muted)) = self.output.as_ref().map(|o| o.level()) else {
            return;
        };
        let mut at = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut at);
        }
        // Its right edge on the bar's last capsule's.
        let rects: Vec<RECT> = self
            .bars
            .iter()
            .map(|b| {
                let mut r = RECT::default();
                unsafe {
                    let _ = GetWindowRect(b.hwnd, &mut r);
                }
                RECT { right: b.right_edge(), ..r }
            })
            .collect();
        let bar = rects.iter().position(|r| at.x >= r.left && at.x < r.right).unwrap_or(0);
        let Some(&rect) = rects.get(bar) else {
            return;
        };
        if self.osd.as_ref().is_some_and(|o| o.bar != bar || o.right != rect.right || o.top != rect.bottom) {
            self.osd = None;
        }
        if self.osd.is_none() {
            let s = self.bars[bar].scale();
            match crate::osd::VolumeOsd::new(&self.gfx, SURFACE_CLASS, &self.config, bar, rect, s) {
                Ok(o) => self.osd = Some(o),
                Err(e) => {
                    crate::log!("volume indicator: {e}");
                    return;
                }
            }
        }
        if let Some(o) = self.osd.as_mut() {
            let _ = o.show(&self.gfx, level, muted);
        }
        unsafe {
            let _ = KillTimer(Some(self.host), TIMER_OSD_GONE);
            SetTimer(Some(self.host), TIMER_OSD_HIDE, crate::osd::HIDE_AFTER_MS, None);
        }
    }

    /// Opens the Control Center under bar `bar`'s `zone` icon.
    fn open_control(&mut self, bar: usize, zone: Zone) {
        self.abort_dock_drag();
        if self.control.is_some() {
            return;
        }
        let Some((at, right)) = self.bars.get(bar).map(|b| {
            let mut at = b.zone_point(zone);
            // Under the icon's middle.
            at.x += (10.0 * b.scale()) as i32;
            (at, b.right_edge())
        }) else {
            return;
        };
        self.close_menu(false);
        self.close_start(false);
        self.close_hardware(false);
        self.close_calendar(false);
        // The panel shows the volume: the indicator goes.
        if let Some(o) = self.osd.as_mut() {
            let _ = o.hide(&self.gfx);
        }
        let (level, muted) = self.output.as_ref().map(|o| o.level()).unwrap_or((0.0, false));
        // The screens' brightness read again (their buttons may have
        // changed it); the tile follows when it comes.
        if zone == Zone::Control && let Some(b) = &self.brightness {
            b.read();
        }
        // The apps' sound, followed while it is open.
        self.mixer = crate::shell::mixer::Mixer::open(self.host, WM_APP_MIXER);
        let (apps, icons) = self.sound_apps();
        match crate::control::ControlCenter::open(
            &self.gfx,
            SURFACE_CLASS,
            &self.config,
            self.lang,
            at,
            Some(right),
            crate::control::Look::parse(&self.config.general.control_center_look),
            // The bar's sound icon opens the sound block.
            zone == Zone::Sound,
            // Its network icon, the connections tile alone.
            zone == Zone::Network,
            level,
            muted,
            crate::shell::mixer::outputs(),
            apps,
            icons,
            self.now_playing.clone(),
            self.links.clone(),
            self.screens.clone(),
        ) {
            Ok(c) => {
                self.control = Some(c);
                self.control_tick_timer();
                // The meters: an exception to "event-driven only", as the
                // refracting glass: sound has no events, so it is read
                // about 30 times a second, only while the panel is open.
                unsafe {
                    SetTimer(Some(self.host), TIMER_METERS, crate::control::METER_MS, None);
                }
                // From the network icon: the Wi-Fi list unfolded at once.
                if zone == Zone::Network {
                    self.show_radio_list(Some(crate::shell::radios::Kind::Wifi));
                }
            }
            Err(e) => crate::log!("control center: {e}"),
        }
    }

    /// The times' tick runs only while the panel is open and playing.
    fn control_tick_timer(&self) {
        let on = self.control.as_ref().is_some_and(|c| c.ticking());
        unsafe {
            if on {
                SetTimer(Some(self.host), TIMER_CONTROL_TICK, 1000, None);
            } else {
                let _ = KillTimer(Some(self.host), TIMER_CONTROL_TICK);
            }
        }
    }

    /// Offer the row's primary action, the option to forget a saved network
    /// and a link to the radio settings.
    fn open_row_menu(&mut self, i: usize, at: POINT) {
        if let Some(e) = self.radio_entries_shown.get(i).cloned() {
            self.open_entry_menu(e, at);
        }
    }

    fn open_entry_menu(&mut self, e: RadioEntry, at: POINT) {
        let lang = self.lang;
        let mut items = Vec::new();
        let mut choices = Vec::new();
        let mut add = |label: &str, glyph: char, choice: RadioChoice| {
            choices.push(choice);
            items.push(crate::menu::Item::new(choices.len() as u32, label).with_icon(glyph));
        };
        let settings = match &e.choice {
            RadioChoice::Join(_) | RadioChoice::Leave => Some("ms-settings:network-wifi"),
            RadioChoice::Open("ms-availablenetworks:") => Some("ms-settings:network-wifi"),
            RadioChoice::Pair | RadioChoice::Audio(..) | RadioChoice::Open("ms-settings:bluetooth") => Some("ms-settings:bluetooth"),
            _ => None,
        };
        match &e.choice {
            RadioChoice::Pair => add(lang.t("pair_in_windows"), '\u{E710}', RadioChoice::Pair),
            RadioChoice::Join(_) | RadioChoice::Open("ms-availablenetworks:")
                if e.group != crate::control::LinkGroup::Other =>
            {
                add(lang.t("connect"), '\u{E701}', e.choice.clone())
            }
            RadioChoice::Leave => add(lang.t("disconnect"), '\u{E711}', RadioChoice::Leave),
            RadioChoice::Audio(name, true) => add(lang.t("connect"), '\u{E702}', RadioChoice::Audio(name.clone(), true)),
            RadioChoice::Audio(name, false) => add(lang.t("disconnect"), '\u{E711}', RadioChoice::Audio(name.clone(), false)),
            _ => {}
        }
        if let Some(profile) = &e.forget {
            add(lang.t("forget_network"), '\u{E74D}', RadioChoice::Forget(profile.clone()));
        }
        if let Some(page) = settings {
            let label = if page == "ms-settings:bluetooth" { lang.t("bluetooth_settings") } else { lang.t("wifi_settings") };
            add(label, '\u{E713}', RadioChoice::Open(page));
        }
        if items.is_empty() {
            return;
        }
        self.open_menu(items, at, crate::menu::Placement::Below, MenuContext::Radio(choices));
    }

    /// Show or refresh the radio list inside its Control Center tile.
    /// Passing `None` collapses the list.
    fn show_radio_list(&mut self, kind: Option<crate::shell::radios::Kind>) {
        use crate::shell::{bluetooth, radios};
        if kind == Some(radios::Kind::Wifi) && self.links.wifi == Some(true)
            && self.control.as_ref().and_then(|c| c.list_kind()) != kind
        {
            radios::scan();
        }
        if kind == Some(radios::Kind::Bluetooth) && self.links.bluetooth == Some(true) {
            if self.bt_search.is_none() {
                if let Some(r) = &self.radios {
                    r.refresh_paired();
                }
                self.bt_search = Some(connections::Search {
                    discovery: bluetooth::Discovery::start(self.host, WM_APP_NEARBY),
                    nearby: Default::default(),
                    audio: Vec::new(),
                });
            }
            if let Some(search) = &mut self.bt_search {
                search.audio = bluetooth::audio_devices();
            }
        } else {
            self.bt_search = None;
        }
        self.draw_radio_list(kind);
    }

    fn draw_radio_list(&mut self, kind: Option<crate::shell::radios::Kind>) {
        use crate::shell::radios::{self, Kind};
        let entries = match kind {
            Some(Kind::Wifi) => connections::wifi(
                self.lang, (self.links.wifi == Some(true)).then(radios::networks),
            ),
            Some(Kind::Bluetooth) => connections::bluetooth(
                self.lang,
                &self.links,
                self.bt_search.as_ref().map(|s| (s.audio.as_slice(), &s.nearby)),
                self.bt_pending.as_ref(),
            ),
            None => Vec::new(),
        };
        let rows = kind.map(|k| {
            (
                k,
                entries
                    .iter()
                    .map(|e| crate::control::LinkRow {
                        group: e.group,
                        glyph: e.glyph,
                        label: e.label.clone(),
                        on: e.on,
                        secured: e.secured,
                        ghost: e.ghost,
                        detail: e.detail.clone(),
                        note: e.note.clone(),
                        busy: e.busy,
                        alert: e.alert,
                    })
                    .collect::<Vec<_>>(),
            )
        });
        if let Some(c) = self.control.as_mut() {
            match c.show_list(&self.gfx, rows) {
                Ok(()) => self.radio_entries_shown = entries,
                Err(e) => {
                    crate::log!("connections: cannot display list: {e}");
                    self.close_control();
                }
            }
        }
    }

    /// Brings the app playing to the front: its window in a dock, out of
    /// its icon if minimized; else, an app known by its id, started.
    fn open_source(&mut self) {
        let Some(p) = self.now_playing.clone() else {
            return;
        };
        let id = p.source_id.to_lowercase();
        let name = p.source.to_lowercase();
        let found = self.docks.iter().enumerate().find_map(|(d, dock)| {
            dock.items.iter().find_map(|item| {
                let app = item.app.as_ref()?;
                let exe = app.identity.exe.as_deref().unwrap_or("").to_lowercase();
                let file = exe.rsplit('\\').next().unwrap_or("");
                let same = app.identity.aumid.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(&id))
                    || (!file.is_empty() && file == id)
                    || (!name.is_empty() && app.name.to_lowercase() == name);
                (same && !item.windows.is_empty()).then(|| (d, item.windows[0]))
            })
        });
        crate::log!("control center: open the app playing ({}) -> {:?}", p.source_id, found.map(|(_, w)| w.0));
        self.close_control();
        match found {
            Some((d, w)) => self.bring_back(d, w),
            None if p.source_id.contains('!') => apps::launch(&format!("shell:AppsFolder\\{}", p.source_id)),
            None => {}
        }
    }

    /// Carries out an item of a radio's list.
    fn radio_choice(&mut self, choice: RadioChoice) {
        match choice {
            RadioChoice::Pair => {
                self.close_control();
                let wizard = std::env::var_os("SystemRoot").map(std::path::PathBuf::from)
                    .map(|p| p.join("System32").join("DevicePairingWizard.exe"));
                if !wizard.is_some_and(|p| p.is_file() && apps::try_launch(&p.to_string_lossy())) {
                    apps::launch("ms-settings:bluetooth");
                }
            }
            RadioChoice::Toggle(kind) => {
                if let Some(r) = &self.radios {
                    r.toggle(kind);
                }
            }
            RadioChoice::Join(profile) => {
                let ok = crate::shell::radios::join(&profile);
                crate::log!("radios: join {}", if ok { "asked" } else { "refused" });
            }
            RadioChoice::Leave => {
                let _ = crate::shell::radios::leave();
            }
            RadioChoice::Forget(profile) => {
                let ok = crate::shell::radios::forget(&profile);
                crate::log!("radios: forget {}", if ok { "done" } else { "refused" });
                if let Some(kind) = self.control.as_ref().and_then(|c| c.list_kind()) {
                    self.show_radio_list(Some(kind));
                }
            }
            RadioChoice::Audio(name, on) => {
                // Asked once: clicks while it connects change nothing.
                if self.bt_pending.as_ref().is_some_and(|p| p.name == name && !p.failed) {
                    return;
                }
                let asked = crate::shell::bluetooth::set_connected(&name, on);
                self.bt_pending = Some(BtPending {
                    name,
                    connect: on,
                    since: std::time::Instant::now(),
                    failed: !asked,
                });
                let wait = if asked { BT_ANSWER } else { BT_FAILED_SHOWN };
                unsafe { SetTimer(Some(self.host), TIMER_BT, wait.as_millis() as u32, None) };
                self.refresh_bluetooth_list();
            }
            RadioChoice::Open(uri) => {
                self.close_control();
                apps::launch(uri);
            }
        }
    }

    /// The Bluetooth list again, if it is the one shown.
    fn refresh_bluetooth_list(&mut self) {
        use crate::shell::radios::Kind;
        if self.control.as_ref().and_then(|c| c.list_kind()) == Some(Kind::Bluetooth) {
            self.show_radio_list(Some(Kind::Bluetooth));
        }
    }

    /// Windows says which devices are connected: the one asked for is
    /// done once Bluetooth, or its sound endpoint, says what was asked.
    /// True if it is.
    fn settle_bluetooth(&mut self) -> bool {
        let Some(p) = &self.bt_pending else {
            return false;
        };
        if p.failed {
            return false;
        }
        let done = self.links.devices.contains(&p.name) == p.connect
            || crate::shell::bluetooth::audio_devices()
                .iter()
                .any(|a| a.name == p.name && a.connected == p.connect);
        if !done {
            return false;
        }
        crate::log!(
            "bluetooth: {} {} after {} ms",
            p.name,
            if p.connect { "connected" } else { "disconnected" },
            p.since.elapsed().as_millis()
        );
        self.bt_pending = None;
        unsafe {
            let _ = KillTimer(Some(self.host), TIMER_BT);
        }
        true
    }

    /// The apps with sound and their icons (loaded once per program).
    fn sound_apps(&mut self) -> (Vec<crate::shell::mixer::AppVolume>, Vec<Option<crate::icon::IconImage>>) {
        let apps = self
            .mixer
            .as_ref()
            .map(|m| m.apps(self.lang.t("system_sounds")))
            .unwrap_or_default();
        let icons = apps
            .iter()
            .map(|a| {
                if a.exe.is_empty() {
                    return None;
                }
                self.sound_icons
                    .entry(a.key.clone())
                    .or_insert_with(|| crate::icon::load(&self.gfx, &a.exe))
                    .clone()
            })
            .collect();
        (apps, icons)
    }

    /// The Control Center shows the apps' sound as it is now.
    fn show_apps(&mut self) {
        if self.control.is_none() {
            return;
        }
        let (apps, icons) = self.sound_apps();
        if let Some(c) = self.control.as_mut() {
            let _ = c.set_apps(&self.gfx, apps, icons);
        }
    }

    fn close_control(&mut self) {
        self.bt_search = None;
        self.radio_entries_shown.clear();
        let Some(c) = self.control.take() else {
            return;
        };
        unsafe {
            let _ = KillTimer(Some(self.host), TIMER_METERS);
        }
        self.mixer = None;
        self.control_tick_timer();
        unsafe {
            let _ = windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
        }
        match c.begin_close(&self.gfx) {
            Ok(()) => {
                self.closing_controls.push(c);
                unsafe {
                    SetTimer(
                        Some(self.host),
                        TIMER_CONTROL_GONE,
                        Motion::Panels.wait(crate::control::CLOSE_MS as u64) + 30,
                        None,
                    );
                }
            }
            Err(_) => c.destroy(),
        }
    }

    /// Does what the Control Center asked.
    fn control_action(&mut self, action: crate::control::Action) {
        use crate::control::Action;
        match action {
            Action::None => {}
            Action::DragLevel { level, unmute } => {
                // The Control Center has already placed the fill. Defer the
                // endpoint readback and bar refresh to release or capture loss.
                if let Some(o) = &self.output {
                    o.set_level(level);
                    if unmute {
                        o.set_muted(false);
                    }
                }
            }
            Action::SyncLevel => self.on_output(crate::shell::media::OUTPUT_LEVEL),
            Action::SetLevel(v) => {
                if let Some(o) = &self.output {
                    let (_, muted) = o.level();
                    o.set_level(v);
                    // Turned up from muted: heard again.
                    if muted && v > 0.0 {
                        o.set_muted(false);
                    }
                }
                self.on_output(crate::shell::media::OUTPUT_LEVEL);
            }
            Action::ToggleMute => {
                if let Some(o) = &self.output {
                    let (_, muted) = o.level();
                    o.set_muted(!muted);
                }
                self.on_output(crate::shell::media::OUTPUT_LEVEL);
            }
            Action::Press(b) => {
                crate::log!("control center: {b:?}");
                if let Some(m) = &self.media {
                    m.press(b);
                }
            }
            Action::Seek(share) => {
                if let (Some(m), Some(p)) = (&self.media, &self.now_playing)
                    && p.duration > 0
                {
                    let ms = (p.duration as f32 * share) as i64;
                    crate::log!("control center: to {}", crate::shell::media::clock(ms));
                    m.seek(ms);
                }
            }
            Action::SetOutput(id) => {
                let ok = crate::shell::mixer::set_default_output(&id);
                crate::log!("sound: output {id} chosen -> {}", if ok { "ok" } else { "refused" });
            }
            Action::SetAppLevel(key, level) => {
                if let Some(m) = &self.mixer {
                    m.set_level(&key, level);
                    // Turned up from muted: heard again.
                    m.set_muted(&key, false);
                }
            }
            Action::RadioList(kind) => {
                // Clicked again: folded away.
                let shown = self.control.as_ref().and_then(|c| c.list_kind());
                self.show_radio_list((shown != Some(kind)).then_some(kind));
            }
            Action::OpenSource => self.open_source(),
            Action::SetBrightness(i, level) => {
                if let Some(sc) = self.screens.get_mut(i) {
                    if let Some(b) = &self.brightness {
                        b.set(sc, level);
                    }
                    sc.level = level;
                }
            }
            Action::LinkRowMenu(i, at) => self.open_row_menu(i, at),
            Action::LinkRow(i) => {
                if let Some(entry) = self.radio_entries_shown.get(i) {
                    self.radio_choice(entry.choice.clone());
                }
            }
            Action::ToggleRadio(kind) => {
                crate::log!("control center: turn {kind:?} on or off");
                if let Some(r) = &self.radios {
                    r.toggle(kind);
                }
            }
            Action::ToggleAppMute(key) => {
                if let Some(m) = &self.mixer {
                    let muted = m.apps("").iter().find(|a| a.key == key).is_some_and(|a| a.muted);
                    m.set_muted(&key, !muted);
                }
            }
        }
    }

    fn handle_control(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<Outcome> {
        let (x, y) = (x_lparam(lp), y_lparam(lp));
        let done = Some(Outcome::Done(LRESULT(0)));
        let action = match msg {
            WM_MOUSEACTIVATE => return Some(Outcome::Done(LRESULT(MA_NOACTIVATE as isize))),
            WM_LBUTTONDOWN if self.control_click_eaten => None,
            WM_LBUTTONUP if std::mem::take(&mut self.control_click_eaten) => None,
            WM_MOUSEMOVE => self.control.as_mut().and_then(|c| c.on_mouse_move(&self.gfx, x, y).ok()),
            WM_MOUSELEAVE => {
                if let Some(c) = self.control.as_mut() {
                    let _ = c.on_mouse_leave(&self.gfx);
                }
                None
            }
            WM_LBUTTONDOWN => self.control.as_mut().map(|c| {
                let a = c.on_press(&self.gfx, x, y);
                if c.holding() {
                    unsafe {
                        windows::Win32::UI::Input::KeyboardAndMouse::SetCapture(c.hwnd);
                    }
                }
                a
            }),
            WM_LBUTTONUP => {
                let a = self.control.as_mut().map(|c| c.on_release(&self.gfx, x, y));
                unsafe {
                    let _ = windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
                }
                a
            }
            WM_CAPTURECHANGED => self.control.as_mut().map(|c| c.release(&self.gfx)),
            WM_RBUTTONUP => self.control.as_ref().map(|c| c.on_right_click(x, y)),
            WM_MOUSEWHEEL => self.control.as_mut().map(|c| {
                // The wheel's point is on screen.
                let mut at = POINT { x, y };
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::ScreenToClient(c.hwnd, &mut at);
                }
                c.on_wheel(&self.gfx, at.x, at.y, (wp.0 >> 16) as i16)
            }),
            WM_TIMER => {
                if let Some(c) = self.control.as_mut() {
                    c.on_timer(&self.gfx, wp.0);
                }
                None
            }
            _ => return None,
        };
        if let Some(a) = action {
            self.control_action(a);
        }
        done
    }

    fn hardware_data(&self) -> crate::hardware::Data {
        build_hardware_data(&self.snapshot, &self.history, self.lang)
    }

    fn toggle_hardware(&mut self, kind: crate::hardware::Kind, anchor: POINT) {
        self.abort_dock_drag();
        if let Some(hw) = &self.hardware
            && hw.kind() == kind
        {
            self.close_hardware(true);
            return;
        }
        let was_open = self.hardware.is_some();
        let inherited_previous = self
            .hardware
            .as_ref()
            .map(|h| h.previous)
            .or_else(|| self.calendar.as_ref().map(|c| c.previous))
            .or_else(|| self.search.as_ref().map(|p| p.previous))
            .or_else(|| self.start.as_ref().map(|p| p.previous))
            .or_else(|| self.menu.as_ref().map(|(m, _)| m.previous));
        self.retire_hardware();
        self.close_calendar(false);
        self.close_control();
        self.close_menu(false);
        self.close_start(false);
        self.close_search(false);
        self.close_peek();
        let data = self.hardware_data();
        match crate::hardware::HardwarePanel::open(
            &self.gfx,
            SURFACE_CLASS,
            &self.config,
            self.lang,
            anchor,
            kind,
            &data,
        ) {
            Ok(mut hw) => {
                if let Some(prev) = inherited_previous
                    && !prev.is_invalid()
                    && !self.is_own_window(prev)
                {
                    hw.previous = prev;
                }
                self.hardware = Some(hw);
                if !was_open
                    && let Some(m) = &self.monitor
                {
                    m.set_details(true);
                }
            }
            Err(e) => {
                crate::log!("hardware panel: {e}");
                if was_open
                    && let Some(m) = &self.monitor
                {
                    m.set_details(false);
                }
            }
        }
    }

    fn retire_hardware(&mut self) {
        let Some(mut h) = self.hardware.take() else {
            return;
        };
        match h.close(&self.gfx) {
            Ok(()) => {
                self.closing_hardware.push(h);
                unsafe {
                    SetTimer(
                        Some(self.host),
                        TIMER_HARDWARE_GONE,
                        Motion::Panels.wait(crate::hardware::CLOSE_MS as u64) + 30,
                        None,
                    );
                }
            }
            Err(_) => h.destroy(),
        }
    }

    pub(super) fn close_hardware(&mut self, restore_focus: bool) {
        let Some(previous) = self.hardware.as_ref().map(|h| h.previous) else {
            return;
        };
        if let Some(m) = &self.monitor {
            m.set_details(false);
        }
        self.retire_hardware();
        if restore_focus && !previous.is_invalid() && !self.is_own_window(previous) {
            unsafe {
                let _ = SetForegroundWindow(previous);
            }
        }
    }

    fn hardware_action(&mut self, action: crate::hardware::Action) {
        use crate::hardware::Action;
        match action {
            Action::None => {}
            Action::Switched(kind) => {
                crate::log!("hardware panel: switched to {kind:?}");
            }
            Action::OpenTaskManager => {
                self.close_hardware(false);
                let ok = apps::try_launch("taskmgr.exe");
                crate::log!(
                    "hardware panel: Task Manager -> {}",
                    if ok { "ok" } else { "refused" }
                );
            }
            Action::Close => self.close_hardware(true),
        }
    }

    fn handle_hardware(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<Outcome> {
        use windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY;
        let (x, y) = (x_lparam(lp), y_lparam(lp));
        let done = Some(Outcome::Done(LRESULT(0)));
        let action = match msg {
            WM_MOUSEACTIVATE => return Some(Outcome::Done(LRESULT(MA_ACTIVATE as isize))),
            WM_MOUSEMOVE => {
                let data = self.hardware_data();
                if let Some(hw) = self.hardware.as_mut()
                    && let Err(e) = hw.on_mouse_move(&self.gfx, x, y, &data)
                {
                    crate::log!("hardware panel: {e}");
                }
                None
            }
            WM_MOUSELEAVE => {
                let data = self.hardware_data();
                if let Some(hw) = self.hardware.as_mut()
                    && let Err(e) = hw.on_mouse_leave(&self.gfx, &data)
                {
                    crate::log!("hardware panel: {e}");
                }
                None
            }
            WM_LBUTTONUP => {
                let data = self.hardware_data();
                self.hardware
                    .as_mut()
                    .and_then(|hw| match hw.on_click(&self.gfx, x, y, &data) {
                        Ok(a) => Some(a),
                        Err(e) => {
                            crate::log!("hardware panel: {e}");
                            None
                        }
                    })
            }
            WM_KEYDOWN => {
                let data = self.hardware_data();
                let vk = VIRTUAL_KEY(wp.0 as u16);
                self.hardware
                    .as_mut()
                    .and_then(|hw| match hw.on_key(&self.gfx, vk, &data) {
                        Ok(a) => Some(a),
                        Err(e) => {
                            crate::log!("hardware panel: {e}");
                            None
                        }
                    })
            }
            WM_ACTIVATE if wp.0 & 0xFFFF == WA_INACTIVE as usize => {
                self.close_hardware(false);
                None
            }
            _ => return None,
        };
        if let Some(a) = action {
            self.hardware_action(a);
        }
        done
    }

    fn calendar_data(&self) -> crate::calendar::Data {
        crate::calendar::collect_data(
            &self.locale,
            &self.config.topbar.time_format,
            &self.config.topbar.world_clocks,
            self.lang,
        )
    }

    fn refresh_calendar(&mut self) {
        if self.calendar.is_none() {
            return;
        }
        let data = self.calendar_data();
        if let Some(cal) = self.calendar.as_mut()
            && let Err(e) = cal.update(&self.gfx, &data)
        {
            crate::log!("calendar panel: {e}");
            self.close_calendar(false);
        }
    }

    fn toggle_calendar(&mut self, anchor: POINT) {
        self.abort_dock_drag();
        if self.calendar.is_some() {
            self.close_calendar(true);
            return;
        }
        let inherited_previous = self
            .hardware
            .as_ref()
            .map(|h| h.previous)
            .or_else(|| self.search.as_ref().map(|p| p.previous))
            .or_else(|| self.start.as_ref().map(|p| p.previous))
            .or_else(|| self.menu.as_ref().map(|(m, _)| m.previous));
        self.close_hardware(false);
        self.close_control();
        self.close_menu(false);
        self.close_start(false);
        self.close_search(false);
        self.close_peek();
        let data = self.calendar_data();
        match crate::calendar::CalendarPanel::open(
            &self.gfx,
            SURFACE_CLASS,
            &self.config,
            self.lang,
            anchor,
            &data,
        ) {
            Ok(mut cal) => {
                if let Some(prev) = inherited_previous
                    && !prev.is_invalid()
                    && !self.is_own_window(prev)
                {
                    cal.previous = prev;
                }
                self.calendar = Some(cal);
            }
            Err(e) => crate::log!("calendar panel: {e}"),
        }
    }

    pub(super) fn close_calendar(&mut self, restore_focus: bool) {
        let Some(mut c) = self.calendar.take() else {
            return;
        };
        let previous = c.previous;
        match c.close(&self.gfx) {
            Ok(()) => {
                self.closing_calendar.push(c);
                unsafe {
                    SetTimer(
                        Some(self.host),
                        TIMER_CALENDAR_GONE,
                        Motion::Panels.wait(crate::calendar::CLOSE_MS as u64) + 30,
                        None,
                    );
                }
            }
            Err(_) => c.destroy(),
        }
        if restore_focus && !previous.is_invalid() && !self.is_own_window(previous) {
            unsafe {
                let _ = SetForegroundWindow(previous);
            }
        }
    }

    fn calendar_action(&mut self, action: crate::calendar::Action) {
        use crate::calendar::Action;
        match action {
            Action::None => {}
            Action::OpenNotifications => {
                self.close_calendar(false);
                apps::win_shortcut(Some(
                    windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY(b'N' as u16),
                ));
            }
            Action::OpenDateTimeSettings => {
                self.close_calendar(false);
                let ok = apps::try_launch("ms-settings:dateandtime");
                crate::log!(
                    "calendar panel: Date & time settings -> {}",
                    if ok { "ok" } else { "refused" }
                );
            }
            Action::Close => self.close_calendar(true),
        }
    }

    fn handle_calendar(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<Outcome> {
        use windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY;
        let (x, y) = (x_lparam(lp), y_lparam(lp));
        let done = Some(Outcome::Done(LRESULT(0)));
        let action = match msg {
            WM_MOUSEACTIVATE => return Some(Outcome::Done(LRESULT(MA_ACTIVATE as isize))),
            WM_MOUSEMOVE => {
                if let Some(cal) = self.calendar.as_mut()
                    && let Err(e) = cal.on_mouse_move(&self.gfx, x, y)
                {
                    crate::log!("calendar panel: {e}");
                }
                None
            }
            WM_MOUSELEAVE => {
                if let Some(cal) = self.calendar.as_mut()
                    && let Err(e) = cal.on_mouse_leave(&self.gfx)
                {
                    crate::log!("calendar panel: {e}");
                }
                None
            }
            WM_MOUSEWHEEL => {
                let delta = ((wp.0 >> 16) & 0xFFFF) as i16;
                if let Some(cal) = self.calendar.as_mut()
                    && let Err(e) = cal.on_wheel(&self.gfx, delta)
                {
                    crate::log!("calendar panel: {e}");
                }
                None
            }
            WM_LBUTTONUP => self.calendar.as_mut().and_then(|cal| {
                match cal.on_click(&self.gfx, x, y) {
                    Ok(a) => Some(a),
                    Err(e) => {
                        crate::log!("calendar panel: {e}");
                        None
                    }
                }
            }),
            WM_KEYDOWN => {
                let vk = VIRTUAL_KEY(wp.0 as u16);
                self.calendar.as_mut().and_then(|cal| {
                    match cal.on_key(&self.gfx, vk) {
                        Ok(a) => Some(a),
                        Err(e) => {
                            crate::log!("calendar panel: {e}");
                            None
                        }
                    }
                })
            }
            WM_ACTIVATE if wp.0 & 0xFFFF == WA_INACTIVE as usize => {
                self.close_calendar(false);
                None
            }
            _ => return None,
        };
        if let Some(a) = action {
            self.calendar_action(a);
        }
        done
    }

    fn start_update_check(&mut self, manual: bool) {
        if matches!(self.update_status, crate::updater::UpdateStatus::Checking) {
            return;
        }
        crate::log!(
            "updater: checking GitHub Releases ({})",
            if manual { "manual" } else { "auto" }
        );
        self.update_status = crate::updater::UpdateStatus::Checking;
        if let Some(s) = self.settings.as_mut() {
            s.set_update_status(&self.gfx, self.update_status.clone());
        }
        let tx = self.update_tx.clone();
        let host_raw = self.host.0 as isize;
        crate::updater::check_async(move |result| {
            if tx.send(result).is_ok() {
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(host_raw as _)),
                        WM_APP_UPDATE,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
        });
    }

    fn finish_update_check(&mut self, result: crate::updater::CheckResult) {
        self.state.last_update_check = crate::updater::now_unix();
        self.state.save();
        match &result {
            crate::updater::CheckResult::UpToDate { current } => {
                crate::log!("updater: up to date (v{current})");
            }
            crate::updater::CheckResult::Available(info) => {
                crate::log!(
                    "updater: {} (v{}) available at {}",
                    info.tag,
                    info.version,
                    info.release_url
                );
            }
            crate::updater::CheckResult::Error(msg) => {
                crate::log!("updater: check failed: {msg}");
            }
        }
        self.update_status = result.into();
        if let Some(s) = self.settings.as_mut() {
            s.set_update_status(&self.gfx, self.update_status.clone());
        }
    }

    fn handle_start(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<Outcome> {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            GetKeyState, ReleaseCapture, SetCapture, VIRTUAL_KEY, VK_CONTROL, VK_MENU, VK_SHIFT,
        };
        let (x, y) = (x_lparam(lp), y_lparam(lp));
        let done = Some(Outcome::Done(LRESULT(0)));
        match msg {
            WM_MOUSEACTIVATE => return Some(Outcome::Done(LRESULT(MA_ACTIVATE as isize))),
            WM_MOUSEMOVE => {
                if let Some(p) = self.start.as_mut() {
                    let _ = if p.selecting() {
                        p.place_caret(&self.gfx, x, true)
                    } else {
                        p.on_mouse_move(x, y)
                    };
                }
            }
            WM_MOUSELEAVE => {
                if let Some(p) = self.start.as_mut() {
                    let _ = p.on_mouse_leave();
                }
            }
            WM_MOUSEWHEEL => {
                if let Some(p) = self.start.as_mut() {
                    let _ = p.on_wheel(&self.gfx, (wp.0 >> 16) as i16);
                }
            }
            WM_RBUTTONUP => {
                // An app: pin or unpin it, then its own context menu, as
                // Explorer shows it (uninstall, run as administrator...);
                // a file or folder found: its context menu. The panel stays
                // behind the menu.
                let app = self.start.as_ref().and_then(|p| p.app_at(x, y));
                let file = self.start.as_ref().and_then(|p| p.file_at(x, y));
                let (target, mut items, context) = if let Some(app) = app {
                    let pinned = self
                        .config
                        .general
                        .start_pinned
                        .iter()
                        .any(|t| t.eq_ignore_ascii_case(&app.target));
                    let item = if pinned {
                        crate::menu::Item::new(CMD_START_UNPIN, self.lang.t("start_unpin"))
                            .with_icon('\u{E77A}')
                    } else {
                        crate::menu::Item::new(CMD_START_PIN, self.lang.t("start_pin"))
                            .with_icon('\u{E718}')
                    };
                    (app.target.clone(), vec![item], MenuContext::StartApp(app.target))
                } else if let Some(file) = file {
                    (file.path.clone(), Vec::new(), MenuContext::StartFile(file.path))
                } else {
                    return done;
                };
                self.shell_menu = crate::shell::context::open(&target, self.host);
                let file = matches!(context, MenuContext::StartFile(_));
                match &self.shell_menu {
                    Some(m) => {
                        let (main, more) = crate::shell::context::split(&m.items);
                        if !items.is_empty() && !main.is_empty() {
                            items.push(crate::menu::Item::separator());
                        }
                        items.extend(shell_items(&main));
                        // A found file: its folder, as search results have.
                        if file {
                            let at = items.iter().position(|i| i.id == 0).unwrap_or(items.len());
                            items.insert(
                                at,
                                crate::menu::Item::new(CMD_LOCATION, self.lang.t("open_location")).with_icon('\u{E838}'),
                            );
                        }
                        if !more.is_empty() {
                            items.push(crate::menu::Item::separator());
                            items.push(crate::menu::Item::new(CMD_MORE, self.lang.t("more_options")).with_icon('\u{E712}'));
                        }
                    }
                    None => crate::log!("start: no context menu for {target}"),
                }
                if items.is_empty() {
                    return done;
                }
                let mut at = POINT::default();
                unsafe {
                    let _ = GetCursorPos(&mut at);
                }
                self.start_hold = true;
                self.open_menu(items, at, crate::menu::Placement::Below, context);
                self.start_hold = self.menu.is_some();
            }
            WM_LBUTTONDOWN if self.start_click_eaten => {}
            WM_LBUTTONUP if std::mem::take(&mut self.start_click_eaten) => {}
            WM_LBUTTONDOWN => {
                if let Some(p) = self.start.as_mut() {
                    if p.on_bar(x, y) {
                        let _ = p.take_bar(y);
                    } else if p.on_field(x, y) {
                        let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                        let _ = p.place_caret(&self.gfx, x, shift);
                    } else {
                        return done;
                    }
                    unsafe {
                        SetCapture(p.hwnd);
                    }
                }
            }
            WM_LBUTTONUP => {
                // The scroll bar or the search let go: no click.
                if let Some(p) = self.start.as_mut()
                    && (p.holding_bar() || p.selecting())
                {
                    p.end_selecting();
                    let _ = p.release_bar(&self.gfx);
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    return done;
                }
                let action = self.start.as_ref().map(|p| p.click(x, y));
                if let Some(a) = action {
                    self.start_action(a);
                }
            }
            WM_CAPTURECHANGED => {
                if let Some(p) = self.start.as_mut() {
                    p.end_selecting();
                    let _ = p.release_bar(&self.gfx);
                }
            }
            WM_CHAR => {
                if let Some(p) = self.start.as_mut() {
                    let _ = p.on_char(&self.gfx, wp.0 as u16);
                }
                self.search_start_files();
            }
            WM_KEYDOWN => {
                let vk = VIRTUAL_KEY(wp.0 as u16);
                let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
                // AltGr is Ctrl and Alt: it types characters.
                let ctrl = down(VK_CONTROL) && !down(VK_MENU);
                let action = self.start.as_mut().map(|p| p.on_key(&self.gfx, vk, ctrl, down(VK_SHIFT)));
                if let Some(Ok(a)) = action {
                    self.start_action(a);
                }
                self.search_start_files();
            }
            // Its power menu took the focus: it stays behind.
            WM_ACTIVATE if wp.0 & 0xFFFF == WA_INACTIVE as usize && self.start_hold => {}
            // Another window took the focus: the user clicked elsewhere.
            WM_ACTIVATE if wp.0 & 0xFFFF == WA_INACTIVE as usize => self.close_start(false),
            _ => return None,
        }
        done
    }

    fn handle_menu(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<Outcome> {
        let (x, y) = (x_lparam(lp), y_lparam(lp));
        let done = Some(Outcome::Done(LRESULT(0)));
        match msg {
            WM_MOUSEACTIVATE => return Some(Outcome::Done(LRESULT(MA_ACTIVATE as isize))),
            WM_MOUSEMOVE => {
                if let Some((m, _)) = self.menu.as_mut() {
                    let _ = m.on_mouse_move(x, y);
                }
            }
            WM_MOUSELEAVE => {
                if let Some((m, _)) = self.menu.as_mut() {
                    let _ = m.on_mouse_leave();
                }
            }
            WM_LBUTTONUP | WM_RBUTTONUP => {
                let chosen = self
                    .menu
                    .as_ref()
                    .and_then(|(m, c)| Some((m.item_at(x, y)?, c.clone())));
                // A tray icon's menu opens under the grid, not over its
                // lower rows.
                let cell = chosen.as_ref().and_then(|(id, _)| {
                    let menu = &self.menu.as_ref()?.0;
                    let mut r = menu.item_screen_rect(*id)?;
                    r.bottom = r.bottom.max(menu.panel_bottom());
                    Some(r)
                });
                if let Some((id, MenuContext::Tray(keys))) = &chosen
                    && msg == WM_RBUTTONUP
                {
                    if let Some(key) = keys.get(*id as usize - 1).copied() {
                        self.hold_tray_grid(key);
                        self.click_tray_key(key, true, cell);
                    }
                    return done;
                }
                if let Some((id, context)) = chosen {
                    self.menu_anchor = self.menu.as_ref().map(|(m, _)| m.anchor_here());
                    self.on_menu(context, id, cell);
                }
            }
            WM_KEYDOWN => {
                let key = self.menu.as_mut().map(|(m, _)| {
                    m.on_key(windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY(
                        wp.0 as u16,
                    ))
                });
                match key {
                    Some(Ok(crate::menu::Key::Choose(id))) => {
                        if let Some((_, context)) = &self.menu {
                            self.on_menu(context.clone(), id, None);
                        }
                    }
                    Some(Ok(crate::menu::Key::Close)) => self.close_menu(true),
                    _ => {}
                }
            }
            // The app's own menu took the focus: stay open behind it.
            WM_ACTIVATE if wp.0 & 0xFFFF == WA_INACTIVE as usize && self.tray_hold.is_some() => {}
            // Another window took the focus: the user clicked elsewhere.
            WM_ACTIVATE if wp.0 & 0xFFFF == WA_INACTIVE as usize => self.close_menu(false),
            _ => return None,
        }
        done
    }

    /// Apply `general.manage_admin_windows`. An explicit setting change
    /// installs or removes the helper. At startup, only launch an existing
    /// helper to avoid an elevation prompt at sign-in.
    fn apply_admin_setting(&self, changed: bool) {
        use crate::shell::elevated;
        let on = self.config.general.manage_admin_windows;
        elevated::set_wanted(on);
        if on {
            elevated::start(self.host.0 as isize, WM_APP_ADMIN, changed);
        } else if changed {
            elevated::uninstall();
        }
    }

    /// Opens the settings window, or brings it to the front.
    fn open_settings(&mut self, section: crate::settings_model::Section, activate: bool) {
        if let Some(s) = &self.settings {
            if activate {
                s.focus();
            }
            return;
        }
        self.config_error = config::load(&self.config_path).1;
        match crate::settings::Settings::open(
            &self.gfx,
            SETTINGS_CLASS,
            &self.config,
            self.lang,
            crate::settings::OpenOptions {
                section,
                error: self.config_error.clone(),
                update_status: self.update_status.clone(),
                activate,
            },
        ) {
            Ok(s) => {
                let focused = unsafe { GetForegroundWindow() } == s.hwnd;
                let mut r = RECT::default();
                unsafe {
                    let _ = GetWindowRect(s.hwnd, &mut r);
                }
                crate::log!(
                    "settings opened at {},{} {}x{} (has focus: {focused})",
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top
                );
                self.settings = Some(s);
            }
            Err(e) => crate::log!("settings: {e}"),
        }
    }

    fn close_settings(&mut self) {
        if let Some(s) = self.settings.take() {
            s.destroy();
        }
        // Closed while a slider was dragged: its previews are undone.
        if self.previewed_from.is_some() {
            self.reload_config();
        }
    }

    /// Shows the current settings in the settings window, if open.
    fn sync_settings(&mut self) {
        if let Some(s) = self.settings.as_mut() {
            s.sync(&self.gfx, &self.config, self.lang, self.config_error.clone());
        }
    }

    fn handle_settings(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<Outcome> {
        let (result, action) = self.settings.as_mut()?.handle(&self.gfx, msg, wp, lp);
        match action {
            Some(crate::settings::Action::Close) => self.close_settings(),
            Some(crate::settings::Action::OpenFile) => {
                apps::launch(&self.config_path.to_string_lossy())
            }
            Some(crate::settings::Action::Write { table, key, value }) => {
                self.write_settings(&[(table, key, value)]);
            }
            Some(crate::settings::Action::Preview { table, key, value }) => {
                self.preview_setting(table, key, &value);
            }
            Some(crate::settings::Action::Reset { table, key }) => {
                if let Some(value) = config::default_value(table, key) {
                    self.write_settings(&[(table, key, value)]);
                }
            }
            Some(crate::settings::Action::ResetAll) => {
                // Back up the configuration before resetting it.
                let backup = self.config_path.with_extension("toml.bak");
                if let Err(e) = std::fs::copy(&self.config_path, &backup) {
                    crate::log!("settings: no backup before reset ({e}), not reset");
                } else {
                    let values: Vec<_> = crate::settings_model::SETTINGS
                        .iter()
                        .filter_map(|s| Some((s.table, s.key, config::default_value(s.table, s.key)?)))
                        .collect();
                    crate::log!("settings: reset all, previous file kept as {}", backup.display());
                    self.write_settings(&values);
                }
            }
            Some(crate::settings::Action::CheckUpdates) => self.start_update_check(true),
            Some(crate::settings::Action::OpenUpdateUrl(url)) => {
                let _ = crate::updater::open_url(&url);
            }
            None => {}
        }
        result.map(Outcome::Done)
    }

    /// Writes settings to the file and applies them at once (not after the
    /// watcher's debounce: its echo then finds nothing changed).
    fn write_settings(&mut self, values: &[(&str, &str, toml_edit::Value)]) {
        let shown: Vec<String> = values
            .iter()
            .map(|(t, k, v)| format!("{t}.{k} = {}", v.to_string().trim()))
            .collect();
        match config::set_values(&self.config_path, values) {
            Ok(()) => {
                let started = std::time::Instant::now();
                crate::log!("settings: {}", shown.join(", "));
                self.reload_config();
                crate::log!("settings: applied in {} ms", started.elapsed().as_millis());
            }
            Err(e) => {
                crate::log!("settings: {} not written: {e}", shown.join(", "));
                if self.previewed_from.is_some() {
                    // A slider's previews: back to what the file says.
                    self.reload_config();
                } else {
                    self.sync_settings();
                }
            }
        }
    }

    /// Applies a value without writing it: a slider being dragged.
    fn preview_setting(&mut self, table: &str, key: &str, value: &toml_edit::Value) {
        let started = std::time::Instant::now();
        let Ok(mut doc) = toml::Value::try_from(&self.config) else {
            return;
        };
        let Ok(parsed) = toml::from_str::<toml::Table>(&format!("v = {value}")) else {
            return;
        };
        let (Some(v), Some(t)) = (
            parsed.get("v").cloned(),
            doc.get_mut(table).and_then(|t| t.as_table_mut()),
        ) else {
            return;
        };
        t.insert(key.to_string(), v);
        let Ok(text) = toml::to_string(&doc) else {
            return;
        };
        let (config, error) = config::parse(&text);
        if error.is_some() || config == self.config {
            return;
        }
        if self.previewed_from.is_none() {
            self.previewed_from = Some(self.config.clone());
        }
        let parsed_ms = started.elapsed().as_millis();
        self.apply_config_as(config, true);
        let ms = started.elapsed().as_millis();
        if ms > 16 {
            crate::log!("settings: preview of {table}.{key} took {ms} ms ({parsed_ms} ms to read it)");
        }
    }

    fn on_menu(&mut self, context: MenuContext, cmd: u32, cell: Option<RECT>) {
        // Keep the result of a close or removal in view. Arm this before
        // dismissing the menu, which would otherwise hide the dock too.
        if let MenuContext::DockItem(d, ..) = &context
            && matches!(cmd, CMD_CLOSE | CMD_FORGET | CMD_UNPIN)
            && let Some(dock) = self.docks.get_mut(*d)
        {
            dock.linger(1500);
        }
        // The settings window takes the focus itself.
        self.close_menu(!matches!(cmd, CMD_CONFIG | CMD_UPDATE));
        if let MenuContext::Tray(keys) = &context {
            if let Some(key) = keys.get(cmd as usize - 1) {
                self.click_tray_key(*key, false, cell);
            }
            return;
        }
        if let MenuContext::Power = context {
            self.close_start(false);
            power(cmd);
            return;
        }
        if let MenuContext::Status(choices) = &context {
            match choices.get((cmd as usize).wrapping_sub(1)).cloned() {
                Some(StatusChoice::Open(target)) => apps::launch(target),
                Some(StatusChoice::Settings(section)) => self.open_settings(section, true),
                Some(StatusChoice::QuickSettings) => apps::win_shortcut(Some(windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY(b'A' as u16))),
                None => {}
            }
            return;
        }
        if let MenuContext::Radio(choices) = &context {
            if let Some(choice) = choices.get((cmd as usize).wrapping_sub(1)).cloned() {
                self.radio_choice(choice);
            }
            return;
        }
        if let MenuContext::StartApp(target) | MenuContext::StartFile(target) = &context {
            if cmd == CMD_MORE {
                // The rest of the shell's items, in a menu where the first
                // was.
                let more = self
                    .shell_menu
                    .as_ref()
                    .map(|m| shell_items(&crate::shell::context::split(&m.items).1))
                    .unwrap_or_default();
                // Crossfade the old and new menus at the same anchor.
                let at = self.menu_anchor.take().unwrap_or_else(|| {
                    let mut at = POINT::default();
                    unsafe {
                        let _ = GetCursorPos(&mut at);
                    }
                    at
                });
                // Keep Start open while the menu takes focus.
                self.start_hold = true;
                self.open_menu(more, at, crate::menu::Placement::Below, context.clone());
                self.start_hold = self.menu.is_some();
                return;
            }
            if cmd == CMD_LOCATION {
                self.close_start(false);
                self.shell_menu = None;
                let target = target.replace('/', "\\");
                let _ = apps::try_launch_with("explorer.exe", &format!("/select,\"{target}\""));
                return;
            }
            if cmd >= CMD_SHELL {
                // The shell carries it out (Explorer for its location, the
                // apps settings to uninstall...): the panel goes first.
                self.close_start(false);
                if let Some(m) = self.shell_menu.take() {
                    let id = cmd - CMD_SHELL;
                    let verb = m.items.iter().find(|i| i.id == id).map(|i| i.verb.clone()).unwrap_or_default();
                    let mut at = POINT::default();
                    unsafe {
                        let _ = GetCursorPos(&mut at);
                    }
                    let ok = m.invoke(id, self.host, at);
                    crate::log!("start: \"{verb}\" on {target}: {}", if ok { "done" } else { "refused" });
                }
            } else if matches!(context, MenuContext::StartApp(_)) {
                self.pin_to_start(target, cmd == CMD_START_PIN);
            }
            return;
        }
        match cmd {
            CMD_CONFIG => self.open_settings(crate::settings_model::Section::General, true),
            CMD_UPDATE => {
                self.open_settings(crate::settings_model::Section::General, true);
                if let Some(s) = self.settings.as_mut() {
                    s.focus_updates(&self.gfx);
                }
            }
            CMD_TASKMGR => apps::launch("taskmgr.exe"),
            CMD_SEARCH => self.toggle_search(),
            CMD_GATHER => self.gather_windows(),
            CMD_QUIT => unsafe {
                let _ = PostMessageW(Some(self.host), WM_CLOSE, WPARAM(0), LPARAM(0));
            },
            _ => {}
        }
        let MenuContext::DockItem(dock, key, window, commands) = context else {
            return;
        };
        let Some((index, item)) = self
            .docks
            .get(dock)
            .and_then(|d| d.items.iter().enumerate().find(|(_, i)| i.key == key))
            .map(|(index, item)| (index, item.clone()))
        else {
            return;
        };
        if let Some(action) = cmd.checked_sub(CMD_DISPLAY).and_then(|i| commands.get(i as usize)) {
            if let Some(w) = window.filter(|w| item.windows.contains(w)) {
                self.display_action(w, action);
            }
            return;
        }
        match cmd {
            CMD_OPEN => match item.kind {
                Kind::Trash => {
                    self.expect_launch(dock, &item);
                    apps::launch("shell:RecycleBinFolder");
                }
                _ => self.click_item(dock, index, true),
            },
            CMD_PIN | CMD_UNPIN => {
                if let Some((pins, keys)) = dock_model::toggle_pin(
                    &self.docks[dock].items, index, &self.pinned_source, &self.pinned, &self.tracker.windows,
                ) && self.save_dock_order(pins, keys) {
                    if item.kind == Kind::Recent {
                        self.state.forget_recent(item.key.trim_start_matches("recent:"));
                        self.state.save();
                    }
                    self.refresh_dock();
                }
            }
            CMD_FORGET if item.kind == Kind::Recent => self.forget_recent(dock, &item.key, false),
            CMD_SCALING if self.scaling.is_none() && window == item.windows.first().copied() => {
                if let Some(refresh) = scaling::Refresh::plan(&item.windows)
                    && refresh.begin()
                {
                    self.scaling = Some(refresh);
                    if unsafe { SetTimer(Some(self.host), TIMER_SCALING, 280, None) } == 0 {
                        self.finish_scaling();
                    }
                }
            }
            CMD_CLOSE => {
                for w in &item.windows {
                    apps::close(*w);
                }
            }
            _ => {}
        }
    }

    fn finish_scaling(&mut self) {
        if let Some(refresh) = self.scaling.take() {
            unsafe { let _ = KillTimer(Some(self.host), TIMER_SCALING); }
            refresh.finish();
            self.displays.schedule(self.host);
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        crate::fade::show_all();
        self.release_windows();
        self.destroy_ui();
        restore_taskbar_if_hidden();
    }
}

/// Treat the same process and helpers in its installation folder as one
/// app. Some tray menus run in a helper process and must keep the hidden
/// icons grid open.
fn same_app(pid: u32, other: u32) -> bool {
    if pid == other {
        return true;
    }
    match (apps::process_path(pid), apps::process_path(other)) {
        (Some(a), Some(b)) => in_app_folder(&a, &b),
        _ => false,
    }
}

/// Whether the program at `other` is in the folder of the one at `app`
/// (or below), case aside (Windows gave "program files (x86)\steam" for
/// one, "Program Files (x86)\Steam" for the other); never for a shared
/// system folder (System32 holds many apps' helpers).
fn in_app_folder(app: &str, other: &str) -> bool {
    let Some(folder) = std::path::Path::new(app).parent() else {
        return false;
    };
    let folder = format!("{}\\", folder.to_string_lossy().to_lowercase());
    let system = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into()).to_lowercase();
    !folder.starts_with(&system) && other.to_lowercase().starts_with(&folder)
}

/// Files found for the Start panel's search, sent back to the UI thread.
struct FilesFound {
    query: String,
    files: Vec<crate::shell::files::FoundFile>,
    icons: Vec<(String, crate::icon::Pixels)>,
}

/// App info for a running window, cached per app.
fn describe_window(
    cache: &mut HashMap<String, AppInfo>,
    w: &crate::shell::tracker::TrackedWindow,
) -> AppInfo {
    cache
        .entry(w.key.clone())
        .or_insert_with(|| {
            let mut info = apps::describe(&w.identity);
            info.name = apps::better_name(&info.name, &apps::window_title(w.hwnd));
            info
        })
        .clone()
}

/// The bar's date and time, now, in `locale` with the bar's formats (the
/// first run shows it too).
pub(crate) fn clock_text(locale: &str, date_format: &str, time_format: &str) -> String {
    let locale = HSTRING::from(locale);
    let mut date = [0u16; 128];
    let mut time = [0u16; 64];
    unsafe {
        let n = GetDateFormatEx(&locale, Default::default(), None, &HSTRING::from(date_format), Some(&mut date), None);
        let m = GetTimeFormatEx(&locale, TIME_FORMAT_FLAGS(0), None, &HSTRING::from(time_format), Some(&mut time));
        let d = String::from_utf16_lossy(&date[..(n.max(1) - 1) as usize]);
        let t = String::from_utf16_lossy(&time[..(m.max(1) - 1) as usize]);
        let d = capitalize(&d);
        if d.is_empty() { t } else { format!("{d}  {t}") }
    }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

pub(crate) fn effective_locale(configured: &str) -> String {
    if !configured.trim().is_empty() {
        return configured.trim().to_string();
    }
    let mut buf = [0u16; 85];
    let n = unsafe { windows::Win32::Globalization::GetUserDefaultLocaleName(&mut buf) };
    if n > 1 {
        String::from_utf16_lossy(&buf[..n as usize - 1])
    } else {
        "en-US".into()
    }
}

/// Posts WM_APP_CONFIG to the host whenever a file in the config folder changes.
fn watch_config(host: isize) {
    let dir = config::config_path()
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(config::config_dir);
    let _ = std::fs::create_dir_all(&dir);
    std::thread::Builder::new()
        .name("taskless-config-watch".into())
        .spawn(move || unsafe {
            let Ok(handle) = FindFirstChangeNotificationW(
                &HSTRING::from(dir.as_os_str()),
                false,
                FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_FILE_NAME,
            ) else {
                return;
            };
            loop {
                if WaitForSingleObject(handle, INFINITE)
                    != windows::Win32::Foundation::WAIT_OBJECT_0
                {
                    break;
                }
                if PostMessageW(Some(HWND(host as _)), WM_APP_CONFIG, WPARAM(0), LPARAM(0)).is_err()
                {
                    break;
                }
                if FindNextChangeNotification(handle).is_err() {
                    break;
                }
            }
        })
        .ok();
}

/// Re-checks dock covering once a burst of window changes has settled.
fn schedule_dodge() {
    let host = HOST.with(|h| h.get());
    unsafe {
        SetTimer(Some(HWND(host as _)), TIMER_DODGE, 60, None);
    }
}

fn intersects(a: &RECT, b: &RECT) -> bool {
    a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
}

/// Move/resize events of the foreground app. Only the watched window's own
/// moves matter; the check itself runs after they settle.
unsafe extern "system" fn location_event(
    _: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    LOCATION_EVENTS.with(|n| n.set(n.get() + 1));
    if object == OBJID_WINDOW.0
        && child == CHILDID_SELF as i32
        && hwnd.0 as isize == WATCHED.with(|w| w.get())
    {
        schedule_dodge();
    }
}

/// Moves of a launched window's process while the window waits out of
/// sight (see `watch_launched`).
unsafe extern "system" fn launch_location_event(
    _: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _: u32,
    time: u32,
) {
    if object != OBJID_WINDOW.0 || child != CHILDID_SELF as i32 {
        return;
    }
    let raw = hwnd.0 as isize;
    if LAUNCH_WATCHED.with(|w| w.borrow().contains(&raw)) {
        // Back in sight while it should wait below the screens: how late
        // that was heard (the event's time against now), and whether the
        // window was transparent meanwhile (see fade.rs).
        let mut r = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut r) }.is_ok()
            && r.top < below_screens() - 1
            && unsafe { IsWindowVisible(hwnd) }.as_bool()
        {
            let late = unsafe { windows::Win32::System::SystemInformation::GetTickCount() }.wrapping_sub(time);
            crate::log!(
                "launch: 0x{:x} in sight at ({}, {}), heard {late} ms after the move, {}",
                raw as usize,
                r.left,
                r.top,
                if crate::fade::is_faded(hwnd) { "transparent" } else { "visible" }
            );
        }
        let host = HOST.with(|h| h.get());
        unsafe {
            let _ = PostMessageW(
                Some(HWND(host as _)),
                WM_APP_LAUNCH_MOVED,
                WPARAM(raw as usize),
                LPARAM(0),
            );
        }
    }
}

/// Moves of a full-screen window's process: once its own moves settle,
/// see whether it still covers its screen.
unsafe extern "system" fn fullscreen_location_event(
    _: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    if object == OBJID_WINDOW.0
        && child == CHILDID_SELF as i32
        && FULLSCREEN_WINDOWS.with(|f| f.borrow().contains(&(hwnd.0 as isize)))
    {
        let host = HOST.with(|h| h.get());
        unsafe {
            SetTimer(Some(HWND(host as _)), TIMER_FULLSCREEN_MOVED, 100, None);
        }
    }
}

/// The Start panel's power menu: sleep, restart, shut down, sign out.
fn power(cmd: u32) {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;
    let args: &[&str] = match cmd {
        CMD_SLEEP => {
            crate::log!("power: sleep");
            unsafe {
                let _ = windows::Win32::System::Power::SetSuspendState(false, false, false);
            }
            return;
        }
        CMD_RESTART => &["/r", "/t", "0"],
        CMD_SHUTDOWN => &["/s", "/t", "0"],
        CMD_SIGN_OUT => &["/l"],
        _ => return,
    };
    crate::log!("power: shutdown {}", args.join(" "));
    if let Err(e) = std::process::Command::new("shutdown.exe")
        .args(args)
        .creation_flags(NO_WINDOW)
        .spawn()
    {
        crate::log!("power: {e}");
    }
}

unsafe extern "system" fn win_event(
    _: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _: u32,
    time: u32,
) {
    if (event == EVENT_OBJECT_HIDE || event == EVENT_OBJECT_DESTROY)
        && object == OBJID_WINDOW.0
        && child == CHILDID_SELF as i32
    {
        // Before anything else: the window closed is gone from the screen
        // already; its still takes its place (see ghost.rs).
        if crate::ghost::show_armed(hwnd) && cfg!(debug_assertions) {
            let mut qpc = 0i64;
            unsafe {
                let _ = windows::Win32::System::Performance::QueryPerformanceCounter(&mut qpc);
            }
            crate::log!("ghost: shown at qpc {qpc}");
        }
    }
    if event == EVENT_OBJECT_CLOAKED
        && object == OBJID_WINDOW.0
        && child == CHILDID_SELF as i32
        && crate::ghost::show_if_closed_by_cloak(hwnd)
        && cfg!(debug_assertions)
    {
        crate::log!("ghost: shown on its cloak");
    }
    if event == EVENT_SYSTEM_MINIMIZESTART && object == OBJID_WINDOW.0 && child == CHILDID_SELF as i32 {
        crate::ghost::disarm(hwnd);
    }
    if event == EVENT_SYSTEM_MINIMIZESTART && object == OBJID_WINDOW.0 && child == CHILDID_SELF as i32 {
        // Before anything else: the window is gone from the screen.
        crate::fly::show_prepared(hwnd);
        let now = unsafe { windows::Win32::System::SystemInformation::GetTickCount() };
        MINIMIZE_HEARD.with(|m| m.set(now.wrapping_sub(time)));
    }
    if (event == EVENT_SYSTEM_MINIMIZEEND || event == EVENT_SYSTEM_FOREGROUND)
        && object == OBJID_WINDOW.0
        && child == CHILDID_SELF as i32
        && crate::fly::raise_landed(hwnd)
    {
        // Before anything else too: an always-on-top window just rose
        // above its landed copy, which went back over it.
        crate::log!(
            "fly: landed copy raised over 0x{:x} ({})",
            hwnd.0 as usize,
            if event == EVENT_SYSTEM_FOREGROUND { "activated" } else { "restored" }
        );
    }
    if event == EVENT_SYSTEM_MINIMIZEEND && object == OBJID_WINDOW.0 {
        RESTORED.with(|r| r.set((hwnd.0 as isize, time)));
    }
    if (event == EVENT_OBJECT_SHOW || event == EVENT_OBJECT_UNCLOAKED) && object == OBJID_WINDOW.0 {
        SHOWN.with(|s| {
            let mut s = s.borrow_mut();
            if s.len() >= 16 {
                s.remove(0);
            }
            s.push((hwnd.0 as isize, time));
        });
    }
    PENDING.with(|q| q.borrow_mut().push_back((event, hwnd, object, child)));
    let applied = APP.with(|c| match c.try_borrow_mut() {
        Ok(mut guard) => {
            if let Some(app) = guard.as_mut() {
                app.drain_events();
            }
            true
        }
        Err(_) => false,
    });
    if !applied {
        let n = APP_DEFERRED.with(|n| {
            n.set(n.get() + 1);
            n.get()
        });
        if n <= 5 {
            crate::log!("window event 0x{event:04X} arrived while busy; queued (#{n})");
        }
        if !DRAIN_POSTED.with(|p| p.replace(true)) {
            // The app is busy further up this thread's stack: apply the
            // queue as soon as it returns to the message loop.
            let host = HOST.with(|h| h.get());
            unsafe {
                let _ = PostMessageW(Some(HWND(host as _)), WM_APP_EVENTS, WPARAM(0), LPARAM(0));
            }
        }
    }
}

/// The settings window's procedure: its frame is answered here, without
/// the app (these come during creation, while the app is busy), the rest
/// goes to the app.
unsafe extern "system" fn settings_wndproc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
    match msg {
        // The client area is the whole window: no caption, no borders.
        WM_NCCALCSIZE => LRESULT(0),
        WM_NCHITTEST => LRESULT(crate::settings::hit_test(hwnd, lp) as isize),
        _ => unsafe { wndproc(hwnd, msg, wp, lp) },
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let outcome = APP.with(|c| match c.try_borrow_mut() {
        Ok(mut guard) => guard.as_mut().and_then(|app| app.handle(hwnd, msg, wp, lp)),
        Err(_) => None,
    });
    match outcome {
        Some(Outcome::Done(r)) => r,
        None => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

/// `taskless --diagnose`: writes what Taskless sees (pinned entries, app
/// windows, the foreground window) to the log, to debug app matching.
pub fn diagnose() {
    let config = config::load(&config::config_path()).0;
    let source = if config.dock.pinned.is_empty() {
        apps::taskbar_pins()
    } else {
        config.dock.pinned.clone()
    };
    crate::log!("--- pinned ({} entries)", source.len());
    let mut pins = Vec::new();
    for e in &source {
        let pin = apps::resolve_entry(e);
        crate::log!("pin {e:?} -> {pin:?}");
        pins.extend(pin);
    }
    let tracker = Tracker::new();
    crate::log!("--- windows ({})", tracker.windows.len());
    for w in &tracker.windows {
        crate::log!(
            "win {:?} class={:?} {:?} -> {:?}, pin {:?}",
            w.hwnd.0,
            class_name(w.hwnd),
            w.identity,
            apps::describe(&w.identity).name,
            pins.iter().find(|p| p.identity.same_app(&w.identity)).map(|p| &p.name)
        );
    }
    let fg = unsafe { GetForegroundWindow() };
    let id = apps::window_identity(fg);
    crate::log!(
        "foreground {:?} class={:?} {:?} -> {:?}",
        fg.0,
        class_name(fg),
        id,
        apps::describe(&id)
    );
}

fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..len])
}

/// The taskbar's progress state for an error (TBPF_ERROR).
const TBPF_ERROR: u32 = 4;

fn progress_state_name(state: u32) -> &'static str {
    match state {
        0 => "none",
        1 => "indeterminate",
        2 => "normal",
        TBPF_ERROR => "error",
        8 => "paused",
        _ => "unknown",
    }
}

/// The executable of the process that owns a window.
fn window_app(window: HWND) -> Option<String> {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
    crate::shell::apps::process_path(pid)
}

/// Format the executable name, window class and maximized state for
/// logging.
fn window_label(window: HWND) -> String {
    let mut buf = [0u16; 64];
    let len = unsafe { GetClassNameW(window, &mut buf) } as usize;
    let class = String::from_utf16_lossy(&buf[..len]);
    let app = window_app(window).unwrap_or_default();
    let name = app.rsplit('\\').next().unwrap_or("?").to_string();
    let zoomed = if unsafe { IsZoomed(window) }.as_bool() {
        ", maximized"
    } else {
        ""
    };
    format!("{name} ({class}{zoomed})")
}

/// The move loop of a window dragged from a bar started or ended.
unsafe extern "system" fn movesize_event(
    _: HWINEVENTHOOK,
    event: u32,
    _: HWND,
    object: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    if object == OBJID_WINDOW.0 {
        let host = HOST.with(|h| h.get());
        unsafe {
            let _ = PostMessageW(
                Some(HWND(host as _)),
                WM_APP_DRAG,
                WPARAM(event as usize),
                LPARAM(0),
            );
        }
    }
}

/// The tray host's window (see `shell::trayhost`), if it runs.
fn tray_host_window() -> Option<HWND> {
    let title: Vec<u16> = taskbar::TRAY_HOST_TITLE
        .encode_utf16()
        .chain(Some(0))
        .collect();
    unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR(title.as_ptr())) }.ok()
}

/// Whether Explorer's `Shell_TrayWnd` currently sits ahead of Taskless's tray
/// host (e.g. raised into a higher shell band while a flyout is open).
fn tray_host_displaced() -> bool {
    let Some(host) = tray_host_window() else {
        return false;
    };
    unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }.unwrap_or_default() != host
}

/// Explorer re-showed its taskbar, which can also put its window first
/// again: ask the tray host to take its place back.
fn raise_tray_host() {
    if let Some(w) = tray_host_window() {
        unsafe {
            let _ = PostMessageW(
                Some(w),
                crate::shell::trayhost::WM_RAISE,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

/// The shell's (Explorer's) process id, 0 if none runs.
fn shell_process() -> u32 {
    let mut pid = 0;
    unsafe {
        let desktop = GetShellWindow();
        if !desktop.is_invalid() {
            GetWindowThreadProcessId(desktop, Some(&mut pid));
        }
    }
    pid
}

/// Another shown window of `front`'s app covering a whole screen, the
/// highest first (a slide show while the presenter view is in front).
fn full_screen_sibling(front: HWND) -> Option<HWND> {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(front, Some(&mut pid)) };
    if pid == 0 {
        return None;
    }
    unsafe {
        let mut w = GetTopWindow(None).ok()?;
        loop {
            let mut owner = 0u32;
            GetWindowThreadProcessId(w, Some(&mut owner));
            // Not maximized: a maximized window on a screen without a top
            // bar covers it too, and is no slide show.
            if owner == pid
                && w != front
                && !IsZoomed(w).as_bool()
                && !crate::shell::tracker::is_cloaked(w)
                && fills_monitor(w, MonitorFromWindow(w, MONITOR_DEFAULTTONEAREST))
            {
                return Some(w);
            }
            w = GetWindow(w, GW_HWNDNEXT).ok()?;
        }
    }
}

/// Whether `window` still covers the screen `monitor` (a monitor handle):
/// alive, shown, not cloaked, not minimized.
fn still_covers(window: HWND, monitor: isize) -> bool {
    let alive = unsafe { IsWindow(Some(window)).as_bool() };
    alive
        && !crate::shell::tracker::is_cloaked(window)
        && covers_monitor(window, windows::Win32::Graphics::Gdi::HMONITOR(monitor as _))
}

/// Match the monitor rectangle within one pixel on each edge. Maximized
/// windows can cover a display with no top bar while their invisible
/// borders extend past the screen edges.
fn fills_monitor(hwnd: HWND, monitor: windows::Win32::Graphics::Gdi::HMONITOR) -> bool {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITORINFO};
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let mut r = RECT::default();
    unsafe {
        if !IsWindowVisible(hwnd).as_bool()
            || IsIconic(hwnd).as_bool()
            || GetWindowRect(hwnd, &mut r).is_err()
            || !GetMonitorInfoW(monitor, &mut info).as_bool()
        {
            return false;
        }
    }
    let m = info.rcMonitor;
    let near = |a: i32, b: i32| (a - b).abs() <= 1;
    near(r.left, m.left) && near(r.top, m.top) && near(r.right, m.right) && near(r.bottom, m.bottom)
}

/// Whether a window's style, extended style, and raw rectangle identify a
/// borderless full-screen window covering `monitor` (not a maximized,
/// captioned, or click-through layered overlay window).
fn is_fullscreen_frame(zoomed: bool, style: u32, ex_style: u32, win: RECT, monitor: RECT) -> bool {
    let click_through = WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0;
    if monitor.right <= monitor.left
        || monitor.bottom <= monitor.top
        || zoomed
        || (style & WS_CAPTION.0) == WS_CAPTION.0
        || (ex_style & click_through) == click_through
    {
        return false;
    }
    let near = |a: i32, b: i32| (a - b).abs() <= 1;
    near(win.left, monitor.left)
        && near(win.top, monitor.top)
        && near(win.right, monitor.right)
        && near(win.bottom, monitor.bottom)
}

/// Whether `hwnd` is a visible, unminimized, uncloaked app window covering
/// `monitor` in borderless full screen.
fn is_borderless_fullscreen(
    hwnd: HWND,
    monitor: windows::Win32::Graphics::Gdi::HMONITOR,
    own_pid: u32,
) -> bool {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITORINFO};
    if !crate::shell::tracker::is_app_window(hwnd, own_pid) {
        return false;
    }
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let mut win = RECT::default();
    unsafe {
        if IsIconic(hwnd).as_bool()
            || GetWindowRect(hwnd, &mut win).is_err()
            || !GetMonitorInfoW(monitor, &mut info).as_bool()
        {
            return false;
        }
        let zoomed = IsZoomed(hwnd).as_bool();
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        is_fullscreen_frame(zoomed, style, ex_style, win, info.rcMonitor)
    }
}

/// Whether `hwnd` is shown and covers all of `monitor` (a full-screen
/// app does; a maximized window leaves the top bar's strip).
fn covers_monitor(hwnd: HWND, monitor: windows::Win32::Graphics::Gdi::HMONITOR) -> bool {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITORINFO};
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let mut r = RECT::default();
    unsafe {
        if !IsWindowVisible(hwnd).as_bool()
            || IsIconic(hwnd).as_bool()
            || GetWindowRect(hwnd, &mut r).is_err()
            || !GetMonitorInfoW(monitor, &mut info).as_bool()
        {
            return false;
        }
    }
    let m = info.rcMonitor;
    r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom
}

/// A menu of the app whose tray icon was right-clicked from the grid
/// opened or closed (native menus report it; for others the hold ends when
/// the foreground moves to another app).
unsafe extern "system" fn tray_menu_event(
    _: HWINEVENTHOOK,
    event: u32,
    _: HWND,
    _: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    let host = HOST.with(|h| h.get());
    unsafe {
        let _ = PostMessageW(
            Some(HWND(host as _)),
            WM_APP_TRAY_MENU_DONE,
            WPARAM(event as usize),
            LPARAM(0),
        );
    }
}

/// A window's width over its height: its visible frame, or a minimized
/// one's restored place.
fn window_aspect(w: HWND) -> f32 {
    let r = if unsafe { IsIconic(w) }.as_bool() {
        crate::fly::place_before_minimize(w)
    } else {
        let mut r = RECT::default();
        unsafe {
            windows::Win32::Graphics::Dwm::DwmGetWindowAttribute(
                w,
                windows::Win32::Graphics::Dwm::DWMWA_EXTENDED_FRAME_BOUNDS,
                (&mut r as *mut RECT).cast(),
                size_of::<RECT>() as u32,
            )
        }
        .ok()
        .map(|_| r)
    };
    r.map(|r| ((r.right - r.left) as f32, (r.bottom - r.top) as f32))
        .filter(|(w, h)| *w > 0.0 && *h > 0.0)
        .map_or(1.6, |(w, h)| w / h)
}

/// Which dock indices are currently held open by Start, a dock menu, window
/// previews, or an in-progress mouse press or drag.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct DockHold {
    start_dock: Option<usize>,
    menu_dock: Option<usize>,
    menu_opening: Option<usize>,
    peek_dock: Option<usize>,
    press_dock: Option<usize>,
    drag_dock: Option<usize>,
    button_dock: Option<usize>,
}

impl DockHold {
    fn holds(self, dock: usize) -> bool {
        self.start_dock == Some(dock)
            || self.menu_dock == Some(dock)
            || self.menu_opening == Some(dock)
            || self.peek_dock == Some(dock)
            || self.press_dock == Some(dock)
            || self.drag_dock == Some(dock)
            || self.button_dock == Some(dock)
    }
}

/// An Alt+Tab before its switcher shows: the windows, their apps' icons,
/// when it came, and the window that held focus beforehand.
struct PendingSwitch {
    model: crate::switcher_model::Model,
    icons: HashMap<isize, Option<crate::icon::IconImage>>,
    since: std::time::Instant,
    previous: Option<HWND>,
}

fn bar_menu_update_label(version: &str, lang: Lang) -> String {
    let ver = version.trim_start_matches(['v', 'V']);
    match lang {
        Lang::Fr => format!("Mise à jour v{ver} disponible…"),
        Lang::En => format!("Update v{ver} available…"),
    }
}

fn stat_kind_to_hardware(kind: topbar::StatKind) -> crate::hardware::Kind {
    match kind {
        topbar::StatKind::Cpu => crate::hardware::Kind::Cpu,
        topbar::StatKind::Gpu => crate::hardware::Kind::Gpu,
        topbar::StatKind::Memory => crate::hardware::Kind::Memory,
        topbar::StatKind::Network => crate::hardware::Kind::Network,
    }
}

fn finite_nonneg(v: f32) -> f32 {
    if v.is_finite() { v.max(0.0) } else { 0.0 }
}

fn normalize_share(value: f32, peak: f32) -> f32 {
    let v = finite_nonneg(value);
    let p = finite_nonneg(peak);
    if p > 0.0 { (v / p).clamp(0.0, 1.0) } else { 0.0 }
}

fn build_hardware_data(
    snapshot: &Snapshot,
    history: &taskless_monitor::History,
    lang: Lang,
) -> crate::hardware::Data {
    use crate::hardware::{CpuData, Data, GpuCard, GpuData, MemoryData, NetworkData, ProcessRow};

    let cpu_peak = snapshot
        .top_cpu
        .iter()
        .map(|p| finite_nonneg(p.cpu_percent))
        .fold(0.0f32, f32::max);
    let top_cpu = snapshot
        .top_cpu
        .iter()
        .map(|p| ProcessRow {
            name: p.name.clone(),
            value_label: format::percent_exact(p.cpu_percent, lang),
            share: normalize_share(p.cpu_percent, cpu_peak),
        })
        .collect();

    let gpu_peak = snapshot
        .top_gpu
        .iter()
        .map(|p| finite_nonneg(p.gpu_percent))
        .fold(0.0f32, f32::max);
    let top_gpu = snapshot
        .top_gpu
        .iter()
        .map(|p| ProcessRow {
            name: p.name.clone(),
            value_label: format::percent_exact(p.gpu_percent, lang),
            share: normalize_share(p.gpu_percent, gpu_peak),
        })
        .collect();

    let mem_peak = snapshot
        .top_memory
        .iter()
        .map(|p| p.memory_bytes)
        .max()
        .unwrap_or(0);
    let top_memory = snapshot
        .top_memory
        .iter()
        .map(|p| ProcessRow {
            name: p.name.clone(),
            value_label: format::bytes(p.memory_bytes, lang),
            share: if mem_peak > 0 {
                (p.memory_bytes as f64 / mem_peak as f64).clamp(0.0, 1.0) as f32
            } else {
                0.0
            },
        })
        .collect();

    let cards = snapshot
        .gpus
        .iter()
        .enumerate()
        .map(|(i, g)| GpuCard {
            name: g.name.clone(),
            integrated: g.integrated,
            usage: g.usage,
            vram_used_bytes: g.dedicated_used_bytes,
            vram_total_bytes: g.dedicated_total_bytes,
            temperature_c: g.temperature_c,
            power_w: g.power_w,
            fan_percent: g.fan_percent,
            clock_mhz: g.clock_mhz,
            history: history.gpu(i),
        })
        .collect();

    Data {
        cpu: CpuData {
            name: snapshot.cpu.name.clone(),
            usage: snapshot.cpu.usage,
            frequency_mhz: snapshot.cpu.frequency_mhz,
            per_core: snapshot.cpu.per_core.clone(),
            history: history.cpu(),
            top_processes: top_cpu,
        },
        gpu: GpuData {
            cards,
            top_processes: top_gpu,
        },
        memory: MemoryData {
            used_bytes: snapshot.memory.used_bytes,
            total_bytes: snapshot.memory.total_bytes,
            available_bytes: snapshot.memory.available_bytes,
            commit_used_bytes: snapshot.memory.commit_used_bytes,
            commit_total_bytes: snapshot.memory.commit_total_bytes,
            cached_bytes: snapshot.memory.cached_bytes,
            history: history.memory(),
            top_processes: top_memory,
        },
        network: NetworkData {
            connected: snapshot.network.connected,
            interface_name: snapshot.network.interface_name.clone(),
            is_wifi: snapshot.network.is_wifi,
            rx_bytes_per_sec: snapshot.network.rx_bytes_per_sec,
            tx_bytes_per_sec: snapshot.network.tx_bytes_per_sec,
            link_speed_bps: snapshot.network.link_speed_bps,
            total_rx_bytes: snapshot.network.total_rx_bytes,
            total_tx_bytes: snapshot.network.total_tx_bytes,
            rx_history: history.net_rx(),
            tx_history: history.net_tx(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::DockHold;

    #[test]
    fn clock_text_formats_with_the_given_locale() {
        let en = super::clock_text("en-US", "ddd d MMM", "HH:mm");
        let (date, time) = en.split_once("  ").expect("date and time apart");
        assert!(!date.is_empty(), "{en}");
        assert_eq!(time.len(), 5, "{en}");
        assert_eq!(time.as_bytes()[2], b':', "{en}");
        let fr = super::clock_text("fr-FR", "ddd d MMM", "HH:mm");
        assert!(fr.chars().next().is_some_and(char::is_uppercase), "{fr}");
    }

    #[test]
    fn helpers_in_an_apps_folder_are_that_app() {
        assert!(super::in_app_folder(
            r"C:\program files (x86)\steam\steam.exe",
            r"C:\Program Files (x86)\Steam\bin\cef\cef.win64\steamwebhelper.exe"
        ));
        assert!(!super::in_app_folder(r"C:\Apps\Steam\steam.exe", r"C:\Apps\Discord\discord.exe"));
        assert!(!super::in_app_folder(r"C:\Windows\System32\a.exe", r"C:\Windows\System32\b.exe"));
    }

    #[test]
    fn dock_hold_keeps_dock_open_across_overlapping_overlays_and_presses() {
        // Start holds dock 0; closing Peek on dock 0 must not drop the hold.
        let mut hold = DockHold {
            start_dock: Some(0),
            peek_dock: Some(0),
            ..Default::default()
        };
        assert!(hold.holds(0));
        assert!(!hold.holds(1));
        hold.peek_dock = None;
        assert!(hold.holds(0));

        // Pressing a dock icon keeps dock 0 up even if Start or a context menu
        // closes on mouse down before mouse up runs.
        hold.start_dock = None;
        hold.press_dock = Some(0);
        assert!(hold.holds(0));
        hold.press_dock = None;
        assert!(!hold.holds(0));

        // Opening a dock context menu holds dock 0 while Start deactivates.
        hold.menu_opening = Some(0);
        assert!(hold.holds(0));
        hold.menu_opening = None;
        hold.menu_dock = Some(0);
        assert!(hold.holds(0));
        hold.menu_dock = None;
        hold.drag_dock = Some(0);
        assert!(hold.holds(0));
        hold.drag_dock = None;
        hold.button_dock = Some(0);
        assert!(hold.holds(0));
        hold.button_dock = None;
        assert!(!hold.holds(0));
    }

    #[test]
    fn fullscreen_frame_distinguishes_borderless_from_maximized_and_overlays() {
        use super::{
            WS_CAPTION, WS_CLIPSIBLINGS, WS_EX_LAYERED, WS_EX_TRANSPARENT, WS_POPUP, WS_VISIBLE,
            is_fullscreen_frame,
        };
        use windows::Win32::Foundation::RECT;

        let mon = RECT {
            left: 0,
            top: 0,
            right: 2560,
            bottom: 1440,
        };
        let borderless_style = WS_VISIBLE.0 | WS_CLIPSIBLINGS.0;
        let popup_style = WS_VISIBLE.0 | WS_POPUP.0;

        // Exact borderless game window and ±1 px popup full-screen window.
        assert!(is_fullscreen_frame(false, borderless_style, 0, mon, mon));
        assert!(is_fullscreen_frame(
            false,
            popup_style,
            0,
            RECT {
                left: -1,
                top: 0,
                right: 2561,
                bottom: 1440,
            },
            mon,
        ));

        // Maximized windows (even without caption) must not match.
        assert!(!is_fullscreen_frame(true, borderless_style, 0, mon, mon));
        // Standard captioned windows must not match even if sized to the monitor.
        assert!(!is_fullscreen_frame(
            false,
            borderless_style | WS_CAPTION.0,
            0,
            mon,
            mon,
        ));
        // Click-through layered overlays must not match.
        assert!(!is_fullscreen_frame(
            false,
            popup_style,
            WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0,
            mon,
            mon,
        ));
        // Windows leaving the top bar strip or resized smaller must not match.
        assert!(!is_fullscreen_frame(
            false,
            borderless_style,
            0,
            RECT {
                left: 0,
                top: 38,
                right: 2560,
                bottom: 1440,
            },
            mon,
        ));
        // Empty monitor rectangle must not match.
        assert!(!is_fullscreen_frame(
            false,
            borderless_style,
            0,
            RECT::default(),
            RECT::default(),
        ));
    }

    #[test]
    fn stat_kind_maps_one_to_one_with_hardware_kind() {
        use crate::hardware::Kind;
        use crate::topbar::StatKind;

        assert_eq!(super::stat_kind_to_hardware(StatKind::Cpu), Kind::Cpu);
        assert_eq!(super::stat_kind_to_hardware(StatKind::Gpu), Kind::Gpu);
        assert_eq!(super::stat_kind_to_hardware(StatKind::Memory), Kind::Memory);
        assert_eq!(super::stat_kind_to_hardware(StatKind::Network), Kind::Network);
    }

    #[test]
    fn hardware_data_maps_snapshot_history_and_normalizes_process_shares() {
        use crate::format::Lang;
        use taskless_monitor::{
            CpuStats, GpuStats, History, MemoryStats, NetworkStats, ProcessUsage, Snapshot,
        };

        const GIB: u64 = 1u64 << 30;
        const MIB: u64 = 1u64 << 20;

        let first = Snapshot {
            cpu: CpuStats {
                usage: 12.0,
                ..Default::default()
            },
            memory: MemoryStats {
                used_bytes: 10 * GIB,
                total_bytes: 32 * GIB,
                ..Default::default()
            },
            gpus: vec![
                GpuStats {
                    usage: 25.0,
                    ..Default::default()
                },
                GpuStats {
                    usage: 4.0,
                    ..Default::default()
                },
            ],
            network: NetworkStats {
                rx_bytes_per_sec: 500_000.0,
                tx_bytes_per_sec: 100_000.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let second = Snapshot {
            cpu: CpuStats {
                name: "AMD Ryzen 9 7950X".into(),
                usage: 36.5,
                per_core: vec![20.0, 53.0],
                frequency_mhz: Some(4850.0),
            },
            memory: MemoryStats {
                used_bytes: 16 * GIB,
                total_bytes: 32 * GIB,
                available_bytes: 16 * GIB,
                commit_used_bytes: 18 * GIB,
                commit_total_bytes: 40 * GIB,
                cached_bytes: 5 * GIB,
            },
            gpus: vec![
                GpuStats {
                    name: "NVIDIA GeForce RTX 4080".into(),
                    integrated: false,
                    usage: 64.0,
                    dedicated_used_bytes: 6 * GIB,
                    dedicated_total_bytes: 16 * GIB,
                    temperature_c: Some(59.0),
                    power_w: Some(142.5),
                    fan_percent: Some(45.0),
                    clock_mhz: Some(2520.0),
                },
                GpuStats {
                    name: "AMD Radeon Graphics".into(),
                    integrated: true,
                    usage: 8.0,
                    dedicated_used_bytes: 512 * MIB,
                    dedicated_total_bytes: 2 * GIB,
                    ..Default::default()
                },
            ],
            network: NetworkStats {
                rx_bytes_per_sec: 4_200_000.0,
                tx_bytes_per_sec: 650_000.0,
                connected: true,
                interface_name: "Ethernet".into(),
                is_wifi: false,
                link_speed_bps: 1_000_000_000,
                total_rx_bytes: 12 * GIB,
                total_tx_bytes: 2 * GIB,
            },
            top_cpu: vec![
                ProcessUsage {
                    pid: 1,
                    name: "rustc.exe".into(),
                    cpu_percent: 24.0,
                    ..Default::default()
                },
                ProcessUsage {
                    pid: 2,
                    name: "Code.exe".into(),
                    cpu_percent: 12.0,
                    ..Default::default()
                },
                ProcessUsage {
                    pid: 3,
                    name: "idle.exe".into(),
                    cpu_percent: 0.0,
                    ..Default::default()
                },
            ],
            top_memory: vec![
                ProcessUsage {
                    pid: 10,
                    name: "msedge.exe".into(),
                    memory_bytes: 4 * GIB,
                    ..Default::default()
                },
                ProcessUsage {
                    pid: 11,
                    name: "Code.exe".into(),
                    memory_bytes: 2 * GIB,
                    ..Default::default()
                },
                ProcessUsage {
                    pid: 12,
                    name: "dwm.exe".into(),
                    memory_bytes: 512 * MIB,
                    ..Default::default()
                },
            ],
            top_gpu: vec![
                ProcessUsage {
                    pid: 20,
                    name: "dwm.exe".into(),
                    gpu_percent: 20.0,
                    ..Default::default()
                },
                ProcessUsage {
                    pid: 21,
                    name: "msedge.exe".into(),
                    gpu_percent: 5.0,
                    ..Default::default()
                },
            ],
        };

        let mut history = History::new();
        history.push(&first);
        history.push(&second);

        let en = super::build_hardware_data(&second, &history, Lang::En);
        assert_eq!(en.cpu.name, "AMD Ryzen 9 7950X");
        assert_eq!(en.cpu.usage, 36.5);
        assert_eq!(en.cpu.frequency_mhz, Some(4850.0));
        assert_eq!(en.cpu.per_core, vec![20.0, 53.0]);
        assert_eq!(en.cpu.history, vec![12.0, 36.5]);
        assert_eq!(en.cpu.top_processes.len(), 3);
        assert_eq!(en.cpu.top_processes[0].value_label, "24%");
        assert!((en.cpu.top_processes[0].share - 1.0).abs() < 1e-6);
        assert_eq!(en.cpu.top_processes[1].value_label, "12%");
        assert!((en.cpu.top_processes[1].share - 0.5).abs() < 1e-6);
        assert_eq!(en.cpu.top_processes[2].share, 0.0);

        assert_eq!(en.gpu.cards.len(), 2);
        assert_eq!(en.gpu.cards[0].name, "NVIDIA GeForce RTX 4080");
        assert!(!en.gpu.cards[0].integrated);
        assert_eq!(en.gpu.cards[0].vram_used_bytes, 6 * GIB);
        assert_eq!(en.gpu.cards[0].vram_total_bytes, 16 * GIB);
        assert_eq!(en.gpu.cards[0].temperature_c, Some(59.0));
        assert_eq!(en.gpu.cards[0].power_w, Some(142.5));
        assert_eq!(en.gpu.cards[0].fan_percent, Some(45.0));
        assert_eq!(en.gpu.cards[0].clock_mhz, Some(2520.0));
        assert_eq!(en.gpu.cards[0].history, vec![25.0, 64.0]);
        assert!(en.gpu.cards[1].integrated);
        assert_eq!(en.gpu.cards[1].history, vec![4.0, 8.0]);
        assert_eq!(en.gpu.top_processes[0].value_label, "20%");
        assert!((en.gpu.top_processes[0].share - 1.0).abs() < 1e-6);
        assert_eq!(en.gpu.top_processes[1].value_label, "5%");
        assert!((en.gpu.top_processes[1].share - 0.25).abs() < 1e-6);

        assert_eq!(en.memory.used_bytes, 16 * GIB);
        assert_eq!(en.memory.available_bytes, 16 * GIB);
        assert_eq!(en.memory.commit_used_bytes, 18 * GIB);
        assert_eq!(en.memory.commit_total_bytes, 40 * GIB);
        assert_eq!(en.memory.cached_bytes, 5 * GIB);
        assert_eq!(en.memory.history, vec![31.25, 50.0]);
        assert_eq!(en.memory.top_processes[0].value_label, "4.0 GB");
        assert!((en.memory.top_processes[0].share - 1.0).abs() < 1e-6);
        assert_eq!(en.memory.top_processes[1].value_label, "2.0 GB");
        assert!((en.memory.top_processes[1].share - 0.5).abs() < 1e-6);
        assert_eq!(en.memory.top_processes[2].value_label, "512 MB");
        assert!((en.memory.top_processes[2].share - 0.125).abs() < 1e-6);

        assert!(en.network.connected);
        assert_eq!(en.network.interface_name, "Ethernet");
        assert!(!en.network.is_wifi);
        assert_eq!(en.network.link_speed_bps, 1_000_000_000);
        assert_eq!(en.network.total_rx_bytes, 12 * GIB);
        assert_eq!(en.network.total_tx_bytes, 2 * GIB);
        assert_eq!(en.network.rx_history, vec![500_000.0, 4_200_000.0]);
        assert_eq!(en.network.tx_history, vec![100_000.0, 650_000.0]);

        // French formatting for process labels uses comma decimals and octets.
        let fr = super::build_hardware_data(&second, &history, Lang::Fr);
        assert_eq!(fr.cpu.top_processes[0].value_label, "24 %");
        assert_eq!(fr.memory.top_processes[0].value_label, "4,0 Go");
        assert_eq!(fr.memory.top_processes[2].value_label, "512 Mo");
    }

    #[test]
    fn hardware_process_share_normalization_handles_zero_and_non_finite_values() {
        use crate::format::Lang;
        use taskless_monitor::{History, ProcessUsage, Snapshot};

        let snapshot = Snapshot {
            top_cpu: vec![
                ProcessUsage {
                    pid: 1,
                    name: "nan.exe".into(),
                    cpu_percent: f32::NAN,
                    ..Default::default()
                },
                ProcessUsage {
                    pid: 2,
                    name: "neg.exe".into(),
                    cpu_percent: -5.0,
                    ..Default::default()
                },
                ProcessUsage {
                    pid: 3,
                    name: "zero.exe".into(),
                    cpu_percent: 0.0,
                    ..Default::default()
                },
            ],
            top_memory: vec![ProcessUsage {
                pid: 4,
                name: "empty.exe".into(),
                memory_bytes: 0,
                ..Default::default()
            }],
            ..Default::default()
        };

        let data = super::build_hardware_data(&snapshot, &History::new(), Lang::En);
        for row in &data.cpu.top_processes {
            assert!(row.share.is_finite());
            assert!((0.0..=1.0).contains(&row.share));
            assert_eq!(row.share, 0.0);
        }
        assert_eq!(data.memory.top_processes[0].share, 0.0);
        assert_eq!(data.memory.top_processes[0].value_label, "0 B");
    }

    #[test]
    fn dock_drag_step_tracks_recent_pull_above_dock_and_return() {
        use super::{DockDrag, DragStep, Kind};

        let mut drag = DockDrag {
            dock: 0,
            key: "recent:app-a".into(),
            kind: Kind::Recent,
            order: None,
            start: (600, 100),
            last: (600, 100),
            dragging: false,
            off: false,
            left: false,
        };
        let off_line = 28.0;

        // Movement below the 8-DIP threshold (at 1.25x = 10 px) does not start a drag.
        assert_eq!(
            drag.step(600, 92, 1.25, off_line),
            DragStep {
                started: false,
                active: false,
                off_changed: false,
                off: false,
            }
        );
        assert!(!drag.dragging);
        assert_eq!(drag.last, (600, 92));

        // Crossing 8 DIPs starts dragging while still below the remove line.
        assert_eq!(
            drag.step(600, 80, 1.25, off_line),
            DragStep {
                started: true,
                active: true,
                off_changed: false,
                off: false,
            }
        );
        assert!(drag.dragging);
        assert!(!drag.off);

        // Pulling above the dock window (negative client Y, over a full-screen window)
        // crosses the remove threshold and records the outside position.
        assert_eq!(
            drag.step(620, -140, 1.25, off_line),
            DragStep {
                started: false,
                active: true,
                off_changed: true,
                off: true,
            }
        );
        assert!(drag.off);
        assert_eq!(drag.last, (620, -140));

        // Pulling back onto the dock clears removal without restarting drag.
        assert_eq!(
            drag.step(600, 95, 1.25, off_line),
            DragStep {
                started: false,
                active: true,
                off_changed: true,
                off: false,
            }
        );
        assert!(!drag.off);

        // Running apps never mark themselves for removal even above the dock.
        let mut running = DockDrag {
            dock: 0,
            key: "run:app-b".into(),
            kind: Kind::Running,
            order: None,
            start: (500, 100),
            last: (500, 100),
            dragging: false,
            off: false,
            left: false,
        };
        let step = running.step(500, -140, 1.25, off_line);
        assert!(step.started && step.active);
        assert!(!step.off && !step.off_changed);
    }

    #[test]
    fn external_release_finishes_drag_or_cancels_outside_press_without_breaking_clicks() {
        use super::{ExternalRelease, external_release_action};

        // Active drag released above the dock over a full-screen window must finish.
        assert_eq!(external_release_action(true, false), ExternalRelease::FinishDrag);
        // Active drag released over the dock finishes too.
        assert_eq!(external_release_action(true, true), ExternalRelease::FinishDrag);
        // Normal click released over the dock defers to WM_LBUTTONUP.
        assert_eq!(external_release_action(false, true), ExternalRelease::DeferToWindow);
        // Press released outside the dock without reaching drag threshold cancels cleanly.
        assert_eq!(external_release_action(false, false), ExternalRelease::CancelPress);
    }

    #[test]
    fn raw_input_drag_actions_handle_release_cancel_swapped_buttons_and_escape() {
        use super::{
            RI_KEY_BREAK, RI_MOUSE_LEFT_BUTTON_DOWN, RI_MOUSE_LEFT_BUTTON_UP,
            RI_MOUSE_RIGHT_BUTTON_DOWN, RI_MOUSE_RIGHT_BUTTON_UP, RawMouseAction,
            defer_start_destroy, raw_key_cancels_drag, raw_mouse_drag_action,
            should_leave_after_drag,
        };
        use windows::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_RETURN};

        // Normal (non-swapped) mouse buttons.
        assert_eq!(raw_mouse_drag_action(0, false, true), RawMouseAction::Move);
        assert_eq!(
            raw_mouse_drag_action(RI_MOUSE_LEFT_BUTTON_UP, false, true),
            RawMouseAction::Release
        );
        assert_eq!(raw_mouse_drag_action(0, false, false), RawMouseAction::Release);
        assert_eq!(
            raw_mouse_drag_action(RI_MOUSE_RIGHT_BUTTON_DOWN, false, true),
            RawMouseAction::Cancel
        );

        // Left-handed (swapped) mouse buttons.
        assert_eq!(
            raw_mouse_drag_action(RI_MOUSE_RIGHT_BUTTON_UP, true, true),
            RawMouseAction::Release
        );
        assert_eq!(
            raw_mouse_drag_action(RI_MOUSE_LEFT_BUTTON_DOWN, true, true),
            RawMouseAction::Cancel
        );

        // Escape press cancels drag; key release and other keys do not.
        assert!(raw_key_cancels_drag(VK_ESCAPE.0, 0));
        assert!(!raw_key_cancels_drag(VK_ESCAPE.0, RI_KEY_BREAK as u16));
        assert!(!raw_key_cancels_drag(VK_RETURN.0, 0));

        // Leave plays after drag if WM_MOUSELEAVE arrived or pointer ended outside hover.
        assert!(should_leave_after_drag(true, false));
        assert!(should_leave_after_drag(false, true));
        assert!(!should_leave_after_drag(false, false));

        // Closing Start waits for an active dock drag to finish before DestroyWindow.
        assert!(defer_start_destroy(true));
        assert!(!defer_start_destroy(false));
    }

    #[test]
    fn bar_menu_update_label_and_status_conversion() {
        use crate::format::Lang;
        use crate::updater::{CheckResult, ReleaseInfo, UpdateStatus};

        assert_eq!(
            super::bar_menu_update_label("0.3.0", Lang::Fr),
            "Mise à jour v0.3.0 disponible…"
        );
        assert_eq!(
            super::bar_menu_update_label("v0.3.0", Lang::En),
            "Update v0.3.0 available…"
        );

        assert_eq!(UpdateStatus::default(), UpdateStatus::Idle);
        let up_to_date: UpdateStatus = CheckResult::UpToDate {
            current: "0.2.1".into(),
        }
        .into();
        assert_eq!(
            up_to_date,
            UpdateStatus::UpToDate {
                current: "0.2.1".into()
            }
        );

        let info = ReleaseInfo {
            version: "0.3.0".into(),
            tag: "v0.3.0".into(),
            release_url: "https://github.com/raph559/Taskless/releases/tag/v0.3.0".into(),
            installer_url: None,
            installer_size: None,
            summary: "Summary".into(),
        };
        assert_eq!(info.download_url(), info.release_url);
        let avail: UpdateStatus = CheckResult::Available(info.clone()).into();
        assert_eq!(avail, UpdateStatus::Available(info));

        let err: UpdateStatus = CheckResult::Error("timeout".into()).into();
        assert_eq!(err, UpdateStatus::Error("timeout".into()));
    }
}
