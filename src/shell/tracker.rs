//! Keeps the list of app windows (the ones the Windows taskbar would show)
//! up to date from system events, without polling.

use super::apps::{self, Identity};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::BOOL;

#[derive(Clone, Debug, PartialEq)]
pub struct TrackedWindow {
    pub hwnd: HWND,
    pub identity: Identity,
    pub key: String,
    pub minimized: bool,
    /// Higher means activated more recently.
    pub last_active: u64,
    /// When the window's process started (FILETIME ticks), so running apps
    /// keep their launch order across Taskless restarts.
    pub started: u64,
}

pub struct Tracker {
    /// In order of appearance, so dock items keep a stable position.
    pub windows: Vec<TrackedWindow>,
    pub foreground: Option<HWND>,
    clock: u64,
    own_pid: u32,
    hooks: Vec<HWINEVENTHOOK>,
    /// Windows their app hid in the notification area once minimized (its
    /// "minimize to tray"): kept, minimized, until they show again.
    parked: Vec<HWND>,
}

/// Event ranges Taskless listens to. Location changes are deliberately left
/// out: they fire on every pixel a window moves.
const RANGES: &[(u32, u32)] = &[
    (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
    (EVENT_SYSTEM_MOVESIZESTART, EVENT_SYSTEM_MOVESIZEEND),
    (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
    (EVENT_OBJECT_CREATE, EVENT_OBJECT_HIDE),
    (EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_NAMECHANGE),
    (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
    // A menu opening (rare): a tray icon's menu is moved under the bar.
    (EVENT_SYSTEM_MENUPOPUPSTART, EVENT_SYSTEM_MENUPOPUPSTART),
];

impl Tracker {
    pub fn new() -> Self {
        let mut t = Self {
            windows: Vec::new(),
            foreground: None,
            clock: 0,
            own_pid: unsafe { GetCurrentProcessId() },
            hooks: Vec::new(),
            parked: Vec::new(),
        };
        t.rescan();
        t
    }

    /// Subscribes `callback` to window events. Events are delivered on this
    /// thread while it pumps messages.
    pub fn install_hooks(&mut self, callback: WINEVENTPROC) {
        for &(min, max) in RANGES {
            let hook = unsafe {
                SetWinEventHook(
                    min,
                    max,
                    None,
                    callback,
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                )
            };
            if !hook.is_invalid() {
                self.hooks.push(hook);
            }
        }
    }

    /// True if `hwnd` still exists and is still an app window.
    pub fn is_live(&self, hwnd: HWND) -> bool {
        is_app_window(hwnd, self.own_pid)
            || (self.parked.contains(&hwnd) && unsafe { IsWindow(Some(hwnd)) }.as_bool())
    }

    /// Keeps `window`, which its app just hid in the notification area once
    /// minimized, in the list as minimized.
    pub fn park(&mut self, window: HWND) {
        if let Some(w) = self.windows.iter_mut().find(|w| w.hwnd == window) {
            w.minimized = true;
            if !self.parked.contains(&window) {
                self.parked.push(window);
            }
        }
    }

    pub fn is_parked(&self, window: HWND) -> bool {
        self.parked.contains(&window)
    }

    /// Adds `window`, hidden in the notification area by its app before
    /// Taskless saw it go, as parked. True if it was added.
    pub fn add_parked(&mut self, window: HWND) -> bool {
        if self.windows.iter().any(|w| w.hwnd == window) {
            return false;
        }
        let mut w = track(window);
        if apps::is_shell_app(&w.key) {
            return false;
        }
        w.minimized = true;
        self.clock += 1;
        w.last_active = self.clock;
        self.windows.push(w);
        self.parked.push(window);
        true
    }

    /// Rebuilds the list from scratch. Returns true if anything changed.
    pub fn rescan(&mut self) -> bool {
        unsafe extern "system" fn each(hwnd: HWND, data: LPARAM) -> BOOL {
            unsafe { (*(data.0 as *mut Vec<HWND>)).push(hwnd) };
            TRUE
        }
        let mut all: Vec<HWND> = Vec::new();
        unsafe {
            let _ = EnumWindows(Some(each), LPARAM(&mut all as *mut _ as isize));
        }
        let before = self.windows.clone();
        self.parked.retain(|p| all.contains(p));
        let parked = self.parked.clone();
        self.windows.retain(|w| {
            all.contains(&w.hwnd)
                && (is_app_window(w.hwnd, self.own_pid) || parked.contains(&w.hwnd))
        });
        // EnumWindows walks the z-order top-down: the first is the most recent.
        let count = all.len() as u64;
        for (i, hwnd) in all.into_iter().enumerate() {
            if is_app_window(hwnd, self.own_pid) && !self.windows.iter().any(|w| w.hwnd == hwnd) {
                let mut w = track(hwnd);
                if apps::is_shell_app(&w.key) {
                    continue;
                }
                w.last_active = count - i as u64;
                self.windows.push(w);
            }
        }
        self.clock = self.clock.max(count + 1);
        let fg = unsafe { GetForegroundWindow() };
        self.set_foreground(fg);
        before != self.windows
    }

    /// Applies one system event. Returns true if the dock should refresh.
    pub fn on_event(&mut self, event: u32, hwnd: HWND, object: i32, child: i32) -> bool {
        if event == EVENT_SYSTEM_FOREGROUND {
            let changed = self.foreground != Some(hwnd);
            let added = self.add_if_eligible(hwnd);
            self.set_foreground(hwnd);
            return changed || added;
        }
        // Only whole-window events matter; skip carets, cursors, controls.
        if object != OBJID_WINDOW.0 || child != CHILDID_SELF as i32 {
            return false;
        }
        let tracked = self.windows.iter().any(|w| w.hwnd == hwnd);
        let changed = self.apply(event, hwnd);
        // Trace what happens to dock windows (not title changes, which are
        // constant), to diagnose windows that stay listed after closing.
        if tracked && event != EVENT_OBJECT_NAMECHANGE {
            crate::log!(
                "track: {} on {:?} ({}): visible={} cloaked={} -> {}",
                event_name(event),
                hwnd.0,
                class_name(hwnd),
                unsafe { IsWindowVisible(hwnd).as_bool() },
                is_cloaked(hwnd),
                if self.windows.iter().any(|w| w.hwnd == hwnd) {
                    "kept"
                } else {
                    "removed"
                }
            );
        }
        changed
    }

    fn apply(&mut self, event: u32, hwnd: HWND) -> bool {
        match event {
            EVENT_OBJECT_DESTROY => {
                self.parked.retain(|p| *p != hwnd);
                self.remove(hwnd)
            }
            EVENT_OBJECT_SHOW
            | EVENT_OBJECT_UNCLOAKED
            | EVENT_OBJECT_CREATE
            | EVENT_OBJECT_NAMECHANGE => {
                // Back from the notification area.
                if unsafe { IsWindowVisible(hwnd) }.as_bool() {
                    self.parked.retain(|p| *p != hwnd);
                }
                self.add_if_eligible(hwnd)
            }
            EVENT_OBJECT_HIDE | EVENT_OBJECT_CLOAKED => {
                if is_app_window(hwnd, self.own_pid) || self.parked.contains(&hwnd) {
                    false
                } else {
                    self.remove(hwnd)
                }
            }
            EVENT_SYSTEM_MINIMIZESTART | EVENT_SYSTEM_MINIMIZEEND => {
                let minimized = unsafe { IsIconic(hwnd).as_bool() };
                match self.windows.iter_mut().find(|w| w.hwnd == hwnd) {
                    Some(w) if w.minimized != minimized => {
                        w.minimized = minimized;
                        true
                    }
                    _ => false,
                }
            }
            _ => false,
        }
    }

    fn add_if_eligible(&mut self, hwnd: HWND) -> bool {
        if self.windows.iter().any(|w| w.hwnd == hwnd) || !is_app_window(hwnd, self.own_pid) {
            return false;
        }
        let mut w = track(hwnd);
        if apps::is_shell_app(&w.key) {
            return false;
        }
        self.clock += 1;
        w.last_active = self.clock;
        self.windows.push(w);
        true
    }

    fn remove(&mut self, hwnd: HWND) -> bool {
        let before = self.windows.len();
        self.windows.retain(|w| w.hwnd != hwnd);
        if self.foreground == Some(hwnd) {
            self.foreground = None;
        }
        before != self.windows.len()
    }

    fn set_foreground(&mut self, hwnd: HWND) {
        self.clock += 1;
        let clock = self.clock;
        match self.windows.iter_mut().find(|w| w.hwnd == hwnd) {
            Some(w) => {
                w.last_active = clock;
                w.minimized = false;
                self.foreground = Some(hwnd);
            }
            None => self.foreground = (!hwnd.is_invalid()).then_some(hwnd),
        }
    }
}

impl Drop for Tracker {
    fn drop(&mut self) {
        for h in self.hooks.drain(..) {
            unsafe {
                let _ = UnhookWinEvent(h);
            }
        }
    }
}

fn track(hwnd: HWND) -> TrackedWindow {
    let identity = apps::window_identity(hwnd);
    TrackedWindow {
        hwnd,
        key: identity.key(),
        identity,
        minimized: unsafe { IsIconic(hwnd).as_bool() },
        last_active: 0,
        started: process_start(hwnd),
    }
}

fn process_start(hwnd: HWND) -> u64 {
    use windows::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return u64::MAX;
        };
        let (mut created, mut exited, mut kernel, mut user) = Default::default();
        let ok = GetProcessTimes(h, &mut created, &mut exited, &mut kernel, &mut user).is_ok();
        let _ = CloseHandle(h);
        let windows::Win32::Foundation::FILETIME {
            dwLowDateTime: lo,
            dwHighDateTime: hi,
        } = created;
        if ok {
            ((hi as u64) << 32) | lo as u64
        } else {
            u64::MAX
        }
    }
}

fn event_name(event: u32) -> &'static str {
    match event {
        EVENT_OBJECT_CREATE => "create",
        EVENT_OBJECT_DESTROY => "destroy",
        EVENT_OBJECT_SHOW => "show",
        EVENT_OBJECT_HIDE => "hide",
        EVENT_OBJECT_CLOAKED => "cloaked",
        EVENT_OBJECT_UNCLOAKED => "uncloaked",
        EVENT_SYSTEM_MINIMIZESTART => "minimize",
        EVENT_SYSTEM_MINIMIZEEND => "restore",
        _ => "other",
    }
}

fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..len])
}

pub fn is_cloaked(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut _ as _,
            size_of::<u32>() as u32,
        )
        .is_ok()
            && cloaked != 0
    }
}

/// The rules the Windows taskbar uses to decide whether a window gets a button.
pub fn is_app_window(hwnd: HWND, own_pid: u32) -> bool {
    !is_cloaked(hwnd) && is_app_window_maybe_cloaked(hwnd, own_pid)
}

/// As `is_app_window`, cloaked or not (a window some apps show cloaked,
/// to uncloak once drawn).
pub fn is_app_window_maybe_cloaked(hwnd: HWND, own_pid: u32) -> bool {
    let visible = unsafe { IsWindowVisible(hwnd).as_bool() };
    visible && could_be_app_window(hwnd, own_pid)
}

/// As `is_app_window_maybe_cloaked`, shown or not yet: a window just
/// created that will be an app window once it shows.
pub fn could_be_app_window(hwnd: HWND, own_pid: u32) -> bool {
    unsafe {
        if hwnd.is_invalid() {
            return false;
        }
        // Only top-level windows: object events also fire for the child
        // windows inside apps (Explorer tabs, title bars, XAML hosts), which
        // must never count as app windows.
        let style = WINDOW_STYLE(GetWindowLongW(hwnd, GWL_STYLE) as u32);
        if style.contains(WS_CHILD) {
            return false;
        }
        let ex = WINDOW_EX_STYLE(GetWindowLongW(hwnd, GWL_EXSTYLE) as u32);
        let app_window = ex.contains(WS_EX_APPWINDOW);
        if !app_window {
            if ex.contains(WS_EX_TOOLWINDOW) || ex.contains(WS_EX_NOACTIVATE) {
                return false;
            }
            if GetWindow(hwnd, GW_OWNER).is_ok_and(|o| !o.is_invalid()) {
                return false;
            }
        }
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == own_pid {
            return false;
        }
        let mut buf = [0u16; 128];
        let len = GetClassNameW(hwnd, &mut buf) as usize;
        let class = String::from_utf16_lossy(&buf[..len]);
        !is_shell_class(&class)
    }
}

/// Windows that belong to the shell itself (desktop, taskbar, Start, Search,
/// flyouts) rather than to an app.
pub fn is_shell_class(class: &str) -> bool {
    matches!(
        class,
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            // A first-run preview can live beside the shell in a
            // separate process. It must not enter the dock or recents.
            | "TasklessWelcome"
            | "Windows.UI.Core.CoreWindow"
            | "XamlExplorerHostIslandWindow"
            | "ControlCenterWindow"
            | "TopLevelWindowForOverflowXamlIsland"
            | "NotifyIconOverflowWindow"
            | "Shell_InputSwitchTopLevelWindow"
            | "MultitaskingViewFrame"
            | "ForegroundStaging"
            | "ApplicationManager_ImmersiveShellWindow"
            | "EdgeUiInputTopWndClass"
    )
}
