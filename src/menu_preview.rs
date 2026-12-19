//! `taskless --menu-preview [seconds]`: Taskless's menus over a dark page
//! and a light one, at the top left of the primary screen for a few
//! seconds, to look at (and screenshot) their style: the hidden tray icons'
//! grid and a dock item's list, each with an entry hovered. It takes no
//! focus and does not touch a running Taskless.

use crate::config::{Color, Config};
use crate::gfx::Gfx;
use crate::menu::{Item, Menu, Placement, Style};
use crate::win;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

const PAGE: PCWSTR = w!("TasklessMenuPreviewPage");
const MENU: PCWSTR = w!("TasklessMenuPreviewMenu");

/// GWLP_USERDATA: 0 for a dark page, 1 for a light one.
pub(crate) unsafe extern "system" fn page_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_PAINT {
        unsafe {
            let light = GetWindowLongPtrW(hwnd, GWLP_USERDATA) == 1;
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            let mut r = RECT::default();
            let _ = GetClientRect(hwnd, &mut r);
            // `TASKLESS_PREVIEW_WALL=1`: a colourful wallpaper instead of a
            // page, for screenshots (the glass blurs what is behind it).
            if std::env::var("TASKLESS_PREVIEW_WALL").is_ok() {
                let v = |x: i32, y: i32, rgb: u32| TRIVERTEX {
                    x,
                    y,
                    Red: (((rgb >> 16) & 0xFF) << 8) as u16,
                    Green: (((rgb >> 8) & 0xFF) << 8) as u16,
                    Blue: ((rgb & 0xFF) << 8) as u16,
                    Alpha: 0,
                };
                let corners = [
                    v(r.left, r.top, 0x1E3A8A),
                    v(r.right, r.top, 0x7C3AED),
                    v(r.right, r.bottom, 0xBE185D),
                    v(r.left, r.bottom, 0x0F766E),
                ];
                let triangles = [
                    GRADIENT_TRIANGLE { Vertex1: 0, Vertex2: 1, Vertex3: 2 },
                    GRADIENT_TRIANGLE { Vertex1: 0, Vertex2: 2, Vertex3: 3 },
                ];
                let _ = GradientFill(
                    dc,
                    &corners,
                    triangles.as_ptr().cast(),
                    triangles.len() as u32,
                    GRADIENT_FILL_TRIANGLE,
                );
                let _ = EndPaint(hwnd, &ps);
                return LRESULT(0);
            }
            let brush = CreateSolidBrush(COLORREF(if light { 0x00F7F6F4 } else { 0x00141414 }));
            FillRect(dc, &r, brush);
            let _ = DeleteObject(brush.into());
            // A few lines of "text", to see through the glass.
            let ink = CreateSolidBrush(COLORREF(if light { 0x00505050 } else { 0x00C8C8C8 }));
            for row in 0..12 {
                let y = r.top + 30 + row * 26;
                let w = [0.8, 0.55, 0.7, 0.4][row as usize % 4];
                let line = RECT {
                    left: r.left + 24,
                    top: y,
                    right: r.left + 24 + ((r.right - r.left - 48) as f32 * w) as i32,
                    bottom: y + 6,
                };
                FillRect(dc, &line, ink);
            }
            let _ = DeleteObject(ink.into());
            let _ = EndPaint(hwnd, &ps);
        }
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

unsafe extern "system" fn menu_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

/// A tray-like icon: a disc of `color`, `side` px, premultiplied BGRA.
fn disc(side: u32, color: Color) -> Vec<u8> {
    let mut px = vec![0u8; (side * side * 4) as usize];
    let c = (side as f32 - 1.0) / 2.0;
    let r = side as f32 / 2.0 - 0.5;
    for y in 0..side {
        for x in 0..side {
            let d = ((x as f32 - c).powi(2) + (y as f32 - c).powi(2)).sqrt();
            let a = (r - d + 0.5).clamp(0.0, 1.0);
            let i = ((y * side + x) * 4) as usize;
            px[i] = (color.b as f32 * a) as u8;
            px[i + 1] = (color.g as f32 * a) as u8;
            px[i + 2] = (color.r as f32 * a) as u8;
            px[i + 3] = (255.0 * a) as u8;
        }
    }
    px
}

pub fn run(seconds: u64) -> Result<()> {
    let gfx = Gfx::new(false)?;
    win::register_class(PAGE, Some(page_proc))?;
    win::register_class(MENU, Some(menu_proc))?;
    let monitor = win::monitors()
        .into_iter()
        .find(|m| m.primary)
        .ok_or_else(|| Error::from(E_FAIL))?;
    let s = monitor.scale;
    let config = Config::default();
    let side = (16.0 * s).round() as u32;
    let colors = [
        Color::rgba(240, 120, 40, 255),
        Color::rgba(235, 235, 235, 255),
        Color::rgba(88, 101, 242, 255),
        Color::rgba(40, 130, 230, 255),
        Color::rgba(40, 200, 110, 255),
        Color::rgba(30, 60, 120, 255),
    ];
    let grid: Vec<Item> = colors
        .iter()
        .enumerate()
        .map(|(n, c)| Item::new(n as u32 + 1, "").with_image(side, disc(side, *c)))
        .collect();
    let list = vec![
        Item::new(1, "Nouvelle fenêtre").with_icon('\u{E710}'),
        Item::new(2, "Garder dans le dock").with_icon('\u{E718}'),
        Item::separator(),
        Item::new(3, "Quitter").with_icon('\u{E711}'),
    ];
    let (pw, ph) = ((520.0 * s) as i32, (380.0 * s) as i32);
    let mut pages = Vec::new();
    let mut menus = Vec::new();
    for light in [0isize, 1] {
        let left = monitor.rect.left + ((40.0 + light as f32 * 560.0) * s) as i32;
        let top = monitor.rect.top + (80.0 * s) as i32;
        let page = unsafe {
            let p = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                PAGE,
                w!("Taskless menu preview page"),
                WS_POPUP,
                left,
                top,
                pw,
                ph,
                None,
                None,
                Some(GetModuleHandleW(None)?.into()),
                None,
            )?;
            SetWindowLongPtrW(p, GWLP_USERDATA, light);
            let _ = ShowWindow(p, SW_SHOWNOACTIVATE);
            let _ = UpdateWindow(p);
            p
        };
        pages.push(page);
        let at = |x: f32, y: f32| POINT {
            x: left + (x * s) as i32,
            y: top + (y * s) as i32,
        };
        let mut g = Menu::open(
            &gfx,
            MENU,
            &config,
            grid.clone(),
            at(130.0, 20.0),
            Placement::BelowCentre,
            Style::Grid,
            false,
        )?;
        g.show_hover(1)?;
        let mut l = Menu::open(
            &gfx,
            MENU,
            &config,
            list.clone(),
            at(270.0, 20.0),
            Placement::Below,
            Style::List,
            false,
        )?;
        l.show_hover(1)?;
        menus.push(g);
        menus.push(l);
    }
    unsafe {
        SetTimer(None, 1, (seconds * 1000) as u32, None);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.message == WM_TIMER && msg.hwnd.is_invalid() {
                break;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    for m in &menus {
        m.destroy();
    }
    for p in pages {
        unsafe {
            let _ = DestroyWindow(p);
        }
    }
    Ok(())
}
