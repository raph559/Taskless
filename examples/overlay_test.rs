//! A look at how a taskbar overlay icon and progress reach the taskbar:
//! shows a window without taking the focus, waits for Explorer's
//! "TaskbarButtonCreated", then sets an overlay icon and a progress value
//! through ITaskbarList3, and closes. Read the Taskless log afterwards
//! (the tray host logs messages it does not know).

use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

static CREATED: AtomicU32 = AtomicU32::new(0);
static READY: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg == CREATED.load(Ordering::SeqCst) && msg != 0 {
            READY.store(true, Ordering::SeqCst);
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

fn pump(ms: u64, until_ready: bool) {
    let end = std::time::Instant::now() + std::time::Duration::from_millis(ms);
    while std::time::Instant::now() < end && !(until_ready && READY.load(Ordering::SeqCst)) {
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
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        CREATED.store(RegisterWindowMessageW(w!("TaskbarButtonCreated")), Ordering::SeqCst);
        let instance = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: w!("TasklessOverlayTest"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("TasklessOverlayTest"),
            w!("Taskless overlay test"),
            WS_OVERLAPPEDWINDOW,
            320,
            320,
            420,
            260,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        pump(3000, true);
        println!("taskbar button created: {}", READY.load(Ordering::SeqCst));
        let list: ITaskbarList3 = CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER)
            .inspect_err(|e| println!("create: {e:?}"))?;
        println!("hrinit: {:?}", list.HrInit());
        let icon = LoadIconW(None, IDI_WARNING).inspect_err(|e| println!("icon: {e:?}"))?;
        println!("overlay: {:?}", list.SetOverlayIcon(hwnd, icon, w!("3 unread")));
        pump(500, false);
        println!("progress: {:?}", list.SetProgressValue(hwnd, 40, 100));
        pump(500, false);
        // `--loop`: a download's worth of progress calls, quickly.
        if std::env::args().any(|a| a == "--loop") {
            for i in 0..=1000u64 {
                let _ = list.SetProgressValue(hwnd, i, 1000);
                if i % 50 == 0 {
                    pump(10, false);
                }
            }
            println!("looped 1001 progress values");
        }
        println!("state: {:?}", list.SetProgressState(hwnd, TBPF_PAUSED));
        pump(3000, false);
        let _ = DestroyWindow(hwnd);
        pump(200, false);
    }
    Ok(())
}
