//! Diagnostic: what puts Explorer's taskbar window back in front of the
//! tray host's, so `FindWindow("Shell_TrayWnd")` stops reaching Taskless?
//!
//! Every 500 ms it checks which window `FindWindow` returns. When the tray
//! host is not first, it prints the window events of the last two seconds
//! (foreground changes, z-order changes, shows and hides of taskbars) and
//! asks the tray host to take its place back.
//!
//! cargo run --release --example tray_order -- [seconds]

use std::cell::RefCell;
use std::time::Instant;
use windows::Win32::Foundation::*;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

thread_local! {
    static EVENTS: RefCell<Vec<(Instant, String)>> = const { RefCell::new(Vec::new()) };
}

fn class(hwnd: HWND) -> String {
    let mut buf = [0u16; 64];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..len])
}

unsafe extern "system" fn on_event(
    _: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    object: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    if object != OBJID_WINDOW.0 && event != EVENT_OBJECT_REORDER {
        return;
    }
    let name = match event {
        EVENT_SYSTEM_FOREGROUND => "foreground",
        EVENT_OBJECT_REORDER => "reorder",
        EVENT_OBJECT_SHOW => "show",
        EVENT_OBJECT_HIDE => "hide",
        EVENT_SYSTEM_MOVESIZEEND => "move end",
        EVENT_SYSTEM_MINIMIZEEND => "restore",
        _ => return,
    };
    let c = class(hwnd);
    if matches!(event, EVENT_OBJECT_SHOW | EVENT_OBJECT_HIDE) && !c.contains("TrayWnd") {
        return;
    }
    EVENTS.with(|e| {
        let mut e = e.borrow_mut();
        e.push((Instant::now(), format!("{name} {hwnd:?} {c}")));
        let cutoff = Instant::now() - std::time::Duration::from_secs(2);
        e.retain(|(t, _)| *t > cutoff);
    });
}

fn main() -> Result<()> {
    let seconds: u64 = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(300);
    unsafe {
        for (a, b) in [
            (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            (EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZEEND),
            (EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZEEND),
            (EVENT_OBJECT_SHOW, EVENT_OBJECT_REORDER),
        ] {
            SetWinEventHook(a, b, None, Some(on_event), 0, 0, WINEVENT_OUTOFCONTEXT);
        }
        let host = FindWindowW(w!("Shell_TrayWnd"), w!("Taskless Tray Host"))?;
        println!("tray host window {host:?}");
        let start = Instant::now();
        SetTimer(None, 1, 500, None);
        let mut msg = MSG::default();
        let mut displaced = 0;
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.message == WM_TIMER {
                if start.elapsed().as_secs() >= seconds {
                    break;
                }
                let first = FindWindowW(w!("Shell_TrayWnd"), None).unwrap_or_default();
                if first != host {
                    displaced += 1;
                    println!(
                        "{:>6.1} s: displaced by {first:?}; events in the last 2 s:",
                        start.elapsed().as_secs_f32()
                    );
                    EVENTS.with(|e| {
                        for (t, what) in e.borrow().iter() {
                            println!("    -{:.2} s {what}", t.elapsed().as_secs_f32());
                        }
                    });
                    let _ = PostMessageW(Some(host), WM_APP + 1, WPARAM(0), LPARAM(0));
                }
                continue;
            }
            DispatchMessageW(&msg);
        }
        println!("done: displaced {displaced} times in {seconds} s");
    }
    Ok(())
}
