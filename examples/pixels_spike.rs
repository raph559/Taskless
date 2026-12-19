//! Spike: where can the pixels of a minimized window come from, to draw a
//! smooth genie (a DWM thumbnail can only be shown, not read)?
//!
//! A test window with coloured bands is shown without taking the focus,
//! then minimized, and each source is tried; each logs its latency and
//! the mean colour of what it got, and saves it as a BMP in the folder
//! given (default: the current one).
//!
//! 1. `PrintWindow(PW_RENDERFULLCONTENT)` on the live window, then on the
//!    minimized one.
//! 2. Windows.Graphics.Capture of the minimized window itself.
//! 3. Windows.Graphics.Capture of a helper window that hosts the minimized
//!    window's DWM thumbnail at full size: on screen, off screen, and on
//!    screen but fully transparent.
//!
//! `cargo run --release --example pixels_spike -- [out folder]`

use std::time::{Duration, Instant};
use windows::Graphics::Capture::*;
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::Direct3D11::*;
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

#[link(name = "user32")]
unsafe extern "system" {
    fn PrintWindow(hwnd: HWND, hdc: HDC, flags: u32) -> BOOL;
}

const PW_RENDERFULLCONTENT: u32 = 2;

unsafe extern "system" fn source_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_PAINT {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            let mut r = RECT::default();
            let _ = GetClientRect(hwnd, &mut r);
            let colors = [0x00FF8C3Cu32, 0x0078C850, 0x0030A0F0, 0x00B450C8];
            for (i, c) in colors.iter().enumerate() {
                let b = CreateSolidBrush(COLORREF(*c));
                let band = RECT {
                    left: 0,
                    top: r.bottom * i as i32 / 4,
                    right: r.right,
                    bottom: r.bottom * (i as i32 + 1) / 4,
                };
                FillRect(dc, &band, b);
                let _ = DeleteObject(b.into());
            }
            let _ = EndPaint(hwnd, &ps);
            return LRESULT(0);
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

unsafe extern "system" fn plain_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

fn pump(ms: u64) {
    let end = Instant::now() + Duration::from_millis(ms);
    loop {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if Instant::now() >= end {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Saves top-down BGRA pixels as a 32-bit BMP and returns their mean colour.
fn save(path: &str, w: usize, h: usize, pixels: &[u8]) -> (u32, u32, u32) {
    let mut out = Vec::with_capacity(54 + pixels.len());
    let size = (54 + w * h * 4) as u32;
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&(-(h as i32)).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&[0; 24]);
    out.extend_from_slice(pixels);
    let _ = std::fs::write(path, out);
    let n = (w * h).max(1) as u64;
    let (mut b, mut g, mut r) = (0u64, 0u64, 0u64);
    for p in pixels.as_chunks::<4>().0 {
        b += p[0] as u64;
        g += p[1] as u64;
        r += p[2] as u64;
    }
    ((r / n) as u32, (g / n) as u32, (b / n) as u32)
}

fn print_window(window: HWND, w: i32, h: i32, path: &str, label: &str) {
    unsafe {
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let bitmap = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
        let old = SelectObject(dc, bitmap.into());
        let start = Instant::now();
        let ok = PrintWindow(window, dc, PW_RENDERFULLCONTENT).as_bool();
        let ms = start.elapsed().as_secs_f32() * 1000.0;
        let pixels = std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize);
        let mean = save(path, w as usize, h as usize, pixels);
        println!("{label}: PrintWindow ok={ok} in {ms:.1} ms, {w}x{h}, mean rgb {mean:?}");
        SelectObject(dc, old);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
        ReleaseDC(None, screen);
    }
}

struct Gpu {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    rt: IDirect3DDevice,
}

fn gpu(warp: bool) -> Result<Gpu> {
    unsafe {
        let start = Instant::now();
        let mut d3d = None;
        let mut context = None;
        D3D11CreateDevice(
            None,
            if warp {
                D3D_DRIVER_TYPE_WARP
            } else {
                D3D_DRIVER_TYPE_HARDWARE
            },
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut d3d),
            None,
            Some(&mut context),
        )?;
        let device: ID3D11Device = d3d.unwrap();
        let dxgi: IDXGIDevice = device.cast()?;
        let rt: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&dxgi)?.cast()?;
        let _ = device
            .cast::<ID3D11Multithread>()?
            .SetMultithreadProtected(true);
        println!(
            "{} D3D11 device created in {:.1} ms",
            if warp { "WARP" } else { "hardware" },
            start.elapsed().as_secs_f32() * 1000.0
        );
        Ok(Gpu {
            device,
            context: context.unwrap(),
            rt,
        })
    }
}

/// Captures one frame of `item`, waiting up to `wait`; saves it.
fn capture_once(gpu: &Gpu, item: &GraphicsCaptureItem, wait: Duration, path: &str, label: &str) {
    let start = Instant::now();
    type Shot = (f32, i32, i32, (u32, u32, u32));
    let run = || -> Result<Option<Shot>> {
        let size = item.Size()?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &gpu.rt,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            1,
            size,
        )?;
        let session = pool.CreateCaptureSession(item)?;
        let _ = session.SetIsBorderRequired(false);
        let _ = session.SetIsCursorCaptureEnabled(false);
        session.StartCapture()?;
        let setup = start.elapsed().as_secs_f32() * 1000.0;
        let deadline = start + wait;
        let frame = loop {
            if let Ok(f) = pool.TryGetNextFrame() {
                break Some(f);
            }
            if Instant::now() > deadline {
                break None;
            }
            pump(1);
        };
        let Some(frame) = frame else {
            println!("{label}: setup {setup:.1} ms, no frame within {} ms", wait.as_millis());
            session.Close()?;
            pool.Close()?;
            return Ok(None);
        };
        let ms = start.elapsed().as_secs_f32() * 1000.0;
        let content = frame.ContentSize()?;
        let texture: ID3D11Texture2D = unsafe {
            frame
                .Surface()?
                .cast::<IDirect3DDxgiInterfaceAccess>()?
                .GetInterface()?
        };
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { texture.GetDesc(&mut desc) };
        let staging_desc = D3D11_TEXTURE2D_DESC {
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
            ..desc
        };
        let mut staging = None;
        unsafe {
            gpu.device
                .CreateTexture2D(&staging_desc, None, Some(&mut staging))?;
        }
        let staging = staging.unwrap();
        unsafe {
            gpu.context.CopyResource(&staging, &texture);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            gpu.context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let (w, h) = (content.Width.max(1) as usize, content.Height.max(1) as usize);
            let mut pixels = Vec::with_capacity(w * h * 4);
            for y in 0..h {
                let row = std::slice::from_raw_parts(
                    (mapped.pData as *const u8).add(y * mapped.RowPitch as usize),
                    w * 4,
                );
                pixels.extend_from_slice(row);
            }
            gpu.context.Unmap(&staging, 0);
            let mean = save(path, w, h, &pixels);
            frame.Close()?;
            session.Close()?;
            pool.Close()?;
            Ok(Some((ms, w as i32, h as i32, mean)))
        }
    };
    match run() {
        Ok(Some((ms, w, h, mean))) => {
            println!("{label}: first frame after {ms:.1} ms, {w}x{h}, mean rgb {mean:?}")
        }
        Ok(None) => {}
        Err(e) => println!("{label}: failed ({e})"),
    }
}

fn window_item(window: HWND) -> Result<GraphicsCaptureItem> {
    unsafe {
        windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?
            .CreateForWindow(window)
    }
}

fn main() -> Result<()> {
    let dir = std::env::args().nth(1).unwrap_or_else(|| ".".into());
    let warp = std::env::args().any(|a| a == "--warp");
    let big = std::env::args().any(|a| a == "--big");
    let path = |name: &str| format!("{dir}/{name}");
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
        let instance = GetModuleHandleW(None)?;
        let procs: [(PCWSTR, WNDPROC); 2] = [
            (w!("TasklessPixelsSource"), Some(source_proc)),
            (w!("TasklessPixelsHelper"), Some(plain_proc)),
        ];
        for (name, proc_) in procs {
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: proc_,
                hInstance: instance.into(),
                lpszClassName: name,
                hbrBackground: HBRUSH::default(),
                ..Default::default()
            });
        }
        let source = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("TasklessPixelsSource"),
            w!("Taskless pixels spike"),
            WS_OVERLAPPEDWINDOW,
            if big { -8 } else { 300 },
            if big { 40 } else { 200 },
            if big { 2576 } else { 900 },
            if big { 1380 } else { 560 },
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        let _ = ShowWindow(source, SW_SHOWNOACTIVATE);
        pump(600);
        let mut r = RECT::default();
        let _ = GetWindowRect(source, &mut r);
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        print_window(source, w, h, &path("live_print.bmp"), "live window");

        let gpu = gpu(warp)?;
        let mut frame_bounds = RECT::default();
        let _ = DwmGetWindowAttribute(
            source,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut frame_bounds as *mut RECT).cast(),
            size_of::<RECT>() as u32,
        );
        println!(
            "window rect {:?}, visible frame {:?}",
            (r.left, r.top, r.right, r.bottom),
            (frame_bounds.left, frame_bounds.top, frame_bounds.right, frame_bounds.bottom)
        );
        capture_once(
            &gpu,
            &window_item(source)?,
            Duration::from_millis(500),
            &path("live_wgc.bmp"),
            "live window, WGC",
        );

        let _ = ShowWindow(source, SW_SHOWMINNOACTIVE);
        pump(400);
        print_window(source, w, h, &path("min_print.bmp"), "minimized window");
        match window_item(source) {
            Ok(item) => capture_once(
                &gpu,
                &item,
                Duration::from_millis(500),
                &path("min_wgc.bmp"),
                "minimized window, WGC",
            ),
            Err(e) => println!("minimized window, WGC: no item ({e})"),
        }

        // Helper windows hosting the minimized window's thumbnail.
        let virt_right = GetSystemMetrics(SM_XVIRTUALSCREEN) + GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let cases: [(&str, i32, i32, Option<u8>); 3] = [
            ("helper on screen", 300, 200, None),
            ("helper off screen", virt_right + 200, 200, None),
            ("helper on screen, alpha 0", 300, 200, Some(0)),
        ];
        for (i, (label, x, y, alpha)) in cases.into_iter().enumerate() {
            let mut ex = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST;
            if alpha.is_some() {
                ex |= WS_EX_LAYERED | WS_EX_TRANSPARENT;
            }
            let helper = CreateWindowExW(
                ex | WS_EX_NOREDIRECTIONBITMAP,
                w!("TasklessPixelsHelper"),
                w!("Taskless pixels helper"),
                WS_POPUP,
                x,
                y,
                w,
                h,
                None,
                None,
                Some(instance.into()),
                None,
            )?;
            if let Some(a) = alpha {
                let _ = SetLayeredWindowAttributes(helper, COLORREF(0), a, LWA_ALPHA);
            }
            let thumb = DwmRegisterThumbnail(helper, source)?;
            if i == 0 {
                println!("thumbnail source size {:?}", DwmQueryThumbnailSourceSize(thumb));
            }
            let props = DWM_THUMBNAIL_PROPERTIES {
                dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY,
                rcDestination: RECT {
                    left: 0,
                    top: 0,
                    right: w,
                    bottom: h,
                },
                opacity: 255,
                fVisible: TRUE,
                ..Default::default()
            };
            DwmUpdateThumbnailProperties(thumb, &props)?;
            let _ = ShowWindow(helper, SW_SHOWNOACTIVATE);
            match window_item(helper) {
                Ok(item) => capture_once(
                    &gpu,
                    &item,
                    Duration::from_millis(500),
                    &path(&format!("helper{i}.bmp")),
                    label,
                ),
                Err(e) => println!("{label}: no item ({e})"),
            }
            let _ = DwmUnregisterThumbnail(thumb);
            let _ = DestroyWindow(helper);
        }
        let _ = DestroyWindow(source);
    }
    Ok(())
}
