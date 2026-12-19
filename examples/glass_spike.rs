//! Spike: does the host backdrop brush blur what is behind a borderless,
//! rounded, non-activating topmost window? Shows a top strip and a dock pill
//! for a few seconds, then exits.

use windows::Foundation::Size;
use windows::Graphics::DirectX::{DirectXAlphaMode, DirectXPixelFormat};
use windows::UI::Color;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{CompositionGraphicsDevice, Compositor, ContainerVisual};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::Composition::*;
use windows::Win32::System::WinRT::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;
use windows_numerics::{Vector2, Vector3};

fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn make_window(x: i32, y: i32, w: i32, h: i32) -> Result<HWND> {
    unsafe {
        let hinst = GetModuleHandleW(None)?;
        let class = w!("TasklessSpike");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            class,
            w!("spike"),
            WS_POPUP,
            x,
            y,
            w,
            h,
            None,
            None,
            Some(hinst.into()),
            None,
        )?;
        let on: BOOL = TRUE;
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_HOSTBACKDROPBRUSH,
            &on as *const _ as _,
            size_of::<BOOL>() as u32,
        )?;
        Ok(hwnd)
    }
}

struct Gfx {
    compositor: Compositor,
    device: CompositionGraphicsDevice,
    dwrite: IDWriteFactory,
}

fn gfx() -> Result<Gfx> {
    unsafe {
        let mut d3d = None;
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut d3d),
            None,
            None,
        )?;
        let d3d = d3d.unwrap();
        let dxgi: IDXGIDevice = d3d.cast()?;
        let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let d2d = factory.CreateDevice(&dxgi)?;
        let compositor = Compositor::new()?;
        let device = compositor
            .cast::<ICompositorInterop>()?
            .CreateGraphicsDevice(&d2d)?;
        let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        Ok(Gfx {
            compositor,
            device,
            dwrite,
        })
    }
}

fn glass(
    g: &Gfx,
    root: &ContainerVisual,
    w: f32,
    h: f32,
    radius: f32,
    tint: Color,
    text: &str,
) -> Result<()> {
    let c = &g.compositor;
    let panel = c.CreateContainerVisual()?;
    panel.SetSize(v2(w, h))?;
    let geom = c.CreateRoundedRectangleGeometry()?;
    geom.SetSize(v2(w, h))?;
    geom.SetCornerRadius(v2(radius, radius))?;
    panel.SetClip(&c.CreateGeometricClipWithGeometry(&geom)?)?;

    let backdrop = c.CreateSpriteVisual()?;
    backdrop.SetSize(v2(w, h))?;
    backdrop.SetBrush(&c.CreateHostBackdropBrush()?)?;
    panel.Children()?.InsertAtTop(&backdrop)?;

    let tint_v = c.CreateSpriteVisual()?;
    tint_v.SetSize(v2(w, h))?;
    tint_v.SetBrush(&c.CreateColorBrushWithColor(tint)?)?;
    panel.Children()?.InsertAtTop(&tint_v)?;

    let surface = g.device.CreateDrawingSurface(
        Size {
            Width: w,
            Height: h,
        },
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        DirectXAlphaMode::Premultiplied,
    )?;
    unsafe {
        let interop: ICompositionDrawingSurfaceInterop = surface.cast()?;
        let mut offset = POINT::default();
        let ctx: ID2D1DeviceContext = interop.BeginDraw(None, &mut offset)?;
        ctx.SetTransform(&windows_numerics::Matrix3x2::translation(
            offset.x as f32,
            offset.y as f32,
        ));
        ctx.Clear(Some(&D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        }));
        // Top highlight edge, like light catching the glass.
        let edge = ctx.CreateSolidColorBrush(
            &D2D1_COLOR_F {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 0.28,
            },
            None,
        )?;
        let rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: 0.75,
                top: 0.75,
                right: w - 0.75,
                bottom: h - 0.75,
            },
            radiusX: radius - 0.75,
            radiusY: radius - 0.75,
        };
        ctx.DrawRoundedRectangle(&rr, &edge, 1.5, None);
        let fmt = g.dwrite.CreateTextFormat(
            w!("Segoe UI Variable Display"),
            None,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            17.0,
            w!("fr-fr"),
        )?;
        fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        let white = ctx.CreateSolidColorBrush(
            &D2D1_COLOR_F {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 0.95,
            },
            None,
        )?;
        let wide: Vec<u16> = text.encode_utf16().collect();
        ctx.DrawText(
            &wide,
            &fmt,
            &D2D_RECT_F {
                left: 24.0,
                top: 0.0,
                right: w,
                bottom: h,
            },
            &white,
            D2D1_DRAW_TEXT_OPTIONS_NONE,
            DWRITE_MEASURING_MODE_NATURAL,
        );
        interop.EndDraw()?;
    }
    let content = c.CreateSpriteVisual()?;
    content.SetSize(v2(w, h))?;
    content.SetBrush(&c.CreateSurfaceBrushWithSurface(&surface)?)?;
    panel.Children()?.InsertAtTop(&content)?;

    root.Children()?.InsertAtTop(&panel)?;
    Ok(())
}

fn target(g: &Gfx, hwnd: HWND) -> Result<(DesktopWindowTarget, ContainerVisual)> {
    let interop: ICompositorDesktopInterop = g.compositor.cast()?;
    let t = unsafe { interop.CreateDesktopWindowTarget(hwnd, false)? };
    let root = g.compositor.CreateContainerVisual()?;
    t.SetRoot(&root)?;
    root.SetOffset(Vector3 {
        X: 0.0,
        Y: 0.0,
        Z: 0.0,
    })?;
    Ok((t, root))
}

fn main() -> Result<()> {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)?;
    }
    let _dq = unsafe {
        CreateDispatcherQueueController(DispatcherQueueOptions {
            dwSize: size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_STA,
        })?
    };
    let g = gfx()?;

    let bar = make_window(0, 0, 2560, 40)?;
    let (_t1, r1) = target(&g, bar)?;
    glass(
        &g,
        &r1,
        2560.0,
        40.0,
        0.0,
        Color {
            A: 0x55,
            R: 0x14,
            G: 0x16,
            B: 0x22,
        },
        "Taskless   CPU 12%   GPU 38%   RAM 46%   VRAM 6,2 Go",
    )?;

    let (dw, dh) = (900, 100);
    let dock = make_window((2560 - dw) / 2, 1440 - 60 - dh - 16, dw, dh)?;
    let (_t2, r2) = target(&g, dock)?;
    glass(
        &g,
        &r2,
        dw as f32,
        dh as f32,
        34.0,
        Color {
            A: 0x30,
            R: 0xFF,
            G: 0xFF,
            B: 0xFF,
        },
        "Dock",
    )?;

    unsafe {
        let _ = ShowWindow(bar, SW_SHOWNOACTIVATE);
        let _ = ShowWindow(dock, SW_SHOWNOACTIVATE);
        SetTimer(Some(bar), 1, 7000, None);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}
