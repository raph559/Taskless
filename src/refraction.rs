//! Refracting glass: what is on screen behind a window, bent by a lens at
//! the glass's edges, live.
//!
//! - A Windows.Graphics.Capture session on the window's monitor, with that
//!   window left out of this session only (`SetWindowExclusionList`, so
//!   screenshots and screen sharing still see it), no capture border and no
//!   cursor; FP16 on an HDR screen. It runs only while the glass is shown
//!   (`pause`, `resume`).
//! - Each new frame that changes what is under the glass (the compositor
//!   only sends one when the screen changed): that part of the screen, with
//!   a margin, is copied, frosted (Gaussian blur), made a little more
//!   vivid (saturation) and bent through a lens map (Direct2D's
//!   DisplacementMap), on the GPU, into a composition surface the glass
//!   shows through its rounded clip.
//! - The lens follows Apple's Liquid Glass (measured on a macOS 26 Control
//!   Center screenshot): along the edge, the glass pulls in what lies just
//!   outside it and squeezes it along the curve, strongest at the rim. The
//!   light on the rim (`edge_light`) is a separate composition layer.
//!
//! One hardware D3D device serves every glass (`Device::shared`); the rest
//! of Taskless may draw with WARP.

use std::cell::RefCell;
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::*;
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::UI::Composition::*;
use windows::UI::WindowId;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::WinRT::Composition::*;
use windows::Win32::System::WinRT::Direct3D11::*;
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
use windows::core::*;

// IDisplayGraphicsCaptureSession (Windows 11 26H1+): a window list this
// session leaves out. Not in windows-rs 0.61's metadata, so declared here.
windows_core::imp::define_interface!(
    DisplaySession,
    DisplaySessionVtbl,
    0xbb91f61b_218a_587d_8580_2701a74c0525
);
#[repr(C)]
#[doc(hidden)]
pub struct DisplaySessionVtbl {
    base: windows_core::IInspectable_Vtbl,
    set_window_exclusion_list: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *mut core::ffi::c_void,
        *mut u64,
    ) -> HRESULT,
    get_window_exclusion_list: usize,
}

/// The lens: the glass's shape and how strongly its edge bends what is
/// behind.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lens {
    /// The glass, in its window's pixels.
    pub shape: RECT,
    pub radius: f32,
    /// How far in from the edge the bending reaches (pixels).
    pub band: f32,
    /// How far outside the edge the rim's pixels look (pixels).
    pub depth: f32,
    /// Gaussian blur of what shows through (standard deviation, pixels).
    pub blur: f32,
    /// 1 leaves colors as they are; above 1 makes them more vivid.
    pub saturation: f32,
}

impl Lens {
    /// The frosted lens, sized for `scale`:
    /// 12 DIP band, 10 DIP pull, 4 DIP blur, saturation 1.1.
    pub fn frosted(shape: RECT, radius: f32, scale: f32) -> Self {
        Self {
            shape,
            radius,
            band: (12.0 * scale).round(),
            depth: (10.0 * scale).round(),
            blur: 4.0 * scale,
            saturation: 1.1,
        }
    }
}

/// The hardware GPU device every refracting glass draws with.
pub struct Device {
    /// A composition graphics device lets one surface be drawn at a time:
    /// two docks drawing at once failed with 0x80131509.
    drawing: Mutex<()>,
    context: ID3D11DeviceContext,
    dxgi: IDXGIDevice3,
    d2d: ID2D1Device,
    graphics: CompositionGraphicsDevice,
    rt: IDirect3DDevice,
}

// D3D is multithread-protected and the D2D factory multithreaded; each
// glass draws with its own D2D context, under its own lock.
unsafe impl Send for Device {}
unsafe impl Sync for Device {}

thread_local! {
    static SHARED: RefCell<Weak<Device>> = const { RefCell::new(Weak::new()) };
}

impl Device {
    /// The device of this (UI) thread's glasses, made on first use and
    /// released with the last glass.
    pub fn shared(compositor: &Compositor) -> Result<Arc<Device>> {
        SHARED.with(|cell| {
            if let Some(d) = cell.borrow().upgrade() {
                return Ok(d);
            }
            let d = Arc::new(Self::new(compositor)?);
            *cell.borrow_mut() = Arc::downgrade(&d);
            Ok(d)
        })
    }

    fn new(compositor: &Compositor) -> Result<Self> {
        unsafe {
            let mut d3d = None;
            let mut context = None;
            // TASKLESS_REFRACTION_WARP=1: the software rasterizer (an
            // experiment: the NVIDIA hardware device alone costs ~52 MB).
            let warp = std::env::var("TASKLESS_REFRACTION_WARP").is_ok();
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
            let (d3d, context): (ID3D11Device, ID3D11DeviceContext) =
                (d3d.unwrap(), context.unwrap());
            // The compositor and the capture's threads use it too.
            // (Returns the previous setting, not a success flag.)
            let _ = d3d
                .cast::<ID3D11Multithread>()?
                .SetMultithreadProtected(true);
            let dxgi: IDXGIDevice = d3d.cast()?;
            let factory: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_MULTI_THREADED, None)?;
            let d2d = factory.CreateDevice(&dxgi)?;
            // Direct2D caches textures for effects (up to hundreds of MB by
            // default); a few small glasses need little.
            d2d.SetMaximumTextureMemory(24 << 20);
            let graphics = compositor
                .cast::<ICompositorInterop>()?
                .CreateGraphicsDevice(&d2d)?;
            let rt: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&dxgi)?.cast()?;
            crate::log!(
                "refraction: {} device ready",
                if warp { "software (WARP)" } else { "hardware GPU" }
            );
            Ok(Self {
                drawing: Mutex::new(()),
                dxgi: dxgi.cast()?,
                context,
                d2d,
                graphics,
                rt,
            })
        }
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        crate::log!("refraction: hardware GPU device released");
    }
}

/// A refracting backdrop for one window, drawn into `surface`, which
/// covers an area of the window.
pub struct Refraction {
    pub surface: CompositionDrawingSurface,
    device: Arc<Device>,
    window: HWND,
    monitor: HMONITOR,
    hdr: bool,
    capture: Option<(GraphicsCaptureSession, Direct3D11CaptureFramePool)>,
    state: Arc<Mutex<State>>,
    settle: Sender<()>,
}

/// What drew our own last image: its echo (see `State::on_frame`) is
/// skipped, and a skipped echo of a capture-driven drawing calls for one
/// later redraw.
#[derive(Clone, Copy, PartialEq)]
enum Echo {
    Frame,
    Quiet,
}

/// What the frame handler (a thread-pool thread), the settle thread and
/// the UI thread share.
struct State {
    device: Arc<Device>,
    d2d: ID2D1DeviceContext,
    surface: ICompositionDrawingSurfaceInterop,
    geometry: Geometry,
    region: ID3D11Texture2D,
    result: ID2D1Bitmap1,
    map: ID2D1Bitmap1,
    /// The effects, input first; the last one's output is drawn.
    chain: Vec<ID2D1Effect>,
    lens: Lens,
    drawn: u64,
    /// Frames whose changes were all elsewhere on the screen, or only
    /// the echo of our own drawing.
    skipped: u64,
    settles: u64,
    echo: Option<Echo>,
    /// The copy is newer than what was drawn.
    stale: bool,
    /// The copy holds a frame (before the first one, nothing to redraw).
    copied: bool,
    /// Drawing failed this many times in a row; after `GIVE_UP` the glass
    /// stops (the frosted glass underneath shows).
    failures: u32,
    failed: bool,
}

const GIVE_UP: u32 = 10;

/// What a frame changed (see `State::touches`).
struct Touch {
    copy: bool,
    glass: bool,
    inside: bool,
}

thread_local! {
    /// Dirty rectangles still to log, per capture thread
    /// (`TASKLESS_REFRACTION_TRACE=<count>`).
    static TRACE: std::cell::Cell<u32> = std::cell::Cell::new(
        std::env::var("TASKLESS_REFRACTION_TRACE")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0),
    );
}

unsafe impl Send for State {}

/// Where things are, in the monitor's pixels unless said otherwise.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Geometry {
    /// The window's top left on the monitor.
    window: (i32, i32),
    /// What the surface covers, in the window's pixels.
    area: RECT,
    /// What is copied: the area and a margin (the blur and the lens look
    /// past its edge), clamped to the monitor.
    source: D3D11_BOX,
    /// The area's top left inside the copy.
    offset: (f32, f32),
}

impl Geometry {
    fn new(window: HWND, monitor: HMONITOR, area: RECT, lens: &Lens) -> Self {
        let mut win = RECT::default();
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        unsafe {
            let _ = GetWindowRect(window, &mut win);
            let _ = GetMonitorInfoW(monitor, &mut info);
        }
        let screen = info.rcMonitor;
        let (mw, mh) = (screen.right - screen.left, screen.bottom - screen.top);
        let origin = (win.left - screen.left, win.top - screen.top);
        let pad = (3.0 * lens.blur + lens.depth).ceil() as i32 + 2;
        let (l, t) = (origin.0 + area.left, origin.1 + area.top);
        let (r, b) = (origin.0 + area.right, origin.1 + area.bottom);
        let source = D3D11_BOX {
            left: (l - pad).clamp(0, mw) as u32,
            top: (t - pad).clamp(0, mh) as u32,
            front: 0,
            right: (r + pad).clamp(0, mw) as u32,
            bottom: (b + pad).clamp(0, mh) as u32,
            back: 1,
        };
        Self {
            window: origin,
            area,
            offset: ((l - source.left as i32) as f32, (t - source.top as i32) as f32),
            source,
        }
    }

    fn copy_size(&self) -> (u32, u32) {
        (
            (self.source.right - self.source.left).max(1),
            (self.source.bottom - self.source.top).max(1),
        )
    }

    fn area_size(&self) -> (u32, u32) {
        (
            (self.area.right - self.area.left).max(1) as u32,
            (self.area.bottom - self.area.top).max(1) as u32,
        )
    }

    /// The lens in the copy's pixels.
    fn in_copy(&self, lens: &Lens) -> Lens {
        let dx = self.offset.0 as i32 - self.area.left;
        let dy = self.offset.1 as i32 - self.area.top;
        let mut l = *lens;
        l.shape = RECT {
            left: lens.shape.left + dx,
            top: lens.shape.top + dy,
            right: lens.shape.right + dx,
            bottom: lens.shape.bottom + dy,
        };
        l
    }
}

impl Refraction {
    /// Starts refracting what is behind `area` of `window` (window pixels)
    /// through `lens`. `hdr`: the screen is in HDR mode (FP16 capture and
    /// surface, values passed through as they are displayed).
    pub fn start(
        device: Arc<Device>,
        window: HWND,
        area: RECT,
        lens: Lens,
        hdr: bool,
    ) -> Result<Self> {
        let monitor = unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) };
        let geometry = Geometry::new(window, monitor, area, &lens);
        let (w, h) = geometry.area_size();
        let surface = device.graphics.CreateDrawingSurface(
            windows::Foundation::Size {
                Width: w as f32,
                Height: h as f32,
            },
            if hdr {
                DirectXPixelFormat::R16G16B16A16Float
            } else {
                DirectXPixelFormat::B8G8R8A8UIntNormalized
            },
            windows::Graphics::DirectX::DirectXAlphaMode::Premultiplied,
        )?;
        let state = Arc::new(Mutex::new(State::new(
            device.clone(),
            hdr,
            surface.cast()?,
            geometry,
            lens,
        )?));
        // Redraws once the screen under the glass settles, when the last
        // change came with the echo of our own drawing and was skipped.
        let (settle, rx) = channel::<()>();
        let quiet = state.clone();
        std::thread::spawn(move || {
            while rx.recv().is_ok() {
                loop {
                    match rx.recv_timeout(Duration::from_millis(120)) {
                        Ok(()) => continue,
                        Err(RecvTimeoutError::Timeout) => break,
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
                if let Ok(mut s) = quiet.lock()
                    && s.stale
                    && !s.failed
                {
                    s.settles += 1;
                    let drawn = s.draw(Echo::Quiet);
                    s.count(drawn);
                }
            }
        });
        let mut r = Self {
            surface,
            device,
            window,
            monitor,
            hdr,
            capture: None,
            state,
            settle,
        };
        r.resume()?;
        crate::log!(
            "refraction: {w}x{h} area at ({}, {}) in the window, copying {:?}, {}",
            area.left,
            area.top,
            geometry.copy_size(),
            if hdr { "FP16" } else { "8-bit" }
        );
        Ok(r)
    }

    /// Starts capturing again (the glass is shown).
    pub fn resume(&mut self) -> Result<()> {
        if self.capture.is_some() {
            return Ok(());
        }
        unsafe {
            let item: GraphicsCaptureItem = windows_core::factory::<
                GraphicsCaptureItem,
                IGraphicsCaptureItemInterop,
            >()?
            .CreateForMonitor(self.monitor)?;
            let size = item.Size()?;
            let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
                &self.device.rt,
                if self.hdr {
                    DirectXPixelFormat::R16G16B16A16Float
                } else {
                    DirectXPixelFormat::B8G8R8A8UIntNormalized
                },
                // One buffer: frames are copied and released at once, and
                // each is a whole screen (29 MB in FP16 at 2560x1440).
                1,
                SizeInt32 {
                    Width: size.Width,
                    Height: size.Height,
                },
            )?;
            let session = pool.CreateCaptureSession(&item)?;
            session.SetIsCursorCaptureEnabled(false)?;
            // Frames say which parts of the screen changed: only those
            // under the glass call for drawing.
            let _ = session.SetDirtyRegionMode(GraphicsCaptureDirtyRegionMode::ReportOnly);
            // Needs borderless capture access (granted to desktop apps).
            if let Err(e) = session.SetIsBorderRequired(false) {
                crate::log!("refraction: capture border stays on ({e})");
            }
            let excluded: windows_collections::IIterable<WindowId> = vec![WindowId {
                Value: self.window.0 as u64,
            }]
            .into();
            let display: DisplaySession = session.cast()?;
            let mut token = 0u64;
            (display.vtable().set_window_exclusion_list)(
                display.as_raw(),
                excluded.as_raw(),
                &mut token,
            )
            .ok()?;
            let shared = self.state.clone();
            let settle = self.settle.clone();
            pool.FrameArrived(&TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new(
                move |pool, _| {
                    let Some(pool) = pool.as_ref() else {
                        return Ok(());
                    };
                    let Ok(frame) = pool.TryGetNextFrame() else {
                        return Ok(());
                    };
                    if let Ok(mut s) = shared.lock()
                        && !s.failed
                    {
                        let owed = s.on_frame(&frame);
                        if s.count(owed) == Some(true) {
                            let _ = settle.send(());
                        }
                    }
                    let _ = frame.Close();
                    Ok(())
                },
            ))?;
            session.StartCapture()?;
            self.capture = Some((session, pool));
        }
        Ok(())
    }

    /// Stops capturing (the glass is out of sight): no copy, no drawing,
    /// and nothing asked of the compositor.
    pub fn pause(&mut self) {
        if let Some((session, pool)) = self.capture.take() {
            let _ = session.Close();
            let _ = pool.Close();
            // Give back what the GPU driver and Direct2D keep around.
            if let Ok(_one_at_a_time) = self.device.drawing.lock() {
                unsafe {
                    self.device.d2d.ClearResources(0);
                    self.device.dxgi.Trim();
                }
            }
        }
    }

    /// The glass changed shape (a dock's ends while it magnifies): redraws
    /// from the last copy with the new lens.
    pub fn set_shape(&self, shape: RECT) {
        if let Ok(mut s) = self.state.lock()
            && s.lens.shape != shape
            && !s.failed
        {
            s.lens.shape = shape;
            let redrawn = s.update_map().and_then(|_| {
                if s.copied {
                    s.draw(Echo::Quiet)
                } else {
                    Ok(())
                }
            });
            s.count(redrawn);
        }
    }

    /// The area the surface covers or the lens changed (a dock's items
    /// changed). Returns whether the surface's size changed, which the
    /// sprite showing it must follow.
    pub fn set_geometry(&mut self, area: RECT, lens: Lens) -> Result<bool> {
        let geometry = Geometry::new(self.window, self.monitor, area, &lens);
        let mut s = self.state.lock().map_err(|_| Error::from(E_FAIL))?;
        if s.geometry == geometry && s.lens == lens {
            return Ok(false);
        }
        let resized = s.geometry.area_size() != geometry.area_size();
        if resized {
            let (w, h) = geometry.area_size();
            unsafe {
                s.surface.Resize(SIZE {
                    cx: w as i32,
                    cy: h as i32,
                })?;
            }
        }
        let fresh = State::new(
            self.device.clone(),
            self.hdr,
            s.surface.clone(),
            geometry,
            lens,
        )?;
        let (drawn, skipped, settles) = (s.drawn, s.skipped, s.settles);
        *s = fresh;
        (s.drawn, s.skipped, s.settles) = (drawn, skipped, settles);
        Ok(resized)
    }

    /// Frames drawn, frames skipped, and redraws once the screen settled.
    pub fn counts(&self) -> (u64, u64, u64) {
        self.state
            .lock()
            .map(|s| (s.drawn, s.skipped, s.settles))
            .unwrap_or((0, 0, 0))
    }
}

impl Drop for Refraction {
    fn drop(&mut self) {
        self.pause();
    }
}

impl State {
    fn new(
        device: Arc<Device>,
        hdr: bool,
        surface: ICompositionDrawingSurfaceInterop,
        geometry: Geometry,
        lens: Lens,
    ) -> Result<Self> {
        unsafe {
            let d2d = device.d2d.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            d2d.SetRenderingControls(&D2D1_RENDERING_CONTROLS {
                bufferPrecision: if hdr {
                    D2D1_BUFFER_PRECISION_16BPC_FLOAT
                } else {
                    D2D1_BUFFER_PRECISION_8BPC_UNORM
                },
                tileSize: D2D_SIZE_U {
                    width: 512,
                    height: 256,
                },
            });
            let dxgi_format = if hdr {
                DXGI_FORMAT_R16G16B16A16_FLOAT
            } else {
                DXGI_FORMAT_B8G8R8A8_UNORM
            };
            let (cw, ch) = geometry.copy_size();
            let (w, h) = geometry.area_size();
            let desc = D3D11_TEXTURE2D_DESC {
                Width: cw,
                Height: ch,
                MipLevels: 1,
                ArraySize: 1,
                Format: dxgi_format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                ..Default::default()
            };
            let d3d: ID3D11Device = device.context.GetDevice()?;
            let mut region = None;
            d3d.CreateTexture2D(&desc, None, Some(&mut region))?;
            let region: ID3D11Texture2D = region.unwrap();
            let props = |format, options| D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: options,
                colorContext: std::mem::ManuallyDrop::new(None),
            };
            let region_bitmap = d2d.CreateBitmapFromDxgiSurface(
                &region.cast::<IDXGISurface>()?,
                Some(&props(dxgi_format, D2D1_BITMAP_OPTIONS_NONE)),
            )?;
            let result = d2d.CreateBitmap(
                D2D_SIZE_U {
                    width: w,
                    height: h,
                },
                None,
                0,
                &props(dxgi_format, D2D1_BITMAP_OPTIONS_TARGET),
            )?;
            let map_px = lens_map(cw, ch, &geometry.in_copy(&lens));
            let map = d2d.CreateBitmap(
                D2D_SIZE_U {
                    width: cw,
                    height: ch,
                },
                Some(map_px.as_ptr().cast()),
                cw * 4,
                &props(DXGI_FORMAT_B8G8R8A8_UNORM, D2D1_BITMAP_OPTIONS_NONE),
            )?;

            // The copy's edge pixels repeat outwards (where the area meets
            // the screen's edge), so the blur does not fade there.
            let border = d2d.CreateEffect(&CLSID_D2D1Border)?;
            border.SetInput(0, &region_bitmap.cast::<ID2D1Image>()?, true);
            let blur = d2d.CreateEffect(&CLSID_D2D1GaussianBlur)?;
            blur.SetInput(0, &border.GetOutput()?, true);
            set_f32(&blur, D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32, lens.blur)?;
            set_u32(
                &blur,
                D2D1_GAUSSIANBLUR_PROP_BORDER_MODE.0 as u32,
                D2D1_BORDER_MODE_HARD.0 as u32,
            )?;
            let vivid = d2d.CreateEffect(&CLSID_D2D1ColorMatrix)?;
            vivid.SetInput(0, &blur.GetOutput()?, true);
            let matrix = saturation_matrix(lens.saturation);
            vivid.SetValue(
                D2D1_COLORMATRIX_PROP_COLOR_MATRIX.0 as u32,
                D2D1_PROPERTY_TYPE_MATRIX_5X4,
                std::slice::from_raw_parts(matrix.as_ptr().cast::<u8>(), 80),
            )?;
            let displace = d2d.CreateEffect(&CLSID_D2D1DisplacementMap)?;
            displace.SetInput(0, &vivid.GetOutput()?, true);
            displace.SetInput(1, &map.cast::<ID2D1Image>()?, true);
            // A channel at 255 moves the sample by +depth, at 0 by -depth.
            set_f32(&displace, D2D1_DISPLACEMENTMAP_PROP_SCALE.0 as u32, 2.0 * lens.depth)?;
            set_u32(
                &displace,
                D2D1_DISPLACEMENTMAP_PROP_X_CHANNEL_SELECT.0 as u32,
                D2D1_CHANNEL_SELECTOR_R.0 as u32,
            )?;
            set_u32(
                &displace,
                D2D1_DISPLACEMENTMAP_PROP_Y_CHANNEL_SELECT.0 as u32,
                D2D1_CHANNEL_SELECTOR_G.0 as u32,
            )?;
            Ok(Self {
                device,
                d2d,
                surface,
                geometry,
                region,
                result,
                map,
                chain: vec![border, blur, vivid, displace],
                lens,
                drawn: 0,
                skipped: 0,
                settles: 0,
                echo: None,
                stale: false,
                copied: false,
                failures: 0,
                failed: false,
            })
        }
    }

    /// Keeps count of failures in a row and gives up after `GIVE_UP`.
    fn count<T>(&mut self, result: Result<T>) -> Option<T> {
        match result {
            Ok(v) => {
                self.failures = 0;
                Some(v)
            }
            Err(e) => {
                self.failures += 1;
                if self.failures >= GIVE_UP {
                    self.failed = true;
                    crate::log!("refraction: giving up after {GIVE_UP} failures ({e})");
                }
                None
            }
        }
    }

    /// Logs which step failed, for which glass.
    fn note(&self, step: &str, e: Error) -> Error {
        if self.failures > 2 {
            return e;
        }
        crate::log!(
            "refraction: {step} failed for the {:?} area ({e})",
            self.geometry.area_size()
        );
        e
    }

    /// Rebuilds the lens map for the current shape.
    fn update_map(&mut self) -> Result<()> {
        let (cw, ch) = self.geometry.copy_size();
        let px = lens_map(cw, ch, &self.geometry.in_copy(&self.lens));
        unsafe { self.map.CopyFromMemory(None, px.as_ptr().cast(), cw * 4) }
    }

    /// The glass on the monitor, to tell our own echo from real changes.
    fn glass_box(&self) -> RECT {
        let (x, y) = self.geometry.window;
        let s = self.lens.shape;
        RECT {
            left: x + s.left - 2,
            top: y + s.top - 2,
            right: x + s.right + 2,
            bottom: y + s.bottom + 2,
        }
    }

    /// What the frame changed: anything in the copy (which is then
    /// refreshed), anything that shows through the glass (the glass and
    /// the margin the blur and lens reach, which calls for drawing), and
    /// whether all of the latter lies inside the glass's own place. Every
    /// frame counts as changing everything when the system does not say.
    fn touches(&self, frame: &Direct3D11CaptureFrame) -> Touch {
        let Ok(regions) = frame.DirtyRegions() else {
            return Touch {
                copy: true,
                glass: true,
                inside: false,
            };
        };
        let b = &self.geometry.source;
        let g = self.glass_box();
        let pad = (3.0 * self.lens.blur + self.lens.depth).ceil() as i32 + 2;
        let zone = RECT {
            left: g.left - pad,
            top: g.top - pad,
            right: g.right + pad,
            bottom: g.bottom + pad,
        };
        let meets = |r: &windows::Graphics::RectInt32, b: (i32, i32, i32, i32)| {
            r.X < b.2 && r.X + r.Width > b.0 && r.Y < b.3 && r.Y + r.Height > b.1
        };
        let mut t = Touch {
            copy: false,
            glass: false,
            inside: true,
        };
        let trace = TRACE.with(|n| {
            let left = n.get();
            if left > 0 {
                n.set(left - 1);
            }
            left > 0
        });
        for r in regions {
            if trace {
                crate::log!(
                    "refraction trace: dirty ({}, {}) {}x{}, glass {:?}, echo {:?}",
                    r.X,
                    r.Y,
                    r.Width,
                    r.Height,
                    (g.left, g.top, g.right, g.bottom),
                    self.echo.map(|e| e == Echo::Frame)
                );
            }
            if !meets(
                &r,
                (b.left as i32, b.top as i32, b.right as i32, b.bottom as i32),
            ) {
                // Elsewhere on the screen (another glass redrawing too).
                continue;
            }
            t.copy = true;
            if !meets(&r, (zone.left, zone.top, zone.right, zone.bottom)) {
                continue;
            }
            t.glass = true;
            if r.X < g.left || r.Y < g.top || r.X + r.Width > g.right || r.Y + r.Height > g.bottom
            {
                t.inside = false;
            }
        }
        t
    }

    /// A new frame from the capture. Returns whether a redraw is owed once
    /// the screen settles.
    ///
    /// Redrawing the glass marks its own place as changed although it is
    /// left out of the capture, so each drawing brings one more frame (its
    /// echo), which alone would keep a 60 fps loop going. The frame after
    /// a drawing is therefore skipped when all its changes lie inside the
    /// glass; it is still copied, and if the drawing came from the screen
    /// changing, a redraw follows once the screen has been quiet a moment,
    /// in case a real change came with the echo. That redraw's own echo is
    /// skipped without owing another.
    fn on_frame(&mut self, frame: &Direct3D11CaptureFrame) -> Result<bool> {
        let Touch {
            copy,
            glass,
            inside,
        } = self.touches(frame);
        if self.copied && !copy {
            self.skipped += 1;
            return Ok(false);
        }
        unsafe {
            let texture: ID3D11Texture2D = frame
                .Surface()
                .and_then(|s| s.cast::<IDirect3DDxgiInterfaceAccess>())
                .and_then(|a| a.GetInterface())
                .map_err(|e| self.note("reading the frame", e))?;
            self.device.context.CopySubresourceRegion(
                &self.region,
                0,
                0,
                0,
                0,
                &texture,
                0,
                Some(&self.geometry.source),
            );
        }
        let first = !self.copied;
        self.copied = true;
        // A change only beside the glass: the copy is fresh for when the
        // glass grows over it, nothing to draw now.
        if !glass && !first {
            self.skipped += 1;
            return Ok(false);
        }
        match self.echo.take() {
            Some(Echo::Quiet) if inside => {
                self.skipped += 1;
                Ok(false)
            }
            Some(Echo::Frame) if inside => {
                self.skipped += 1;
                self.stale = true;
                Ok(true)
            }
            _ => self.draw(Echo::Frame).map(|_| false),
        }
    }

    /// Blur, color and lens from the copy into the surface, on the GPU.
    fn draw(&mut self, echo: Echo) -> Result<()> {
        unsafe {
            let last = self.chain.last().ok_or_else(|| Error::from(E_FAIL))?;
            self.d2d.SetTarget(&self.result);
            self.d2d.BeginDraw();
            self.d2d.Clear(None);
            self.d2d.DrawImage(
                &last.GetOutput()?,
                Some(&windows_numerics::Vector2 {
                    X: -self.geometry.offset.0,
                    Y: -self.geometry.offset.1,
                }),
                None,
                D2D1_INTERPOLATION_MODE_LINEAR,
                D2D1_COMPOSITE_MODE_SOURCE_COPY,
            );
            self.d2d
                .EndDraw(None, None)
                .map_err(|e| self.note("the effects", e))?;
            let device = self.device.clone();
            let _one_at_a_time = device.drawing.lock().map_err(|_| Error::from(E_FAIL))?;
            let mut offset = POINT::default();
            let target: ID2D1DeviceContext = self
                .surface
                .BeginDraw(None, &mut offset)
                .map_err(|e| self.note("opening the surface", e))?;
            target.SetTransform(&windows_numerics::Matrix3x2::identity());
            let (w, h) = self.geometry.area_size();
            let dest = D2D_RECT_F {
                left: offset.x as f32,
                top: offset.y as f32,
                right: (offset.x + w as i32) as f32,
                bottom: (offset.y + h as i32) as f32,
            };
            target.DrawBitmap(
                &self.result,
                Some(&dest),
                1.0,
                D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                None,
                None,
            );
            self.surface
                .EndDraw()
                .map_err(|e| self.note("closing the surface", e))?;
        }
        self.drawn += 1;
        self.stale = false;
        self.echo = Some(echo);
        Ok(())
    }
}

fn set_f32(effect: &ID2D1Effect, index: u32, value: f32) -> Result<()> {
    unsafe { effect.SetValue(index, D2D1_PROPERTY_TYPE_FLOAT, &value.to_le_bytes()) }
}

fn set_u32(effect: &ID2D1Effect, index: u32, value: u32) -> Result<()> {
    unsafe { effect.SetValue(index, D2D1_PROPERTY_TYPE_ENUM, &value.to_le_bytes()) }
}

/// Signed distance from `p` to a rounded rectangle (negative inside).
fn rounded_distance(px: f32, py: f32, shape: &RECT, radius: f32) -> f32 {
    let (cx, cy) = (
        (shape.left + shape.right) as f32 / 2.0,
        (shape.top + shape.bottom) as f32 / 2.0,
    );
    let (hw, hh) = (
        (shape.right - shape.left) as f32 / 2.0,
        (shape.bottom - shape.top) as f32 / 2.0,
    );
    let r = radius.min(hw).min(hh);
    let qx = (px - cx).abs() - (hw - r);
    let qy = (py - cy).abs() - (hh - r);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    outside + qx.max(qy).min(0.0) - r
}

/// A 5x4 color matrix (row vectors, as Direct2D takes it) that scales
/// saturation around luminance (Rec. 709 weights).
fn saturation_matrix(s: f32) -> [f32; 20] {
    let (r, g, b) = (0.2126 * (1.0 - s), 0.7152 * (1.0 - s), 0.0722 * (1.0 - s));
    [
        r + s, r, r, 0.0, //
        g, g + s, g, 0.0, //
        b, b, b + s, 0.0, //
        0.0, 0.0, 0.0, 1.0, //
        0.0, 0.0, 0.0, 0.0,
    ]
}

/// The lens map, BGRA: in the band along the glass's edge, each pixel
/// samples further out, along the edge's outward normal: at the rim it
/// shows what lies `depth` outside the glass, and the pull fades by the
/// square of the distance into the band. What lies around the glass is
/// thus squeezed into its edge, as with Apple's Liquid Glass. 128 means
/// "no shift".
pub fn lens_map(w: u32, h: u32, lens: &Lens) -> Vec<u8> {
    let mut px = vec![0u8; (w * h * 4) as usize];
    let d = |x: f32, y: f32| rounded_distance(x, y, &lens.shape, lens.radius);
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let dist = -d(fx, fy);
            let (mut r, mut g) = (128.0f32, 128.0f32);
            if dist > 0.0 && dist < lens.band {
                // Outward normal from the distance's gradient.
                let nx = d(fx + 1.0, fy) - d(fx - 1.0, fy);
                let ny = d(fx, fy + 1.0) - d(fx, fy - 1.0);
                let len = (nx * nx + ny * ny).sqrt().max(1e-3);
                let k = (1.0 - dist / lens.band).powi(2);
                // Sample outward: along the normal.
                r = 128.0 + 127.0 * k * nx / len;
                g = 128.0 + 127.0 * k * ny / len;
            }
            let i = ((y * w + x) * 4) as usize;
            px[i] = 0;
            px[i + 1] = g.round().clamp(0.0, 255.0) as u8;
            px[i + 2] = r.round().clamp(0.0, 255.0) as u8;
            px[i + 3] = 255;
        }
    }
    px
}

/// The light on the glass's edge, as a nine-grid source: premultiplied
/// white BGRA, `side` pixels square, the corners `inset` pixels.
/// After Apple's glass (2x screenshot): a rim 1.5 DIP wide, lit where the
/// edge faces the light (top left) or faces away from it (bottom right),
/// and inside it a glow that fades over 2 DIP at the top and 5 DIP at the
/// bottom, where the light passing through gathers; both kept faint, so
/// the glass has no outline on a dark desktop. `highlight` scales it.
pub fn edge_light(radius: f32, scale: f32, highlight: f32) -> (Vec<u8>, u32, u32) {
    let inset = radius.max(6.0 * scale).ceil() as u32 + 1;
    let side = 2 * inset + 2;
    let shape = RECT {
        left: 0,
        top: 0,
        right: side as i32,
        bottom: side as i32,
    };
    let strength = highlight / 0.5;
    let rim_w = (1.5 * scale).max(1.0);
    let (lx, ly) = (-0.8f32, -0.6f32);
    let mut px = vec![0u8; (side * side * 4) as usize];
    const N: usize = 4;
    for y in 0..side {
        for x in 0..side {
            let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
            let d = |x: f32, y: f32| rounded_distance(x, y, &shape, radius);
            let (nx, ny) = (d(cx + 0.5, cy) - d(cx - 0.5, cy), d(cx, cy + 0.5) - d(cx, cy - 0.5));
            let len = (nx * nx + ny * ny).sqrt().max(1e-3);
            let (nx, ny) = (nx / len, ny / len);
            let facing = nx * lx + ny * ly;
            // A uniform rim looks like a white outline on dark backgrounds.
            // Keep the glint on the arcs facing toward and away from the light.
            let rim_a = (0.04 + 0.32 * facing.powi(6)) * strength;
            let low = (ny + 1.0) / 2.0;
            let glow_a = (0.03 + 0.08 * low * low) * strength;
            let glow_w = (2.5 + 3.5 * low) * scale;
            let mut sum = 0.0;
            for sy in 0..N {
                for sx in 0..N {
                    let depth = -d(
                        x as f32 + (sx as f32 + 0.5) / N as f32,
                        y as f32 + (sy as f32 + 0.5) / N as f32,
                    );
                    if depth <= 0.0 {
                        continue;
                    }
                    let rim = if depth < rim_w { rim_a } else { 0.0 };
                    let glow = if depth < glow_w {
                        glow_a * (1.0 - depth / glow_w).powf(1.5)
                    } else {
                        0.0
                    };
                    sum += 1.0 - (1.0 - rim) * (1.0 - glow);
                }
            }
            let a = (sum / (N * N) as f32).clamp(0.0, 1.0);
            let v = (a * 255.0).round() as u8;
            let i = ((y * side + x) * 4) as usize;
            px[i..i + 4].copy_from_slice(&[v, v, v, v]);
        }
    }
    (px, side, inset)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lens() -> Lens {
        Lens {
            shape: RECT {
                left: 10,
                top: 10,
                right: 210,
                bottom: 70,
            },
            radius: 20.0,
            band: 12.0,
            depth: 10.0,
            blur: 2.0,
            saturation: 1.0,
        }
    }

    #[test]
    fn the_edge_looks_outward_and_the_middle_stays() {
        let l = lens();
        let px = lens_map(220, 80, &l);
        let at = |x: u32, y: u32| {
            let i = ((y * 220 + x) * 4) as usize;
            (px[i + 2], px[i + 1])
        };
        // Middle of the glass: no shift.
        assert_eq!(at(110, 40), (128, 128));
        // Just inside the top edge: samples from above (green down).
        let (r, g) = at(110, 11);
        assert!(g < 60 && r.abs_diff(128) <= 2, "{r} {g}");
        // Just inside the bottom edge: samples from below.
        let (_, g) = at(110, 68);
        assert!(g > 200, "{g}");
        // Just inside the left end: samples from the left.
        let (r, _) = at(11, 40);
        assert!(r < 60, "{r}");
        // Outside the glass: nothing.
        assert_eq!(at(2, 2), (128, 128));
    }

    #[test]
    fn the_rim_is_lit_and_the_middle_is_clear() {
        let (px, side, inset) = edge_light(27.0, 1.25, 0.5);
        let alpha = |x: u32, y: u32| px[((y * side + x) * 4 + 3) as usize];
        let mid = inset + 1;
        // Middle of the nine-grid: no light.
        assert_eq!(alpha(mid, mid), 0);
        // The straight top edge stays faint (no outline); the arc facing
        // the light, at the top left, glints.
        assert!(alpha(mid, 0) < 30, "{}", alpha(mid, 0));
        let r = 27.0f32;
        let (gx, gy) = ((r - 0.8 * r + 0.5) as u32, (r - 0.6 * r + 0.5) as u32);
        assert!(alpha(gx, gy) > alpha(mid, 0) * 2, "{} {}", alpha(gx, gy), alpha(mid, 0));
        // The bottom glow reaches further in than the top one.
        assert!(alpha(mid, side - 5) > alpha(mid, 4), "{} {}", alpha(mid, side - 5), alpha(mid, 4));
        // Outside the rounded corner: nothing.
        assert_eq!(alpha(0, 0), 0);
    }

    #[test]
    fn distance_is_negative_inside() {
        let l = lens();
        assert!(rounded_distance(110.0, 40.0, &l.shape, l.radius) < 0.0);
        assert!(rounded_distance(5.0, 5.0, &l.shape, l.radius) > 0.0);
        assert!(rounded_distance(110.0, 10.0, &l.shape, l.radius).abs() < 0.01);
    }
}
