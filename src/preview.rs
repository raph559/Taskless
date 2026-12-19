//! `taskless --glass-preview [seconds]`: the dock's glass over a light page
//! and a dark one, side by side on the primary screen for a few seconds,
//! to judge (and screenshot) how it reads on both. It takes no focus and
//! does not touch a running Taskless.
//!
//! Environment, to compare and tune:
//! - `TASKLESS_PREVIEW_STYLES=refraction,frosted`: one row per style.
//! - `TASKLESS_PREVIEW_PAGES=image,dark`: the two columns' pages (light,
//!   dark, image), `TASKLESS_PREVIEW_IMAGE=<file.bmp>` the image.
//! - `TASKLESS_PREVIEW_LENS=band,depth,blur,saturation,tint` (DIPs; tint
//!   is a white alpha 0-255) for the refracting glass.
//! - `TASKLESS_PREVIEW_TINT=RRGGBBAA` for the frosted glass.

use crate::config::{Color, Config};
use crate::gfx::{self, Edge, Gfx, Glass, GlassStyle, v2, v3};
use crate::win;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

const PAGE: PCWSTR = w!("TasklessPreviewPage");
const GLASS: PCWSTR = w!("TasklessPreviewGlass");

/// The image page's bitmap (`TASKLESS_PREVIEW_IMAGE`), loaded once.
static IMAGE: std::sync::OnceLock<isize> = std::sync::OnceLock::new();

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Light,
    Dark,
    Image,
}

unsafe extern "system" fn page_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_PAINT {
        unsafe {
            let data = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
            let page = [Page::Light, Page::Dark, Page::Image][(data & 3).min(2) as usize];
            let dark = page == Page::Dark;
            let style = [
                "Liquide (liquid)",
                "Givr\u{e9} (frosted)",
                "Fum\u{e9} (smoked)",
                "R\u{e9}fraction (refraction)",
            ][((data >> 2) as usize).min(3)];
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            let mut r = RECT::default();
            let _ = GetClientRect(hwnd, &mut r);
            if page == Page::Image
                && let Some(&bmp) = IMAGE.get()
                && bmp != 0
            {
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
                let _ = EndPaint(hwnd, &ps);
                return LRESULT(0);
            }
            let (bg, fg) = if dark {
                (0x001E1A18, 0x00D8D8D8)
            } else {
                (0x00F4F6F7, 0x00303030)
            };
            let brush = CreateSolidBrush(COLORREF(bg));
            FillRect(dc, &r, brush);
            let _ = DeleteObject(brush.into());
            // Colored blocks, so the blur has something to carry.
            for (i, c) in [0x003C8CFF, 0x0050C878, 0x00F0A030, 0x00C850B4]
                .iter()
                .enumerate()
            {
                let b = CreateSolidBrush(COLORREF(*c));
                let x = r.left + 60 + i as i32 * 220;
                FillRect(
                    dc,
                    &RECT {
                        left: x,
                        top: r.bottom - 70,
                        right: x + 120,
                        bottom: r.bottom - 10,
                    },
                    b,
                );
                let _ = DeleteObject(b.into());
            }
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, COLORREF(fg));
            let mut text: Vec<u16> = format!(
                "{style}: compared to the app we relaunched, initial load times are 50% \
                 faster, with memory use reduced by up to 70%. The quick brown fox jumps \
                 over the lazy dog."
            )
            .encode_utf16()
            .collect();
            let mut tr = RECT {
                left: r.left + 30,
                top: r.top + 20,
                right: r.right - 30,
                bottom: r.bottom - 80,
            };
            DrawTextW(dc, &mut text, &mut tr, DT_WORDBREAK);
            // Large text running under the glass's edges, to see the lens.
            let font = CreateFontW(
                r.bottom / 7,
                0,
                0,
                0,
                FW_SEMIBOLD.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                w!("Segoe UI"),
            );
            let old = SelectObject(dc, font.into());
            for (n, line) in [
                "Liquid Glass bends the light at its edge \u{2014} Taskless 0123456789",
                "The quick brown fox jumps over the lazy dog \u{2014} ABCDEFGHIJKLM",
            ]
            .iter()
            .enumerate()
            {
                let mut text: Vec<u16> = line.encode_utf16().collect();
                let top = r.bottom * (55 + 20 * n as i32) / 100;
                let mut tr = RECT {
                    left: r.left + 20,
                    top,
                    right: r.right,
                    bottom: top + r.bottom / 5,
                };
                DrawTextW(dc, &mut text, &mut tr, DT_SINGLELINE);
            }
            SelectObject(dc, old);
            let _ = DeleteObject(font.into());
            let _ = EndPaint(hwnd, &ps);
        }
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

unsafe extern "system" fn glass_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

pub fn run(seconds: u64) -> Result<()> {
    let mut config = Config::default();
    // TASKLESS_PREVIEW_TINT=RRGGBBAA tries another glass tint.
    if let Ok(hex) = std::env::var("TASKLESS_PREVIEW_TINT")
        && let Ok(v) = u32::from_str_radix(hex.trim_start_matches('#'), 16)
    {
        config.theme.glass_tint =
            Color::rgba((v >> 24) as u8, (v >> 16) as u8, (v >> 8) as u8, v as u8);
    }
    let gfx = Gfx::new(false)?;
    win::register_class(PAGE, Some(page_proc))?;
    win::register_class(GLASS, Some(glass_proc))?;
    let monitor = win::monitors()
        .into_iter()
        .find(|m| m.primary)
        .ok_or_else(|| Error::from(E_FAIL))?;
    let s = monitor.scale;
    let mut dpi = (96u32, 96u32);
    let _ = unsafe { GetDpiForMonitor(monitor.handle, MDT_EFFECTIVE_DPI, &mut dpi.0, &mut dpi.1) };
    let (pw, ph) = ((900.0 * s) as i32, (190.0 * s) as i32);
    let mut keep = Vec::new();
    // TASKLESS_PREVIEW_STYLES=refraction,frosted picks the rows.
    let styles: Vec<GlassStyle> = std::env::var("TASKLESS_PREVIEW_STYLES")
        .map(|v| v.split(',').map(GlassStyle::parse).collect())
        .unwrap_or_else(|_| vec![GlassStyle::Liquid, GlassStyle::Frosted, GlassStyle::Smoked]);
    let pages: Vec<Page> = std::env::var("TASKLESS_PREVIEW_PAGES")
        .map(|v| {
            v.split(',')
                .map(|p| match p {
                    "dark" => Page::Dark,
                    "image" => Page::Image,
                    _ => Page::Light,
                })
                .collect()
        })
        .unwrap_or_else(|_| vec![Page::Light, Page::Dark]);
    if let Ok(path) = std::env::var("TASKLESS_PREVIEW_IMAGE") {
        let wide = gfx::wide(&path);
        let bitmap = unsafe {
            LoadImageW(
                None,
                PCWSTR(wide.as_ptr()),
                IMAGE_BITMAP,
                0,
                0,
                LR_LOADFROMFILE | LR_CREATEDIBSECTION,
            )
        };
        match bitmap {
            Ok(h) => {
                let _ = IMAGE.set(h.0 as isize);
            }
            Err(e) => win::log(&format!("glass preview: no image ({e})")),
        }
    }
    let hdr = crate::hdr::sdr_white(&monitor.name).is_some();
    let mut refractions = Vec::new();
    for n in 0..styles.len() * 2 {
        let row = n / 2;
        let page_kind = pages.get(n % 2).copied().unwrap_or(Page::Light);
        let style = styles[row];
        let top = monitor.rect.top + ((60.0 + row as f32 * 210.0) * s) as i32;
        let left =
            monitor.rect.left + (60.0 * s) as i32 + (n % 2) as i32 * (pw + (40.0 * s) as i32);
        let page = unsafe {
            let instance = GetModuleHandleW(None)?;
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                PAGE,
                w!("Taskless glass preview page"),
                WS_POPUP,
                left,
                top,
                pw,
                ph,
                None,
                None,
                Some(instance.into()),
                None,
            )?
        };
        unsafe {
            let kind = match style {
                GlassStyle::Liquid => 0,
                GlassStyle::Frosted => 1,
                GlassStyle::Smoked => 2,
                GlassStyle::Refraction => 3,
            };
            let page_bits = match page_kind {
                Page::Light => 0,
                Page::Dark => 1,
                Page::Image => 2,
            };
            SetWindowLongPtrW(page, GWLP_USERDATA, page_bits | (kind << 2));
            let _ = ShowWindow(page, SW_SHOWNOACTIVATE);
            let _ = UpdateWindow(page);
        }
        // The glass window over the page's lower half, like the dock.
        let (gw, gh) = ((620.0 * s) as i32, (110.0 * s) as i32);
        let rect = RECT {
            left: left + (pw - gw) / 2,
            top: top + ph - gh - (10.0 * s) as i32,
            right: left + (pw + gw) / 2,
            bottom: top + ph - (10.0 * s) as i32,
        };
        let hwnd = win::create_surface_window(GLASS, "Taskless glass preview", rect)?;
        let (target, base) = gfx.target(hwnd)?;
        let radius = config.dock.corner_radius * s;
        // TASKLESS_PREVIEW_LENS=band,depth,blur,saturation,tint tries other
        // lenses (DIPs; tint is a white alpha).
        let tune: Vec<f32> = std::env::var("TASKLESS_PREVIEW_LENS")
            .map(|v| v.split(',').filter_map(|p| p.parse().ok()).collect())
            .unwrap_or_default();
        let pick = |i: usize, d: f32| tune.get(i).copied().unwrap_or(d);
        let glass = if style == GlassStyle::Refraction {
            Glass::liquid(
                &gfx,
                radius,
                s,
                config.theme.glass_highlight,
                Color::rgba(255, 255, 255, pick(4, 6.0).clamp(0.0, 255.0) as u8),
            )?
        } else if style == GlassStyle::Frosted {
            Glass::new(
                &gfx,
                radius,
                config.theme.glass_tint,
                config.theme.glass_highlight,
                Edge::Rim,
            )?
        } else {
            Glass::styled(&gfx, radius, style, config.theme.glass_highlight, s)?
        };
        let spread = (10.0 * s).round();
        base.Children()?.InsertAtTop(&glass.shadow(
            &gfx,
            radius,
            spread,
            s,
            style == GlassStyle::Frosted,
        )?)?;
        base.Children()?.InsertAtTop(&glass.frame)?;
        // The dock's shelf: 40 DIP icons, 6 DIP padding.
        let (shelf_w, shelf_h) = (520.0 * s, 52.0 * s);
        let (x, y) = (((gw as f32) - shelf_w) / 2.0, (gh as f32) - shelf_h - 14.0 * s);
        glass.set_bounds(x, y, shelf_w, shelf_h)?;
        // Six stand-in icons.
        let icons = gfx.surface(shelf_w, shelf_h)?;
        gfx.draw(&icons, s, |ctx| {
            let colors = [
                Color::rgba(60, 140, 255, 255),
                Color::rgba(250, 200, 60, 255),
                Color::rgba(88, 101, 242, 255),
                Color::rgba(40, 200, 90, 255),
                Color::rgba(20, 20, 20, 255),
                Color::rgba(240, 110, 40, 255),
            ];
            for (n, c) in colors.iter().enumerate() {
                let r = gfx::rect(14.0 + n as f32 * 84.0, 6.0, 40.0, 40.0);
                gfx::fill_rounded(ctx, r, 9.0, *c)?;
            }
            Ok(())
        })?;
        let sprite = gfx.sprite(&icons)?;
        sprite.SetOffset(v3(x, y))?;
        sprite.SetSize(v2(shelf_w, shelf_h))?;
        base.Children()?.InsertAtTop(&sprite)?;
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        if style == GlassStyle::Refraction {
            let lens = crate::refraction::Lens {
                shape: RECT {
                    left: x as i32,
                    top: y as i32,
                    right: (x + shelf_w) as i32,
                    bottom: (y + shelf_h) as i32,
                },
                radius,
                band: (pick(0, 12.0) * s).round(),
                depth: (pick(1, 10.0) * s).round(),
                blur: pick(2, 4.0) * s,
                saturation: pick(3, 1.1),
            };
            let area = RECT {
                left: 0,
                top: 0,
                right: gw,
                bottom: gh,
            };
            let started = crate::refraction::Device::shared(&gfx.compositor).and_then(|device| {
                crate::refraction::Refraction::start(device, hwnd, area, lens, hdr)
            });
            match started {
                Ok(r) => {
                    let brush = gfx.compositor.CreateSurfaceBrushWithSurface(&r.surface)?;
                    brush.SetStretch(windows::UI::Composition::CompositionStretch::Fill)?;
                    glass.show_through(&gfx, &brush.cast()?, (0.0, 0.0), (gw as f32, gh as f32), None)?;
                    refractions.push(r);
                }
                Err(e) => win::log(&format!("glass preview: refraction failed ({e})")),
            }
        }
        keep.push((page, hwnd, target, glass));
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
        for r in &refractions {
            let (drawn, skipped, settles) = r.counts();
            win::log(&format!(
                "glass preview: refraction drew {drawn} frames, skipped {skipped}, \
                 {settles} once settled"
            ));
        }
        drop(refractions);
        for (page, hwnd, _, _) in &keep {
            let _ = DestroyWindow(*hwnd);
            let _ = DestroyWindow(*page);
        }
    }
    Ok(())
}
