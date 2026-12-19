//! `taskless --bar-preview [seconds]`: the top bar's capsules in each
//! style, over a dark bar, a light bar and the desktop wallpaper, side by
//! side at the top of the primary screen for a few seconds, to compare
//! (and screenshot) them. It takes no focus and does not touch a running
//! Taskless.
//!
//! `TASKLESS_PREVIEW_IMAGE=<file.bmp>`: the wallpaper strip shown behind
//! the transparent bar.

use crate::config::Color;
use crate::gfx::{self, Edge, Gfx, Glass, v2, v3};
use crate::topbar::{CapsuleStyle, paint_capsule};
use crate::win;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

const PAGE: PCWSTR = w!("TasklessBarPreviewPage");
const BAR: PCWSTR = w!("TasklessBarPreviewBar");

static IMAGE: std::sync::OnceLock<isize> = std::sync::OnceLock::new();

/// GWLP_USERDATA: 0 a dark page, 1 a light page, 2 the wallpaper.
unsafe extern "system" fn page_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_PAINT {
        unsafe {
            let kind = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            let mut r = RECT::default();
            let _ = GetClientRect(hwnd, &mut r);
            match (kind, IMAGE.get()) {
                (2, Some(&bmp)) if bmp != 0 => {
                    let bitmap = HBITMAP(bmp as *mut _);
                    let mem = CreateCompatibleDC(Some(dc));
                    let old = SelectObject(mem, bitmap.into());
                    let mut info = BITMAP::default();
                    GetObjectW(
                        bitmap.into(),
                        size_of::<BITMAP>() as i32,
                        Some((&mut info as *mut BITMAP).cast()),
                    );
                    SetStretchBltMode(dc, HALFTONE);
                    let _ = StretchBlt(
                        dc,
                        0,
                        0,
                        r.right,
                        r.bottom,
                        Some(mem),
                        0,
                        0,
                        info.bmWidth,
                        info.bmHeight,
                        SRCCOPY,
                    );
                    SelectObject(mem, old);
                    let _ = DeleteDC(mem);
                }
                _ => {
                    // Simulate light and dark application title bars.
                    let color = if kind == 1 { 0x00F7F6F4 } else { 0x000B0B0B };
                    let brush = CreateSolidBrush(COLORREF(color));
                    FillRect(dc, &r, brush);
                    let _ = DeleteObject(brush.into());
                }
            }
            let _ = EndPaint(hwnd, &ps);
        }
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

unsafe extern "system" fn bar_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

/// One strip: a page and a bar over it.
struct Strip {
    style: CapsuleStyle,
    /// 0 dark, 1 light, 2 wallpaper.
    page: isize,
    /// Real frosted glass under the capsules (the transparent bar).
    frosted: bool,
}

pub fn run(seconds: u64) -> Result<()> {
    let gfx = Gfx::new(false)?;
    win::register_class(PAGE, Some(page_proc))?;
    win::register_class(BAR, Some(bar_proc))?;
    let monitor = win::monitors()
        .into_iter()
        .find(|m| m.primary)
        .ok_or_else(|| Error::from(E_FAIL))?;
    if let Ok(path) = std::env::var("TASKLESS_PREVIEW_IMAGE") {
        let wide = gfx::wide(&path);
        if let Ok(h) = unsafe {
            LoadImageW(
                None,
                PCWSTR(wide.as_ptr()),
                IMAGE_BITMAP,
                0,
                0,
                LR_LOADFROMFILE | LR_CREATEDIBSECTION,
            )
        } {
            let _ = IMAGE.set(h.0 as isize);
        }
    }
    let s = monitor.scale;
    let strips = [
        Strip { style: CapsuleStyle::Frost, page: 0, frosted: false },
        Strip { style: CapsuleStyle::Frost, page: 1, frosted: false },
        Strip { style: CapsuleStyle::Veil, page: 0, frosted: false },
        Strip { style: CapsuleStyle::Veil, page: 1, frosted: false },
        Strip { style: CapsuleStyle::Lens, page: 0, frosted: false },
        Strip { style: CapsuleStyle::Lens, page: 1, frosted: false },
        Strip { style: CapsuleStyle::Rim, page: 2, frosted: true },
    ];
    // Fit the light reference on the same monitor, including at 125%.
    let available = (monitor.rect.right - monitor.rect.left) as f32 / s;
    let columns = if available >= 1800.0 { 2 } else { 1 };
    let width = ((available - 40.0) / columns as f32 - 40.0).clamp(840.0, 1000.0);
    let (bw, bh) = ((width * s).floor(), (30.0 * s).round());
    let (pw, ph) = (bw as i32, (54.0 * s) as i32);
    let mut keep: Vec<Glass> = Vec::new();
    let mut windows = Vec::new();
    for (n, strip) in strips.iter().enumerate() {
        let (row, col) = (n / columns, n % columns);
        let left = monitor.rect.left + (40.0 * s) as i32 + col as i32 * (pw + (40.0 * s) as i32);
        let top = monitor.rect.top + ((80.0 + row as f32 * 74.0) * s) as i32;
        let page = unsafe {
            let p = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                PAGE,
                w!("Taskless bar preview page"),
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
            SetWindowLongPtrW(p, GWLP_USERDATA, strip.page);
            let _ = ShowWindow(p, SW_SHOWNOACTIVATE);
            let _ = UpdateWindow(p);
            p
        };
        let rect = RECT {
            left,
            top,
            right: left + bw as i32,
            bottom: top + bh as i32,
        };
        let hwnd = win::create_surface_window(BAR, "Taskless bar preview", rect)?;
        let (target, base) = gfx.target(hwnd)?;
        let dark = strip.page != 1;
        let text = if dark {
            Color::rgba(236, 236, 240, 255)
        } else {
            Color::rgba(32, 32, 36, 255)
        };
        // Sample app title, system metrics and tray.
        let font = "Segoe UI Variable Text";
        let icons = "Segoe Fluent Icons";
        let size = 13.0;
        let medium = gfx.text_format(font, size, DWRITE_FONT_WEIGHT_MEDIUM)?;
        let bold = gfx.text_format(font, size, DWRITE_FONT_WEIGHT_BOLD)?;
        let glyphs = gfx.text_format(icons, size, DWRITE_FONT_WEIGHT_NORMAL)?;
        let h = 30.0;
        let groups: Vec<Vec<(gfx::TextBlock, f32)>> = vec![
            vec![(gfx.layout("Browser", &bold, h)?, 22.0)],
            ["CPU 41%", "GPU 3%", "34\u{b0}C", "RAM 58%", "VRAM 1.9 GB", "\u{2193} 447 KB/s"]
                .iter()
                .map(|t| Ok((gfx.layout(t, &medium, h)?, 0.0)))
                .collect::<Result<_>>()?,
            ["\u{E70D}", "\u{E839}", "\u{E767}", "\u{E713}"]
                .iter()
                .map(|t| Ok((gfx.layout(t, &glyphs, h)?, 0.0)))
                .chain(std::iter::once(Ok((gfx.layout("Wed 16 Dec  19:29", &medium, h)?, 0.0))))
                .collect::<Result<_>>()?,
        ];
        let (pad, gap) = (10.0, 14.0);
        let widths: Vec<f32> = groups
            .iter()
            .map(|g| {
                g.iter().map(|(b, lead)| b.width + lead).sum::<f32>()
                    + gap * (g.len() as f32 - 1.0)
                    + 2.0 * pad
            })
            .collect();
        let width = bw / s;
        let lefts = [
            14.0,
            width - 14.0 - widths[2] - 8.0 - widths[1],
            width - 14.0 - widths[2],
        ];
        let (top_dip, ch) = (4.0, h - 8.0);
        if strip.frosted {
            // Real frosted glass under each capsule, like the dock's.
            for (x, w) in lefts.iter().zip(&widths) {
                let glass = Glass::new(&gfx, ch / 2.0 * s, Color::rgba(255, 255, 255, 18), 0.5, Edge::None)?;
                glass.set_bounds(x * s, top_dip * s, w * s, ch * s)?;
                base.Children()?.InsertAtTop(&glass.frame)?;
                keep.push(glass);
            }
        }
        let surface = gfx.surface(bw, bh)?;
        let light = strip.style.light(&gfx, ch / 2.0, s, crate::config::Theme::default().glass_highlight)?;
        gfx.draw(&surface, s, |ctx| {
            for (x, w) in lefts.iter().zip(&widths) {
                let r = gfx::rect(*x, top_dip, *w, ch);
                paint_capsule(ctx, r, strip.style, dark, light.as_ref(), s)?;
            }
            for (g, x0) in groups.iter().zip(lefts) {
                let mut x = x0 + pad;
                for (block, lead) in g {
                    if *lead > 0.0 {
                        // The Start glyph.
                        let cell = 7.0;
                        for (cx, cy) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
                            let r = gfx::rect(x + cx * 8.5, h / 2.0 - 8.0 + cy * 8.5, cell, cell);
                            gfx::fill_rounded(ctx, r, 1.2, text)?;
                        }
                    }
                    gfx::draw_text(ctx, block, x + lead, 0.0, text)?;
                    x += block.width + lead + gap;
                }
            }
            Ok(())
        })?;
        let sprite = gfx.sprite(&surface)?;
        sprite.SetOffset(v3(0.0, 0.0))?;
        sprite.SetSize(v2(bw, bh))?;
        base.Children()?.InsertAtTop(&sprite)?;
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        windows.push((page, hwnd, target));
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
    for (page, bar, _) in windows {
        unsafe {
            let _ = DestroyWindow(bar);
            let _ = DestroyWindow(page);
        }
    }
    drop(keep);
    Ok(())
}
