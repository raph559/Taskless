//! Spike: can Taskless receive tray icons while Explorer runs?
//!
//! Host mode creates a second `Shell_TrayWnd`, topmost, so that
//! `Shell_NotifyIcon` and `SHAppBarMessage` (which look the window up by
//! class) reach it first. Everything it receives is logged and forwarded
//! unchanged to Explorer's window, whose answer is returned. A test icon is
//! added (with a GUID, a state and version 4, to locate those fields in the
//! raw message) and removed again. With `--broadcast`, "TaskbarCreated" is
//! sent so running apps add their icons again, as the real feature would.
//! The first icon handle received from another app is copied and drawn to
//! `tray_spike_icon.bmp` in the current directory.
//!
//! Client mode (`--client`, run as a second process) registers a hidden app
//! bar and asks for a top strip with `ABM_QUERYPOS`, as Taskless's bar does.
//!
//! cargo run --release --example tray_spike -- [seconds] [--broadcast]
//! cargo run --release --example tray_spike -- --client

use std::cell::Cell;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

thread_local! {
    static EXPLORER: Cell<isize> = const { Cell::new(0) };
    static COPIED: Cell<isize> = const { Cell::new(0) };
    static DUMPED: Cell<bool> = const { Cell::new(false) };
}

const SIGNATURE: i32 = 0x34753423;
/// {7A5C1E55-1234-5678-9ABC-DEF012345678}
const TEST_GUID: GUID = GUID::from_u128(0x7a5c1e55_1234_5678_9abc_def012345678);

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--client") {
        return client();
    }
    let seconds: u32 = args.iter().find_map(|a| a.parse().ok()).unwrap_or(10);
    let broadcast = args.iter().any(|a| a == "--broadcast");
    unsafe {
        let explorer = explorer_tray().ok_or_else(|| Error::from(E_FAIL))?;
        EXPLORER.with(|e| e.set(explorer.0 as isize));
        println!("before: FindWindow -> {:?} (Explorer {explorer:?})", find());
        println!("before: {}", appbar_answers());

        let instance = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(tray_proc),
            hInstance: instance.into(),
            lpszClassName: w!("Shell_TrayWnd"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let tray = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            w!("Shell_TrayWnd"),
            w!("Taskless Tray Spike"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        let _ = SetWindowPos(
            tray,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        println!(
            "with spike: FindWindow -> {:?} ({})",
            find(),
            if find() == Some(tray) { "SPIKE" } else { "not the spike" }
        );

        // A test icon from this process, on a plain message window.
        let owner = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            w!("spike icon owner"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(instance.into()),
            None,
        )?;
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: owner,
            uID: 7,
            uFlags: NIF_ICON | NIF_TIP | NIF_MESSAGE | NIF_GUID | NIF_STATE,
            uCallbackMessage: WM_APP + 9,
            hIcon: LoadIconW(None, IDI_APPLICATION)?,
            dwState: NIS_SHAREDICON,
            dwStateMask: NIS_SHAREDICON,
            guidItem: TEST_GUID,
            ..Default::default()
        };
        let tip: Vec<u16> = "Taskless spike".encode_utf16().collect();
        nid.szTip[..tip.len()].copy_from_slice(&tip);
        println!("test icon: NIM_ADD -> {:?}", Shell_NotifyIconW(NIM_ADD, &nid));
        nid.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        println!(
            "test icon: NIM_SETVERSION 4 -> {:?}",
            Shell_NotifyIconW(NIM_SETVERSION, &nid)
        );

        if broadcast {
            let msg = RegisterWindowMessageW(w!("TaskbarCreated"));
            println!("broadcasting TaskbarCreated ({msg:#x})");
            let _ = SendNotifyMessageW(HWND_BROADCAST, msg, WPARAM(0), LPARAM(0));
        }

        SetTimer(Some(tray), 1, seconds * 1000, None);
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            if m.message == WM_TIMER && m.hwnd == tray {
                break;
            }
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        println!(
            "end of run: FindWindow -> {:?} ({})",
            find(),
            if find() == Some(tray) {
                "still the spike"
            } else {
                "NOT the spike any more"
            }
        );

        println!(
            "test icon: NIM_DELETE -> {:?}",
            Shell_NotifyIconW(NIM_DELETE, &nid)
        );
        let copied = HICON(COPIED.with(|c| c.get()) as _);
        if !copied.is_invalid() {
            draw_icon(copied);
            let _ = DestroyIcon(copied);
        }
        let _ = DestroyWindow(owner);
        let _ = DestroyWindow(tray);
        println!(
            "after: FindWindow -> {:?} ({})",
            find(),
            if find() == Some(explorer) {
                "Explorer again"
            } else {
                "NOT Explorer"
            }
        );
        println!("after: {}", appbar_answers());
    }
    Ok(())
}

fn find() -> Option<HWND> {
    unsafe { FindWindowW(w!("Shell_TrayWnd"), None).ok() }
}

/// Explorer's own `Shell_TrayWnd`, by owner rather than first match.
fn explorer_tray() -> Option<HWND> {
    unsafe {
        let mut shell = 0;
        GetWindowThreadProcessId(GetShellWindow(), Some(&mut shell));
        let mut after = None;
        loop {
            let h = FindWindowExW(None, after, w!("Shell_TrayWnd"), None).ok()?;
            let mut pid = 0;
            GetWindowThreadProcessId(h, Some(&mut pid));
            if pid == shell {
                return Some(h);
            }
            after = Some(h);
        }
    }
}

/// A hidden app bar asking for a 40 px strip at the top of the primary
/// screen, as Taskless's bar does (without `ABM_SETPOS`, which would move
/// windows).
fn client() -> Result<()> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("STATIC"),
            w!("spike app bar"),
            WS_POPUP,
            0,
            0,
            10,
            10,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        let mut data = APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            hWnd: hwnd,
            uCallbackMessage: WM_APP + 1,
            ..Default::default()
        };
        let new = SHAppBarMessage(ABM_NEW, &mut data);
        data.uEdge = ABE_TOP;
        data.rc = RECT {
            left: 0,
            top: 0,
            right: GetSystemMetrics(SM_CXSCREEN),
            bottom: 40,
        };
        let query = SHAppBarMessage(ABM_QUERYPOS, &mut data);
        println!(
            "client: ABM_NEW {new}, ABM_QUERYPOS {query} -> rect {:?}",
            data.rc
        );
        SHAppBarMessage(ABM_REMOVE, &mut data);
        let _ = DestroyWindow(hwnd);
    }
    Ok(())
}

fn appbar_answers() -> String {
    unsafe {
        let mut data = APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            ..Default::default()
        };
        let state = SHAppBarMessage(ABM_GETSTATE, &mut data);
        let mut pos = APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            ..Default::default()
        };
        let ok = SHAppBarMessage(ABM_GETTASKBARPOS, &mut pos);
        format!(
            "ABM_GETSTATE {state}, ABM_GETTASKBARPOS {ok} edge {} rect {:?}",
            pos.uEdge, pos.rc
        )
    }
}

/// Draws an icon into a 32 px 32-bit DIB, reports how many pixels it
/// covered, and writes it as a BMP.
fn draw_icon(icon: HICON) {
    unsafe {
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: 32,
                biHeight: -32,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        if let Ok(dib) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
            let old = SelectObject(dc, HGDIOBJ(dib.0));
            let drawn = DrawIconEx(dc, 0, 0, icon, 32, 32, 0, None, DI_NORMAL);
            let px = std::slice::from_raw_parts(bits as *const u8, 32 * 32 * 4);
            let covered = px.as_chunks::<4>().0.iter().filter(|p| p[3] > 0).count();
            println!("copied foreign icon: DrawIconEx {drawn:?}, {covered} of 1024 pixels covered");
            let mut bmp = Vec::new();
            let size = 54 + px.len() as u32;
            bmp.extend_from_slice(b"BM");
            bmp.extend_from_slice(&size.to_le_bytes());
            bmp.extend_from_slice(&0u32.to_le_bytes());
            bmp.extend_from_slice(&54u32.to_le_bytes());
            bmp.extend_from_slice(&40u32.to_le_bytes());
            bmp.extend_from_slice(&32i32.to_le_bytes());
            bmp.extend_from_slice(&(-32i32).to_le_bytes());
            bmp.extend_from_slice(&1u16.to_le_bytes());
            bmp.extend_from_slice(&32u16.to_le_bytes());
            bmp.extend_from_slice(&[0u8; 24]);
            bmp.extend_from_slice(px);
            let _ = std::fs::write("tray_spike_icon.bmp", bmp);
            SelectObject(dc, old);
            let _ = DeleteObject(HGDIOBJ(dib.0));
        }
        let _ = DeleteDC(dc);
        ReleaseDC(None, screen);
    }
}

fn wide(data: &[u8], offset: usize, chars: usize) -> String {
    let end = (offset + chars * 2).min(data.len());
    if offset >= end {
        return String::new();
    }
    let units: Vec<u16> = data[offset..end]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .take_while(|&u| u != 0)
        .collect();
    String::from_utf16_lossy(&units)
}

fn u32_at(data: &[u8], offset: usize) -> u32 {
    data.get(offset..offset + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .unwrap_or(0)
}

/// Where the test icon's GUID, state and version sit in the raw message.
fn locate(data: &[u8]) {
    let guid = TEST_GUID.to_u128().to_le_bytes();
    // GUID in memory: Data1 (LE u32), Data2 (LE u16), Data3 (LE u16), Data4.
    let g = TEST_GUID;
    let mut want = Vec::new();
    want.extend_from_slice(&g.data1.to_le_bytes());
    want.extend_from_slice(&g.data2.to_le_bytes());
    want.extend_from_slice(&g.data3.to_le_bytes());
    want.extend_from_slice(&g.data4);
    let _ = guid;
    let at = data.windows(16).position(|w| w == want.as_slice());
    println!(
        "  raw test icon: GUID at {at:?}, u32 at 288 (state) {:#x}, 292 (mask) {:#x}, \
         808 (version) {}, 960 {:#x}",
        u32_at(data, 288),
        u32_at(data, 292),
        u32_at(data, 808),
        u32_at(data, 960)
    );
}

unsafe extern "system" fn tray_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let explorer = HWND(EXPLORER.with(|e| e.get()) as _);
    if msg == WM_COPYDATA {
        let cds = unsafe { &*(lp.0 as *const COPYDATASTRUCT) };
        let data = unsafe {
            std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize)
        };
        let what = match cds.dwData {
            0 => "app bar message".to_string(),
            1 => {
                let message = u32_at(data, 4);
                let owner = u32_at(data, 12);
                let flags = u32_at(data, 20);
                let icon = u32_at(data, 28);
                let tip = wide(data, 32, 128);
                if tip == "Taskless spike" && message == 4 && !DUMPED.with(|d| d.get()) {
                    DUMPED.with(|d| d.set(true));
                    locate(data);
                } else if tip == "Taskless spike" && message == 0 {
                    locate(data);
                }
                // Copy the first icon from another process while its owner
                // still waits on this call.
                if tip != "Taskless spike"
                    && flags & 2 != 0
                    && icon != 0
                    && COPIED.with(|c| c.get()) == 0
                {
                    let copy =
                        unsafe { CopyIcon(HICON(icon as usize as _)) }.unwrap_or_default();
                    COPIED.with(|c| c.set(copy.0 as isize));
                }
                let alive = unsafe { IsWindow(Some(HWND(owner as usize as _))) }.as_bool();
                format!(
                    "tray icon: signature ok {}, message {message}, hWnd {owner:#x} (alive \
                     {alive}), uID {}, flags {flags:#x}, hIcon {icon:#x}, tip {tip:?}",
                    u32_at(data, 0) as i32 == SIGNATURE,
                    u32_at(data, 16),
                )
            }
            n => format!("dwData {n}"),
        };
        let mut result = 0usize;
        let sent = unsafe {
            SendMessageTimeoutW(
                explorer,
                WM_COPYDATA,
                wp,
                lp,
                SMTO_ABORTIFHUNG,
                2000,
                Some(&mut result),
            )
        };
        println!(
            "  WM_COPYDATA {} bytes, {what} -> Explorer answered {result} (sent {})",
            cds.cbData,
            sent.0 != 0
        );
        return LRESULT(result as isize);
    }
    if msg >= WM_USER {
        println!("  message {msg:#x} wp {:#x} lp {:#x}, forwarded", wp.0, lp.0);
        let mut result = 0usize;
        unsafe {
            SendMessageTimeoutW(
                explorer,
                msg,
                wp,
                lp,
                SMTO_ABORTIFHUNG,
                2000,
                Some(&mut result),
            )
        };
        return LRESULT(result as isize);
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}
