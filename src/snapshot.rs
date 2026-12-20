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
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT,
};
use windows::Win32::Graphics::Dxgi::IDXGISurface;
use windows::Win32::Graphics::Gdi::{
    HMONITOR, MONITOR_DEFAULTTONEAREST, MonitorFromRect, MonitorFromWindow,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

const CLASS: PCWSTR = w!("TasklessSnapshot");
const OFF_SCREEN_MARGIN: i32 = 64;

unsafe extern "system" fn plain_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

/// Off-screen helper placement and HDR white level for a window capture.
///
/// On a system with HDR enabled, capturing a DWM thumbnail in 8-bit BGRA8
/// clips HDR windows at 80 nits (1.0 scRGB) instead of the display's SDR
/// white level, leaving previews overexposed. Placing the off-screen helper
/// nearest to an HDR display and capturing in FP16 puts every window—SDR and
/// HDR alike—onto that display's scRGB scale, where SDR white is `hdr_white`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CapturePlan {
    pub origin: POINT,
    pub hdr_white: Option<f32>,
}

impl CapturePlan {
    pub fn pixel_format(self) -> DirectXPixelFormat {
        if self.hdr_white.is_some() {
            DirectXPixelFormat::R16G16B16A16Float
        } else {
            DirectXPixelFormat::B8G8R8A8UIntNormalized
        }
    }
}

/// Resolves the monitor a window belongs to, using its restored placement
/// when minimized (minimized windows sit at (-32000, -32000)).
fn window_monitor(window: HWND) -> HMONITOR {
    unsafe {
        if IsIconic(window).as_bool() {
            let mut wp = WINDOWPLACEMENT {
                length: size_of::<WINDOWPLACEMENT>() as u32,
                ..Default::default()
            };
            if GetWindowPlacement(window, &mut wp).is_ok() {
                return MonitorFromRect(&wp.rcNormalPosition, MONITOR_DEFAULTTONEAREST);
            }
        }
        MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST)
    }
}

/// Chooses where to place the off-screen capture helper for `window` and
/// whether to capture in FP16 normalized by an HDR display's SDR white level.
pub fn capture_plan(window: HWND, size: SIZE) -> CapturePlan {
    let monitors = crate::win::monitors();
    let displays: Vec<(isize, RECT, Option<f32>)> = monitors
        .iter()
        .map(|m| (m.handle.0 as isize, m.rect, crate::hdr::sdr_white(&m.name)))
        .collect();
    let preferred = window_monitor(window).0 as isize;
    plan_for_displays(&displays, preferred, size)
}

fn rects_intersect(a: RECT, b: RECT) -> bool {
    a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top
}

fn dist2_point_to_rect(x: i64, y: i64, r: RECT) -> i64 {
    let dx = if x < r.left as i64 {
        r.left as i64 - x
    } else if x > r.right as i64 {
        x - r.right as i64
    } else {
        0
    };
    let dy = if y < r.top as i64 {
        r.top as i64 - y
    } else if y > r.bottom as i64 {
        y - r.bottom as i64
    } else {
        0
    };
    dx * dx + dy * dy
}

fn nearest_display(displays: &[(isize, RECT, Option<f32>)], rect: RECT) -> Option<usize> {
    let cx = (rect.left as i64 + rect.right as i64) / 2;
    let cy = (rect.top as i64 + rect.bottom as i64) / 2;
    displays
        .iter()
        .enumerate()
        .min_by_key(|(_, (_, r, _))| dist2_point_to_rect(cx, cy, *r))
        .map(|(i, _)| i)
}

fn plan_for_displays(
    displays: &[(isize, RECT, Option<f32>)],
    preferred_monitor: isize,
    size: SIZE,
) -> CapturePlan {
    let w = size.cx.max(1);
    let h = size.cy.max(1);
    let (vx_min, vy_min, vx_max, vy_max) = displays.iter().fold(
        (i32::MAX, i32::MAX, i32::MIN, i32::MIN),
        |(l, t, r, b), (_, m, _)| (l.min(m.left), t.min(m.top), r.max(m.right), b.max(m.bottom)),
    );
    let fallback_origin = if displays.is_empty() {
        POINT { x: OFF_SCREEN_MARGIN, y: 0 }
    } else {
        POINT { x: vx_max + OFF_SCREEN_MARGIN, y: vy_min }
    };
    let hdr_index = displays
        .iter()
        .position(|(id, _, white)| *id == preferred_monitor && white.is_some_and(|w| w > 0.0))
        .or_else(|| displays.iter().position(|(_, _, white)| white.is_some_and(|w| w > 0.0)));
    let Some(target_idx) = hdr_index else {
        return CapturePlan {
            origin: fallback_origin,
            hdr_white: None,
        };
    };
    let (_, tr, target_white) = displays[target_idx];
    let cx = tr.left + (tr.right - tr.left - w) / 2;
    let cy = tr.top + (tr.bottom - tr.top - h) / 2;
    let m = OFF_SCREEN_MARGIN;
    let candidates = [
        POINT { x: tr.right + m, y: tr.top },
        POINT { x: tr.right + m, y: cy },
        POINT { x: tr.left - w - m, y: tr.top },
        POINT { x: tr.left - w - m, y: cy },
        POINT { x: tr.left, y: tr.top - h - m },
        POINT { x: cx, y: tr.top - h - m },
        POINT { x: tr.left, y: tr.bottom + m },
        POINT { x: cx, y: tr.bottom + m },
        POINT { x: vx_max + m, y: cy },
        POINT { x: vx_min - w - m, y: cy },
        POINT { x: cx, y: vy_min - h - m },
        POINT { x: cx, y: vy_max + m },
    ];
    let clear = |p: POINT| {
        let r = RECT { left: p.x, top: p.y, right: p.x + w, bottom: p.y + h };
        !displays.iter().any(|(_, d, _)| rects_intersect(r, *d))
    };
    for p in candidates {
        let r = RECT { left: p.x, top: p.y, right: p.x + w, bottom: p.y + h };
        if clear(p) && nearest_display(displays, r) == Some(target_idx) {
            return CapturePlan {
                origin: p,
                hdr_white: target_white,
            };
        }
    }
    // If every side of the target display is flanked by other screens, stay
    // off-screen and match the SDR white level of whichever screen is nearest.
    let origin = candidates.into_iter().find(|&p| clear(p)).unwrap_or(fallback_origin);
    let r = RECT { left: origin.x, top: origin.y, right: origin.x + w, bottom: origin.y + h };
    let hdr_white = nearest_display(displays, r)
        .and_then(|i| displays[i].2)
        .filter(|&w| w > 0.0);
    CapturePlan { origin, hdr_white }
}

/// Draws a captured `IDXGISurface` (BGRA8 or FP16 scRGB) onto `ctx`.
///
/// When `hdr_white` is `Some(white)`, scales linear scRGB by `1 / white` and
/// converts scRGB -> sRGB so SDR and HDR windows match their displayed
/// brightness without clipping at 80 nits. `rim` leaves the outer pixels with
/// their captured alpha (rounded corners and window border); `0` paints the
/// whole frame over opaque black so GDI windows (alpha 0) keep their colors.
///
/// # Safety
/// Must be called between `BeginDraw` and `EndDraw` on a Direct2D context
/// created from the same D3D device as `captured`.
pub unsafe fn draw_captured(
    ctx: &ID2D1DeviceContext,
    captured: &IDXGISurface,
    size: SIZE,
    hdr_white: Option<f32>,
    rim: f32,
    radius: f32,
    interpolation: D2D1_INTERPOLATION_MODE,
) -> Result<()> {
    unsafe {
        if let Some(white) = hdr_white.filter(|&w| w > 0.0) {
            let old_controls = ctx.GetRenderingControls();
            ctx.SetRenderingControls(&D2D1_RENDERING_CONTROLS {
                bufferPrecision: D2D1_BUFFER_PRECISION_16BPC_FLOAT,
                ..old_controls
            });
            let drawn = draw_captured_fp16(ctx, captured, size, white, rim, radius, interpolation);
            ctx.SetRenderingControls(&old_controls);
            return drawn;
        }
        // Over opaque black: an app drawn with GDI comes with no alpha
        // (its colors are there, its alpha 0), and alone it was
        // see-through, lighter than it is. Not under the rim: the
        // border Windows draws is see-through, darker over black.
        let black = D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
        if rim <= 0.0 {
            ctx.Clear(Some(&black));
        } else {
            let (w, h) = (size.cx as f32, size.cy as f32);
            crate::gfx::fill_rounded(
                ctx,
                crate::gfx::rect(rim, rim, w - 2.0 * rim, h - 2.0 * rim),
                (radius - rim).max(0.0),
                crate::config::Color::rgba(0, 0, 0, 255),
            )?;
        }
        let bitmap = ctx.CreateBitmapFromDxgiSurface(
            captured,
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
        ctx.DrawBitmap(&bitmap, None, 1.0, interpolation, None, None);
        Ok(())
    }
}

unsafe fn draw_captured_fp16(
    ctx: &ID2D1DeviceContext,
    captured: &IDXGISurface,
    size: SIZE,
    white: f32,
    rim: f32,
    radius: f32,
    interpolation: D2D1_INTERPOLATION_MODE,
) -> Result<()> {
    unsafe {
        let bitmap = ctx.CreateBitmapFromDxgiSurface(
            captured,
            Some(&D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_R16G16B16A16_FLOAT,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                colorContext: std::mem::ManuallyDrop::new(None),
            }),
        )?;
        let src_cc = ctx.CreateColorContext(D2D1_COLOR_SPACE_SCRGB, None)?;
        let dst_cc = ctx.CreateColorContext(D2D1_COLOR_SPACE_SRGB, None)?;
        let make_effect = |force_opaque: bool| -> Result<ID2D1Effect> {
            let scale = ctx.CreateEffect(&CLSID_D2D1ColorMatrix)?;
            scale.SetInput(0, &bitmap.cast::<ID2D1Image>()?, true);
            let s = 1.0f32 / white;
            let m: [f32; 20] = if force_opaque {
                [
                    s, 0.0, 0.0, 0.0,
                    0.0, s, 0.0, 0.0,
                    0.0, 0.0, s, 0.0,
                    0.0, 0.0, 0.0, 0.0,
                    0.0, 0.0, 0.0, 1.0,
                ]
            } else {
                [
                    s, 0.0, 0.0, 0.0,
                    0.0, s, 0.0, 0.0,
                    0.0, 0.0, s, 0.0,
                    0.0, 0.0, 0.0, 1.0,
                    0.0, 0.0, 0.0, 0.0,
                ]
            };
            scale.SetValue(
                D2D1_COLORMATRIX_PROP_COLOR_MATRIX.0 as u32,
                D2D1_PROPERTY_TYPE_MATRIX_5X4,
                std::slice::from_raw_parts(m.as_ptr().cast::<u8>(), 80),
            )?;
            // STRAIGHT multiplies the raw premultiplied channels without
            // unpremultiplying, so GDI pixels (alpha 0) keep their RGB.
            let cm_am = D2D1_COLORMATRIX_ALPHA_MODE_STRAIGHT.0 as u32;
            scale.SetValue(
                D2D1_COLORMATRIX_PROP_ALPHA_MODE.0 as u32,
                D2D1_PROPERTY_TYPE_ENUM,
                &cm_am.to_ne_bytes(),
            )?;
            let clamp_false = 0u32;
            scale.SetValue(
                D2D1_COLORMATRIX_PROP_CLAMP_OUTPUT.0 as u32,
                D2D1_PROPERTY_TYPE_BOOL,
                &clamp_false.to_ne_bytes(),
            )?;

            let cm = ctx.CreateEffect(&CLSID_D2D1ColorManagement)?;
            cm.SetInput(0, &scale.GetOutput()?, true);
            let sp = src_cc.as_raw();
            let dp = dst_cc.as_raw();
            cm.SetValue(
                D2D1_COLORMANAGEMENT_PROP_SOURCE_COLOR_CONTEXT.0 as u32,
                D2D1_PROPERTY_TYPE_COLOR_CONTEXT,
                std::slice::from_raw_parts(
                    &sp as *const _ as *const u8,
                    size_of::<*mut std::ffi::c_void>(),
                ),
            )?;
            cm.SetValue(
                D2D1_COLORMANAGEMENT_PROP_DESTINATION_COLOR_CONTEXT.0 as u32,
                D2D1_PROPERTY_TYPE_COLOR_CONTEXT,
                std::slice::from_raw_parts(
                    &dp as *const _ as *const u8,
                    size_of::<*mut std::ffi::c_void>(),
                ),
            )?;
            let cmm_am = D2D1_COLORMANAGEMENT_ALPHA_MODE_PREMULTIPLIED.0 as u32;
            cm.SetValue(
                D2D1_COLORMANAGEMENT_PROP_ALPHA_MODE.0 as u32,
                D2D1_PROPERTY_TYPE_ENUM,
                &cmm_am.to_ne_bytes(),
            )?;
            Ok(cm)
        };

        if rim <= 0.0 {
            let black = D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
            ctx.Clear(Some(&black));
            let effect = make_effect(true)?;
            ctx.DrawImage(
                &effect.GetOutput()?,
                None,
                None,
                interpolation,
                D2D1_COMPOSITE_MODE_SOURCE_OVER,
            );
        } else {
            let rim_effect = make_effect(false)?;
            ctx.DrawImage(
                &rim_effect.GetOutput()?,
                None,
                None,
                interpolation,
                D2D1_COMPOSITE_MODE_SOURCE_OVER,
            );
            let (w, h) = (size.cx as f32, size.cy as f32);
            let inner_r = (radius - rim).max(0.0);
            let factory: ID2D1Factory = ctx.GetFactory()?;
            let geom = factory.CreateRoundedRectangleGeometry(&D2D1_ROUNDED_RECT {
                rect: crate::gfx::rect(
                    rim,
                    rim,
                    (w - 2.0 * rim).max(0.0),
                    (h - 2.0 * rim).max(0.0),
                ),
                radiusX: inner_r,
                radiusY: inner_r,
            })?;
            let mask: ID2D1Geometry = geom.cast()?;
            let mut params = D2D1_LAYER_PARAMETERS1 {
                contentBounds: D2D_RECT_F {
                    left: rim,
                    top: rim,
                    right: (w - rim).max(rim),
                    bottom: (h - rim).max(rim),
                },
                geometricMask: std::mem::ManuallyDrop::new(Some(mask)),
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                maskTransform: windows_numerics::Matrix3x2::identity(),
                opacity: 1.0,
                opacityBrush: std::mem::ManuallyDrop::new(None),
                layerOptions: D2D1_LAYER_OPTIONS1_NONE,
            };
            let inner_effect = make_effect(true)?;
            ctx.PushLayer(&params, None);
            ctx.DrawImage(
                &inner_effect.GetOutput()?,
                None,
                None,
                interpolation,
                D2D1_COMPOSITE_MODE_SOURCE_OVER,
            );
            ctx.PopLayer();
            std::mem::ManuallyDrop::drop(&mut params.geometricMask);
        }
        Ok(())
    }
}

pub struct Snapshot {
    helper: HWND,
    thumb: isize,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    hdr_white: Option<f32>,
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
        let plan = capture_plan(window, size);
        // Off every screen, nearest to the chosen display: shown (a capture
        // needs it), seen by no one.
        let helper = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP,
                CLASS,
                w!("Taskless snapshot"),
                WS_POPUP,
                plan.origin.x,
                plan.origin.y,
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
                plan.pixel_format(),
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
                hdr_white: plan.hdr_white,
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
            draw_captured(
                ctx,
                &captured,
                self.size,
                self.hdr_white,
                rim,
                radius,
                D2D1_INTERPOLATION_MODE_LINEAR,
            )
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

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(l: i32, t: i32, r: i32, b: i32) -> RECT {
        RECT { left: l, top: t, right: r, bottom: b }
    }

    fn helper_rect(p: POINT, s: SIZE) -> RECT {
        rect(p.x, p.y, p.x + s.cx, p.y + s.cy)
    }

    #[test]
    fn sdr_only_stays_bgra8() {
        let displays = [
            (1, rect(0, 0, 2560, 1440), None),
            (2, rect(-1920, 270, 0, 1350), None),
        ];
        let plan = plan_for_displays(&displays, 1, SIZE { cx: 640, cy: 360 });
        assert_eq!(plan.hdr_white, None);
        assert_eq!(plan.pixel_format(), DirectXPixelFormat::B8G8R8A8UIntNormalized);
        let hr = helper_rect(plan.origin, SIZE { cx: 640, cy: 360 });
        assert!(displays.iter().all(|(_, d, _)| !rects_intersect(hr, *d)));
    }

    #[test]
    fn hdr_right_places_helper_near_hdr_display() {
        let displays = [
            (1, rect(0, 0, 2560, 1440), Some(6.0)),
            (2, rect(-1920, 270, 0, 1350), None),
        ];
        let size = SIZE { cx: 1178, cy: 663 };
        for preferred in [1, 2] {
            let plan = plan_for_displays(&displays, preferred, size);
            assert_eq!(plan.hdr_white, Some(6.0));
            assert_eq!(plan.pixel_format(), DirectXPixelFormat::R16G16B16A16Float);
            let hr = helper_rect(plan.origin, size);
            assert!(displays.iter().all(|(_, d, _)| !rects_intersect(hr, *d)));
            assert_eq!(nearest_display(&displays, hr), Some(0));
        }
    }

    #[test]
    fn hdr_left_places_helper_off_left_of_hdr_display() {
        let displays = [
            (1, rect(0, 0, 1920, 1080), None),
            (2, rect(-2560, 0, 0, 1440), Some(4.0)),
        ];
        let size = SIZE { cx: 1178, cy: 663 };
        let plan = plan_for_displays(&displays, 2, size);
        assert_eq!(plan.hdr_white, Some(4.0));
        let hr = helper_rect(plan.origin, size);
        assert!(displays.iter().all(|(_, d, _)| !rects_intersect(hr, *d)));
        assert_eq!(nearest_display(&displays, hr), Some(1));
    }

    #[test]
    fn dual_hdr_picks_window_display_white_level() {
        let displays = [
            (1, rect(0, 0, 2560, 1440), Some(6.0)),
            (2, rect(2560, 0, 4480, 1080), Some(3.0)),
        ];
        let size = SIZE { cx: 640, cy: 360 };
        let p1 = plan_for_displays(&displays, 1, size);
        assert_eq!(p1.hdr_white, Some(6.0));
        let hr1 = helper_rect(p1.origin, size);
        assert!(displays.iter().all(|(_, d, _)| !rects_intersect(hr1, *d)));
        assert_eq!(nearest_display(&displays, hr1), Some(0));

        let p2 = plan_for_displays(&displays, 2, size);
        assert_eq!(p2.hdr_white, Some(3.0));
        let hr2 = helper_rect(p2.origin, size);
        assert!(displays.iter().all(|(_, d, _)| !rects_intersect(hr2, *d)));
        assert_eq!(nearest_display(&displays, hr2), Some(1));
    }

    #[test]
    fn stacked_monitors_clear_both_and_match_target() {
        let displays = [
            (1, rect(0, 0, 2560, 1440), None),
            (2, rect(0, 1440, 2560, 2880), Some(5.0)),
        ];
        let size = SIZE { cx: 2560, cy: 1402 };
        let plan = plan_for_displays(&displays, 2, size);
        assert_eq!(plan.hdr_white, Some(5.0));
        let hr = helper_rect(plan.origin, size);
        assert!(displays.iter().all(|(_, d, _)| !rects_intersect(hr, *d)));
        assert_eq!(nearest_display(&displays, hr), Some(1));
    }

    fn f32_to_f16(v: f32) -> u16 {
        let bits = v.to_bits();
        let sign = ((bits >> 16) & 0x8000) as u16;
        let exp = ((bits >> 23) & 0xff) as i32 - 127 + 15;
        let mant = (bits >> 13) & 0x3ff;
        if exp <= 0 {
            sign
        } else if exp >= 31 {
            sign | 0x7c00
        } else {
            sign | ((exp as u16) << 10) | (mant as u16)
        }
    }

    #[test]
    fn fp16_capture_scales_by_sdr_white_and_preserves_gdi_and_rim() {
        use windows::Win32::Graphics::Direct3D::*;
        use windows::Win32::Graphics::Direct3D11::*;
        use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
        use windows::Win32::Graphics::Dxgi::*;
        unsafe {
            let mut d3d = None;
            let mut ctx3d = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_WARP,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut d3d),
                None,
                Some(&mut ctx3d),
            )
            .expect("warp d3d11");
            let (d3d, ctx3d) = (d3d.unwrap(), ctx3d.unwrap());
            let dxgi: IDXGIDevice = d3d.cast().unwrap();
            let f: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).unwrap();
            let d2d = f.CreateDevice(&dxgi).unwrap();

            let render = |px: [f32; 4], white: f32, rim: f32| -> (u8, u8, u8, u8) {
                let (w, h) = (8u32, 8u32);
                let data = [px.map(f32_to_f16); 64];
                let mut src_tex = None;
                d3d.CreateTexture2D(
                    &D3D11_TEXTURE2D_DESC {
                        Width: w,
                        Height: h,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
                        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                        Usage: D3D11_USAGE_DEFAULT,
                        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                        ..Default::default()
                    },
                    Some(&D3D11_SUBRESOURCE_DATA {
                        pSysMem: data.as_ptr().cast(),
                        SysMemPitch: w * 8,
                        SysMemSlicePitch: 0,
                    }),
                    Some(&mut src_tex),
                )
                .unwrap();
                let src_tex = src_tex.unwrap();
                let mut out_tex = None;
                d3d.CreateTexture2D(
                    &D3D11_TEXTURE2D_DESC {
                        Width: w,
                        Height: h,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                        Usage: D3D11_USAGE_DEFAULT,
                        BindFlags: (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32,
                        ..Default::default()
                    },
                    None,
                    Some(&mut out_tex),
                )
                .unwrap();
                let out_tex = out_tex.unwrap();
                let dc = d2d.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE).unwrap();
                let target = dc
                    .CreateBitmapFromDxgiSurface(
                        &out_tex.cast::<IDXGISurface>().unwrap(),
                        Some(&D2D1_BITMAP_PROPERTIES1 {
                            pixelFormat: D2D1_PIXEL_FORMAT {
                                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                            },
                            dpiX: 96.0,
                            dpiY: 96.0,
                            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET
                                | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                            colorContext: std::mem::ManuallyDrop::new(None),
                        }),
                    )
                    .unwrap();
                dc.SetTarget(&target);
                let before = dc.GetRenderingControls();
                dc.BeginDraw();
                dc.Clear(Some(&D2D1_COLOR_F::default()));
                draw_captured(
                    &dc,
                    &src_tex.cast::<IDXGISurface>().unwrap(),
                    SIZE { cx: w as i32, cy: h as i32 },
                    Some(white),
                    rim,
                    0.0,
                    D2D1_INTERPOLATION_MODE_LINEAR,
                )
                .unwrap();
                dc.EndDraw(None, None).unwrap();
                assert_eq!(dc.GetRenderingControls(), before);

                let mut staging = None;
                d3d.CreateTexture2D(
                    &D3D11_TEXTURE2D_DESC {
                        Width: w,
                        Height: h,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                        Usage: D3D11_USAGE_STAGING,
                        BindFlags: 0,
                        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                        MiscFlags: 0,
                    },
                    None,
                    Some(&mut staging),
                )
                .unwrap();
                let staging = staging.unwrap();
                ctx3d.CopyResource(&staging, &out_tex);
                let mut map = D3D11_MAPPED_SUBRESOURCE::default();
                ctx3d.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map)).unwrap();
                // Sample (0, 0) for rim check when rim > 0, else interior (4, 4).
                let (sx, sy) = if rim > 0.0 { (0usize, 0usize) } else { (4, 4) };
                let row = (map.pData as *const u8).add(sy * map.RowPitch as usize);
                let res = (
                    *row.add(sx * 4 + 2),
                    *row.add(sx * 4 + 1),
                    *row.add(sx * 4),
                    *row.add(sx * 4 + 3),
                );
                ctx3d.Unmap(&staging, 0);
                res
            };

            // 120/60/24 nits on 480-nit SDR white (6x) -> linear (0.25, 0.125, 0.05) -> sRGB (137, 99, 63).
            assert_eq!(render([1.5, 0.75, 0.3, 1.0], 6.0, 0.0), (137, 99, 63, 255));
            // GDI window (alpha 0) keeps its colors over opaque black.
            assert_eq!(render([1.5, 0.75, 0.3, 0.0], 6.0, 0.0), (137, 99, 63, 255));
            // Out-of-gamut BT.2020 red with negative scRGB green/blue clamps cleanly.
            assert_eq!(render([13.4, -0.8, -0.3, 1.0], 6.0, 0.0), (255, 0, 0, 255));
            // Translucent outer 1-px window border keeps its alpha on the rim.
            assert_eq!(render([3.0, 3.0, 3.0, 0.5], 6.0, 1.0), (128, 128, 128, 128));
        }
    }
}
