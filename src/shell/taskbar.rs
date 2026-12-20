//! Hiding and restoring the Windows taskbar.
//!
//! While Explorer's taskbars are hidden we reclaim their bottom strips.
//! Top bar reservations have to survive display changes in either mode.

use windows::Win32::Foundation::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

/// Explorer's taskbars, the main one first. Found by class:
/// `EnumWindows` leaves out a taskbar that Explorer has raised into one of
/// the shell's own z-order bands, where it can stay after sign-in. It was
/// then neither hidden nor were its strips given back.
pub fn windows() -> Vec<HWND> {
    let mut out = Vec::new();
    for class in [w!("Shell_TrayWnd"), w!("Shell_SecondaryTrayWnd")] {
        let mut after = None;
        while let Ok(h) = unsafe { FindWindowExW(None, after, class, None) } {
            if out.contains(&h) {
                break;
            }
            if is_explorer(h) {
                out.push(h);
            }
            after = Some(h);
        }
    }
    out
}

/// An Explorer taskbar window. Matched by owner as well as class: Taskless
/// itself creates a `Shell_TrayWnd` to host tray icons, and that one must
/// never be hidden, shown or asked for the auto-hide state in its place.
pub fn is_taskbar(hwnd: HWND) -> bool {
    let mut buf = [0u16; 64];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) } as usize;
    let class = String::from_utf16_lossy(&buf[..len]);
    (class == "Shell_TrayWnd" || class == "Shell_SecondaryTrayWnd") && is_explorer(hwnd)
}

/// Title of the `Shell_TrayWnd` that Taskless's tray host creates, so it
/// is never taken for Explorer's.
pub const TRAY_HOST_TITLE: &str = "Taskless Tray Host";

/// Whether a window belongs to the shell's process (Explorer), or, when
/// no shell runs (Explorer restarting), at least not to Taskless.
fn is_explorer(hwnd: HWND) -> bool {
    let mut title = [0u16; 64];
    let len = unsafe { GetWindowTextW(hwnd, &mut title) } as usize;
    if String::from_utf16_lossy(&title[..len]) == TRAY_HOST_TITLE {
        return false;
    }
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    let mut shell = 0;
    unsafe {
        let desktop = GetShellWindow();
        if !desktop.is_invalid() {
            GetWindowThreadProcessId(desktop, Some(&mut shell));
        }
    }
    if shell != 0 {
        pid == shell
    } else {
        pid != std::process::id()
    }
}

pub fn class_of(hwnd: HWND) -> String {
    let mut buf = [0u16; 64];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..len])
}

/// Explorer's main taskbar window (not one Taskless made with that class).
pub fn explorer_tray() -> Option<HWND> {
    primary()
}

fn primary() -> Option<HWND> {
    windows().into_iter().find(|&h| class_of(h) == "Shell_TrayWnd")
}

pub fn autohide() -> bool {
    let mut data = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        ..Default::default()
    };
    if let Some(h) = primary() {
        data.hWnd = h;
    }
    unsafe { SHAppBarMessage(ABM_GETSTATE, &mut data) as u32 & ABS_AUTOHIDE != 0 }
}

pub fn set_autohide(on: bool) {
    let Some(h) = primary() else { return };
    let mut data = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: h,
        lParam: LPARAM(if on {
            ABS_AUTOHIDE as isize
        } else {
            ABS_ALWAYSONTOP as isize
        }),
        ..Default::default()
    };
    unsafe {
        SHAppBarMessage(ABM_SETSTATE, &mut data);
    }
}

/// Hides every taskbar window (primary and secondary screens) without
/// touching the auto-hide setting.
pub fn hide_windows() {
    for h in windows() {
        unsafe {
            let _ = ShowWindow(h, SW_HIDE);
        }
    }
}

/// Hides the taskbar. Returns its auto-hide setting, to pass back to
/// [`restore`].
///
/// Disable auto-hide while the native taskbar is hidden. Otherwise
/// Chromium-based apps leave a 2 px reveal strip on maximized windows.
/// Use [`reclaim_work_areas`] to release the taskbar's reserved space.
pub fn hide() -> bool {
    let before = autohide();
    if before {
        set_autohide(false);
    }
    hide_windows();
    before
}

/// Shows the taskbar again, puts auto-hide back as it was, and makes
/// Explorer recompute the strips it reserves (undoing the reclaim).
pub fn restore(autohide_before: bool) {
    if autohide() != autohide_before {
        set_autohide(autohide_before);
    }
    for h in windows() {
        unsafe {
            let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
        }
    }
    // Re-applying the current state makes Explorer lay its taskbars out
    // and reserve their strips again.
    set_autohide(autohide());
}

/// Repairs missing top bar reservations and gives hidden taskbars' strips
/// back to windows. Returns how many screens' work areas changed.
///
/// The change is deliberately not broadcast: Explorer answers a broadcast
/// by reserving its strip again, which turns into a loop (measured: 42
/// rounds in 43 s). Silently, it held for a full test minute. Callers run
/// this again whenever Explorer broadcasts a work-area change of its own.
///
/// `docks` and `tops` are reserved strips, without any visual overlap.
pub fn reclaim_work_areas(
    monitors: &[crate::win::Monitor],
    docks: &[RECT],
    tops: &[RECT],
    hidden: bool,
) -> usize {
    let mut bars = Vec::new();
    if hidden {
        for hwnd in windows() {
            let mut r = RECT::default();
            if unsafe { GetWindowRect(hwnd, &mut r) }.is_ok() {
                bars.push(r);
            }
        }
    }
    let mut changed = 0;
    let mut refit = Vec::new();
    for m in monitors {
        let Some(mut work) = work_to_fit(m.rect, m.work, &bars, docks, tops) else {
            continue;
        };
        if work != m.work {
            if unsafe {
                SystemParametersInfoW(
                    SPI_SETWORKAREA,
                    0,
                    Some(&mut work as *mut RECT as _),
                    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
                )
            }
            .is_err()
            {
                continue;
            }
            changed += 1;
        }
        refit.push((m, work));
    }
    if !refit.is_empty() {
        refit_maximized(&refit);
    }
    changed
}

/// Without the broadcast, Windows does not resize the windows itself.
fn refit_maximized(areas: &[(&crate::win::Monitor, RECT)]) {
    use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
    use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromWindow};
    unsafe extern "system" fn each(hwnd: HWND, data: LPARAM) -> BOOL {
        unsafe { (*(data.0 as *mut Vec<HWND>)).push(hwnd) };
        TRUE
    }
    let mut all: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut all as *mut _ as isize));
    }
    for hwnd in all {
        unsafe {
            if !IsZoomed(hwnd).as_bool()
                || IsIconic(hwnd).as_bool()
                || !super::tracker::is_app_window(hwnd, std::process::id())
            {
                continue;
            }
            let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL);
            let Some(&(m, work)) = areas.iter().find(|(m, _)| m.handle == monitor) else {
                continue;
            };
            let mut window = RECT::default();
            let mut frame = RECT::default();
            if GetWindowRect(hwnd, &mut window).is_err()
                || DwmGetWindowAttribute(
                    hwnd,
                    DWMWA_EXTENDED_FRAME_BOUNDS,
                    &mut frame as *mut _ as _,
                    size_of::<RECT>() as u32,
                )
                .is_err()
            {
                continue;
            }
            let bottom_changed = work.bottom != m.work.bottom;
            let Some(target) = refit_target(m.rect, work, window, frame, bottom_changed) else {
                continue;
            };
            // A DPI change can move or restore the window while DWM is
            // answering. Don't apply geometry from two different states.
            let mut current = RECT::default();
            if GetWindowRect(hwnd, &mut current).is_err()
                || current != window
                || !IsZoomed(hwnd).as_bool()
                || IsIconic(hwnd).as_bool()
            {
                continue;
            }
            let _ = SetWindowPos(
                hwnd,
                None,
                target.left,
                target.top,
                target.right - target.left,
                target.bottom - target.top,
                SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_NOACTIVATE,
            );
        }
    }
}

fn valid(r: RECT) -> bool {
    r.right.checked_sub(r.left).is_some_and(|w| w > 0)
        && r.bottom.checked_sub(r.top).is_some_and(|h| h > 0)
}

fn contains(outer: RECT, inner: RECT) -> bool {
    valid(outer)
        && valid(inner)
        && outer.left <= inner.left
        && outer.top <= inner.top
        && outer.right >= inner.right
        && outer.bottom >= inner.bottom
}

fn refit_target(
    monitor: RECT,
    work: RECT,
    window: RECT,
    frame: RECT,
    bottom_changed: bool,
) -> Option<RECT> {
    if !contains(monitor, work)
        || !contains(window, frame)
        || (!bottom_changed && frame.top >= work.top)
    {
        return None;
    }
    // Same test as fills_monitor: a full-screen window's raw rectangle
    // matches the monitor, a maximized one's invisible borders extend
    // beyond it, even when the visible frame fills the monitor.
    if window.left.abs_diff(monitor.left) <= 1
        && window.top.abs_diff(monitor.top) <= 1
        && window.right.abs_diff(monitor.right) <= 1
        && window.bottom.abs_diff(monitor.bottom) <= 1
    {
        return None;
    }
    // Ignore stale bounds during a transition. Preserve the invisible
    // resize borders on each side, including on negative-coordinate screens.
    let edge = |raw: i32, visible: i32, dest: i32| {
        let border = raw.checked_sub(visible)?;
        if border.unsigned_abs() > 64 {
            return None;
        }
        dest.checked_add(border)
    };
    let target = RECT {
        left: edge(window.left, frame.left, work.left)?,
        top: edge(window.top, frame.top, work.top)?,
        right: edge(window.right, frame.right, work.right)?,
        bottom: edge(window.bottom, frame.bottom, work.bottom)?,
    };
    (valid(target) && target != window).then_some(target)
}

/// Which work area to fit maximized windows to, if any. Explorer can
/// restore rcWork after hot-plug without moving the windows that filled
/// the monitor in the meantime, so a reserved top is always checked.
fn work_to_fit(
    monitor: RECT,
    work: RECT,
    taskbars: &[RECT],
    docks: &[RECT],
    tops: &[RECT],
) -> Option<RECT> {
    if !contains(monitor, work) {
        return None;
    }
    // A monitor can disappear between the display notification and
    // the rebuild. Never apply a stale strip to a neighbouring screen.
    let here = |r: &RECT| contains(monitor, *r) && r.left <= work.left && r.right >= work.right;
    let top = tops
        .iter()
        .filter(|t| here(t) && t.top <= work.top && t.bottom < work.bottom)
        .map(|t| t.bottom)
        .max();
    let mut target = work;
    if let Some(top) = top {
        target.top = top.max(work.top);
    }
    // Only give back a known Explorer reservation, alone or with our
    // dock stacked above it. Another app bar may also reserve the bottom.
    if let Some(bar) = taskbars
        .iter()
        .find(|t| here(t) && t.bottom.abs_diff(monitor.bottom) <= 2)
    {
        let bottom = docks
            .iter()
            .filter(|d| here(d) && d.bottom == monitor.bottom)
            .map(|d| d.top)
            .min()
            .unwrap_or(monitor.bottom);
        let dock_height = monitor.bottom - bottom;
        if work.bottom == bar.top
            || bar.top.checked_sub(dock_height) == Some(work.bottom)
            || work.bottom > bottom
        {
            target.bottom = bottom;
        }
    }
    ((top.is_some() || target != work) && contains(monitor, target)).then_some(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(l: i32, t: i32, rt: i32, b: i32) -> RECT {
        RECT {
            left: l,
            top: t,
            right: rt,
            bottom: b,
        }
    }

    #[test]
    fn hidden_taskbar_strip_goes_back_to_windows() {
        let monitor = r(0, 0, 2560, 1440);
        let work = r(0, 38, 2560, 1380);
        let taskbar = r(0, 1380, 2560, 1440);
        assert_eq!(
            work_to_fit(monitor, work, &[taskbar], &[], &[]),
            Some(r(0, 38, 2560, 1440))
        );
    }

    #[test]
    fn a_reserving_dock_keeps_its_strip() {
        let monitor = r(0, 0, 2560, 1440);
        let taskbar = r(0, 1380, 2560, 1440);
        let docks = [r(0, 1358, 2560, 1440)];
        // Windows granted the dock the strip above its hidden taskbar's.
        let shell_work = r(0, 38, 2560, 1298);
        assert_eq!(
            work_to_fit(monitor, shell_work, &[taskbar], &docks, &[]),
            Some(r(0, 38, 2560, 1358))
        );
        // Settled: nothing more to do.
        assert_eq!(
            work_to_fit(monitor, r(0, 38, 2560, 1358), &[taskbar], &docks, &[]),
            None
        );
        // Given back too far (before the dock reserved): taken back.
        assert_eq!(
            work_to_fit(monitor, r(0, 38, 2560, 1440), &[taskbar], &docks, &[]),
            Some(r(0, 38, 2560, 1358))
        );
    }

    #[test]
    fn nothing_to_do_once_reclaimed_or_without_taskbar() {
        let monitor = r(0, 0, 2560, 1440);
        assert_eq!(
            work_to_fit(
                monitor,
                r(0, 38, 2560, 1440),
                &[r(0, 1380, 2560, 1440)],
                &[],
                &[]
            ),
            None
        );
        assert_eq!(
            work_to_fit(monitor, r(0, 0, 2560, 1380), &[], &[], &[]),
            None
        );
    }

    #[test]
    fn taskbars_on_other_screens_are_ignored() {
        let monitor = r(-1920, 270, 0, 1350);
        let work = r(-1920, 270, 0, 1302);
        assert_eq!(
            work_to_fit(
                monitor,
                work,
                &[r(0, 1380, 2560, 1440)],
                &[],
                &[r(0, 0, 2560, 38)]
            ),
            None
        );
        assert_eq!(
            work_to_fit(monitor, work, &[r(-1920, 1302, 0, 1350)], &[], &[]),
            Some(r(-1920, 270, 0, 1350))
        );
    }

    #[test]
    fn hotplug_repairs_a_lost_top_even_without_a_bottom_change() {
        let monitor = r(0, 0, 2560, 1440);
        let tops = [r(0, 0, 2560, 38)];
        let work = r(0, 38, 2560, 1440);
        let hidden = [r(0, 1380, 2560, 1440)];
        assert_eq!(
            work_to_fit(monitor, monitor, &hidden, &[], &tops),
            Some(work)
        );
        // Already reserved: check the windows without rewriting rcWork.
        assert_eq!(work_to_fit(monitor, work, &hidden, &[], &tops), Some(work));
        // With the native taskbar visible the bottom must stay reserved.
        let initial = r(0, 0, 2560, 1380);
        assert_eq!(
            work_to_fit(monitor, initial, &[], &[], &tops),
            Some(r(0, 38, 2560, 1380))
        );
        assert_eq!(
            work_to_fit(monitor, initial, &hidden, &[], &tops),
            Some(work)
        );
    }

    #[test]
    fn other_app_bars_keep_their_space_on_every_edge() {
        let monitor = r(-1920, 270, 0, 1350);
        let native = [r(-1920, 1302, 0, 1350)];
        let work = r(-1880, 310, -50, 1280);
        let tops = [r(-1920, 270, 0, 300)];
        assert_eq!(work_to_fit(monitor, work, &native, &[], &tops), Some(work));
        let shifted = [r(-1880, 310, -50, 340)];
        assert_eq!(
            work_to_fit(monitor, work, &native, &[], &shifted),
            Some(RECT { top: 340, ..work })
        );
        let docks = [r(-1920, 1285, 0, 1350)];
        assert_eq!(
            work_to_fit(monitor, work, &native, &docks, &tops),
            Some(work)
        );
    }

    #[test]
    fn refit_uses_visible_frame_and_preserves_resize_borders() {
        let monitor = r(0, 0, 2560, 1440);
        let work = r(0, 38, 2560, 1440);
        let before = r(-9, -9, 2569, 1449);
        let after = r(-9, 29, 2569, 1449);
        assert_eq!(
            refit_target(monitor, work, before, monitor, false),
            Some(after)
        );
        assert_eq!(refit_target(monitor, work, after, work, false), None);
        assert_eq!(refit_target(monitor, work, after, work, true), None);
        // A window already clear of the bar is left alone unless the
        // bottom strip was given back.
        let shorter = r(0, 38, 2560, 1380);
        assert_eq!(refit_target(monitor, work, shorter, shorter, false), None);
        assert_eq!(
            refit_target(monitor, work, shorter, shorter, true),
            Some(work)
        );
    }

    #[test]
    fn refit_ignores_frames_from_the_previous_monitor_or_dpi() {
        let screen = r(0, 0, 2560, 1440);
        let work = r(0, 38, 2560, 1440);
        let window = r(-9, -9, 2569, 1449);
        for stale in [r(-1920, 270, 0, 1350), r(0, 0, 2048, 1152)] {
            assert_eq!(refit_target(screen, work, window, stale, true), None);
        }
    }

    #[test]
    fn skip_full_screen_and_unusable_frames() {
        let monitor = r(-1920, 270, 0, 1350);
        let work = r(-1920, 300, 0, 1350);
        let window = r(-1928, 262, 8, 1358);
        assert_eq!(
            refit_target(monitor, work, window, monitor, false),
            Some(r(-1928, 292, 8, 1358))
        );
        assert_eq!(refit_target(monitor, work, monitor, monitor, true), None);
        assert_eq!(
            refit_target(monitor, work, window, RECT::default(), true),
            None
        );
        assert_eq!(
            refit_target(monitor, work, window, r(-20, 600, 0, 830), true),
            None
        );
        let extreme = r(i32::MIN, 0, i32::MAX, 1440);
        assert_eq!(refit_target(monitor, work, extreme, monitor, true), None);
        let edge = r(0, 0, i32::MAX, 1440);
        assert_eq!(
            refit_target(edge, edge, r(0, 0, 105, 100), r(0, 0, 100, 100), true),
            None
        );
    }
}
