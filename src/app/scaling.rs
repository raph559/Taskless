//! Some per-monitor-aware apps report the correct DPI while stretching
//! a low-resolution surface. A real DPI transition asks them to redraw.
//! Only the explicit dock command initiates this round trip.

use super::{apps, fills_monitor, win, window_rects};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromWindow};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub(super) struct Refresh {
    hwnd: HWND,
    pid: u32,
    source: win::Monitor,
    via: win::Monitor,
    original: RECT,
}

/// Chromium can keep reporting the right DPI while its content is blurred.
/// Record geometry at placement/restore events for comparison with the
/// flight log. No pixels, window titles, continuous capture or polling.
pub(super) fn trace(host: HWND, hwnd: HWND, monitor: &win::Monitor) {
    if super::class_name(hwnd) != "Chrome_WidgetWin_1" {
        return;
    }
    let Some((_, frame)) = window_rects(hwnd) else {
        return;
    };
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    let display = (monitor.scale * 96.0).round() as u32;
    let source = crate::fly::source_size(host, hwnd).map(|s| (s.cx, s.cy));
    crate::log!(
        "scaling: {:?} on {} window/display DPI {dpi}/{display}, frame {:?}, thumbnail {source:?}",
        hwnd.0,
        monitor.name,
        win::rect_wh(&frame)
    );
}

fn destination(monitors: &[win::Monitor], source: &win::Monitor) -> Option<win::Monitor> {
    monitors
        .iter()
        .find(|m| {
            m.scale != source.scale && m.work.left < m.work.right && m.work.top < m.work.bottom
        })
        .cloned()
}

fn position(hwnd: HWND, rect: RECT) -> bool {
    unsafe {
        SetWindowPos(
            hwnd,
            None,
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
            SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_NOACTIVATE,
        )
        .is_ok()
    }
}

impl Refresh {
    pub(super) fn plan(windows: &[HWND]) -> Option<Self> {
        let &[hwnd] = windows else { return None };
        let mut pid = 0;
        unsafe {
            if !IsZoomed(hwnd).as_bool()
                || IsIconic(hwnd).as_bool()
                || IsHungAppWindow(hwnd).as_bool()
                || GetAwarenessFromDpiAwarenessContext(GetWindowDpiAwarenessContext(hwnd))
                    != DPI_AWARENESS_PER_MONITOR_AWARE
                || GetWindowThreadProcessId(hwnd, Some(&mut pid)) == 0
            {
                return None;
            }
        }
        let monitors = win::monitors();
        let handle = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL) };
        let source = monitors.iter().find(|m| m.handle == handle)?.clone();
        let via = destination(&monitors, &source)?;
        let (original, frame) = window_rects(hwnd)?;
        if frame != source.work
            || fills_monitor(hwnd, handle)
            || !crate::shell::tracker::is_app_window(hwnd, std::process::id())
            || apps::is_elevated(hwnd)
        {
            return None;
        }
        Some(Self {
            hwnd,
            pid,
            source,
            via,
            original,
        })
    }

    pub(super) fn begin(&self) -> bool {
        let dpi = (self.via.scale * 96.0).round() as u32;
        let (x, y) = unsafe {
            let edge = GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
            (
                edge + GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi),
                edge + GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi),
            )
        };
        let r = self.via.work;
        position(
            self.hwnd,
            RECT {
                left: r.left - x,
                top: r.top - y,
                right: r.right + x,
                bottom: r.bottom + y,
            },
        )
    }

    pub(super) fn finish(self) {
        // A close, a manual restore or another display change takes priority.
        let mut pid = 0;
        unsafe {
            GetWindowThreadProcessId(self.hwnd, Some(&mut pid));
            if pid != self.pid
                || !IsZoomed(self.hwnd).as_bool()
                || IsIconic(self.hwnd).as_bool()
                || MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONULL) != self.via.handle
            {
                return;
            }
        }
        if !win::monitors().contains(&self.source) {
            return;
        }
        if position(self.hwnd, self.original) {
            crate::log!("scaling: returned window to {}", self.source.name);
        } else {
            crate::log!("scaling: could not return window to {}", self.source.name);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(left: i32, scale: f32) -> win::Monitor {
        let rect = RECT {
            left,
            top: 0,
            right: left + 1920,
            bottom: 1080,
        };
        win::Monitor {
            handle: Default::default(),
            name: left.to_string(),
            rect,
            work: rect,
            primary: left == 0,
            scale,
        }
    }

    #[test]
    fn only_a_different_scale_can_trigger_a_redraw() {
        let source = monitor(0, 1.25);
        let mut screens = vec![source.clone(), monitor(1920, 1.25)];
        assert!(destination(&screens, &source).is_none());
        screens.push(monitor(-1920, 1.0));
        assert_eq!(destination(&screens, &source), Some(screens[2].clone()));
        screens[2].work = RECT::default();
        assert!(destination(&screens, &source).is_none());
    }
}
