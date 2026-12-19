//! Registers Taskless windows as application desktop toolbars ("app bars")
//! so Windows shrinks the work area and maximized windows stay clear.

use windows::Win32::Foundation::*;
use windows::Win32::UI::Shell::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Side {
    Top,
    Bottom,
}

/// Registers `hwnd`. The shell then sends `callback` messages to it
/// (position changes, full-screen apps).
pub fn register(hwnd: HWND, callback: u32) -> bool {
    let mut data = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        uCallbackMessage: callback,
        ..Default::default()
    };
    unsafe { SHAppBarMessage(ABM_NEW, &mut data) != 0 }
}

/// Reserves `thickness` pixels along `side` of `monitor`. Returns the rect
/// the shell granted, which can be shifted by other app bars on that edge.
/// The rect the shell would grant now, without claiming it.
pub fn query(hwnd: HWND, monitor: RECT, side: Side, thickness: i32) -> RECT {
    let mut data = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        uEdge: match side {
            Side::Top => ABE_TOP,
            Side::Bottom => ABE_BOTTOM,
        },
        rc: monitor,
        ..Default::default()
    };
    match side {
        Side::Top => data.rc.bottom = data.rc.top + thickness,
        Side::Bottom => data.rc.top = data.rc.bottom - thickness,
    }
    unsafe {
        SHAppBarMessage(ABM_QUERYPOS, &mut data);
    }
    match side {
        Side::Top => data.rc.bottom = data.rc.top + thickness,
        Side::Bottom => data.rc.top = data.rc.bottom - thickness,
    }
    data.rc
}

pub fn reserve(hwnd: HWND, monitor: RECT, side: Side, thickness: i32) -> RECT {
    let edge = match side {
        Side::Top => ABE_TOP,
        Side::Bottom => ABE_BOTTOM,
    };
    let mut data = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        uEdge: edge,
        rc: monitor,
        ..Default::default()
    };
    match side {
        Side::Top => data.rc.bottom = data.rc.top + thickness,
        Side::Bottom => data.rc.top = data.rc.bottom - thickness,
    }
    unsafe {
        SHAppBarMessage(ABM_QUERYPOS, &mut data);
        // QUERYPOS may move the edge we pinned; restore the thickness.
        match side {
            Side::Top => data.rc.bottom = data.rc.top + thickness,
            Side::Bottom => data.rc.top = data.rc.bottom - thickness,
        }
        SHAppBarMessage(ABM_SETPOS, &mut data);
    }
    data.rc
}

pub fn notify_moved(hwnd: HWND) {
    let mut data = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        ..Default::default()
    };
    unsafe {
        SHAppBarMessage(ABM_WINDOWPOSCHANGED, &mut data);
    }
}

pub fn unregister(hwnd: HWND) {
    let mut data = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        ..Default::default()
    };
    unsafe {
        SHAppBarMessage(ABM_REMOVE, &mut data);
    }
}
