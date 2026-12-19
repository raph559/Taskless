//! Use Explorer's context menu for apps, files and folders in Start.
//! It supplies commands such as Open, Run as administrator, Open file
//! location, Uninstall, Copy as path, Properties and shell extensions.
//!
//! Its items are read out of the menu the shell fills, to be shown in
//! Taskless's own menu; the one chosen is carried out by the shell. Items
//! with a submenu ("Send to", "Open with") or drawn by their extension,
//! with no words, are left out, as are the pins to Windows's Start and
//! taskbar, which Taskless replaces.

use windows::Win32::Foundation::*;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

/// The shell's command ids start here (Taskless's own are below).
const FIRST: u32 = 1;
const LAST: u32 = 0x7FFF;

/// One item read from the shell's menu.
#[derive(Clone, Debug, PartialEq)]
pub struct ShellItem {
    pub id: u32,
    pub label: String,
    /// The shell's name for it ("open", "runas", "properties"), when it
    /// has one.
    pub verb: String,
    /// The app-provided icon's side length and premultiplied BGRA pixels.
    pub image: Option<(u32, Vec<u8>)>,
}

/// The shell's menu for one item, kept until an item is chosen.
pub struct ShellMenu {
    menu: IContextMenu,
    popup: HMENU,
    pub items: Vec<ShellItem>,
}

impl Drop for ShellMenu {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyMenu(self.popup);
        }
    }
}

/// Taskless handles pinning to Start and the dock. Skip "Create shortcut"
/// because Windows prompts for a desktop shortcut when the original
/// location cannot hold one.
const SKIPPED: &[&str] = &["pintostartscreen", "unpinfromstartscreen", "taskbarpin", "taskbarunpin", "pintohome", "link"];

/// A label as a menu shows it: without the access key's "&" and the
/// shortcut after a tab.
pub fn clean_label(raw: &str) -> String {
    let text = raw.split('\t').next().unwrap_or("");
    // "開く(&O)": the access key in brackets, as some languages write it.
    let text = match (text.rfind("(&"), text.ends_with(')')) {
        (Some(i), true) if text[i..].chars().count() == 4 => &text[..i],
        _ => text,
    };
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '&' {
            if chars.peek() == Some(&'&') {
                out.push('&');
                chars.next();
            }
            continue;
        }
        out.push(c);
    }
    out.trim().to_string()
}

/// The shell's menu for `target`, a path or a shell parsing name
/// ("shell:AppsFolder\..."). Needs COM (STA) on the calling thread.
pub fn open(target: &str, owner: HWND) -> Option<ShellMenu> {
    unsafe {
        let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
        SHParseDisplayName(&HSTRING::from(target), None, &mut pidl, 0, None).ok()?;
        let free = scopeguard(pidl);
        let mut child: *mut ITEMIDLIST = std::ptr::null_mut();
        let folder: IShellFolder = SHBindToParent(free.0, Some(&mut child)).ok()?;
        let menu: IContextMenu = folder.GetUIObjectOf(owner, &[child as *const _], None).ok()?;
        let popup = CreatePopupMenu().ok()?;
        if menu.QueryContextMenu(popup, 0, FIRST, LAST, CMF_NORMAL | CMF_EXTENDEDVERBS).is_err() {
            let _ = DestroyMenu(popup);
            return None;
        }
        let mut items = Vec::new();
        let count = GetMenuItemCount(Some(popup)).max(0) as u32;
        for k in 0..count {
            let mut text = [0u16; 260];
            let mut info = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_FTYPE | MIIM_ID | MIIM_STATE | MIIM_SUBMENU | MIIM_STRING | MIIM_BITMAP,
                dwTypeData: PWSTR(text.as_mut_ptr()),
                cch: text.len() as u32,
                ..Default::default()
            };
            if GetMenuItemInfoW(popup, k, true, &mut info).is_err() {
                continue;
            }
            let separator = info.fType.0 & MFT_SEPARATOR.0 != 0;
            if separator {
                items.push(ShellItem { id: 0, label: String::new(), verb: String::new(), image: None });
                continue;
            }
            if !info.hSubMenu.is_invalid()
                || info.fState.0 & MFS_DISABLED.0 != 0
                || info.fType.0 & MFT_OWNERDRAW.0 != 0
                || !(FIRST..=LAST).contains(&info.wID)
            {
                continue;
            }
            let label = clean_label(&String::from_utf16_lossy(&text[..info.cch as usize]));
            if label.is_empty() {
                continue;
            }
            let mut verb = [0u16; 64];
            let _ = menu.GetCommandString(
                (info.wID - FIRST) as usize,
                GCS_VERBW,
                None,
                PSTR(verb.as_mut_ptr().cast()),
                verb.len() as u32,
            );
            let end = verb.iter().position(|&c| c == 0).unwrap_or(verb.len());
            let verb = String::from_utf16_lossy(&verb[..end]).to_lowercase();
            if SKIPPED.contains(&verb.as_str()) {
                continue;
            }
            let image = picture(info.hbmpItem);
            items.push(ShellItem { id: info.wID, label, verb, image });
        }
        Some(ShellMenu { menu, popup, items: tidy(items) })
    }
}

/// A menu item's bitmap as square premultiplied BGRA pixels. The
/// HBMMENU_* stand-ins (small numbers: drawn on demand, system glyphs)
/// have none.
fn picture(bitmap: windows::Win32::Graphics::Gdi::HBITMAP) -> Option<(u32, Vec<u8>)> {
    use windows::Win32::Graphics::Gdi::*;
    if (bitmap.0 as isize).unsigned_abs() <= 12 {
        return None;
    }
    unsafe {
        let mut info = BITMAP::default();
        if GetObjectW(bitmap.into(), size_of::<BITMAP>() as i32, Some(&mut info as *mut _ as *mut _)) == 0 {
            return None;
        }
        let (w, h) = (info.bmWidth, info.bmHeight.abs());
        if w <= 0 || h <= 0 || w > 256 || h > 256 {
            return None;
        }
        let mut header = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut px = vec![0u8; (w * h * 4) as usize];
        let dc = GetDC(None);
        let rows = GetDIBits(dc, bitmap, 0, h as u32, Some(px.as_mut_ptr().cast()), &mut header, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        if rows == 0 {
            return None;
        }
        // No alpha at all: an opaque picture.
        if px.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
            for p in px.as_chunks_mut::<4>().0 {
                p[3] = 255;
            }
        }
        Some(square(&px, w as u32, h as u32))
    }
}

/// `px` (w by h) centred in a square.
fn square(px: &[u8], w: u32, h: u32) -> (u32, Vec<u8>) {
    let side = w.max(h);
    let mut out = vec![0u8; (side * side * 4) as usize];
    let (dx, dy) = ((side - w) / 2, (side - h) / 2);
    for y in 0..h {
        let from = (y * w * 4) as usize;
        let to = (((y + dy) * side + dx) * 4) as usize;
        out[to..to + (w * 4) as usize].copy_from_slice(&px[from..from + (w * 4) as usize]);
    }
    (side, out)
}

/// No separator first, last or twice in a row.
fn tidy(items: Vec<ShellItem>) -> Vec<ShellItem> {
    let mut out: Vec<ShellItem> = Vec::new();
    for i in items {
        if i.id == 0 && out.last().is_none_or(|l| l.id == 0) {
            continue;
        }
        out.push(i);
    }
    while out.last().is_some_and(|l| l.id == 0) {
        out.pop();
    }
    out
}

impl ShellMenu {
    /// Carries out item `id` (one of `items`), as if chosen in Explorer's
    /// menu at `at`.
    pub fn invoke(&self, id: u32, owner: HWND, at: POINT) -> bool {
        let info = CMINVOKECOMMANDINFOEX {
            cbSize: size_of::<CMINVOKECOMMANDINFOEX>() as u32,
            // CMIC_MASK_UNICODE is SEE_MASK_UNICODE (0x4000).
            fMask: SEE_MASK_UNICODE | CMIC_MASK_PTINVOKE,
            hwnd: owner,
            lpVerb: PCSTR((id - FIRST) as usize as *const u8),
            lpVerbW: PCWSTR((id - FIRST) as usize as *const u16),
            nShow: SW_SHOWNORMAL.0,
            ptInvoke: at,
            ..Default::default()
        };
        unsafe {
            // Taskless never takes the focus: what the command opens may
            // come to the front all the same.
            let _ = windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(
                windows::Win32::UI::WindowsAndMessaging::ASFW_ANY,
            );
            self.menu.InvokeCommand(&info as *const _ as *const CMINVOKECOMMANDINFO).is_ok()
        }
    }
}

/// Show launch commands, move and copy actions, then properties.
///
/// Empty strings separate groups. App-specific commands stay under
/// "More options" to keep the first menu short.
const MAIN: &[&str] = &[
    "open",
    "opennewwindow",
    "openas",
    "runas",
    "openfilelocation",
    TERMINAL,
    "",
    "copyaspath",
    "cut",
    "copy",
    "delete",
    "uninstall",
    "",
    "properties",
];

/// Windows Terminal's "Open in Terminal", named by its id.
const TERMINAL: &str = "{9f156763-7844-4dc4-b2b1-901f640f5155}";

/// The shell's items split in two: the main ones, in `MAIN`'s order with
/// separators between their groups, and the others, as the shell had
/// them.
pub fn split(items: &[ShellItem]) -> (Vec<ShellItem>, Vec<ShellItem>) {
    let sep = || ShellItem { id: 0, label: String::new(), verb: String::new(), image: None };
    let mut main = Vec::new();
    for verb in MAIN {
        if verb.is_empty() {
            main.push(sep());
        } else if let Some(i) = items.iter().find(|i| i.id != 0 && i.verb == *verb) {
            main.push(i.clone());
        }
    }
    let others = items
        .iter()
        .filter(|i| i.id == 0 || !MAIN.contains(&i.verb.as_str()) || i.verb.is_empty())
        .cloned()
        .collect();
    (tidy(main), tidy(others))
}

/// An item's glyph by its verb, else none.
pub fn glyph(verb: &str) -> Option<char> {
    Some(match verb {
        "open" | "opennewwindow" | "explore" => '\u{E8A7}',
        "openas" => '\u{E7AC}',
        TERMINAL => '\u{E756}',
        "runas" | "runasuser" => '\u{E7EF}',
        "opencontaining" | "openfilelocation" => '\u{E838}',
        "uninstall" => '\u{E74D}',
        "copyaspath" => '\u{E8C8}',
        "copy" => '\u{E8C8}',
        "cut" => '\u{E8C6}',
        "delete" => '\u{E74D}',
        "rename" => '\u{E8AC}',
        "properties" => '\u{E946}',
        "print" => '\u{E749}',
        "edit" => '\u{E70F}',
        "link" => '\u{E71B}',
        _ => return None,
    })
}

/// Frees an item id list when dropped.
struct Pidl(*mut ITEMIDLIST);

fn scopeguard(p: *mut ITEMIDLIST) -> Pidl {
    Pidl(p)
}

impl Drop for Pidl {
    fn drop(&mut self) {
        unsafe { windows::Win32::System::Com::CoTaskMemFree(Some(self.0 as _)) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_lose_their_access_keys() {
        assert_eq!(clean_label("&Open"), "Open");
        assert_eq!(clean_label("Run as &administrator"), "Run as administrator");
        assert_eq!(clean_label("Copy &as path\tCtrl+Shift+C"), "Copy as path");
        assert_eq!(clean_label("Tom && Jerry"), "Tom & Jerry");
        assert_eq!(clean_label("開く(&O)"), "開く");
    }

    #[test]
    fn main_items_first_the_rest_behind() {
        let item = |id, verb: &str| ShellItem { id, label: verb.into(), verb: verb.into(), image: None };
        let sep = || ShellItem { id: 0, label: String::new(), verb: String::new(), image: None };
        let shell = [
            item(1, "open"),
            item(2, "mobadiff"),
            item(3, ""),
            sep(),
            item(4, "copyaspath"),
            item(5, "properties"),
            item(6, "cut"),
        ];
        let (main, more) = split(&shell);
        let verbs: Vec<&str> = main.iter().map(|i| i.verb.as_str()).collect();
        assert_eq!(verbs, ["open", "", "copyaspath", "cut", "", "properties"]);
        let ids: Vec<u32> = more.iter().map(|i| i.id).collect();
        assert_eq!(ids, [2, 3]);
    }

    #[test]
    fn separators_only_between_items() {
        let sep = || ShellItem { id: 0, label: String::new(), verb: String::new(), image: None };
        let item = |id| ShellItem { id, label: "x".into(), verb: String::new(), image: None };
        let ids: Vec<u32> = tidy(vec![sep(), item(1), sep(), sep(), item(2), sep()]).iter().map(|i| i.id).collect();
        assert_eq!(ids, [1, 0, 2]);
    }
}
