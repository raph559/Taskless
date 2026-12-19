//! Checks what a running Taskless does with shell hook messages: shows a
//! test window without taking the focus, makes it flash (attention dot),
//! minimizes and restores it without activating it (the animation aims
//! at the dock icon), then closes it. Read the Taskless log afterwards.
//!
//! `SHELL_HOOK_TEST_TOPMOST=1`: always on top, and raised to the top
//! again when restored, as an activated always-on-top window (Task
//! Manager's option) comes above every other one.
//! `SHELL_HOOK_TEST_LATE=<ms>`: once restored, a plain grey window for
//! that long before its content, as Task Manager draws itself late.
//! `SHELL_HOOK_TEST_CLOAK=1` (with `SHELL_HOOK_TEST_STAY`): leaves by
//! cloaking itself, as Discord does for the notification area, then is
//! destroyed a second later.

use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

use std::sync::atomic::{AtomicBool, Ordering};

static MINIMIZED: AtomicBool = AtomicBool::new(false);
static LATE: AtomicBool = AtomicBool::new(false);
const TIMER_LATE: usize = 1;

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    use windows::Win32::Graphics::Gdi::*;
    unsafe {
        if msg == WM_SIZE {
            if wp.0 as u32 == SIZE_MINIMIZED {
                MINIMIZED.store(true, Ordering::SeqCst);
            } else if wp.0 as u32 == SIZE_RESTORED && MINIMIZED.swap(false, Ordering::SeqCst) {
                if std::env::var("SHELL_HOOK_TEST_TOPMOST").is_ok() {
                    let _ = SetWindowPos(
                        hwnd,
                        Some(HWND_TOPMOST),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                }
                if let Some(ms) = std::env::var("SHELL_HOOK_TEST_LATE")
                    .ok()
                    .and_then(|v| v.parse::<u32>().ok())
                {
                    LATE.store(true, Ordering::SeqCst);
                    let _ = InvalidateRect(Some(hwnd), None, true);
                    SetTimer(Some(hwnd), TIMER_LATE, ms, None);
                }
            }
        }
        if msg == WM_TIMER && wp.0 == TIMER_LATE {
            let _ = KillTimer(Some(hwnd), TIMER_LATE);
            LATE.store(false, Ordering::SeqCst);
            let _ = InvalidateRect(Some(hwnd), None, true);
            return LRESULT(0);
        }
        if msg == WM_PAINT && LATE.load(Ordering::SeqCst) {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            let mut r = RECT::default();
            let _ = GetClientRect(hwnd, &mut r);
            let grey = CreateSolidBrush(COLORREF(0x00535353));
            FillRect(dc, &r, grey);
            let _ = DeleteObject(grey.into());
            let _ = EndPaint(hwnd, &ps);
            return LRESULT(0);
        }
        if msg == WM_PAINT {
            // Coloured bands, to see the window's content in recordings.
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            let mut r = RECT::default();
            let _ = GetClientRect(hwnd, &mut r);
            for (i, c) in [0x00FF8C3Cu32, 0x0078C850, 0x0030A0F0, 0x00B450C8].iter().enumerate() {
                let b = CreateSolidBrush(COLORREF(*c));
                let band = RECT {
                    left: 0,
                    top: r.bottom * i as i32 / 4,
                    right: r.right,
                    bottom: r.bottom * (i as i32 + 1) / 4,
                };
                FillRect(dc, &band, b);
                let _ = DeleteObject(b.into());
            }
            // Fine detail, to see any blur: 1 px lines and text.
            let black = CreateSolidBrush(COLORREF(0));
            for x in (20..r.right).step_by(40) {
                let line = RECT {
                    left: x,
                    top: 0,
                    right: x + 1,
                    bottom: r.bottom,
                };
                FillRect(dc, &line, black);
            }
            let _ = DeleteObject(black.into());
            SetBkMode(dc, TRANSPARENT);
            for row in 0..8 {
                let text: Vec<u16> = "Taskless test window: sharp text 0123456789"
                    .encode_utf16()
                    .collect();
                let _ = TextOutW(dc, 30, 20 + row * 60, &text);
            }
            let _ = EndPaint(hwnd, &ps);
            return LRESULT(0);
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

fn pump(ms: u64) {
    let end = std::time::Instant::now() + std::time::Duration::from_millis(ms);
    while std::time::Instant::now() < end {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

fn main() -> Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let instance = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: w!("TasklessHookTest"),
            hbrBackground: windows::Win32::Graphics::Gdi::HBRUSH(
                (windows::Win32::Graphics::Gdi::COLOR_WINDOW.0 + 1) as usize as *mut _,
            ),
            ..Default::default()
        };
        RegisterClassW(&class);
        let topmost = std::env::var("SHELL_HOOK_TEST_TOPMOST").is_ok();
        let hwnd = CreateWindowExW(
            if topmost {
                WS_EX_TOPMOST
            } else {
                WINDOW_EX_STYLE::default()
            },
            w!("TasklessHookTest"),
            w!("Taskless hook test"),
            WS_OVERLAPPEDWINDOW,
            300,
            300,
            900,
            560,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        // --at x,y: somewhere else (the second screen); also
        // SHELL_HOOK_TEST_AT=x,y, launched by a debug Taskless (beside
        // the terminal its console opens in).
        let args: Vec<String> = std::env::args().collect();
        let at = args
            .iter()
            .position(|a| a == "--at")
            .and_then(|i| args.get(i + 1).cloned())
            .or_else(|| std::env::var("SHELL_HOOK_TEST_AT").ok());
        if let Some(at) = at {
            let xy: Vec<i32> = at.split(',').filter_map(|v| v.parse().ok()).collect();
            if xy.len() == 2 {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    xy[0],
                    xy[1],
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
        if std::env::args().any(|a| a == "--big") {
            // The size of a maximized window, without being one.
            let mut work = RECT::default();
            let _ = SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some((&mut work as *mut RECT).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            );
            let _ = SetWindowPos(
                hwnd,
                None,
                work.left - 8,
                work.top,
                work.right - work.left + 16,
                work.bottom - work.top + 8,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        let mut start = RECT::default();
        let _ = GetWindowRect(hwnd, &mut start);
        // SHELL_HOOK_TEST_SHOW_AT=<ms>: made, then shown that much later,
        // put back in its place first as File Explorer does with a new
        // window (wherever Taskless moved it meanwhile).
        if let Some(ms) = std::env::var("SHELL_HOOK_TEST_SHOW_AT")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
        {
            pump(ms);
            let _ = SetWindowPos(
                hwnd,
                None,
                start.left,
                start.top,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
            // SHELL_HOOK_TEST_BUSY=<ms>: its thread busy that long between
            // the two (File Explorer's is, some 35 ms): a move from
            // Taskless waits until after it shows.
            if let Some(busy) = std::env::var("SHELL_HOOK_TEST_BUSY")
                .ok()
                .and_then(|v| v.parse::<u64>().ok())
            {
                std::thread::sleep(std::time::Duration::from_millis(busy));
            }
        }
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        if std::env::var("SHELL_HOOK_TEST_STAY").is_ok() {
            // Launched by a debug Taskless (TASKLESS_DEMO_LAUNCH): just be
            // there a moment. SHELL_HOOK_TEST_MOVE=<ms>: then move itself
            // 160 px right and 20 down, as Task Manager goes back to its
            // last place a moment after showing.
            // SHELL_HOOK_TEST_STAY=<ms>: that long instead of 3 s.
            let stay = std::env::var("SHELL_HOOK_TEST_STAY")
                .ok()
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(3000);
            if let Some(ms) = std::env::var("SHELL_HOOK_TEST_MOVE")
                .ok()
                .and_then(|v| v.parse::<u64>().ok())
            {
                pump(ms);
                let mut r = RECT::default();
                let _ = GetWindowRect(hwnd, &mut r);
                // From wherever it was (Taskless may hold it out of sight):
                // where it wants to be.
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    start.left + 160,
                    start.top + 20,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
                println!("moved itself from ({}, {})", r.left, r.top);
                pump(stay.saturating_sub(ms));
            } else {
                pump(stay);
            }
            // When it goes, on the clock Taskless logs its closing copy with
            // (debug builds).
            let mut qpc = 0i64;
            let _ = windows::Win32::System::Performance::QueryPerformanceCounter(&mut qpc);
            if std::env::var("SHELL_HOOK_TEST_CLOAK").is_ok() {
                // Leaves as Discord does for the notification area: cloaked
                // by itself, still there.
                use windows::Win32::Graphics::Dwm::*;
                println!("cloaking at qpc {qpc}");
                let on = BOOL(1);
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_CLOAK,
                    (&on as *const BOOL).cast(),
                    size_of::<BOOL>() as u32,
                );
                pump(1000);
            } else {
                println!("destroying at qpc {qpc}");
            }
            let _ = DestroyWindow(hwnd);
            pump(200);
            return Ok(());
        }
        pump(1500);
        let flash = FLASHWINFO {
            cbSize: size_of::<FLASHWINFO>() as u32,
            hwnd,
            dwFlags: FLASHW_TRAY,
            uCount: 3,
            dwTimeout: 0,
        };
        let _ = FlashWindowEx(&flash);
        println!("flashed");
        pump(1500);
        let _ = ShowWindow(hwnd, SW_SHOWMINNOACTIVE);
        println!("minimized");
        if std::env::args().any(|a| a == "--wait-open") {
            // A debug Taskless with TASKLESS_DEMO_FLIGHT=TasklessHookTest
            // opens it from the dock.
            let end = std::time::Instant::now() + std::time::Duration::from_secs(6);
            while IsIconic(hwnd).as_bool() && std::time::Instant::now() < end {
                pump(20);
            }
            println!("restored by Taskless: {}", !IsIconic(hwnd).as_bool());
        } else {
            pump(1200);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            println!("restored");
        }
        pump(1000);
        let _ = DestroyWindow(hwnd);
        pump(300);
    }
    Ok(())
}
