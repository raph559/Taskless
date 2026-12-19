//! One still frame of a window, at a chosen size, for the compositor: its
//! DWM thumbnail is shown in a helper window off the screens, and that
//! window is captured once (Windows.Graphics.Capture), as the genie does
//! (src/fly.rs). Works for minimized windows too (their thumbnail is their
//! last frame). The dock's window previews use it (src/peek.rs).

use crate::gfx::Gfx;
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::*;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::UI::Composition::CompositionDrawingSurface;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::IDXGISurface;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

const CLASS: PCWSTR = w!("TasklessSnapshot");

unsafe extern "system" fn plain_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

pub struct Snapshot {
    helper: HWND,
    thumb: isize,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    pub size: SIZE,
}

impl Snapshot {
    /// Starts taking `window` drawn at `size` pixels. `message` is posted
    /// to `notify` with `id` once the frame is there (`surface` then).
    pub fn start(
        gfx: &Gfx,
        window: HWND,
        size: SIZE,
        notify: HWND,
        message: u32,
        id: usize,
    ) -> Result<Self> {
        static REGISTERED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
        let instance = unsafe { GetModuleHandleW(None)? };
        REGISTERED.get_or_init(|| unsafe {
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(plain_proc),
                hInstance: instance.into(),
                lpszClassName: CLASS,
                ..Default::default()
            });
        });
        let (vx, vy, vw) = unsafe {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
            )
        };
        // Off every screen, to the right: shown (a capture needs it), seen
        // by no one.
        let helper = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP,
                CLASS,
                w!("Taskless snapshot"),
                WS_POPUP,
                vx + vw + 64,
                vy,
                size.cx,
                size.cy,
                None,
                None,
                Some(instance.into()),
                None,
            )?
        };
        let thumb = match unsafe { DwmRegisterThumbnail(helper, window) } {
            Ok(t) => t,
            Err(e) => {
                unsafe {
                    let _ = DestroyWindow(helper);
                }
                return Err(e);
            }
        };
        let started = (|| -> Result<(Direct3D11CaptureFramePool, GraphicsCaptureSession)> {
            let props = DWM_THUMBNAIL_PROPERTIES {
                dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY,
                rcDestination: RECT {
                    left: 0,
                    top: 0,
                    right: size.cx,
                    bottom: size.cy,
                },
                opacity: 255,
                fVisible: TRUE,
                ..Default::default()
            };
            unsafe {
                DwmUpdateThumbnailProperties(thumb, &props)?;
                let _ = ShowWindow(helper, SW_SHOWNOACTIVATE);
            }
            let item = unsafe {
                factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?
                    .CreateForWindow::<GraphicsCaptureItem>(helper)?
            };
            let pool = Direct3D11CaptureFramePool::Create(
                &gfx.rt,
                DirectXPixelFormat::B8G8R8A8UIntNormalized,
                1,
                item.Size()?,
            )?;
            let session = pool.CreateCaptureSession(&item)?;
            let _ = session.SetIsBorderRequired(false);
            let _ = session.SetIsCursorCaptureEnabled(false);
            let notify = notify.0 as isize;
            pool.FrameArrived(&TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new(
                move |_, _| {
                    unsafe {
                        let _ = PostMessageW(Some(HWND(notify as _)), message, WPARAM(id), LPARAM(0));
                    }
                    Ok(())
                },
            ))?;
            session.StartCapture()?;
            Ok((pool, session))
        })();
        match started {
            Ok((pool, session)) => Ok(Self {
                helper,
                thumb,
                pool,
                session,
                size,
            }),
            Err(e) => {
                unsafe {
                    let _ = DwmUnregisterThumbnail(thumb);
                    let _ = DestroyWindow(helper);
                }
                Err(e)
            }
        }
    }

    /// The frame, copied into a surface the compositor can show, once it
    /// has come (None before). `rim`: the outer pixels left as they come,
    /// with their own transparency (a window's border, its rounded corners
    /// of `radius`); 0: all over black.
    #[track_caller]
    pub fn surface(
        &self,
        gfx: &Gfx,
        rim: f32,
        radius: f32,
    ) -> Result<Option<CompositionDrawingSurface>> {
        let Ok(frame) = self.pool.TryGetNextFrame() else {
            return Ok(None);
        };
        let surface = gfx.surface(self.size.cx as f32, self.size.cy as f32)?;
        let captured: IDXGISurface = unsafe {
            frame
                .Surface()?
                .cast::<IDirect3DDxgiInterfaceAccess>()?
                .GetInterface()?
        };
        gfx.draw(&surface, 1.0, |ctx| unsafe {
            // Over opaque black: an app drawn with GDI comes with no alpha
            // (its colors are there, its alpha 0), and alone it was
            // see-through, lighter than it is. Not under the rim: the
            // border Windows draws is see-through, darker over black.
            let black = D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 1.0,
            };
            if rim <= 0.0 {
                ctx.Clear(Some(&black));
            } else {
                let (w, h) = (self.size.cx as f32, self.size.cy as f32);
                crate::gfx::fill_rounded(
                    ctx,
                    crate::gfx::rect(rim, rim, w - 2.0 * rim, h - 2.0 * rim),
                    (radius - rim).max(0.0),
                    crate::config::Color::rgba(0, 0, 0, 255),
                )?;
            }
            let bitmap = ctx.CreateBitmapFromDxgiSurface(
                &captured,
                Some(&D2D1_BITMAP_PROPERTIES1 {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                    bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                    colorContext: std::mem::ManuallyDrop::new(None),
                }),
            )?;
            ctx.DrawBitmap(&bitmap, None, 1.0, D2D1_INTERPOLATION_MODE_LINEAR, None, None);
            Ok(())
        })?;
        let _ = frame.Close();
        Ok(Some(surface))
    }
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
        unsafe {
            let _ = DwmUnregisterThumbnail(self.thumb);
            let _ = DestroyWindow(self.helper);
        }
    }
}
