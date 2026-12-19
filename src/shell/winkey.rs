//! Low-level input hooks, on a thread of their own (a slow hook would be
//! dropped by Windows, and every key and click goes through them); they
//! only post messages to Taskless's thread.
//!
//! - The Windows key, alone, opens Taskless's Start panel instead of
//!   Windows's Start menu: pressed and released with no other key between,
//!   it is followed by an unassigned key, so Windows sees a shortcut and
//!   opens nothing. With another key (Win+E, Win+Shift+S) it is Windows's
//!   shortcut, untouched.
//! - Alt+Tab, when Taskless's switcher takes it over: from the first Tab
//!   with Alt down to Alt's release, Tab, the arrows, Escape and Enter are
//!   swallowed and posted as the switcher's steps (see `session_step`).
//! - The left button's presses and releases, and Alt+F4: a close is seen
//!   coming before the window goes, so its closing still shows in time
//!   (see ghost.rs).

use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Where the lone presses go: a window and its message.
static HOST: AtomicIsize = AtomicIsize::new(0);
static MESSAGE: AtomicU32 = AtomicU32::new(0);
/// Where clicks and Alt+F4 go (wParam: `PRESS`, `RELEASE` or `ALT_F4`;
/// lParam: the point, x and y as two i16).
static INPUT_MESSAGE: AtomicU32 = AtomicU32::new(0);
static ENABLED: AtomicBool = AtomicBool::new(false);
static STARTED: AtomicBool = AtomicBool::new(false);
/// A Windows key is down, and another key went down with it.
static WIN_DOWN: AtomicBool = AtomicBool::new(false);
static COMBO: AtomicBool = AtomicBool::new(false);
static ALT_DOWN: AtomicBool = AtomicBool::new(false);

pub const PRESS: usize = 0;
pub const RELEASE: usize = 1;
pub const ALT_F4: usize = 2;

/// The Alt+Tab switcher's steps, posted as wParam of its message.
pub const SW_OPEN: usize = 10;
/// Opened by Alt+Shift+Tab: the selection starts at the far end.
pub const SW_OPEN_BACK: usize = 15;
pub const SW_NEXT: usize = 11;
pub const SW_PREV: usize = 12;
pub const SW_COMMIT: usize = 13;
pub const SW_CANCEL: usize = 14;

/// A key as the Alt+Tab session sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Key {
    Tab,
    Left,
    Right,
    Up,
    Down,
    Escape,
    Enter,
    Alt,
    Shift,
    Other,
}

/// An Alt+Tab session: from the first Tab with Alt down to Alt's release
/// (or Escape, Enter, a click on the switcher).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Session {
    pub active: bool,
    pub shift: bool,
}

/// What the hook does with a key during Alt+Tab: whether it swallows it,
/// and the step it posts.
pub(crate) fn session_step(s: &mut Session, key: Key, down: bool, alt_down: bool) -> (bool, Option<usize>) {
    if key == Key::Shift {
        s.shift = down;
        return (false, None);
    }
    if !s.active {
        if key == Key::Tab && down && alt_down {
            s.active = true;
            return (true, Some(if s.shift { SW_OPEN_BACK } else { SW_OPEN }));
        }
        return (false, None);
    }
    if !alt_down && key != Key::Alt {
        // Alt went up unheard (Ctrl+Alt+Del's secure desktop, an elevated
        // window in front): the session ends, the key goes through.
        s.active = false;
        return (false, Some(SW_CANCEL));
    }
    match key {
        // Alt's release goes on to Windows and the app (the nudge sent at
        // the opening made it a shortcut's, not a lone Alt's).
        Key::Alt if !down => {
            s.active = false;
            (false, Some(SW_COMMIT))
        }
        Key::Tab if down => (true, Some(if s.shift { SW_PREV } else { SW_NEXT })),
        Key::Right | Key::Down if down => (true, Some(SW_NEXT)),
        Key::Left | Key::Up if down => (true, Some(SW_PREV)),
        Key::Escape if down => {
            s.active = false;
            (true, Some(SW_CANCEL))
        }
        Key::Enter if down => {
            s.active = false;
            (true, Some(SW_COMMIT))
        }
        Key::Tab | Key::Right | Key::Down | Key::Left | Key::Up => (true, None),
        _ => (false, None),
    }
}

impl Key {
    fn of(vk: u32) -> Key {
        match VIRTUAL_KEY(vk as u16) {
            VK_TAB => Key::Tab,
            VK_LEFT => Key::Left,
            VK_RIGHT => Key::Right,
            VK_UP => Key::Up,
            VK_DOWN => Key::Down,
            VK_ESCAPE => Key::Escape,
            VK_RETURN => Key::Enter,
            VK_MENU | VK_LMENU | VK_RMENU => Key::Alt,
            VK_SHIFT | VK_LSHIFT | VK_RSHIFT => Key::Shift,
            _ => Key::Other,
        }
    }
}

/// The volume keys, taken from Windows (no flyout of its own) and posted
/// as `VOLUME_MESSAGE` (wParam: `VOLUME_UP`, `VOLUME_DOWN`, `VOLUME_MUTE`,
/// plus 256 if the key was injected by software); 0: Windows keeps them.
static VOLUME_MESSAGE: AtomicU32 = AtomicU32::new(0);
pub const VOLUME_UP: usize = 0;
pub const VOLUME_DOWN: usize = 1;
pub const VOLUME_MUTE: usize = 2;

/// Takes the volume keys (`message` not 0) or gives them back to Windows.
/// Needs the hooks started (`set`).
pub fn set_volume_keys(message: u32) {
    VOLUME_MESSAGE.store(message, Ordering::SeqCst);
}

/// The volume step a key is, if it is one.
pub(crate) fn volume_key(vk: u32) -> Option<usize> {
    match VIRTUAL_KEY(vk as u16) {
        VK_VOLUME_UP => Some(VOLUME_UP),
        VK_VOLUME_DOWN => Some(VOLUME_DOWN),
        VK_VOLUME_MUTE => Some(VOLUME_MUTE),
        _ => None,
    }
}

static SESSION: std::sync::Mutex<Session> = std::sync::Mutex::new(Session { active: false, shift: false });
static SWITCH_MESSAGE: AtomicU32 = AtomicU32::new(0);
static SWITCH_ON: AtomicBool = AtomicBool::new(false);

/// Takes Alt+Tab over (`on`): its steps come to the host as `message`
/// (wParam one of the `SW_` steps). Needs the hooks started (`set`).
pub fn set_alt_tab(message: u32, on: bool) {
    SWITCH_MESSAGE.store(message, Ordering::SeqCst);
    SWITCH_ON.store(on, Ordering::SeqCst);
    if !on {
        end_session();
    }
}

/// Ends the session without a step (the switcher chose by a click): the
/// keys that follow go through.
pub fn end_session() {
    if let Ok(mut s) = SESSION.lock() {
        s.active = false;
    }
}

/// Whether the admin helper's hook handles a key: over an elevated window
/// (Taskless's own hook does not hear the keys then), or to finish a
/// session it started.
pub(crate) fn helper_handles(active: bool, front_elevated: bool) -> bool {
    active || front_elevated
}

/// The Alt+Tab part of the keyboard hook: whether to swallow the key.
/// `enabled`: whether a session may start now.
fn alt_tab_key(vk: u32, down: bool, alt_down: bool, enabled: impl FnOnce() -> bool) -> bool {
    let Ok(mut s) = SESSION.lock() else {
        return false;
    };
    if !s.active && !(Key::of(vk) == Key::Tab && enabled()) {
        // Still follow Shift, for a session starting with it held.
        if Key::of(vk) == Key::Shift {
            s.shift = down;
        }
        return false;
    }
    let (swallow, step) = session_step(&mut s, Key::of(vk), down, alt_down);
    drop(s);
    if let Some(step) = step {
        if matches!(step, SW_OPEN | SW_OPEN_BACK) {
            // Before Alt's release reaches the app in front: with a key
            // between, it is not a lone Alt (which opens its menu bar).
            nudge();
        }
        post(SWITCH_MESSAGE.load(Ordering::SeqCst), step, POINT::default());
    }
    swallow
}

/// In the admin helper (src/shell/elevated.rs): Alt+Tab over an elevated
/// window, which Taskless's own hook does not hear (UIPI), posted to
/// Taskless's `host` as `message` (0: off). Starts the hook once.
pub fn start_helper_hook(host: isize, message: u32) {
    HOST.store(host, Ordering::SeqCst);
    SWITCH_MESSAGE.store(message, Ordering::SeqCst);
    if message == 0 {
        // Off (also when Taskless goes away): the hook, if set, lets
        // every key through.
        end_session();
        return;
    }
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("alt+tab hook".into())
        .spawn(|| unsafe {
            let instance = GetModuleHandleW(None).ok().map(Into::into);
            if let Err(e) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(helper_key_hook), instance, 0) {
                crate::log!("admin helper: no keyboard hook ({e})");
                return;
            }
            crate::log!("admin helper: alt+tab hook set");
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                DispatchMessageW(&msg);
            }
        });
    if spawned.is_err() {
        STARTED.store(false, Ordering::SeqCst);
    }
}

/// Whether Alt is really down at this key: the key's own flag, or the
/// keyboard's state (the hook's record of Alt misses a release made on
/// the secure desktop).
fn alt_held(k: &KBDLLHOOKSTRUCT) -> bool {
    k.flags.0 & LLKHF_ALTDOWN.0 != 0 || unsafe { GetAsyncKeyState(VK_MENU.0 as i32) } < 0
}

/// Whether the window in front belongs to an elevated process (the last
/// answer kept for the same window: this runs for every key).
fn front_elevated() -> bool {
    static LAST: AtomicIsize = AtomicIsize::new(0);
    static ELEVATED: AtomicBool = AtomicBool::new(false);
    let front = unsafe { GetForegroundWindow() };
    if front.0 as isize != LAST.load(Ordering::Relaxed) {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(front, Some(&mut pid)) };
        let elevated = super::apps::process_elevated(pid).unwrap_or(false);
        ELEVATED.store(elevated, Ordering::Relaxed);
        LAST.store(front.0 as isize, Ordering::Relaxed);
    }
    ELEVATED.load(Ordering::Relaxed)
}

unsafe extern "system" fn helper_key_hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if code == HC_ACTION as i32 {
            let k = &*(lp.0 as *const KBDLLHOOKSTRUCT);
            let vk = k.vkCode;
            let down = matches!(wp.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            if k.flags.0 & LLKHF_INJECTED.0 == 0 {
                if Key::of(vk) == Key::Alt {
                    ALT_DOWN.store(down, Ordering::SeqCst);
                }
                let alt_down = alt_held(k);
                let on = SWITCH_MESSAGE.load(Ordering::SeqCst) != 0;
                let active = SESSION.lock().map(|s| s.active).unwrap_or(false);
                if (active || on)
                    && alt_tab_key(vk, down, alt_down, || on && helper_handles(active, front_elevated()))
                {
                    return LRESULT(1);
                }
            }
        }
        CallNextHookEx(None, code, wp, lp)
    }
}

/// An unassigned virtual key: Windows and apps ignore it.
const NUDGE: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);

/// Starts the hooks (once). Lone presses of the Windows key come to
/// `host` as `message` while `start_menu`; clicks and Alt+F4 as `input`.
pub fn set(host: HWND, message: u32, input: u32, start_menu: bool) {
    HOST.store(host.0 as isize, Ordering::SeqCst);
    MESSAGE.store(message, Ordering::SeqCst);
    INPUT_MESSAGE.store(input, Ordering::SeqCst);
    ENABLED.store(start_menu, Ordering::SeqCst);
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("input hooks".into())
        .spawn(|| unsafe {
            let instance = GetModuleHandleW(None).ok().map(Into::into);
            let keys = SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_hook), instance, 0);
            let mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), instance, 0);
            if let Err(e) = &keys {
                crate::log!("input: no keyboard hook ({e})");
            }
            if let Err(e) = &mouse {
                crate::log!("input: no mouse hook ({e})");
            }
            if keys.is_err() && mouse.is_err() {
                return;
            }
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                DispatchMessageW(&msg);
            }
        });
    if let Err(e) = spawned {
        crate::log!("input: no thread ({e})");
        STARTED.store(false, Ordering::SeqCst);
    }
}

/// An input of Taskless's own that does nothing: Windows lets a process
/// take the foreground after its own input.
pub fn nudge() {
    let key = |up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: NUDGE,
                dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                ..Default::default()
            },
        },
    };
    unsafe {
        SendInput(&[key(false), key(true)], size_of::<INPUT>() as i32);
    }
}

/// The point a message's lParam carries.
pub fn point(lp: LPARAM) -> POINT {
    POINT {
        x: (lp.0 & 0xFFFF) as u16 as i16 as i32,
        y: ((lp.0 >> 16) & 0xFFFF) as u16 as i16 as i32,
    }
}

fn post(message: u32, wp: usize, pt: POINT) {
    let host = HWND(HOST.load(Ordering::SeqCst) as _);
    let lp = (pt.x as i16 as u16 as isize) | ((pt.y as i16 as u16 as isize) << 16);
    unsafe {
        let _ = PostMessageW(Some(host), message, WPARAM(wp), LPARAM(lp));
    }
}

unsafe extern "system" fn key_hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if code == HC_ACTION as i32 {
            let k = &*(lp.0 as *const KBDLLHOOKSTRUCT);
            let injected = k.flags.0 & LLKHF_INJECTED.0 != 0;
            let vk = k.vkCode;
            let win = vk == VK_LWIN.0 as u32 || vk == VK_RWIN.0 as u32;
            let alt = vk == VK_MENU.0 as u32 || vk == VK_LMENU.0 as u32 || vk == VK_RMENU.0 as u32;
            let down = matches!(wp.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            // Handle both press and release so Windows leaves the volume
            // flyout hidden. A held key repeats its press. Include injected
            // events because keyboard utilities can generate media keys.
            // Taskless never injects volume keys itself.
            let volume = VOLUME_MESSAGE.load(Ordering::Relaxed);
            if volume != 0
                && let Some(step) = volume_key(vk)
            {
                if down {
                    post(volume, step | (injected as usize) << 8, POINT::default());
                }
                return LRESULT(1);
            }
            if !injected {
                if alt {
                    ALT_DOWN.store(down, Ordering::SeqCst);
                }
                if alt_tab_key(vk, down, alt_held(k), || SWITCH_ON.load(Ordering::Relaxed)) {
                    return LRESULT(1);
                }
                if !alt && vk == VK_F4.0 as u32 && down && ALT_DOWN.load(Ordering::SeqCst) {
                    post(INPUT_MESSAGE.load(Ordering::SeqCst), ALT_F4, POINT::default());
                }
                if ENABLED.load(Ordering::Relaxed) {
                    if win && down {
                        if !WIN_DOWN.swap(true, Ordering::SeqCst) {
                            COMBO.store(false, Ordering::SeqCst);
                        }
                    } else if win {
                        let lone =
                            WIN_DOWN.swap(false, Ordering::SeqCst) && !COMBO.load(Ordering::SeqCst);
                        if lone {
                            // Before the key's release reaches Windows: a
                            // "shortcut", so its Start menu stays shut.
                            nudge();
                            post(MESSAGE.load(Ordering::SeqCst), 0, POINT::default());
                        }
                    } else if down && WIN_DOWN.load(Ordering::SeqCst) {
                        COMBO.store(true, Ordering::SeqCst);
                    }
                }
            }
        }
        CallNextHookEx(None, code, wp, lp)
    }
}

unsafe extern "system" fn mouse_hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if code == HC_ACTION as i32 {
            let which = match wp.0 as u32 {
                WM_LBUTTONDOWN => Some(PRESS),
                WM_LBUTTONUP => Some(RELEASE),
                _ => None,
            };
            if let Some(which) = which {
                let m = &*(lp.0 as *const MSLLHOOKSTRUCT);
                if m.flags & LLMHF_INJECTED == 0 {
                    post(INPUT_MESSAGE.load(Ordering::SeqCst), which, m.pt);
                }
            }
        }
        CallNextHookEx(None, code, wp, lp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helper_hook_only_over_elevated_windows() {
        assert!(!helper_handles(false, false));
        assert!(helper_handles(false, true));
        assert!(helper_handles(true, false));
        assert!(helper_handles(true, true));
    }

    #[test]
    fn stale_session_cancels_on_key_without_alt() {
        // Alt's release went unheard (Ctrl+Alt+Del, an elevated window in
        // front): the next key, Alt up, ends the session and goes through.
        let mut s = Session::default();
        session_step(&mut s, Key::Tab, true, true);
        assert_eq!(session_step(&mut s, Key::Tab, true, false), (false, Some(SW_CANCEL)));
        assert!(!s.active);
        session_step(&mut s, Key::Tab, true, true);
        assert_eq!(session_step(&mut s, Key::Other, true, false), (false, Some(SW_CANCEL)));
        session_step(&mut s, Key::Tab, true, true);
        assert_eq!(session_step(&mut s, Key::Enter, true, false), (false, Some(SW_CANCEL)));
        // Shift with Alt still down is no reason to end it.
        session_step(&mut s, Key::Tab, true, true);
        assert_eq!(session_step(&mut s, Key::Shift, true, true), (false, None));
        assert!(s.active);
    }

    #[test]
    fn tab_without_alt_passes() {
        let mut s = Session::default();
        assert_eq!(session_step(&mut s, Key::Tab, true, false), (false, None));
        assert_eq!(session_step(&mut s, Key::Tab, false, false), (false, None));
        assert!(!s.active);
    }

    #[test]
    fn alt_tab_opens_and_swallows() {
        let mut s = Session::default();
        assert_eq!(session_step(&mut s, Key::Alt, true, true), (false, None));
        assert_eq!(session_step(&mut s, Key::Tab, true, true), (true, Some(SW_OPEN)));
        assert!(s.active);
        assert_eq!(session_step(&mut s, Key::Tab, false, true), (true, None));
    }

    #[test]
    fn volume_keys_are_known() {
        assert_eq!(volume_key(VK_VOLUME_UP.0 as u32), Some(VOLUME_UP));
        assert_eq!(volume_key(VK_VOLUME_DOWN.0 as u32), Some(VOLUME_DOWN));
        assert_eq!(volume_key(VK_VOLUME_MUTE.0 as u32), Some(VOLUME_MUTE));
        assert_eq!(volume_key(VK_TAB.0 as u32), None);
    }

    #[test]
    fn second_tab_next() {
        let mut s = Session::default();
        session_step(&mut s, Key::Tab, true, true);
        session_step(&mut s, Key::Tab, false, true);
        assert_eq!(session_step(&mut s, Key::Tab, true, true), (true, Some(SW_NEXT)));
    }

    #[test]
    fn shift_tab_prev() {
        let mut s = Session::default();
        session_step(&mut s, Key::Shift, true, true);
        assert_eq!(session_step(&mut s, Key::Tab, true, true), (true, Some(SW_OPEN_BACK)));
        assert_eq!(session_step(&mut s, Key::Tab, true, true), (true, Some(SW_PREV)));
        session_step(&mut s, Key::Shift, false, true);
        assert_eq!(session_step(&mut s, Key::Tab, true, true), (true, Some(SW_NEXT)));
    }

    #[test]
    fn alt_up_ends_session() {
        let mut s = Session::default();
        session_step(&mut s, Key::Tab, true, true);
        assert_eq!(session_step(&mut s, Key::Alt, false, false), (false, Some(SW_COMMIT)));
        assert!(!s.active);
        assert_eq!(session_step(&mut s, Key::Tab, true, false), (false, None));
        // Alt's release with no session: nothing.
        assert_eq!(session_step(&mut s, Key::Alt, false, false), (false, None));
    }

    #[test]
    fn escape_cancels() {
        let mut s = Session::default();
        session_step(&mut s, Key::Tab, true, true);
        assert_eq!(session_step(&mut s, Key::Escape, true, true), (true, Some(SW_CANCEL)));
        assert!(!s.active);
        assert_eq!(session_step(&mut s, Key::Alt, false, false), (false, None));
    }

    #[test]
    fn enter_commits() {
        let mut s = Session::default();
        session_step(&mut s, Key::Tab, true, true);
        assert_eq!(session_step(&mut s, Key::Enter, true, true), (true, Some(SW_COMMIT)));
        assert!(!s.active);
    }

    #[test]
    fn arrows_only_while_active() {
        let mut s = Session::default();
        assert_eq!(session_step(&mut s, Key::Right, true, true), (false, None));
        session_step(&mut s, Key::Tab, true, true);
        assert_eq!(session_step(&mut s, Key::Right, true, true), (true, Some(SW_NEXT)));
        assert_eq!(session_step(&mut s, Key::Down, true, true), (true, Some(SW_NEXT)));
        assert_eq!(session_step(&mut s, Key::Left, true, true), (true, Some(SW_PREV)));
        assert_eq!(session_step(&mut s, Key::Up, true, true), (true, Some(SW_PREV)));
        assert_eq!(session_step(&mut s, Key::Left, false, true), (true, None));
        assert_eq!(session_step(&mut s, Key::Other, true, true), (false, None));
    }
}
