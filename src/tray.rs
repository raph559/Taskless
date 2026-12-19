//! Tray icons (the notification area), shown in the top bar.
//!
//! Apps add their icons with `Shell_NotifyIcon`, which finds the window of
//! class `Shell_TrayWnd` and sends it `WM_COPYDATA`. A helper process
//! (`taskless --tray-host`, see `shell::trayhost`) owns a second such
//! window, placed before Explorer's so it is the one found, and forwards
//! every message to Explorer unchanged. It has to be another process: app
//! bar messages from the process that owns that window lose their answer
//! (measured with `examples/tray_spike.rs`), and Taskless's bars use them.
//!
//! The helper keeps each icon's full state, renders its image to pixels
//! while the app still waits on the call, and sends Taskless a snapshot
//! whenever an icon changes, over a pipe. Taskless draws them and, on a
//! click, posts the icon's callback message to its app, as Explorer does.

use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// `dwData` of the `WM_COPYDATA` that `Shell_NotifyIcon` sends.
pub const COPYDATA_NOTIFY: usize = 1;
pub const SIGNATURE: u32 = 0x34753423;
/// Size of the message up to the end of `hBalloonIcon` (the system sends
/// more, 1484 bytes on Windows 11).
const NOTIFY_MIN: usize = 964;

pub const NIM_ADD: u32 = 0;
pub const NIM_MODIFY: u32 = 1;
pub const NIM_DELETE: u32 = 2;
pub const NIM_SETVERSION: u32 = 4;
const NIF_MESSAGE: u32 = 0x1;
const NIF_ICON: u32 = 0x2;
const NIF_TIP: u32 = 0x4;
const NIF_STATE: u32 = 0x8;
const NIF_GUID: u32 = 0x20;
/// Only meaningful with version 4, so it tells the version of icons
/// added before the tray host started (whose `NIM_SETVERSION` it missed).
const NIF_SHOWTIP: u32 = 0x80;
const NIS_HIDDEN: u32 = 0x1;
const NIN_SELECT: u32 = WM_USER;

/// One `Shell_NotifyIcon` call as it arrives. The layout uses 32-bit
/// handles whatever the caller's bitness; offsets were checked against a
/// test icon with known values (`examples/tray_spike.rs`).
#[derive(Clone, Debug, PartialEq)]
pub struct Notify {
    pub message: u32,
    pub owner: u32,
    pub uid: u32,
    pub flags: u32,
    pub callback: u32,
    pub icon: u32,
    pub tip: String,
    pub state: u32,
    pub state_mask: u32,
    pub version: u32,
    pub guid: [u8; 16],
}

impl Notify {
    pub fn key(&self) -> Key {
        if self.flags & NIF_GUID != 0 {
            Key::Guid(self.guid)
        } else {
            Key::Id(self.owner, self.uid)
        }
    }

    pub fn has_icon(&self) -> bool {
        self.flags & NIF_ICON != 0 && self.icon != 0
    }
}

fn u32_at(data: &[u8], offset: usize) -> u32 {
    data.get(offset..offset + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .unwrap_or(0)
}

fn wide_at(data: &[u8], offset: usize, chars: usize) -> String {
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

/// Reads a `Shell_NotifyIcon` message (`WM_COPYDATA` with dwData 1).
pub fn parse_notify(data: &[u8]) -> Option<Notify> {
    if data.len() < NOTIFY_MIN || u32_at(data, 0) != SIGNATURE {
        return None;
    }
    let mut guid = [0u8; 16];
    guid.copy_from_slice(&data[944..960]);
    Some(Notify {
        message: u32_at(data, 4),
        owner: u32_at(data, 12),
        uid: u32_at(data, 16),
        flags: u32_at(data, 20),
        callback: u32_at(data, 24),
        icon: u32_at(data, 28),
        tip: wide_at(data, 32, 128),
        state: u32_at(data, 288),
        state_mask: u32_at(data, 292),
        version: u32_at(data, 808),
        guid,
    })
}

/// How an icon is identified: by GUID if it has one, else by its window
/// and ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Guid([u8; 16]),
    Id(u32, u32),
}

/// An icon's full state.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Icon {
    pub owner: u32,
    pub uid: u32,
    pub guid: Option<[u8; 16]>,
    pub callback: u32,
    pub version: u32,
    pub tip: String,
    pub hidden: bool,
    /// Side length of `pixels`.
    pub size: u32,
    /// Premultiplied BGRA, `size` squared; empty without an image.
    pub pixels: Vec<u8>,
}

impl Icon {
    pub fn key(&self) -> Key {
        match self.guid {
            Some(g) => Key::Guid(g),
            None => Key::Id(self.owner, self.uid),
        }
    }

    /// Applies a call's fields to the icon. `pixels` is the call's image,
    /// already rendered, when it carries one.
    pub fn apply(&mut self, n: &Notify, pixels: Option<(u32, Vec<u8>)>) {
        self.owner = n.owner;
        self.uid = n.uid;
        if n.flags & NIF_GUID != 0 {
            self.guid = Some(n.guid);
        }
        if n.flags & NIF_MESSAGE != 0 {
            self.callback = n.callback;
        }
        if let Some((size, px)) = pixels {
            self.size = size;
            self.pixels = px;
        }
        if n.flags & NIF_TIP != 0 {
            self.tip = n.tip.clone();
        }
        if n.flags & NIF_STATE != 0 && n.state_mask & NIS_HIDDEN != 0 {
            self.hidden = n.state & NIS_HIDDEN != 0;
        }
        if n.message == NIM_SETVERSION {
            self.version = n.version;
        } else if n.flags & NIF_SHOWTIP != 0 {
            self.version = self.version.max(4);
        }
    }
}

/// What the helper tells Taskless.
#[derive(Clone, Debug, PartialEq)]
pub enum Update {
    Upsert(Icon),
    Remove(Key),
    /// A window's taskbar overlay icon (an unread count, a status), drawn
    /// `size` square; no pixels: cleared.
    Overlay {
        window: u32,
        size: u32,
        pixels: Vec<u8>,
    },
    /// A window's taskbar progress: `state` is a TBPF_ value (0 none,
    /// 1 indeterminate, 2 normal, 4 error, 8 paused), `value` 0..=65535.
    Progress { window: u32, state: u32, value: u32 },
}

fn put_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_key(out: &mut Vec<u8>, key: Key) {
    match key {
        Key::Guid(g) => {
            out.push(1);
            out.extend_from_slice(&g);
        }
        Key::Id(owner, uid) => {
            out.push(0);
            put_u32(out, owner);
            put_u32(out, uid);
        }
    }
}

/// Serializes an update for the pipe (without the length prefix).
pub fn encode(update: &Update) -> Vec<u8> {
    let mut out = Vec::new();
    match update {
        Update::Remove(key) => {
            out.push(0);
            put_key(&mut out, *key);
        }
        Update::Overlay {
            window,
            size,
            pixels,
        } => {
            out.push(2);
            put_u32(&mut out, *window);
            put_u32(&mut out, *size);
            put_u32(&mut out, pixels.len() as u32);
            out.extend_from_slice(pixels);
        }
        Update::Progress {
            window,
            state,
            value,
        } => {
            out.push(3);
            put_u32(&mut out, *window);
            put_u32(&mut out, *state);
            put_u32(&mut out, *value);
        }
        Update::Upsert(icon) => {
            out.push(1);
            put_u32(&mut out, icon.owner);
            put_u32(&mut out, icon.uid);
            match icon.guid {
                Some(g) => {
                    out.push(1);
                    out.extend_from_slice(&g);
                }
                None => out.push(0),
            }
            put_u32(&mut out, icon.callback);
            put_u32(&mut out, icon.version);
            out.push(icon.hidden as u8);
            let tip: Vec<u16> = icon.tip.encode_utf16().collect();
            put_u32(&mut out, tip.len() as u32);
            for u in tip {
                out.extend_from_slice(&u.to_le_bytes());
            }
            put_u32(&mut out, icon.size);
            put_u32(&mut out, icon.pixels.len() as u32);
            out.extend_from_slice(&icon.pixels);
        }
    }
    out
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn bytes(&mut self, n: usize) -> Option<&[u8]> {
        let b = self.data.get(self.at..self.at.checked_add(n)?)?;
        self.at += n;
        Some(b)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.bytes(1)?[0])
    }
    fn u32(&mut self) -> Option<u32> {
        let b = self.bytes(4)?;
        Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn guid(&mut self) -> Option<[u8; 16]> {
        let mut g = [0u8; 16];
        g.copy_from_slice(self.bytes(16)?);
        Some(g)
    }
    fn key(&mut self) -> Option<Key> {
        Some(match self.u8()? {
            1 => Key::Guid(self.guid()?),
            _ => Key::Id(self.u32()?, self.u32()?),
        })
    }
}

/// Reads an update written by `encode`.
pub fn decode(data: &[u8]) -> Option<Update> {
    let mut r = Reader { data, at: 0 };
    match r.u8()? {
        0 => Some(Update::Remove(r.key()?)),
        1 => {
            let owner = r.u32()?;
            let uid = r.u32()?;
            let guid = match r.u8()? {
                1 => Some(r.guid()?),
                _ => None,
            };
            let callback = r.u32()?;
            let version = r.u32()?;
            let hidden = r.u8()? != 0;
            let tip_len = r.u32()? as usize;
            let tip: Vec<u16> = r
                .bytes(tip_len.checked_mul(2)?)?
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes(*c))
                .collect();
            let size = r.u32()?;
            let len = r.u32()? as usize;
            let pixels = r.bytes(len)?.to_vec();
            Some(Update::Upsert(Icon {
                owner,
                uid,
                guid,
                callback,
                version,
                tip: String::from_utf16_lossy(&tip),
                hidden,
                size,
                pixels,
            }))
        }
        2 => {
            let window = r.u32()?;
            let size = r.u32()?;
            let len = r.u32()? as usize;
            let pixels = r.bytes(len)?.to_vec();
            Some(Update::Overlay {
                window,
                size,
                pixels,
            })
        }
        3 => Some(Update::Progress {
            window: r.u32()?,
            state: r.u32()?,
            value: r.u32()?,
        }),
        _ => None,
    }
}

/// Which button the user clicked an icon with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Click {
    Left,
    Double,
    Right,
}

/// Posts one event to the icon's app. With version 4 the event and icon ID
/// go in lParam and the pointer position in wParam; before that, the ID
/// goes in wParam and the event in lParam (NOTIFYICONDATA,
/// uCallbackMessage).
fn post(icon: &Icon, event: u32, at: POINT) -> bool {
    if icon.callback == 0 {
        return false;
    }
    let (wp, lp) = if icon.version >= 4 {
        let wp = (at.x as i16 as u16 as u32) | ((at.y as i16 as u16 as u32) << 16);
        let lp = (event & 0xFFFF) | ((icon.uid & 0xFFFF) << 16);
        (WPARAM(wp as usize), LPARAM(lp as isize))
    } else {
        (WPARAM(icon.uid as usize), LPARAM(event as isize))
    };
    unsafe {
        PostMessageW(
            Some(HWND(icon.owner as usize as _)),
            icon.callback,
            wp,
            lp,
        )
    }
    .is_ok()
}

/// Sends a click to the icon's app the way Explorer does: the button
/// messages, then (version 3 and up) the selection or menu request. The
/// app is allowed to come to the front, which it needs to show its window
/// or its menu.
pub fn click(icon: &Icon, click: Click, at: POINT) -> bool {
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(HWND(icon.owner as usize as _), Some(&mut pid));
        let _ = AllowSetForegroundWindow(pid);
    }
    let modern = icon.version >= 3;
    match click {
        Click::Left => {
            post(icon, WM_LBUTTONDOWN, at)
                && post(icon, WM_LBUTTONUP, at)
                && (!modern || post(icon, NIN_SELECT, at))
        }
        Click::Double => post(icon, WM_LBUTTONDBLCLK, at) && post(icon, WM_LBUTTONUP, at),
        Click::Right => {
            post(icon, WM_RBUTTONDOWN, at)
                && post(icon, WM_RBUTTONUP, at)
                && (!modern || post(icon, WM_CONTEXTMENU, at))
        }
    }
}

/// Tells the app the pointer is over its icon (some refresh their tooltip
/// or state then).
pub fn hover(icon: &Icon, at: POINT) {
    let _ = post(icon, WM_MOUSEMOVE, at);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(message: u32, flags: u32, tip: &str) -> Vec<u8> {
        let mut data = vec![0u8; 1484];
        data[0..4].copy_from_slice(&SIGNATURE.to_le_bytes());
        data[4..8].copy_from_slice(&message.to_le_bytes());
        data[8..12].copy_from_slice(&956u32.to_le_bytes());
        data[12..16].copy_from_slice(&0x14e0ef0u32.to_le_bytes());
        data[16..20].copy_from_slice(&7u32.to_le_bytes());
        data[20..24].copy_from_slice(&flags.to_le_bytes());
        data[24..28].copy_from_slice(&0x8009u32.to_le_bytes());
        data[28..32].copy_from_slice(&0x1002bu32.to_le_bytes());
        for (i, u) in tip.encode_utf16().enumerate() {
            data[32 + i * 2..34 + i * 2].copy_from_slice(&u.to_le_bytes());
        }
        data[288..292].copy_from_slice(&2u32.to_le_bytes());
        data[292..296].copy_from_slice(&2u32.to_le_bytes());
        data[808..812].copy_from_slice(&4u32.to_le_bytes());
        data[944..960].copy_from_slice(&[0x55; 16]);
        data
    }

    #[test]
    fn overlay_and_progress_survive_the_pipe() {
        for update in [
            Update::Overlay {
                window: 0x2f0d78,
                size: 2,
                pixels: vec![1; 16],
            },
            Update::Overlay {
                window: 7,
                size: 0,
                pixels: Vec::new(),
            },
            Update::Progress {
                window: 0x2f0d78,
                state: 8,
                value: 0x6665,
            },
        ] {
            let back = decode(&encode(&update)).unwrap();
            assert_eq!(format!("{back:?}"), format!("{update:?}"));
        }
    }

    #[test]
    fn reads_the_spike_s_test_icon() {
        // Values the spike set and found on the wire.
        let n = parse_notify(&message(4, 0x2f, "Taskless spike")).unwrap();
        assert_eq!(n.message, NIM_SETVERSION);
        assert_eq!((n.owner, n.uid), (0x14e0ef0, 7));
        assert_eq!((n.flags, n.callback, n.icon), (0x2f, 0x8009, 0x1002b));
        assert_eq!(n.tip, "Taskless spike");
        assert_eq!((n.state, n.state_mask, n.version), (2, 2, 4));
        assert_eq!(n.key(), Key::Guid([0x55; 16]));
        // Too short or unsigned: not a tray message.
        assert_eq!(parse_notify(&[0u8; 100]), None);
        assert_eq!(parse_notify(&vec![0u8; 1484]), None);
    }

    #[test]
    fn modify_only_changes_the_flagged_fields() {
        let mut icon = Icon::default();
        let add = parse_notify(&message(NIM_ADD, 0x7, "Steam")).unwrap();
        icon.apply(&add, Some((20, vec![1; 20 * 20 * 4])));
        // A tip-only change keeps the image and callback.
        let tip = parse_notify(&message(NIM_MODIFY, 0x4, "Steam - Online")).unwrap();
        icon.apply(&tip, None);
        assert_eq!(icon.tip, "Steam - Online");
        assert_eq!(icon.callback, 0x8009);
        assert_eq!(icon.size, 20);
        assert_eq!(icon.version, 0);
        let hide = parse_notify(&message(NIM_MODIFY, 0x8 | 0x20, "")).unwrap();
        let mut hide = hide;
        hide.state = 1;
        hide.state_mask = 1;
        icon.apply(&hide, None);
        assert!(icon.hidden);
    }

    #[test]
    fn showtip_means_version_4() {
        // EarTrumpet's modify (flags 0x87), seen before any NIM_SETVERSION.
        let mut icon = Icon::default();
        icon.apply(&parse_notify(&message(NIM_MODIFY, 0x87, "EarTrumpet")).unwrap(), None);
        assert_eq!(icon.version, 4);
    }

    #[test]
    fn updates_survive_the_pipe() {
        let icon = Icon {
            owner: 0x20872,
            uid: 2,
            guid: Some([9; 16]),
            callback: 0x8001,
            version: 4,
            tip: "Discord — été".into(),
            hidden: false,
            size: 20,
            pixels: (0..1600u32).map(|i| i as u8).collect(),
        };
        let up = Update::Upsert(icon.clone());
        assert_eq!(decode(&encode(&up)), Some(up));
        let rm = Update::Remove(Key::Id(5, 6));
        assert_eq!(decode(&encode(&rm)), Some(rm));
        assert_eq!(decode(&[1, 2, 3]), None);
    }
}
