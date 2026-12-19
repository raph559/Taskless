//! Keep a newly launched window transparent until its genie starts.
//!
//! File Explorer can display a blank window before the location event
//! reaches Taskless. The event can arrive 16 to 30 ms after the move,
//! so drawing a cover in response would expose the first frame.
//!
//! Adding the layered style can block on the window thread, so it
//! runs on a worker. Changing the alpha alone takes effect immediately.
//! Restore the alpha as the genie starts and drop the style when it
//! lands. Also restore any faded windows on rollback, quit or panic.

use std::collections::HashMap;
use std::sync::Mutex;
use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, PartialEq, Debug)]
enum State {
    /// Being made transparent (the style change waits for its thread).
    Fading,
    /// Transparent.
    Faded,
    /// Shown again (alpha 255), still layered.
    Shown,
}

/// The longest a window stays transparent.
const LONGEST: std::time::Duration = std::time::Duration::from_secs(5);

/// The windows Taskless made layered, and how.
static FADED: Mutex<Option<HashMap<isize, State>>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut HashMap<isize, State>) -> R) -> R {
    let mut guard = FADED.lock().unwrap_or_else(|e| e.into_inner());
    f(guard.get_or_insert_with(HashMap::new))
}

/// Makes `window` fully transparent, on a thread of its own. Not for a
/// window already layered (its app's own transparency stays untouched).
pub fn fade(window: HWND) {
    // Debug builds, TASKLESS_NO_FADE=1: not done, to compare.
    if cfg!(debug_assertions) && std::env::var("TASKLESS_NO_FADE").is_ok() {
        return;
    }
    let raw = window.0 as isize;
    let ex = unsafe { GetWindowLongW(window, GWL_EXSTYLE) } as u32;
    if ex & WS_EX_LAYERED.0 != 0 {
        return;
    }
    let fresh = with(|m| match m.entry(raw) {
        std::collections::hash_map::Entry::Occupied(_) => false,
        std::collections::hash_map::Entry::Vacant(v) => {
            v.insert(State::Fading);
            true
        }
    });
    if !fresh {
        return;
    }
    std::thread::spawn(move || {
        let window = HWND(raw as _);
        unsafe {
            SetWindowLongW(window, GWL_EXSTYLE, (ex | WS_EX_LAYERED.0) as i32);
        }
        // Alpha 0 only if still wanted: shown meanwhile, it stays shown.
        with(|m| {
            if m.get(&raw) == Some(&State::Fading) {
                let ok = unsafe { SetLayeredWindowAttributes(window, COLORREF(0), 0, LWA_ALPHA) }.is_ok();
                m.insert(raw, if ok { State::Faded } else { State::Shown });
            } else {
                unsafe {
                    let _ = SetLayeredWindowAttributes(window, COLORREF(0), 255, LWA_ALPHA);
                }
            }
        });
        // Never left invisible: no genie came for it (its app slow to
        // show it, a launch given up), it shows again.
        std::thread::sleep(LONGEST);
        if with(|m| m.get(&raw) == Some(&State::Faded)) {
            crate::log!("fade: 0x{:x} still transparent after {} s, shown again", raw as usize, LONGEST.as_secs());
            restore(window);
        }
    });
}

/// Opaque again at once (its genie captures it), still layered.
pub fn show(window: HWND) {
    let raw = window.0 as isize;
    with(|m| {
        if let Some(state) = m.get_mut(&raw) {
            if *state == State::Faded {
                unsafe {
                    let _ = SetLayeredWindowAttributes(window, COLORREF(0), 255, LWA_ALPHA);
                }
            }
            *state = State::Shown;
        }
    });
}

/// Opaque again and no longer layered (the style dropped on a thread of
/// its own: it waits for the window's thread).
pub fn restore(window: HWND) {
    let raw = window.0 as isize;
    show(window);
    if with(|m| m.remove(&raw)).is_none() {
        return;
    }
    std::thread::spawn(move || {
        let window = HWND(raw as _);
        unsafe {
            let ex = GetWindowLongW(window, GWL_EXSTYLE) as u32;
            if ex & WS_EX_LAYERED.0 != 0 {
                SetWindowLongW(window, GWL_EXSTYLE, (ex & !WS_EX_LAYERED.0) as i32);
            }
        }
    });
}

/// Every faded window opaque again, at once (Taskless quits or panics:
/// the style stays, a window never stays invisible).
pub fn show_all() {
    with(|m| {
        for (&raw, state) in m.iter_mut() {
            unsafe {
                let _ = SetLayeredWindowAttributes(HWND(raw as _), COLORREF(0), 255, LWA_ALPHA);
            }
            *state = State::Shown;
        }
    });
}

/// Whether Taskless faded `window` (and has not restored it).
pub fn is_faded(window: HWND) -> bool {
    with(|m| m.contains_key(&(window.0 as isize)))
}
