//! Diagnostic: what does `Shell_NotifyIconGetRect` answer for an icon, and
//! does the question reach the tray host? Adds a test icon, asks for its
//! rectangle (by window and ID, then by GUID), prints the answers, removes
//! the icon. Check Taskless's log for "tray host: icon position asked".
//!
//! cargo run --release --example icon_rect

use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

const TEST_GUID: GUID = GUID::from_u128(0x7a5c1e55_4321_5678_9abc_def012345679);

fn main() -> Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let instance = GetModuleHandleW(None)?;
        let owner = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            w!("icon rect probe"),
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
            uID: 9,
            uFlags: NIF_ICON | NIF_TIP | NIF_MESSAGE,
            uCallbackMessage: WM_APP + 9,
            hIcon: LoadIconW(None, IDI_APPLICATION)?,
            ..Default::default()
        };
        let tip: Vec<u16> = "Icon rect probe".encode_utf16().collect();
        nid.szTip[..tip.len()].copy_from_slice(&tip);
        println!("NIM_ADD -> {:?}", Shell_NotifyIconW(NIM_ADD, &nid));
        let id = NOTIFYICONIDENTIFIER {
            cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
            hWnd: owner,
            uID: 9,
            ..Default::default()
        };
        match Shell_NotifyIconGetRect(&id) {
            Ok(r) => println!("by window and ID: {r:?}"),
            Err(e) => println!("by window and ID: error {e}"),
        }
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        // The same with a GUID.
        nid.uFlags |= NIF_GUID;
        nid.guidItem = TEST_GUID;
        println!("NIM_ADD (GUID) -> {:?}", Shell_NotifyIconW(NIM_ADD, &nid));
        let id = NOTIFYICONIDENTIFIER {
            cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
            guidItem: TEST_GUID,
            ..Default::default()
        };
        match Shell_NotifyIconGetRect(&id) {
            Ok(r) => println!("by GUID: {r:?}"),
            Err(e) => println!("by GUID: error {e}"),
        }
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        let mut cursor = POINT::default();
        let _ = GetCursorPos(&mut cursor);
        println!("cursor now at {cursor:?}");
        let _ = DestroyWindow(owner);
    }
    Ok(())
}
