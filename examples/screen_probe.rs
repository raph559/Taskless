//! Shows what the primary screen really displays, as opposed to what GDI
//! reads back (GDI is how the top bar samples the window below it). On an
//! HDR screen the two differ: GDI returns each window's own colors, while
//! the display shows them after the compositor's SDR brightness boost, which
//! some apps (Chromium in HDR mode) do not get.
//!
//! cargo run --example screen_probe -- 300,30 300,40
//!   prints display (scRGB, from desktop duplication) and GDI at each point.
//! cargo run --example screen_probe -- --patch
//!   also shows two small plain GDI windows in the bottom-left corner of the
//!   primary screen for a moment and measures them: an ordinary app's pixels.
//! cargo run --example screen_probe -- --grab x,y,w,h out.bmp
//!   saves that part of a screen as it is displayed (the screen holding
//!   x,y; the area must fit in it), an HDR screen's brought back to SDR with
//!   its SDR white (what the user sees, as a picture).

use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

const PATCHES: [(u8, u8, u8); 2] = [(43, 34, 30), (13, 9, 7)];
const PATCH: i32 = 24;

fn main() -> Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let mut patch = false;
    let mut points: Vec<(i32, i32)> = Vec::new();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let grab = args.iter().position(|a| a == "--grab").and_then(|i| {
        let v: Vec<i32> = args.get(i + 1)?.split(',').filter_map(|p| p.parse().ok()).collect();
        (v.len() == 4).then(|| ((v[0], v[1], v[2], v[3]), args.get(i + 2).cloned()))
    });
    for a in &args {
        if a == "--patch" {
            patch = true;
        } else if let Some((x, y)) = a.split_once(',')
            && let (Ok(x), Ok(y)) = (x.parse(), y.parse())
            && grab.is_none()
        {
            points.push((x, y));
        }
    }
    unsafe {
        print_white_levels();
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        let adapter = factory.EnumAdapters1(0)?;
        let mut i = 0;
        while let Ok(output) = adapter.EnumOutputs(i) {
            i += 1;
            let d = output.cast::<IDXGIOutput6>()?.GetDesc1()?;
            println!(
                "output {}: {:?} color space {:?} bits {}",
                String::from_utf16_lossy(&d.DeviceName).trim_end_matches('\0'),
                d.DesktopCoordinates,
                d.ColorSpace,
                d.BitsPerColor,
            );
        }
        // The screen the grab (or the first point) is on: its frame is
        // indexed in its own coordinates. Reading another screen's
        // coordinates in the first one's frame gave a shifted piece of the
        // first screen.
        let at = grab
            .as_ref()
            .map(|((x, y, _, _), _)| (*x, *y))
            .or(points.first().copied())
            .unwrap_or((0, 0));
        let mut chosen = 0;
        let mut j = 0;
        while let Ok(o) = adapter.EnumOutputs(j) {
            let r = o.GetDesc()?.DesktopCoordinates;
            if at.0 >= r.left && at.0 < r.right && at.1 >= r.top && at.1 < r.bottom {
                chosen = j;
                break;
            }
            j += 1;
        }
        let output: IDXGIOutput5 = adapter.EnumOutputs(chosen)?.cast()?;
        let desc = output.cast::<IDXGIOutput6>()?.GetDesc1()?;
        let origin = (desc.DesktopCoordinates.left, desc.DesktopCoordinates.top);
        let hdr = desc.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020;
        let bottom = desc.DesktopCoordinates.bottom;
        let mut windows = Vec::new();
        if patch {
            for (n, (r, g, b)) in PATCHES.iter().enumerate() {
                let (x, y) = (n as i32 * PATCH, bottom - PATCH);
                windows.push(show_patch(x, y, *r, *g, *b)?);
                points.push((x + PATCH / 2, y + PATCH / 2));
            }
        }
        let mut device = None;
        let mut context = None;
        D3D11CreateDevice(
            &adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
        let device = device.unwrap();
        let context = context.unwrap();
        // Asking for FP16 gets the composed frame as it is (scRGB on an HDR
        // screen) instead of a converted 8-bit copy.
        let dup = output.DuplicateOutput1(&device, 0, &[DXGI_FORMAT_R16G16B16A16_FLOAT])?;
        // The first frame after creating a duplication is empty; wait for
        // one the compositor actually presented.
        let mut frame = None;
        for _ in 0..40 {
            pump();
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut res = None;
            if dup.AcquireNextFrame(100, &mut info, &mut res).is_ok() {
                if info.LastPresentTime != 0 {
                    frame = res;
                    break;
                }
                let _ = dup.ReleaseFrame();
            }
        }
        let Some(frame) = frame else {
            println!("no presented frame within 4 s");
            return Ok(());
        };
        let tex: ID3D11Texture2D = frame.cast()?;
        let mut td = D3D11_TEXTURE2D_DESC::default();
        tex.GetDesc(&mut td);
        td.Usage = D3D11_USAGE_STAGING;
        td.BindFlags = 0;
        td.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        td.MiscFlags = 0;
        let mut staging = None;
        device.CreateTexture2D(&td, None, Some(&mut staging))?;
        let staging = staging.unwrap();
        context.CopyResource(&staging, &tex);
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
        let float = td.Format == DXGI_FORMAT_R16G16B16A16_FLOAT;
        if let Some(((gx, gy, gw, gh), path)) = &grab {
            let (gx, gy) = (gx - origin.0, gy - origin.1);
            if gx < 0 || gy < 0 || gx + gw > td.Width as i32 || gy + gh > td.Height as i32 {
                println!("the grab does not fit in one screen ({}x{} at {:?})", td.Width, td.Height, origin);
                context.Unmap(&staging, 0);
                let _ = dup.ReleaseFrame();
                return Ok(());
            }
            let (gx, gy) = (&gx, &gy);
            let white = if hdr { primary_white().unwrap_or(1.0) } else { 1.0 };
            let mut px = Vec::with_capacity((gw * gh * 4) as usize);
            for y in 0..*gh {
                let row = (map.pData as *const u8).add((gy + y) as usize * map.RowPitch as usize);
                for x in 0..*gw {
                    if float {
                        let p = row.add((gx + x) as usize * 8) as *const u16;
                        let c = [half(*p), half(*p.add(1)), half(*p.add(2))].map(|v| encode(v / white));
                        px.extend_from_slice(&[c[2], c[1], c[0], 255]);
                    } else {
                        let p = row.add((gx + x) as usize * 4);
                        px.extend_from_slice(&[*p, *p.add(1), *p.add(2), 255]);
                    }
                }
            }
            let out = path.clone().unwrap_or_else(|| "grab.bmp".into());
            write_bmp(&out, *gw, *gh, &px);
            println!("saved {out} ({gw}x{gh}, SDR white {white:.2}x)");
        }
        let screen = GetDC(None);
        for (x, y) in points {
            let c = GetPixel(screen, x, y);
            let gdi = [c.0 & 0xff, (c.0 >> 8) & 0xff, (c.0 >> 16) & 0xff];
            let (lx, ly) = (x - origin.0, y - origin.1);
            if lx < 0 || ly < 0 || lx >= td.Width as i32 || ly >= td.Height as i32 {
                println!("({x},{y}) is not on the screen of the first point");
                continue;
            }
            let row = (map.pData as *const u8).add(ly as usize * map.RowPitch as usize);
            if float {
                // scRGB: linear, 1.0 = 80 nits.
                let p = row.add(lx as usize * 8) as *const u16;
                let d = [half(*p), half(*p.add(1)), half(*p.add(2))];
                let gain: Vec<String> = (0..3)
                    .map(|i| format!("{:.2}", d[i] / srgb_to_linear(gdi[i] as u8)))
                    .collect();
                println!(
                    "({x},{y}) gdi {gdi:?} display ({:.4},{:.4},{:.4}) {:.2} nits, gain {}",
                    d[0],
                    d[1],
                    d[2],
                    (0.2126 * d[0] + 0.7152 * d[1] + 0.0722 * d[2]) * 80.0,
                    gain.join("/")
                );
            } else {
                let p = row.add(lx as usize * 4);
                println!(
                    "({x},{y}) gdi {gdi:?} display ({},{},{})",
                    *p.add(2),
                    *p.add(1),
                    *p
                );
            }
        }
        ReleaseDC(None, screen);
        context.Unmap(&staging, 0);
        let _ = dup.ReleaseFrame();
        for w in windows {
            let _ = DestroyWindow(w);
        }
    }
    Ok(())
}

/// SDR white level and HDR state of every active display path.
unsafe fn print_white_levels() {
    unsafe {
        let (mut np, mut nm) = (0u32, 0u32);
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm).is_err() {
            return;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
        if QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut np,
            paths.as_mut_ptr(),
            &mut nm,
            modes.as_mut_ptr(),
            None,
        )
        .is_err()
        {
            return;
        }
        for p in &paths[..np as usize] {
            let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
            source.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
            source.header.size = size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
            source.header.adapterId = p.sourceInfo.adapterId;
            source.header.id = p.sourceInfo.id;
            DisplayConfigGetDeviceInfo(&mut source.header);
            let mut white = DISPLAYCONFIG_SDR_WHITE_LEVEL::default();
            white.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL;
            white.header.size = size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>() as u32;
            white.header.adapterId = p.targetInfo.adapterId;
            white.header.id = p.targetInfo.id;
            DisplayConfigGetDeviceInfo(&mut white.header);
            let mut color = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO::default();
            color.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO;
            color.header.size = size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>() as u32;
            color.header.adapterId = p.targetInfo.adapterId;
            color.header.id = p.targetInfo.id;
            DisplayConfigGetDeviceInfo(&mut color.header);
            let bits = color.Anonymous.value;
            println!(
                "path {}: SDR white {} nits, advanced color supported {} enabled {}",
                String::from_utf16_lossy(&source.viewGdiDeviceName).trim_end_matches('\0'),
                white.SDRWhiteLevel as f32 * 80.0 / 1000.0,
                bits & 1 != 0,
                bits & 2 != 0
            );
        }
    }
}

unsafe fn show_patch(x: i32, y: i32, r: u8, g: u8, b: u8) -> Result<HWND> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let name: Vec<u16> = format!("TasklessProbe{r}_{g}_{b}\0").encode_utf16().collect();
        let class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            hbrBackground: CreateSolidBrush(COLORREF(
                r as u32 | (g as u32) << 8 | (b as u32) << 16,
            )),
            lpszClassName: PCWSTR(name.as_ptr()),
            ..Default::default()
        };
        RegisterClassW(&class);
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            PCWSTR(name.as_ptr()),
            w!(""),
            WS_POPUP,
            x,
            y,
            PATCH,
            PATCH,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let _ = UpdateWindow(hwnd);
        Ok(hwnd)
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

fn pump() {
    unsafe {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// The primary screen's SDR white as a multiple of 80 nits, in HDR mode.
fn primary_white() -> Option<f32> {
    unsafe {
        let (mut np, mut nm) = (0u32, 0u32);
        GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm).ok().ok()?;
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
        QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut np, paths.as_mut_ptr(), &mut nm, modes.as_mut_ptr(), None)
            .ok()
            .ok()?;
        for p in &paths[..np as usize] {
            let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
            source.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
            source.header.size = size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
            source.header.adapterId = p.sourceInfo.adapterId;
            source.header.id = p.sourceInfo.id;
            DisplayConfigGetDeviceInfo(&mut source.header);
            if !String::from_utf16_lossy(&source.viewGdiDeviceName).starts_with("\\\\.\\DISPLAY1") {
                continue;
            }
            let mut white = DISPLAYCONFIG_SDR_WHITE_LEVEL::default();
            white.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL;
            white.header.size = size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>() as u32;
            white.header.adapterId = p.targetInfo.adapterId;
            white.header.id = p.targetInfo.id;
            DisplayConfigGetDeviceInfo(&mut white.header);
            return Some(white.SDRWhiteLevel as f32 / 1000.0);
        }
        None
    }
}

fn encode(l: f32) -> u8 {
    let l = l.clamp(0.0, 1.0);
    let c = if l <= 0.0031308 { l * 12.92 } else { 1.055 * l.powf(1.0 / 2.4) - 0.055 };
    (c * 255.0).round() as u8
}

fn write_bmp(path: &str, w: i32, h: i32, bgra: &[u8]) {
    let mut bmp = Vec::new();
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&(54 + bgra.len() as u32).to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    bmp.extend_from_slice(&54u32.to_le_bytes());
    bmp.extend_from_slice(&40u32.to_le_bytes());
    bmp.extend_from_slice(&w.to_le_bytes());
    bmp.extend_from_slice(&(-h).to_le_bytes());
    bmp.extend_from_slice(&1u16.to_le_bytes());
    bmp.extend_from_slice(&32u16.to_le_bytes());
    bmp.extend_from_slice(&[0u8; 24]);
    bmp.extend_from_slice(bgra);
    let _ = std::fs::write(path, bmp);
}

fn srgb_to_linear(v: u8) -> f32 {
    let c = v as f32 / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn half(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exp = ((h >> 10) & 0x1f) as i32;
    let man = (h & 0x3ff) as f32;
    sign * match exp {
        0 => man / 1024.0 * 2f32.powi(-14),
        31 => f32::INFINITY,
        e => (1.0 + man / 1024.0) * 2f32.powi(e - 15),
    }
}
