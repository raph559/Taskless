//! Keep a normal application's title accessible when it supplies its own
//! desktop coordinates, including during the launch animation.

use super::{App, fills_monitor, shifted, window_rects};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromRect, MonitorFromWindow};
use windows::Win32::UI::WindowsAndMessaging::*;

impl App {
    /// The app name always refers to the foreground app. A name on a
    /// second bar must never drag a different window or reach across screens.
    pub(super) fn active_on_bar(&self, index: usize) -> Option<HWND> {
        let window = unsafe { GetForegroundWindow() };
        let monitor = self.bars[index].monitor.handle;
        (self.tracker.windows.iter().any(|w| w.hwnd == window)
            && !self.tracker.is_parked(window)
            && unsafe {
                !IsIconic(window).as_bool()
                    && !IsHungAppWindow(window).as_bool()
                    && MonitorFromWindow(window, MONITOR_DEFAULTTONULL) == monitor
            }
            && !fills_monitor(window, monitor))
        .then_some(window)
    }

    pub(super) fn launch_frame(&self, window: HWND, raw: RECT, frame: RECT) -> (RECT, RECT) {
        if self.pending_rebuild.is_some()
            || self.bars.is_empty()
            || unsafe { IsZoomed(window).as_bool() || IsIconic(window).as_bool() }
        {
            return (raw, frame);
        }
        // The real HWND can be parked outside the virtual desktop. Use the
        // landing rectangle to find the bar, not the HWND's current monitor.
        let handle = unsafe { MonitorFromRect(&frame, MONITOR_DEFAULTTONULL) };
        let Some(bar) = self.bars.iter().find(|b| b.monitor.handle == handle) else {
            return (raw, frame);
        };
        let Some(strip) = bar.reserved_strip() else {
            return (raw, frame);
        };
        clear_title(raw, frame, bar.monitor.rect, strip)
    }

    /// Also cover windows launched outside the dock, without an animation,
    /// or placed by Windows on the remaining display after a disconnect.
    pub(super) fn clear_landed_title(&self, hwnd: HWND) -> bool {
        let Some((raw, frame)) = window_rects(hwnd) else {
            return false;
        };
        let (target, _) = self.launch_frame(hwnd, raw, frame);
        if target.top == raw.top {
            return false;
        }
        unsafe {
            SetWindowPos(
                hwnd,
                None,
                target.left,
                target.top,
                0,
                0,
                SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS | SWP_NOSIZE,
            )
            .is_ok()
        }
    }
}

fn clear_title(raw: RECT, frame: RECT, screen: RECT, strip: RECT) -> (RECT, RECT) {
    // Limit this to a title in the reserved strip. Do not disturb a full
    // screen app, a window spanning stacked displays or a stale DWM frame.
    if frame.top < strip.top
        || frame.top >= strip.bottom
        || frame.bottom <= strip.bottom
        || frame.left >= strip.right
        || frame.right <= strip.left
        || raw.top > frame.top
        || raw.top.abs_diff(frame.top) > 64
        || raw.bottom.abs_diff(frame.bottom) > 64
        || raw.left.abs_diff(frame.left) > 64
        || raw.right.abs_diff(frame.right) > 64
        || (raw.left <= screen.left + 1
            && raw.top <= screen.top + 1
            && raw.right >= screen.right - 1
            && raw.bottom >= screen.bottom - 1)
    {
        return (raw, frame);
    }
    let dy = strip.bottom - frame.top;
    (shifted(raw, 0, dy), shifted(frame, 0, dy))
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

    #[test]
    fn restored_window_lands_below_the_bar_without_changing_its_size() {
        let display = rect(0, 0, 2560, 1440);
        let bar = rect(0, 0, 2560, 38);
        let frame = rect(0, 10, 1920, 1090);
        let expected = rect(0, 38, 1920, 1118);
        assert_eq!(
            clear_title(frame, frame, display, bar),
            (expected, expected)
        );
        assert_eq!(
            clear_title(expected, expected, display, bar),
            (expected, expected)
        );
    }

    #[test]
    fn preserves_nonclient_borders_and_skips_stale_or_full_screen_frames() {
        let screen = rect(-1920, 270, 0, 1350);
        let bar = rect(-1920, 270, 0, 300);
        let raw = rect(-1430, 266, -680, 800);
        let visible = rect(-1422, 274, -688, 792);
        assert_eq!(
            clear_title(raw, visible, screen, bar),
            (shifted(raw, 0, 26), shifted(visible, 0, 26))
        );
        let parked = shifted(raw, 0, 1800);
        for (r, v) in [(screen, screen), (parked, visible), (raw, raw)] {
            assert_eq!(clear_title(r, v, screen, bar), (r, v));
        }
    }
}
