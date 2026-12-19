//! Spike for a macOS-like minimize: a test window with some content is
//! shown (without taking the focus), minimized, and a live DWM thumbnail
//! of it flies from its place to a target near the bottom centre of the
//! primary screen, in a click-through window. Record it with
//! `screen_record` to see whether the thumbnail keeps the minimized
//! window's content and how smooth the flight is.
//!
//! `cargo run --example fly_test -- [milliseconds]`

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

unsafe extern "system" fn source_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_PAINT {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            let mut r = RECT::default();
            let _ = GetClientRect(hwnd, &mut r);
            let colors = [0x00FF8C3C, 0x0078C850, 0x0030A0F0, 0x00B450C8];
            for (i, c) in colors.iter().enumerate() {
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
            let _ = EndPaint(hwnd, &ps);
            return LRESULT(0);
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

unsafe extern "system" fn plain_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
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
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// The flight's curve: slow start, fast landing (falling into the dock).
fn ease_in(t: f32) -> f32 {
    t * t * (2.0 - 0.6 * t) / 1.4
}

fn lerp(a: i32, b: i32, t: f32) -> i32 {
    (a as f32 + (b - a) as f32 * t).round() as i32
}

fn main() -> Result<()> {
    let ms: u64 = std::env::args()
        .nth(1)
        .and_then(|a| a.parse().ok())
        .unwrap_or(320);
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let instance = GetModuleHandleW(None)?;
        let procs: [(PCWSTR, WNDPROC); 2] = [
            (w!("TasklessFlySource"), Some(source_proc)),
            (w!("TasklessFlyer"), Some(plain_proc)),
        ];
        for (name, proc_) in procs {
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: proc_,
                hInstance: instance.into(),
                lpszClassName: name,
                ..Default::default()
            });
        }
        let source = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("TasklessFlySource"),
            w!("Taskless fly test"),
            WS_OVERLAPPEDWINDOW,
            400,
            250,
            700,
            450,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        let _ = ShowWindow(source, SW_SHOWNOACTIVATE);
        pump(800);
        let mut from = RECT::default();
        let _ = DwmGetWindowAttribute(
            source,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut from as *mut RECT).cast(),
            size_of::<RECT>() as u32,
        );
        let screen = RECT {
            left: 0,
            top: 0,
            right: GetSystemMetrics(SM_CXSCREEN),
            bottom: GetSystemMetrics(SM_CYSCREEN),
        };
        // The flyer: the whole screen, no content of its own, click-through.
        let flyer = CreateWindowExW(
            WS_EX_LAYERED
                | WS_EX_TRANSPARENT
                | WS_EX_TOPMOST
                | WS_EX_TOOLWINDOW
                | WS_EX_NOACTIVATE
                | WS_EX_NOREDIRECTIONBITMAP,
            w!("TasklessFlyer"),
            w!(""),
            WS_POPUP,
            screen.left,
            screen.top,
            screen.right,
            screen.bottom,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        let _ = SetLayeredWindowAttributes(flyer, COLORREF(0), 255, LWA_ALPHA);
        let thumb = DwmRegisterThumbnail(flyer, source)?;
        let props = |rect: RECT, opacity: u8| DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY,
            rcDestination: rect,
            opacity,
            fVisible: TRUE,
            ..Default::default()
        };
        DwmUpdateThumbnailProperties(thumb, &props(from, 255))?;
        let _ = ShowWindow(flyer, SW_SHOWNOACTIVATE);
        let _ = DwmFlush();
        let _ = ShowWindow(source, SW_SHOWMINNOACTIVE);
        // Into a 50 px icon near the bottom centre.
        let to = RECT {
            left: screen.right / 2 - 25,
            top: screen.bottom - 75,
            right: screen.right / 2 + 25,
            bottom: screen.bottom - 25,
        };
        let start = std::time::Instant::now();
        let mut frames = 0;
        loop {
            let t = (start.elapsed().as_millis() as f32 / ms as f32).min(1.0);
            let e = ease_in(t);
            let rect = RECT {
                left: lerp(from.left, to.left, e),
                top: lerp(from.top, to.top, e),
                right: lerp(from.right, to.right, e),
                bottom: lerp(from.bottom, to.bottom, e),
            };
            let opacity = if t > 0.75 {
                (255.0 * (1.0 - t) / 0.25) as u8
            } else {
                255
            };
            DwmUpdateThumbnailProperties(thumb, &props(rect, opacity))?;
            let _ = DwmFlush();
            frames += 1;
            if t >= 1.0 {
                break;
            }
        }
        println!("{frames} frames in {} ms", start.elapsed().as_millis());
        let _ = DwmUnregisterThumbnail(thumb);
        let _ = DestroyWindow(flyer);
        pump(300);
        let _ = DestroyWindow(source);
        pump(100);
    }
    Ok(())
}
