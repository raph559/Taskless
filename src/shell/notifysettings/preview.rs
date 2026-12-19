//! A read-only view of the tray before Taskless takes it over. Explorer
//! keeps PNGs even for uninstalled apps. Only use one if Explorer still
//! recognises its GUID or its live window and ID.

use super::{string, visit};
use crate::shell::{apps, taskbar, trayhost};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

#[derive(Clone)]
pub struct Snapshot {
    pub png: Vec<u8>,
    pub promoted: bool,
}

pub fn icons(mut windows: Vec<HWND>) -> Option<Vec<Snapshot>> {
    let explorer = taskbar::explorer_tray()?;
    // Some tray owners have only a message window, missed by EnumWindows.
    let mut after = None;
    while let Ok(w) = unsafe { FindWindowExW(Some(HWND_MESSAGE), after, None, None) } {
        windows.push(w);
        after = Some(w);
    }
    let pid = |w| {
        let mut id = 0;
        unsafe { GetWindowThreadProcessId(w, Some(&mut id)) };
        id
    };
    let shell = pid(explorer);
    let mut processes = HashMap::<u32, Vec<HWND>>::new();
    for w in windows {
        let id = pid(w);
        if id != shell && id != 0 {
            processes.entry(id).or_default().push(w);
        }
    }
    let mut owners = HashMap::<String, Vec<HWND>>::new();
    for (id, handles) in processes {
        if let Some(path) = apps::process_path(id) {
            owners
                .entry(path.to_lowercase())
                .or_default()
                .extend(handles);
        }
    }

    let mut candidates = Vec::new();
    visit(|key, setting| {
        let Some(handles) = owners.get(&setting.exe) else {
            return;
        };
        let keys = if let Some(s) = string(key, w!("IconGuid")) {
            let Ok(value) = u128::from_str_radix(&s.trim_matches(['{', '}']).replace('-', ""), 16)
            else {
                return;
            };
            vec![Query::new(0, 0, GUID::from_u128(value))]
        } else if let Some(uid) = setting.uid {
            handles
                .iter()
                .map(|w| Query::new(w.0 as u32, uid, GUID::zeroed()))
                .collect()
        } else {
            return;
        };
        if let Some(png) = snapshot(key) {
            candidates.push((
                keys,
                Snapshot {
                    png,
                    promoted: setting.promoted,
                },
            ));
        }
    });
    let deadline = Instant::now() + Duration::from_millis(100);
    active_icons(candidates, |q| {
        if Instant::now() >= deadline {
            None
        } else {
            q.registered(explorer)
        }
    })
}

// Keep the last complete snapshot when Explorer times out. The same UID
// can belong to several instances, but a GUID names just one tray icon.
fn active_icons(
    mut candidates: Vec<(Vec<Query>, Snapshot)>,
    mut registered: impl FnMut(&Query) -> Option<bool>,
) -> Option<Vec<Snapshot>> {
    candidates.sort_by_key(|(_, icon)| !icon.promoted);
    let mut seen = HashSet::new();
    let mut icons = Vec::new();
    for (keys, icon) in candidates {
        for key in keys {
            if seen.insert(key) && registered(&key)? {
                icons.push(icon.clone());
            }
        }
    }
    Some(icons)
}

fn snapshot(key: HKEY) -> Option<Vec<u8>> {
    let mut size = 0;
    let read = |size: &mut u32, data| unsafe {
        RegGetValueW(
            key,
            None,
            w!("IconSnapshot"),
            RRF_RT_REG_BINARY,
            None,
            data,
            Some(size),
        )
    };
    if read(&mut size, None) != ERROR_SUCCESS || !(8..=256 * 1024).contains(&size) {
        return None;
    }
    let mut bytes = vec![0u8; size as usize];
    if read(&mut size, Some(bytes.as_mut_ptr().cast())) != ERROR_SUCCESS {
        return None;
    }
    bytes.truncate(size as usize);
    bytes.starts_with(b"\x89PNG\r\n\x1a\n").then_some(bytes)
}

// Shell_NotifyIconGetRect's size request on x64. Ask Explorer directly,
// even in --welcome-preview: our own tray host returns the bar's location
// for *any* key so apps always have an anchor (trayhost::icon_rect_answer).
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Query {
    signature: u32,
    message: u32,
    size: u32,
    reserved: u32,
    owner: u32,
    uid: u32,
    guid: GUID,
}

impl Query {
    fn new(owner: u32, uid: u32, guid: GUID) -> Self {
        Self {
            signature: crate::tray::SIGNATURE,
            message: 2,
            size: 32,
            reserved: 0,
            owner,
            uid,
            guid,
        }
    }

    fn registered(&self, explorer: HWND) -> Option<bool> {
        let data = COPYDATASTRUCT {
            dwData: trayhost::COPYDATA_ICON_RECT,
            cbData: size_of::<Self>() as u32,
            lpData: std::ptr::from_ref(self).cast_mut().cast(),
        };
        let mut size = 0;
        let sent = unsafe {
            SendMessageTimeoutW(
                explorer,
                WM_COPYDATA,
                WPARAM(0),
                LPARAM(std::ptr::from_ref(&data) as isize),
                SMTO_ABORTIFHUNG | SMTO_BLOCK,
                15,
                Some(&mut size),
            )
        };
        (sent.0 != 0).then_some(size != 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_keys_duplicates_and_distinct_instances() {
        let guid = Query::new(0, 0, GUID::from_u128(123));
        let id = |owner| Query::new(owner, 42, GUID::zeroed());
        let image = |promoted| Snapshot {
            png: Vec::new(),
            promoted,
        };
        let candidates = vec![
            (vec![guid], image(false)),
            (vec![id(1), id(2), id(3)], image(false)),
            (vec![guid], image(true)),
        ];
        let icons = active_icons(candidates.clone(), |q| Some(q.owner != 2)).unwrap();
        assert_eq!(icons.len(), 3);
        assert!(icons[0].promoted && !icons[1].promoted && !icons[2].promoted);
        assert!(active_icons(candidates, |q| (q.owner != 2).then_some(true)).is_none());
    }

    #[test]
    fn explorer_size_request_uses_the_x64_shell_layout() {
        assert_eq!(size_of::<Query>(), 40);
        assert_eq!(std::mem::offset_of!(Query, owner), 16);
        assert_eq!(std::mem::offset_of!(Query, uid), 20);
        assert_eq!(std::mem::offset_of!(Query, guid), 24);
    }
}
