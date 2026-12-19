//! Starting Taskless at sign-in, through the per-user `Run` key
//! (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`). The entry is
//! kept in step with `general.start_at_login` and with where the running
//! executable lives; turning it off in Settings > Apps > Startup still
//! wins, as Windows keeps that choice elsewhere.

use windows::Win32::Foundation::*;
use windows::Win32::System::Registry::*;
use windows::core::*;

const KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const VALUE: PCWSTR = w!("Taskless");

/// Adds, updates or removes the sign-in entry. Debug builds never touch
/// it: they live in `target\debug` and come and go.
pub fn sync(enabled: bool) {
    if cfg!(debug_assertions) {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let want = format!("\"{}\"", exe.display());
    let current = read();
    if enabled && current.as_deref() != Some(want.as_str()) {
        if write(&want) {
            crate::log!("start at sign-in: on ({want})");
        } else {
            crate::log!("start at sign-in: could not write the Run key");
        }
    } else if !enabled && current.is_some() {
        remove();
        crate::log!("start at sign-in: off");
    }
}

fn open(access: REG_SAM_FLAGS) -> Option<HKEY> {
    let mut key = HKEY::default();
    unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, KEY, None, access, &mut key) }
        .ok()
        .ok()?;
    Some(key)
}

fn read() -> Option<String> {
    let key = open(KEY_QUERY_VALUE)?;
    let mut buf = [0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    let mut kind = REG_VALUE_TYPE::default();
    let ok = unsafe {
        RegQueryValueExW(
            key,
            VALUE,
            None,
            Some(&mut kind),
            Some(buf.as_mut_ptr() as *mut u8),
            Some(&mut size),
        )
    };
    unsafe {
        let _ = RegCloseKey(key);
    }
    ok.ok().ok()?;
    let len = (size as usize / 2).min(buf.len());
    let s = String::from_utf16_lossy(&buf[..len]);
    Some(s.trim_end_matches('\0').to_string())
}

fn write(value: &str) -> bool {
    let Some(key) = open(KEY_SET_VALUE) else {
        return false;
    };
    let data: Vec<u16> = value.encode_utf16().chain(Some(0)).collect();
    let bytes =
        unsafe { std::slice::from_raw_parts(data.as_ptr() as *const u8, data.len() * 2) };
    let ok = unsafe { RegSetValueExW(key, VALUE, None, REG_SZ, Some(bytes)) };
    unsafe {
        let _ = RegCloseKey(key);
    }
    ok == ERROR_SUCCESS
}

fn remove() {
    if let Some(key) = open(KEY_SET_VALUE) {
        unsafe {
            let _ = RegDeleteValueW(key, VALUE);
            let _ = RegCloseKey(key);
        }
    }
}
