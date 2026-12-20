//! The tray host: `taskless --tray-host <pipe> <parent pid> <icon px>`, a
//! small helper process that owns a `Shell_TrayWnd` placed before
//! Explorer's, so `Shell_NotifyIcon` and `SHAppBarMessage` reach it first
//! (see `tray.rs` for why it is a separate process).
//!
//! Every message is forwarded unchanged to Explorer's own window and
//! Explorer's answer returned, so Explorer keeps working and keeps every
//! icon (nothing is lost when Taskless stops). Icon calls are also read:
//! the helper keeps each icon's state, renders its image while the app
//! still waits on the call, and writes a snapshot to the pipe whenever an
//! icon actually changes. Some apps resend identical updates every second.
//!
//! It never waits on Taskless itself: the pipe is drained by a thread over
//! there. It quits when Taskless's process ends or the pipe breaks.

use crate::shell::taskbar::TRAY_HOST_TITLE;
use crate::tray::{self, Icon, Key, Update};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::FileSystem::WriteFile;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

/// Posted by Taskless when Explorer re-showed its taskbar: make sure this
/// window is still the one apps find.
pub const WM_RAISE: u32 = WM_APP + 1;
/// Sent by Taskless just before it forwards a click on an icon: where that
/// icon is on screen (wParam: left, top; lParam: right, bottom; 16 bits
/// each), for the app that asks right after.
pub const WM_ICON_RECT: u32 = WM_APP + 2;
/// Sent by Taskless when the tray icons move in the bar: their area, the
/// answer when no click just happened.
pub const WM_TRAY_AREA: u32 = WM_APP + 3;
/// `dwData` of `Shell_NotifyIconGetRect`'s question.
pub(super) const COPYDATA_ICON_RECT: usize = 3;

/// Packs a rectangle's corners for `WM_ICON_RECT` / `WM_TRAY_AREA`.
pub fn pack(r: RECT) -> (WPARAM, LPARAM) {
    let corner = |x: i32, y: i32| (x as i16 as u16 as u32) | ((y as i16 as u16 as u32) << 16);
    (
        WPARAM(corner(r.left, r.top) as usize),
        LPARAM(corner(r.right, r.bottom) as i32 as isize),
    )
}

fn unpack(wp: WPARAM, lp: LPARAM) -> RECT {
    let x = |v: usize| (v & 0xFFFF) as u16 as i16 as i32;
    let y = |v: usize| ((v >> 16) & 0xFFFF) as u16 as i16 as i32;
    RECT {
        left: x(wp.0),
        top: y(wp.0),
        right: x(lp.0 as usize),
        bottom: y(lp.0 as usize),
    }
}

#[derive(Default)]
struct Host {
    pipe: isize,
    explorer: isize,
    window: isize,
    taskbar_created: u32,
    icon_px: u32,
    icons: HashMap<Key, Icon>,
    sent: HashMap<Key, u64>,
    /// The icon last clicked and when, then the tray area in the bar.
    clicked: Option<(RECT, std::time::Instant)>,
    area: RECT,
    /// The `TrayNotifyWnd` child.
    notify: isize,
    received: u64,
    updates: u64,
    repeats: u64,
    /// Times Explorer's window had gone back in front of this one.
    retakes: u64,
    /// Explorer's taskbar currently sits in a higher shell band above this
    /// window; broadcast `TaskbarCreated` once first place is reclaimed.
    displaced: bool,
    /// Bounded one-shot retries already armed for the current displacement.
    retries: usize,
    /// Each window's taskbar progress: state and value.
    progress: HashMap<u32, (u32, u32)>,
    /// What was last sent per window: progress (state, value in steps of
    /// 1/200) and a hash of the overlay icon.
    progress_sent: HashMap<u32, (u32, u32)>,
    overlay_sent: HashMap<u32, u64>,
}

/// Bounded one-shot retry while Explorer's taskbar sits in a higher shell band.
const TIMER_RETRY: usize = 1;
const RETRY_MS: [u32; 3] = [1500, 3500, 7000];

/// Result of trying to put the tray host ahead of Explorer's `Shell_TrayWnd`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Raise {
    /// Already first and still first.
    Kept,
    /// Was behind Explorer (now or since an earlier blocked attempt) and is
    /// first again.
    Reclaimed,
    /// Still behind Explorer (e.g. Explorer is in a shell z-order band).
    Blocked,
}

fn raise_outcome(was_displaced: bool, was_first: bool, is_first: bool) -> Raise {
    if !is_first {
        Raise::Blocked
    } else if was_displaced || !was_first {
        Raise::Reclaimed
    } else {
        Raise::Kept
    }
}

/// Returns the next one-shot retry delay when blocked, or `None` once the
/// bounded schedule is exhausted (later WinEvents still trigger `WM_RAISE`).
fn next_retry_ms(retries: usize) -> Option<u32> {
    RETRY_MS.get(retries).copied()
}

/// Reads a window's z-order band (`GetWindowBand`, undocumented user32 API)
/// for diagnostics when `FindWindow` still returns Explorer's taskbar.
fn window_band(hwnd: HWND) -> Option<u32> {
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    type GetWindowBandFn = unsafe extern "system" fn(HWND, *mut u32) -> BOOL;
    unsafe {
        let user32 = GetModuleHandleW(w!("user32.dll")).ok()?;
        let sym = GetProcAddress(user32, s!("GetWindowBand"))?;
        let f: GetWindowBandFn = std::mem::transmute(sym);
        let mut band = 0u32;
        f(hwnd, &mut band).as_bool().then_some(band)
    }
}

/// What the taskbar list (`ITaskbarList3`) sends the taskband, found
/// with `examples/overlay_test.rs`: wParam is the app's window.
const TASKBAND_PROGRESS_VALUE: u32 = WM_USER + 64;
const TASKBAND_PROGRESS_STATE: u32 = WM_USER + 65;
const TASKBAND_OVERLAY: u32 = WM_USER + 79;
const TASKBAND_OVERLAY_TIP: u32 = WM_USER + 85;
/// Overlay icons are drawn at this size for the dock.
const OVERLAY_PX: u32 = 32;

thread_local! {
    static HOST: RefCell<Host> = RefCell::new(Host::default());
    /// Set while this process broadcasts "TaskbarCreated", which it also
    /// receives.
    static BROADCASTING: Cell<bool> = const { Cell::new(false) };
}

/// Runs the helper; returns the process exit code.
pub fn run(pipe: isize, parent: u32, icon_px: u32) -> i32 {
    unsafe {
        // Icon positions are answered in physical pixels, as Taskless
        // sends them.
        let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
        let _single = CreateMutexW(None, true, w!("Local\\Taskless.TrayHost"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            crate::log!("tray host: another one is running, leaving");
            return 1;
        }
        let Ok(parent) = OpenProcess(PROCESS_SYNCHRONIZE, false, parent) else {
            return 1;
        };
        let Some(explorer) = explorer_tray() else {
            crate::log!("tray host: no Explorer taskbar to forward to, leaving");
            return 1;
        };
        let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
        HOST.with(|h| {
            let mut h = h.borrow_mut();
            h.pipe = pipe;
            h.explorer = explorer.0 as isize;
            h.taskbar_created = taskbar_created;
            h.icon_px = icon_px.clamp(16, 64);
        });
        let Ok(instance) = GetModuleHandleW(None) else {
            return 1;
        };
        let class = WNDCLASSW {
            lpfnWndProc: Some(proc_),
            hInstance: instance.into(),
            lpszClassName: w!("Shell_TrayWnd"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let title: Vec<u16> = TRAY_HOST_TITLE.encode_utf16().chain(Some(0)).collect();
        let Ok(window) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            w!("Shell_TrayWnd"),
            PCWSTR(title.as_ptr()),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        ) else {
            return 1;
        };
        HOST.with(|h| h.borrow_mut().window = window.0 as isize);
        // The taskbar list (overlay icons, progress, thumbnail buttons...)
        // finds the taskband through this property of the first
        // Shell_TrayWnd; without it, ITaskbarList::HrInit failed with
        // E_NOTIMPL in every app. A window of its own receives all of it
        // (its message numbers overlap the tray window's) and passes it on
        // to Explorer's taskband, keeping overlays and progress.
        let band_class = WNDCLASSW {
            lpfnWndProc: Some(taskband_proc),
            hInstance: instance.into(),
            lpszClassName: w!("TasklessTaskband"),
            ..Default::default()
        };
        RegisterClassW(&band_class);
        if let Ok(band) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("TasklessTaskband"),
            w!(""),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        ) {
            let _ = SetPropW(window, w!("TaskbandHWND"), Some(HANDLE(band.0)));
        }
        // Apps that look for the notification area by window find it here
        // (sized and placed when Taskless sends the tray area).
        let notify_class: Vec<u16> = "TrayNotifyWnd\0".encode_utf16().collect();
        let child_class = WNDCLASSW {
            lpfnWndProc: Some(plain_proc),
            hInstance: instance.into(),
            lpszClassName: PCWSTR(notify_class.as_ptr()),
            ..Default::default()
        };
        RegisterClassW(&child_class);
        if let Ok(notify) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(notify_class.as_ptr()),
            w!(""),
            WS_CHILD,
            0,
            0,
            0,
            0,
            Some(window),
            None,
            Some(instance.into()),
            None,
        ) {
            HOST.with(|h| h.borrow_mut().notify = notify.0 as isize);
        }
        match raise(window) {
            Raise::Blocked => schedule_retry(window),
            Raise::Kept | Raise::Reclaimed => {
                // Running apps add their icons again on this, now to this window.
                broadcast(taskbar_created);
            }
        }
        crate::log!("tray host: running, forwarding to Explorer's taskbar {explorer:?}");

        let mut msg = MSG::default();
        'run: loop {
            let woke = MsgWaitForMultipleObjects(Some(&[parent]), false, INFINITE, QS_ALLINPUT);
            if woke == WAIT_OBJECT_0 {
                crate::log!("tray host: Taskless ended");
                break;
            }
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    break 'run;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        let _ = DestroyWindow(window);
        HOST.with(|h| {
            let h = h.borrow();
            crate::log!(
                "tray host: stopped; {} icon calls, {} updates sent, {} repeats skipped, \
                 place taken back {} times",
                h.received,
                h.updates,
                h.repeats,
                h.retakes
            );
        });
        let _ = CloseHandle(parent);
    }
    0
}

/// Explorer's own `Shell_TrayWnd`: owned by the shell's process, and never
/// this helper's window.
fn explorer_tray() -> Option<HWND> {
    unsafe {
        let mut shell = 0;
        let desktop = GetShellWindow();
        if !desktop.is_invalid() {
            GetWindowThreadProcessId(desktop, Some(&mut shell));
        }
        let mut after = None;
        loop {
            let h = FindWindowExW(None, after, w!("Shell_TrayWnd"), None).ok()?;
            let mut pid = 0;
            GetWindowThreadProcessId(h, Some(&mut pid));
            let mine = pid == GetCurrentProcessId();
            if !mine && (shell == 0 || pid == shell) {
                return Some(h);
            }
            after = Some(h);
        }
    }
}

/// Puts this window first among topmost windows, where `FindWindow` looks
/// first. Only returns `Raise::Reclaimed` when first place is actually held
/// again, so `TaskbarCreated` is never broadcast while Explorer is still first.
fn raise(window: HWND) -> Raise {
    let was_first = unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }.unwrap_or_default() == window;
    unsafe {
        let _ = SetWindowPos(
            window,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
    let found = unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }.unwrap_or_default();
    let is_first = found == window;
    let was_displaced = HOST.with(|h| h.borrow().displaced);
    let outcome = raise_outcome(was_displaced, was_first, is_first);
    match outcome {
        Raise::Blocked => {
            HOST.with(|h| h.borrow_mut().displaced = true);
            if !was_displaced {
                match window_band(found) {
                    Some(band) => crate::log!(
                        "tray host: FindWindow still returns {found:?} (band {band}), waiting to reclaim"
                    ),
                    None => crate::log!(
                        "tray host: FindWindow still returns {found:?}, waiting to reclaim"
                    ),
                }
            }
        }
        Raise::Reclaimed => {
            HOST.with(|h| {
                let mut h = h.borrow_mut();
                h.displaced = false;
                h.retries = 0;
            });
            unsafe {
                let _ = KillTimer(Some(window), TIMER_RETRY);
            }
            if was_displaced {
                crate::log!("tray host: reclaimed first place from Explorer's taskbar");
            }
        }
        Raise::Kept => {
            unsafe {
                let _ = KillTimer(Some(window), TIMER_RETRY);
            }
        }
    }
    outcome
}

fn schedule_retry(window: HWND) {
    let delay = HOST.with(|h| {
        let mut h = h.borrow_mut();
        let delay = next_retry_ms(h.retries);
        if delay.is_some() {
            h.retries += 1;
        }
        delay
    });
    if let Some(ms) = delay {
        unsafe {
            SetTimer(Some(window), TIMER_RETRY, ms, None);
        }
    }
}

fn broadcast(message: u32) {
    BROADCASTING.with(|b| b.set(true));
    unsafe {
        let _ = SendNotifyMessageW(HWND_BROADCAST, message, WPARAM(0), LPARAM(0));
    }
    BROADCASTING.with(|b| b.set(false));
}

/// Explorer's window, found again if it went away (Explorer restarted).
fn explorer() -> HWND {
    let current = HOST.with(|h| HWND(h.borrow().explorer as _));
    if unsafe { IsWindow(Some(current)) }.as_bool() {
        return current;
    }
    let found = explorer_tray().unwrap_or_default();
    HOST.with(|h| h.borrow_mut().explorer = found.0 as isize);
    found
}

/// Sends a taskbar list message on to Explorer's taskband.
fn forward_taskband(msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let tray = explorer();
    let band = unsafe { GetPropW(tray, w!("TaskbandHWND")) };
    if band.is_invalid() {
        return LRESULT(0);
    }
    let mut result = 0usize;
    unsafe {
        SendMessageTimeoutW(
            HWND(band.0),
            msg,
            wp,
            lp,
            SMTO_ABORTIFHUNG,
            2000,
            Some(&mut result),
        );
    }
    LRESULT(result as isize)
}

/// An app set its window's overlay icon or progress: tell Taskless. The
/// overlay icon is drawn now, while the app still waits on the call.
fn on_taskband(msg: u32, window: u32, lp: isize) {
    let update = match msg {
        TASKBAND_OVERLAY => {
            let (size, pixels) = if lp == 0 {
                (0, Vec::new())
            } else {
                render_icon(HICON(lp as _), OVERLAY_PX).unwrap_or((0, Vec::new()))
            };
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            pixels.hash(&mut hasher);
            let hash = hasher.finish();
            let same = HOST.with(|h| h.borrow_mut().overlay_sent.insert(window, hash)) == Some(hash);
            if same {
                return;
            }
            Update::Overlay {
                window,
                size,
                pixels,
            }
        }
        // The overlay's accessible text: not shown (and not a global atom
        // as first guessed: reading it as one gave garbage).
        TASKBAND_OVERLAY_TIP => return,
        _ => {
            let (state, value) = HOST.with(|h| {
                let mut h = h.borrow_mut();
                let entry = h.progress.entry(window).or_insert((2, 0));
                if msg == TASKBAND_PROGRESS_STATE {
                    entry.0 = lp as u32;
                } else {
                    entry.1 = (lp as u32).min(65535);
                }
                *entry
            });
            if state == 0 {
                HOST.with(|h| h.borrow_mut().progress.remove(&window));
            }
            // Apps report progress often; the dock's bar needs 1/200 steps.
            let step = (state, value * 200 / 65535);
            let same =
                HOST.with(|h| h.borrow_mut().progress_sent.insert(window, step)) == Some(step);
            if same {
                return;
            }
            Update::Progress {
                window,
                state,
                value,
            }
        }
    };
    if !write_frame(&tray::encode(&update)) {
        unsafe { PostQuitMessage(0) };
    }
}

fn forward(msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let target = explorer();
    if target.is_invalid() {
        return LRESULT(0);
    }
    let mut result = 0usize;
    unsafe {
        SendMessageTimeoutW(
            target,
            msg,
            wp,
            lp,
            SMTO_ABORTIFHUNG,
            2000,
            Some(&mut result),
        );
    }
    LRESULT(result as isize)
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let taskbar_created = HOST.with(|h| h.borrow().taskbar_created);
    match msg {
        WM_COPYDATA
            if unsafe { (*(lp.0 as *const COPYDATASTRUCT)).dwData } == COPYDATA_ICON_RECT =>
        {
            icon_rect_answer(lp)
        }
        WM_ICON_RECT => {
            let r = unpack(wp, lp);
            crate::log!("tray host: clicked icon at {r:?}");
            HOST.with(|h| h.borrow_mut().clicked = Some((r, std::time::Instant::now())));
            LRESULT(1)
        }
        WM_TRAY_AREA => {
            let area = unpack(wp, lp);
            HOST.with(|h| h.borrow_mut().area = area);
            place_window(hwnd, area);
            LRESULT(1)
        }
        WM_COPYDATA => {
            // Explorer first: its answer says whether the call made sense
            // (a change to an icon nobody has is refused). The app still
            // waits on this call, so its icon is still valid after.
            let answer = forward(msg, wp, lp);
            let cds = unsafe { &*(lp.0 as *const COPYDATASTRUCT) };
            if cds.dwData > 1 {
                crate::log!(
                    "tray host: copy data {} ({} bytes) forwarded, Explorer answered {}",
                    cds.dwData,
                    cds.cbData,
                    answer.0
                );
            }
            if cds.dwData == tray::COPYDATA_NOTIFY && !cds.lpData.is_null() {
                let data = unsafe {
                    std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize)
                };
                if let Some(n) = tray::parse_notify(data) {
                    on_notify(&n, answer.0 != 0);
                }
            }
            answer
        }
        m if m == taskbar_created && taskbar_created != 0 => {
            if !BROADCASTING.with(|b| b.get()) {
                // Explorer restarted: its new taskbar may now be found
                // first. Take the place back, and ask apps again.
                crate::log!("tray host: Explorer restarted");
                HOST.with(|h| {
                    let mut h = h.borrow_mut();
                    h.explorer = 0;
                    h.retries = 0;
                });
                let _ = explorer();
                if raise(hwnd) == Raise::Blocked {
                    schedule_retry(hwnd);
                } else {
                    broadcast(taskbar_created);
                }
            }
            LRESULT(0)
        }
        WM_RAISE => {
            HOST.with(|h| h.borrow_mut().retries = 0);
            match raise(hwnd) {
                Raise::Reclaimed => {
                    // Calls made while Explorer's window was first went to it
                    // alone: ask apps for their icons again to catch up.
                    HOST.with(|h| h.borrow_mut().retakes += 1);
                    broadcast(taskbar_created);
                }
                Raise::Blocked => schedule_retry(hwnd),
                Raise::Kept => {}
            }
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_RETRY => {
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_RETRY);
            }
            match raise(hwnd) {
                Raise::Reclaimed => {
                    HOST.with(|h| h.borrow_mut().retakes += 1);
                    broadcast(taskbar_created);
                }
                Raise::Blocked => schedule_retry(hwnd),
                Raise::Kept => {}
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = unsafe { DestroyWindow(hwnd) };
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        m if m >= WM_USER => {
            // What else reaches the taskbar's window: the first few of
            // each message, then counted.
            let n = SEEN.with(|seen| {
                let mut seen = seen.borrow_mut();
                let n = seen.entry(m).or_insert(0u32);
                *n += 1;
                *n
            });
            let answer = forward(msg, wp, lp);
            if n <= 3 {
                crate::log!(
                    "tray host: message {m:#x} (WM_USER+{}) wp {:#x} lp {:#x}, Explorer answered {:#x}",
                    m - WM_USER,
                    wp.0,
                    lp.0,
                    answer.0
                );
            }
            answer
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

thread_local! {
    /// Times each other message reached the host (see `proc_`).
    static SEEN: std::cell::RefCell<std::collections::HashMap<u32, u32>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

/// The taskband stand-in: everything goes on to Explorer's taskband (so
/// its taskbar is as it was if Taskless stops); overlays and progress
/// are also sent to Taskless.
unsafe extern "system" fn taskband_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
    if msg < WM_USER && msg != WM_COPYDATA {
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    }
    let answer = forward_taskband(msg, wp, lp);
    if matches!(
        msg,
        TASKBAND_PROGRESS_VALUE | TASKBAND_PROGRESS_STATE | TASKBAND_OVERLAY | TASKBAND_OVERLAY_TIP
    ) {
        on_taskband(msg, wp.0 as u32, lp.0);
    }
    answer
}

unsafe extern "system" fn plain_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

/// Give the hidden window and its `TrayNotifyWnd` child the bounds of
/// the top bar and tray area. Apps use these bounds to position menus.
/// Zero bounds would place menus in the top-left corner of the screen.
fn place_window(window: HWND, area: RECT) {
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect,
    };
    unsafe {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let monitor = MonitorFromRect(&area, MONITOR_DEFAULTTONEAREST);
        let _ = GetMonitorInfoW(monitor, &mut info);
        let screen = info.rcMonitor;
        let bar = RECT {
            left: screen.left,
            top: screen.top,
            right: screen.right,
            bottom: area.bottom.max(screen.top + 1),
        };
        let flags = SWP_NOZORDER | SWP_NOACTIVATE;
        let _ = SetWindowPos(
            window,
            None,
            bar.left,
            bar.top,
            bar.right - bar.left,
            bar.bottom - bar.top,
            flags,
        );
        let notify = HWND(HOST.with(|h| h.borrow().notify) as _);
        if !notify.is_invalid() {
            let _ = SetWindowPos(
                notify,
                None,
                area.left - bar.left,
                area.top - bar.top,
                area.right - area.left,
                area.bottom - area.top,
                flags,
            );
        }
    }
}

/// Answer `Shell_NotifyIconGetRect` using the most recently clicked icon
/// for a few seconds, then the tray area. Explorer's hidden tray cannot
/// provide useful coordinates. The two calls return the top-left corner
/// (dwMessage 1) and size (dwMessage 2), each packed as `x | y << 16`.
/// See `examples/icon_rect.rs` for the round-trip check.
fn icon_rect_answer(lp: LPARAM) -> LRESULT {
    let cds = unsafe { &*(lp.0 as *const COPYDATASTRUCT) };
    let data = unsafe { std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize) };
    let message = data
        .get(4..8)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .unwrap_or(0);
    let r = HOST.with(|h| {
        let h = h.borrow();
        match h.clicked {
            Some((r, at)) if at.elapsed() < std::time::Duration::from_secs(5) => r,
            _ => h.area,
        }
    });
    let corner = |x: i32, y: i32| (x as i16 as u16 as u32) | ((y as i16 as u16 as u32) << 16);
    let value = match message {
        1 => corner(r.left, r.top),
        // The second call wants the size, not the far corner (measured:
        // answering the corner gave apps a rectangle 4491 px wide).
        2 => corner(r.right - r.left, r.bottom - r.top),
        _ => 0,
    };
    let head: Vec<String> = data.iter().take(48).map(|b| format!("{b:02x}")).collect();
    crate::log!(
        "tray host: icon position asked ({} bytes: {}), message {message}, answered {:?}",
        data.len(),
        head.join(""),
        r
    );
    LRESULT(value as i32 as isize)
}

/// Keeps the icon's state, and writes it to the pipe if it changed.
/// `accepted`: Explorer's answer. A refused add is still kept (Explorer
/// already had the icon: an app adding it again after "TaskbarCreated"),
/// but a refused change to an icon unknown here is not (Remote Desktop
/// kept changing an icon that no longer existed).
fn on_notify(n: &tray::Notify, accepted: bool) {
    let key = n.key();
    HOST.with(|h| h.borrow_mut().received += 1);
    let known = HOST.with(|h| h.borrow().icons.contains_key(&key));
    if n.message == tray::NIM_MODIFY && !accepted && !known {
        return;
    }
    let update = match n.message {
        tray::NIM_DELETE => {
            let existed = HOST.with(|h| {
                let mut h = h.borrow_mut();
                h.sent.remove(&key);
                h.icons.remove(&key).is_some()
            });
            if !existed {
                return;
            }
            Update::Remove(key)
        }
        tray::NIM_ADD | tray::NIM_MODIFY | tray::NIM_SETVERSION => {
            let px = HOST.with(|h| h.borrow().icon_px);
            // The image, drawn now: the app may destroy its icon once the
            // call returns.
            let pixels = if n.has_icon() {
                render_icon(HICON(n.icon as usize as _), px)
            } else {
                None
            };
            let icon = HOST.with(|h| {
                let mut h = h.borrow_mut();
                let icon = h.icons.entry(key).or_default();
                icon.apply(n, pixels);
                icon.clone()
            });
            Update::Upsert(icon)
        }
        _ => return,
    };
    let bytes = tray::encode(&update);
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut hasher);
    let hash = hasher.finish();
    let repeat = HOST.with(|h| {
        let mut h = h.borrow_mut();
        if matches!(update, Update::Upsert(_)) && h.sent.get(&key) == Some(&hash) {
            h.repeats += 1;
            true
        } else {
            h.sent.insert(key, hash);
            h.updates += 1;
            false
        }
    });
    if !repeat && !write_frame(&bytes) {
        // Taskless is gone.
        unsafe { PostQuitMessage(0) };
    }
}

fn write_frame(bytes: &[u8]) -> bool {
    let pipe = HANDLE(HOST.with(|h| h.borrow().pipe) as _);
    let mut frame = (bytes.len() as u32).to_le_bytes().to_vec();
    frame.extend_from_slice(bytes);
    let mut written = 0;
    unsafe { WriteFile(pipe, Some(&frame), Some(&mut written), None) }.is_ok()
        && written as usize == frame.len()
}

/// Draws an icon into premultiplied BGRA pixels, `size` square. Icons
/// without an alpha channel get theirs from the mask.
fn render_icon(icon: HICON, size: u32) -> Option<(u32, Vec<u8>)> {
    let draw = |flags: DI_FLAGS| -> Option<Vec<u8>> {
        unsafe {
            let screen = GetDC(None);
            let dc = CreateCompatibleDC(Some(screen));
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: size as i32,
                    biHeight: -(size as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let out = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
                .ok()
                .and_then(|dib| {
                    let old = SelectObject(dc, HGDIOBJ(dib.0));
                    let drawn = DrawIconEx(
                        dc,
                        0,
                        0,
                        icon,
                        size as i32,
                        size as i32,
                        0,
                        None,
                        flags,
                    )
                    .is_ok();
                    let px = std::slice::from_raw_parts(
                        bits as *const u8,
                        (size * size * 4) as usize,
                    )
                    .to_vec();
                    SelectObject(dc, old);
                    let _ = DeleteObject(HGDIOBJ(dib.0));
                    drawn.then_some(px)
                });
            let _ = DeleteDC(dc);
            ReleaseDC(None, screen);
            out
        }
    };
    let mut px = draw(DI_NORMAL)?;
    let chunks = px.as_chunks_mut::<4>().0;
    if chunks.iter().all(|p| p[3] == 0) && chunks.iter().any(|p| p[0] | p[1] | p[2] != 0) {
        // No alpha: opaque where the mask is black.
        let mask = draw(DI_MASK)?;
        for (p, m) in chunks.iter_mut().zip(mask.as_chunks::<4>().0) {
            if m[0] | m[1] | m[2] == 0 {
                p[3] = 255;
            } else {
                *p = [0; 4];
            }
        }
    }
    Some((size, px))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rects_survive_packing() {
        // The second screen sits left of the primary: negative x.
        for r in [
            RECT { left: 2190, top: 0, right: 2215, bottom: 38 },
            RECT { left: -1900, top: 280, right: -1870, bottom: 310 },
        ] {
            let (wp, lp) = pack(r);
            assert_eq!(unpack(wp, lp), r);
        }
    }

    #[test]
    fn raise_waits_while_blocked_and_reclaims_once_first_again() {
        // Healthy: already first and still first -> no broadcast.
        assert_eq!(raise_outcome(false, true, true), Raise::Kept);
        // Explorer moved to band 6: blocked, do not claim reclaim yet.
        assert_eq!(raise_outcome(false, false, false), Raise::Blocked);
        assert_eq!(raise_outcome(true, false, false), Raise::Blocked);
        // Explorer drops back to band 1: even if `was_first` became true
        // before `SetWindowPos`, `was_displaced` still triggers reclaim.
        assert_eq!(raise_outcome(true, true, true), Raise::Reclaimed);
        assert_eq!(raise_outcome(true, false, true), Raise::Reclaimed);
        assert_eq!(raise_outcome(false, false, true), Raise::Reclaimed);
        // Bounded retry schedule stops after three checks.
        assert_eq!(next_retry_ms(0), Some(1500));
        assert_eq!(next_retry_ms(1), Some(3500));
        assert_eq!(next_retry_ms(2), Some(7000));
        assert_eq!(next_retry_ms(3), None);
    }
}
