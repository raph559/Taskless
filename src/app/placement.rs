//! Move a live window between work areas without showing or activating it.
//! The caller defers minimized windows until their restore event.

use super::{apps, fills_monitor, win, window_rects};
use std::ops::Range;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{HMONITOR, MONITOR_DEFAULTTONULL, MonitorFromWindow};
use windows::Win32::UI::HiDpi::GetSystemMetricsForDpi;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Window {
    hwnd: HWND,
    pid: u32,
    thread: u32,
    maximized: bool,
    tool: bool,
}

impl Window {
    fn eligible(hwnd: HWND) -> Option<(Self, HMONITOR)> {
        let mut pid = 0;
        unsafe {
            let thread = GetWindowThreadProcessId(hwnd, Some(&mut pid));
            let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL);
            if thread == 0
                || monitor.is_invalid()
                || IsIconic(hwnd).as_bool()
                || IsHungAppWindow(hwnd).as_bool()
                || !crate::shell::tracker::is_app_window(hwnd, std::process::id())
                || fills_monitor(hwnd, monitor)
                || apps::process_elevated(pid) != Some(false)
            {
                return None;
            }
            Some((
                Self {
                    hwnd,
                    pid,
                    thread,
                    maximized: IsZoomed(hwnd).as_bool(),
                    tool: GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0,
                },
                monitor,
            ))
        }
    }

    fn zoomed_placement(&self) -> Option<WINDOWPLACEMENT> {
        if !self.maximized {
            return None;
        }
        let mut p = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        unsafe { GetWindowPlacement(self.hwnd, &mut p).ok()? };
        (p.showCmd == SW_SHOWMAXIMIZED.0 as u32).then_some(p)
    }
}

// Normal app windows report rcNormalPosition in workspace coordinates.
// Each display retains its virtual origin but loses its own left/top strips.
// Tool windows use screen coordinates even in WINDOWPLACEMENT.
fn placement_area(m: &win::Monitor, tool: bool) -> RECT {
    if tool {
        return m.work;
    }
    let (width, height) = win::rect_wh(&m.work);
    RECT {
        left: m.rect.left,
        top: m.rect.top,
        right: m.rect.left + width,
        bottom: m.rect.top + height,
    }
}

#[derive(Clone, Debug)]
struct Restore {
    area: RECT,
    normal: RECT,
}

impl Restore {
    fn new(area: RECT, normal: RECT) -> Option<Self> {
        // A maximized window may still have restore bounds on a different
        // display. Never interpret those in this display's coordinates.
        if !valid(normal) {
            return None;
        }
        let (width, height) = win::rect_wh(&normal);
        ((area.left..area.right).contains(&(normal.left + width / 2))
            && (area.top..area.bottom).contains(&(normal.top + height / 2)))
        .then_some(Self { area, normal })
    }

    fn update(&self, live: &mut WINDOWPLACEMENT, area: RECT, ratio: f64) {
        live.flags |= WPF_ASYNCWINDOWPLACEMENT;
        // Let Windows choose the maximized origin on the new display.
        live.ptMaxPosition = POINT { x: -1, y: -1 };
        live.rcNormalPosition = remap(self.area, self.normal, area, ratio);
    }
}

#[derive(Clone, Debug)]
pub(super) struct Snapshot {
    window: Window,
    work: RECT,
    scale: f32,
    // Both are in physical screen pixels. DWM's visible frame omits the
    // invisible resize borders that SetWindowPos needs in its rectangle.
    frame: RECT,
    outer: RECT,
    // Keep the original bounds through a disconnect. Windows may rewrite
    // rcNormalPosition while the window is on its fallback display.
    restore: Option<Restore>,
}

impl Snapshot {
    pub(super) fn capture(hwnd: HWND, source: &win::Monitor) -> Option<Self> {
        let (window, monitor) = Window::eligible(hwnd)?;
        if source.handle != monitor || !usable(source) {
            return None;
        }
        let (outer, frame) = window_rects(hwnd)?;
        if !consistent(outer, frame) {
            return None;
        }
        let restore = window
            .zoomed_placement()
            .and_then(|p| Restore::new(placement_area(source, window.tool), p.rcNormalPosition));
        Some(Self {
            window,
            work: source.work,
            scale: source.scale,
            frame,
            outer,
            restore,
        })
    }

    pub(super) fn same_window_state(&self, other: &Self) -> bool {
        self.window == other.window
    }

    /// Allow a couple of pixels for rounding across DPI changes. Monitor
    /// handles can change when a display reconnects, even for a stationary
    /// window. A change of window or maximize state always takes priority.
    pub(super) fn same_frame(&self, other: &Self) -> bool {
        let (a, b) = (self.frame, other.frame);
        self.window == other.window
            && a.left.abs_diff(b.left) <= 2
            && a.top.abs_diff(b.top) <= 2
            && a.right.abs_diff(b.right) <= 2
            && a.bottom.abs_diff(b.bottom) <= 2
    }

    /// True means the window thread accepted the request. Applications may
    /// still constrain their size or move themselves on WM_DPICHANGED.
    pub(super) fn apply(&self, hwnd: HWND, target: &win::Monitor) -> bool {
        // A monitor can disappear between opening a menu and clicking, and
        // the work area can change while app bars reclaim their space.
        let Some(current) = win::monitors()
            .into_iter()
            .find(|m| m.handle == target.handle && m.name == target.name && usable(m))
        else {
            return false;
        };
        let Some(rect) = self.destination(&current) else {
            return false;
        };
        if !Window::eligible(hwnd).is_some_and(|(w, _)| w == self.window) {
            return false;
        }
        let (w, h) = win::rect_wh(&rect);
        let moved = unsafe {
            SetWindowPos(
                hwnd,
                None,
                rect.left,
                rect.top,
                w,
                h,
                SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
            )
            .is_ok()
        };
        // SetWindowPos moves the maximized frame only. Preserve the live
        // show state and never re-maximize a window the user just restored.
        if moved
            && let Some(restore) = &self.restore
            && Window::eligible(hwnd).is_some_and(|(w, _)| w == self.window)
            && let Some(mut p) = self.window.zoomed_placement()
        {
            restore.update(
                &mut p,
                placement_area(&current, self.window.tool),
                f64::from(current.scale) / f64::from(self.scale),
            );
            unsafe {
                let _ = SetWindowPlacement(hwnd, &p);
            }
        }
        moved
    }

    fn destination(&self, target: &win::Monitor) -> Option<RECT> {
        let ratio = f64::from(target.scale) / f64::from(self.scale);
        let (work, from, seen, raw) = (target.work, self.work, self.frame, self.outer);
        let frame = if self.window.maximized {
            work
        } else {
            remap(from, seen, work, ratio)
        };
        // Standard maximized borders are 9 px at 125%, 8 px at 100%.
        // Rounding 9 / 1.25 gives 7, leaving a gap. Use the actual metrics
        // for those edges and preserve custom or absent borders.
        let metrics = self
            .window
            .maximized
            .then(|| (borders(self.scale), borders(target.scale)));
        let inset = |n: i32, index: usize| {
            if let Some((before, after)) = metrics
                && n == before[index]
            {
                after[index]
            } else {
                (f64::from(n) * ratio).round() as i32
            }
        };
        let rect = RECT {
            left: frame.left.checked_sub(inset(seen.left - raw.left, 0))?,
            top: frame.top.checked_sub(inset(seen.top - raw.top, 1))?,
            right: frame.right.checked_add(inset(raw.right - seen.right, 0))?,
            bottom: frame
                .bottom
                .checked_add(inset(raw.bottom - seen.bottom, 1))?,
        };
        valid(rect).then_some(rect)
    }
}

fn remap(from: RECT, frame: RECT, to: RECT, ratio: f64) -> RECT {
    let (left, right) = axis(
        from.left..from.right,
        frame.left..frame.right,
        to.left..to.right,
        ratio,
    );
    let (top, bottom) = axis(
        from.top..from.bottom,
        frame.top..frame.bottom,
        to.top..to.bottom,
        ratio,
    );
    RECT {
        left,
        top,
        right,
        bottom,
    }
}

fn borders(scale: f32) -> [i32; 2] {
    let dpi = (scale * 96.).round() as u32;
    unsafe {
        let padding = GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
        [SM_CXSIZEFRAME, SM_CYSIZEFRAME].map(|index| GetSystemMetricsForDpi(index, dpi) + padding)
    }
}

fn valid(r: RECT) -> bool {
    r.right.checked_sub(r.left).is_some_and(|n| n > 0)
        && r.bottom.checked_sub(r.top).is_some_and(|n| n > 0)
}

fn usable(m: &win::Monitor) -> bool {
    m.scale.is_finite()
        && m.scale > 0.
        && valid(m.work)
        && m.rect.left <= m.work.left
        && m.rect.top <= m.work.top
        && m.rect.right >= m.work.right
        && m.rect.bottom >= m.work.bottom
}

// GetWindowRect and DWM may see different frames during a resize. Never
// turn a stale offset into a huge invisible border on the next display.
fn consistent(raw: RECT, frame: RECT) -> bool {
    let edge = |lo: i32, hi: i32| lo <= hi && lo.abs_diff(hi) <= 64;
    valid(frame)
        && valid(raw)
        && edge(raw.left, frame.left)
        && edge(raw.top, frame.top)
        && edge(frame.right, raw.right)
        && edge(frame.bottom, raw.bottom)
}

/// Keep the size in DIPs and the fraction of travel along each axis.
/// A window flush with the right edge stays there even on a wider screen.
fn axis(from: Range<i32>, frame: Range<i32>, to: Range<i32>, ratio: f64) -> (i32, i32) {
    let size = frame.end - frame.start;
    let travel = from.end - from.start - size;
    let space = to.end - to.start;
    if frame == from {
        return (to.start, to.end);
    }
    let length = ((f64::from(size) * ratio).round() as i32).clamp(1, space);
    let fraction = if travel > 0 {
        ((f64::from(frame.start) - f64::from(from.start)) / f64::from(travel)).clamp(0., 1.)
    } else {
        0.5
    };
    let left = to.start + (f64::from(space - length) * fraction).round() as i32;
    (left, left + length)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    fn main_display() -> win::Monitor {
        win::Monitor {
            handle: Default::default(),
            name: "primary".into(),
            rect: rect(0, 0, 2560, 1440),
            work: rect(0, 38, 2560, 1440),
            scale: 1.25,
            primary: true,
        }
    }

    fn left_window() -> Snapshot {
        Snapshot {
            window: Window {
                hwnd: Default::default(),
                pid: 1,
                thread: 2,
                maximized: false,
                tool: false,
            },
            work: rect(-1920, 270, 0, 1350),
            scale: 1.,
            frame: rect(-800, 270, 0, 870),
            outer: rect(-807, 270, 7, 877),
            restore: None,
        }
    }

    #[test]
    fn right_anchored_window_keeps_dip_size_and_clears_the_top_bar() {
        let snapshot = left_window();
        let target = main_display();
        let raw = snapshot.destination(&target).unwrap();
        assert_eq!(raw, rect(1551, 38, 2569, 797));
        // A round trip returns to the original screen and placement.
        let back = Snapshot {
            work: target.work,
            scale: target.scale,
            frame: rect(1560, 38, 2560, 788),
            outer: raw,
            ..snapshot.clone()
        };
        let left = win::Monitor {
            rect: snapshot.work,
            work: snapshot.work,
            primary: false,
            scale: 1.,
            ..target
        };
        assert_eq!(back.destination(&left), Some(snapshot.outer));
    }

    #[test]
    fn maximized_borders_follow_the_target_metrics_even_at_fractional_dpi() {
        let mut snapshot = left_window();
        let [x, y] = borders(snapshot.scale);
        snapshot.frame = snapshot.work;
        snapshot.outer = rect(-1920 - x, 270 - y, x, 1350 + y);
        snapshot.window.maximized = true;
        let target = main_display();
        let [x, y] = borders(target.scale);
        assert_eq!(
            snapshot.destination(&target),
            Some(rect(-x, 38 - y, 2560 + x, 1440 + y))
        );
        snapshot.outer = snapshot.frame;
        assert_eq!(snapshot.destination(&target), Some(target.work));
    }

    #[test]
    fn restore_down_uses_each_displays_workspace_and_dpi() {
        let mut source = main_display();
        source.work.left = 20;
        let target = win::Monitor {
            rect: rect(-1920, 270, 0, 1350),
            work: rect(-1900, 300, 0, 1350),
            scale: 1.,
            ..main_display()
        };
        for (tool, before, expected) in [
            (false, rect(0, 0, 1000, 750), rect(-1920, 270, -1120, 870)),
            (true, rect(20, 38, 1020, 788), rect(-1900, 300, -1100, 900)),
        ] {
            let restore = Restore::new(placement_area(&source, tool), before).unwrap();
            let mut live = WINDOWPLACEMENT {
                showCmd: SW_SHOWMAXIMIZED.0 as u32,
                flags: WPF_SETMINPOSITION,
                ptMinPosition: POINT { x: 8, y: 12 },
                ..Default::default()
            };
            restore.update(&mut live, placement_area(&target, tool), 0.8);
            assert_eq!(live.rcNormalPosition, expected);
            assert_eq!(live.showCmd, SW_SHOWMAXIMIZED.0 as u32);
            assert_eq!(live.ptMaxPosition, POINT { x: -1, y: -1 });
            assert_eq!(live.ptMinPosition, POINT { x: 8, y: 12 });
            assert_eq!(live.flags, WPF_SETMINPOSITION | WPF_ASYNCWINDOWPLACEMENT);
        }
    }

    #[test]
    fn reconnect_uses_the_saved_restore_bounds_instead_of_the_fallback() {
        let area = left_window().work;
        let original = rect(-1360, 510, -560, 1110);
        let restore = Restore::new(area, original).unwrap();
        let mut live = WINDOWPLACEMENT {
            showCmd: SW_SHOWMAXIMIZED.0 as u32,
            rcNormalPosition: rect(270, 90, 1270, 840),
            ..Default::default()
        };
        restore.update(&mut live, area, 1.);
        assert_eq!(live.rcNormalPosition, original);
    }

    #[test]
    fn invalid_or_foreign_restore_frames_are_left_alone() {
        let area = left_window().work;
        for r in [
            RECT::default(),
            rect(-400, 450, -800, 900),
            rect(-20, 450, 880, 900),
            rect(-1100, -600, -200, 190),
            rect(i32::MIN, 300, i32::MAX, 600),
        ] {
            assert!(Restore::new(area, r).is_none());
        }
    }

    #[test]
    fn travel_is_relative_and_off_screen_bounds_are_clamped() {
        assert_eq!(axis(0..1000, 400..600, -2000..0, 1.5), (-1150, -850));
        assert_eq!(axis(-1600..0, -1600..0, 38..2400, 1.), (38, 2400));
        assert_eq!(axis(0..1080, -10..690, 38..1440, 1.), (38, 738));
        assert_eq!(axis(0..1080, 600..1200, 38..1440, 1.), (840, 1440));
        assert_eq!(axis(0..1000, 100..900, -600..0, 1.25), (-600, 0));
    }

    #[test]
    fn invalid_work_areas_and_out_of_sync_dwm_samples_are_rejected() {
        let mut display = main_display();
        assert!(usable(&display));
        display.work.top = -1;
        assert!(!usable(&display));
        display.work.top = display.work.bottom;
        assert!(!usable(&display));
        let s = left_window();
        assert!(consistent(s.outer, s.frame));
        assert!(!consistent(s.frame, s.outer));
        assert!(!consistent(s.outer, rect(-500, 300, 0, 870)));
        assert!(!consistent(s.outer, RECT::default()));
    }

    #[test]
    fn manual_move_restore_or_reused_window_supersedes_rounding() {
        let s = left_window();
        let mut other = s.clone();
        other.frame.left += 2;
        assert!(s.same_frame(&other));
        other.frame.left += 1;
        assert!(!s.same_frame(&other));
        other = s.clone();
        other.window.maximized = true;
        assert!(!s.same_frame(&other));
        other = s.clone();
        other.window.pid += 1;
        assert!(!s.same_frame(&other));
    }
}
