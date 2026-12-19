//! Which tray icons the user chose to show on the Windows taskbar
//! (Settings > Personalization > Taskbar > Other system tray icons), read
//! from `HKCU\Control Panel\NotifyIconSettings`. Each subkey names an
//! executable (its folder sometimes as a known-folder GUID) and, for icons
//! the user turned on, `IsPromoted` = 1. Missing means off.

use windows::Win32::Foundation::*;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Shell::*;
use windows::core::*;

pub mod preview;

/// One remembered icon: its executable (lower case), its ID if recorded,
/// and whether it is shown on the taskbar.
#[derive(Clone, Debug, PartialEq)]
pub struct Setting {
    pub exe: String,
    pub uid: Option<u32>,
    pub promoted: bool,
}

pub fn read() -> Vec<Setting> {
    let mut out = Vec::new();
    visit(|_, setting| out.push(setting));
    out
}

// Keep the binary icon data out of the running shell's settings reads.
fn visit(mut each: impl FnMut(HKEY, Setting)) {
    unsafe {
        let mut root = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("Control Panel\\NotifyIconSettings"),
            None,
            KEY_READ,
            &mut root,
        ) != ERROR_SUCCESS
        {
            return;
        }
        let mut i = 0;
        loop {
            let mut name = [0u16; 64];
            let mut len = name.len() as u32;
            if RegEnumKeyExW(
                root,
                i,
                Some(PWSTR(name.as_mut_ptr())),
                &mut len,
                None,
                None,
                None,
                None,
            ) != ERROR_SUCCESS
            {
                break;
            }
            i += 1;
            let mut key = HKEY::default();
            if RegOpenKeyExW(root, PCWSTR(name.as_ptr()), None, KEY_READ, &mut key)
                != ERROR_SUCCESS
            {
                continue;
            }
            if let Some(path) = string(key, w!("ExecutablePath")) {
                each(key, Setting {
                    exe: expand(&path).to_lowercase(),
                    uid: dword(key, w!("UID")),
                    promoted: dword(key, w!("IsPromoted")) == Some(1),
                });
            }
            let _ = RegCloseKey(key);
        }
        let _ = RegCloseKey(root);
    }
}

/// Whether the icon (`uid` of the app at `exe`) is shown on the taskbar:
/// the entry with the same ID if there is one, else any for the app.
pub fn promoted(settings: &[Setting], exe: &str, uid: u32) -> bool {
    let exe = exe.to_lowercase();
    let same: Vec<&Setting> = settings.iter().filter(|s| s.exe == exe).collect();
    match same.iter().find(|s| s.uid == Some(uid)) {
        Some(s) => s.promoted,
        None => same.iter().any(|s| s.promoted),
    }
}

/// "{7C5A40EF-...}\Steam\steam.exe" -> "C:\Program Files (x86)\Steam\steam.exe".
fn expand(path: &str) -> String {
    let Some(rest) = path.strip_prefix('{') else {
        return path.to_string();
    };
    let Some((guid, tail)) = rest.split_once('}') else {
        return path.to_string();
    };
    let Ok(value) = u128::from_str_radix(&guid.replace('-', ""), 16) else {
        return path.to_string();
    };
    let folder = unsafe {
        SHGetKnownFolderPath(&GUID::from_u128(value), KNOWN_FOLDER_FLAG(0), None)
            .ok()
            .map(|p| {
                let s = p.to_string().unwrap_or_default();
                windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as _));
                s
            })
    };
    match folder {
        Some(f) => format!("{f}{tail}"),
        None => path.to_string(),
    }
}

fn string(key: HKEY, name: PCWSTR) -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    let ok = unsafe {
        RegQueryValueExW(
            key,
            name,
            None,
            None,
            Some(buf.as_mut_ptr() as *mut u8),
            Some(&mut size),
        )
    };
    (ok == ERROR_SUCCESS).then(|| {
        let len = (size as usize / 2).min(buf.len());
        String::from_utf16_lossy(&buf[..len])
            .trim_end_matches('\0')
            .to_string()
    })
}

fn dword(key: HKEY, name: PCWSTR) -> Option<u32> {
    let mut value = 0u32;
    let mut size = 4u32;
    let ok = unsafe {
        RegQueryValueExW(
            key,
            name,
            None,
            None,
            Some(&mut value as *mut u32 as *mut u8),
            Some(&mut size),
        )
    };
    (ok == ERROR_SUCCESS).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_by_id_then_by_app() {
        let s = |exe: &str, uid: Option<u32>, promoted| Setting {
            exe: exe.into(),
            uid,
            promoted,
        };
        let settings = vec![
            s("c:\\a\\ear.exe", Some(0), true),
            s("c:\\steam\\steam.exe", Some(1), false),
            s("c:\\x\\two.exe", Some(1), false),
            s("c:\\x\\two.exe", Some(2), true),
        ];
        assert!(promoted(&settings, "C:\\A\\Ear.exe", 0));
        assert!(!promoted(&settings, "c:\\steam\\steam.exe", 1));
        assert!(!promoted(&settings, "c:\\x\\two.exe", 1));
        assert!(promoted(&settings, "c:\\x\\two.exe", 2));
        // Not in the list: off, as on Windows.
        assert!(!promoted(&settings, "c:\\new\\app.exe", 1));
    }
}
