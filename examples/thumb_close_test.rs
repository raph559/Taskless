//! What a DWM thumbnail shows once its window hides, then is destroyed:
//! a window painted magenta (its own animations off, as Taskless leaves
//! the window in front) and a second window showing its thumbnail, both
//! small, without the focus. Prints when it hides and when it is
//! destroyed; probe the second window's middle around those times
//! (`screen_probe`). `--at x,y`: where the pair goes (default 40,900).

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
            let b = CreateSolidBrush(COLORREF(0x00FF00FF));
            FillRect(dc, &r, b);
            let _ = DeleteObject(b.into());
            let _ = EndPaint(hwnd, &ps);
            return LRESULT(0);
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

unsafe extern "system" fn dest_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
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

type WindowProc = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let (x, y) = args
        .iter()
        .position(|a| a == "--at")
        .and_then(|i| args.get(i + 1))
        .and_then(|v| {
            let n: Vec<i32> = v.split(',').filter_map(|p| p.parse().ok()).collect();
            (n.len() == 2).then(|| (n[0], n[1]))
        })
        .unwrap_or((40, 900));
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let instance = GetModuleHandleW(None)?;
        for (name, proc) in [
            (w!("ThumbCloseSource"), source_proc as WindowProc),
            (w!("ThumbCloseDest"), dest_proc as WindowProc),
        ] {
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(proc),
                hInstance: instance.into(),
                lpszClassName: name,
                hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
                ..Default::default()
            });
        }
        let make = |class: PCWSTR, left: i32| {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
                class,
                w!("thumb close test"),
                WS_POPUP,
                left,
                y,
                200,
                120,
                None,
                None,
                Some(instance.into()),
                None,
            )
        };
        let source = make(w!("ThumbCloseSource"), x)?;
        let dest = make(w!("ThumbCloseDest"), x + 240)?;
        let off: BOOL = TRUE;
        let _ = DwmSetWindowAttribute(
            source,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&off as *const BOOL).cast(),
            size_of::<BOOL>() as u32,
        );
        let _ = ShowWindow(source, SW_SHOWNOACTIVATE);
        let _ = ShowWindow(dest, SW_SHOWNOACTIVATE);
        let thumb = DwmRegisterThumbnail(dest, source)?;
        let props = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY,
            rcDestination: RECT {
                left: 0,
                top: 0,
                right: 200,
                bottom: 120,
            },
            opacity: 255,
            fVisible: TRUE,
            ..Default::default()
        };
        DwmUpdateThumbnailProperties(thumb, &props)?;
        let start = std::time::Instant::now();
        let at = |what: &str| println!("{what} at {} ms", start.elapsed().as_millis());
        at("shown");
        pump(800);
        let _ = ShowWindow(source, SW_HIDE);
        at("hidden");
        pump(800);
        let _ = DestroyWindow(source);
        at("destroyed");
        pump(800);
        let _ = DwmUnregisterThumbnail(thumb);
        let _ = DestroyWindow(dest);
        at("done");
    }
    Ok(())
}
