//! Rendering: Windows.UI.Composition for the visual tree and animations,
//! Direct2D/DirectWrite for the pixels inside it.
//!
//! The compositor (DWM) owns the frame clock. Taskless only draws into a
//! surface when its content changes; movement, scaling and fades are
//! composition properties and animations that cost no CPU in this process.

use crate::config::Color;
use windows::Foundation::Size;
use windows::Graphics::DirectX::{DirectXAlphaMode, DirectXPixelFormat};
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::WinRT::Composition::*;
use windows::core::*;
use windows_numerics::{Matrix3x2, Vector2, Vector3};

pub fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

pub fn v3(x: f32, y: f32) -> Vector3 {
    Vector3 { X: x, Y: y, Z: 0.0 }
}

pub fn ui_color(c: Color) -> windows::UI::Color {
    windows::UI::Color {
        A: c.a,
        R: c.r,
        G: c.g,
        B: c.b,
    }
}

pub fn d2d_color(c: Color) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: c.r as f32 / 255.0,
        g: c.g as f32 / 255.0,
        b: c.b as f32 / 255.0,
        a: c.a as f32 / 255.0,
    }
}

pub fn rect(x: f32, y: f32, w: f32, h: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}

/// How much longer animations take than written (the inverse of the
/// compositor's playback rate), as f32 bits.
static TIME_FACTOR: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x3f80_0000);

/// A wait (ms) that must last as long as an animation of `ms` does at the
/// animation speed in effect: the compositor plays every animation at
/// that speed, timers do not.
pub fn anim_ms(ms: u64) -> u32 {
    let factor = f32::from_bits(TIME_FACTOR.load(std::sync::atomic::Ordering::Relaxed));
    (ms as f32 * factor).round().max(1.0) as u32
}

/// An animation's delay or length that lasts `real` whatever the
/// animation speed (the compositor plays it `1 / factor` times faster).
pub fn unscaled(real: std::time::Duration) -> std::time::Duration {
    let factor = f32::from_bits(TIME_FACTOR.load(std::sync::atomic::Ordering::Relaxed));
    if factor > 0.0 { real.div_f32(factor) } else { real }
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

pub struct Gfx {
    pub compositor: Compositor,
    pub device: CompositionGraphicsDevice,
    /// The same Direct3D device for WinRT (screen captures land on it).
    pub rt: windows::Graphics::DirectX::Direct3D11::IDirect3DDevice,
    /// Context used only to create device resources such as bitmaps.
    pub resources: ID2D1DeviceContext,
    pub dwrite: IDWriteFactory,
}

impl Gfx {
    /// `gpu` draws surfaces with the graphics card's driver; otherwise they
    /// are drawn by WARP on the CPU. Either way DWM composes, blurs and
    /// animates on the GPU. WARP avoids loading the GPU driver into the
    /// process, which on NVIDIA halves memory and spawns far fewer threads;
    /// the few small surfaces Taskless draws cost almost nothing on the CPU.
    pub fn new(gpu: bool) -> Result<Self> {
        unsafe {
            let mut d3d = None;
            let driver = if gpu {
                D3D_DRIVER_TYPE_HARDWARE
            } else {
                D3D_DRIVER_TYPE_WARP
            };
            let mut result = D3D11CreateDevice(
                None,
                driver,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut d3d),
                None,
                None,
            );
            if result.is_err() {
                // No usable GPU (remote session, broken driver): use WARP.
                result = D3D11CreateDevice(
                    None,
                    D3D_DRIVER_TYPE_WARP,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut d3d),
                    None,
                    None,
                );
            }
            result?;
            let d3d = d3d.ok_or_else(|| Error::from(E_FAIL))?;
            // Captures use it from their own threads too. (Returns the
            // previous setting, not a success flag.)
            let _ = d3d
                .cast::<ID3D11Multithread>()?
                .SetMultithreadProtected(true);
            let dxgi: IDXGIDevice = d3d.cast()?;
            let rt = windows::Win32::System::WinRT::Direct3D11::CreateDirect3D11DeviceFromDXGIDevice(
                &dxgi,
            )?
            .cast()?;
            let factory: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let d2d = factory.CreateDevice(&dxgi)?;
            let resources = d2d.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            let compositor = Compositor::new()?;
            let device = compositor
                .cast::<ICompositorInterop>()?
                .CreateGraphicsDevice(&d2d)?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            Ok(Self {
                compositor,
                device,
                rt,
                resources,
                dwrite,
            })
        }
    }

    /// Hooks a window up to the compositor. The window must have been created
    /// with `WS_EX_NOREDIRECTIONBITMAP`.
    pub fn target(&self, hwnd: HWND) -> Result<(DesktopWindowTarget, ContainerVisual)> {
        unsafe {
            let on: BOOL = TRUE;
            // Lets this Win32 window sample the desktop behind it.
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_HOSTBACKDROPBRUSH,
                &on as *const _ as _,
                size_of::<BOOL>() as u32,
            );
            let interop: ICompositorDesktopInterop = self.compositor.cast()?;
            let target = interop.CreateDesktopWindowTarget(hwnd, false)?;
            let root = self.compositor.CreateContainerVisual()?;
            root.SetRelativeSizeAdjustment(v2(1.0, 1.0))?;
            target.SetRoot(&root)?;
            Ok((target, root))
        }
    }

    #[track_caller]
    pub fn surface(&self, w: f32, h: f32) -> Result<CompositionDrawingSurface> {
        note_big("surface", w.max(1.0).ceil() as u32, h.max(1.0).ceil() as u32);
        self.device.CreateDrawingSurface(
            Size {
                Width: w.max(1.0).ceil(),
                Height: h.max(1.0).ceil(),
            },
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            DirectXAlphaMode::Premultiplied,
        )
    }

    /// Clears `surface` and calls `paint` with a context whose units are DIPs
    /// (one unit = `scale` pixels).
    pub fn draw(
        &self,
        surface: &CompositionDrawingSurface,
        scale: f32,
        paint: impl FnOnce(&ID2D1DeviceContext) -> Result<()>,
    ) -> Result<()> {
        unsafe {
            let interop: ICompositionDrawingSurfaceInterop = surface.cast()?;
            let mut offset = POINT::default();
            let ctx: ID2D1DeviceContext = interop.BeginDraw(None, &mut offset)?;
            ctx.SetTransform(&Matrix3x2 {
                M11: scale,
                M12: 0.0,
                M21: 0.0,
                M22: scale,
                M31: offset.x as f32,
                M32: offset.y as f32,
            });
            ctx.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            ctx.Clear(Some(&D2D1_COLOR_F::default()));
            let painted = paint(&ctx);
            let ended = interop.EndDraw();
            painted.and(ended)
        }
    }

    /// A sprite showing `surface`, sized to it.
    pub fn sprite(&self, surface: &CompositionDrawingSurface) -> Result<SpriteVisual> {
        let sprite = self.compositor.CreateSpriteVisual()?;
        let brush = self.compositor.CreateSurfaceBrushWithSurface(surface)?;
        sprite.SetBrush(&brush)?;
        let size = surface.Size()?;
        sprite.SetSize(v2(size.Width, size.Height))?;
        Ok(sprite)
    }

    pub fn text_format(
        &self,
        family: &str,
        size: f32,
        weight: DWRITE_FONT_WEIGHT,
    ) -> Result<IDWriteTextFormat> {
        unsafe {
            let format = self.dwrite.CreateTextFormat(
                &HSTRING::from(family),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!(""),
            )?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            Ok(format)
        }
    }

    pub fn layout(&self, text: &str, format: &IDWriteTextFormat, height: f32) -> Result<TextBlock> {
        unsafe {
            let layout = self
                .dwrite
                .CreateTextLayout(&wide(text), format, 10_000.0, height)?;
            let mut m = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut m)?;
            Ok(TextBlock {
                layout,
                width: m.widthIncludingTrailingWhitespace.ceil(),
            })
        }
    }

    /// A Direct2D bitmap from premultiplied BGRA pixels.
    #[track_caller]
    pub fn bitmap_bgra(&self, px: &[u8], width: u32, height: u32) -> Result<ID2D1Bitmap1> {
        note_big("bitmap", width, height);
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
            colorContext: std::mem::ManuallyDrop::new(None),
        };
        unsafe {
            self.resources.CreateBitmap(
                D2D_SIZE_U { width, height },
                Some(px.as_ptr().cast()),
                width * 4,
                &props,
            )
        }
    }

    /// Easing used by every Taskless transition: a soft ease-out.
    pub fn ease(&self) -> Result<CubicBezierEasingFunction> {
        self.compositor
            .CreateCubicBezierEasingFunction(v2(0.2, 0.8), v2(0.2, 1.0))
    }

    /// Makes future changes of `properties` ("Offset", "Size", ...) animate
    /// over `ms` instead of jumping.
    /// Sets how fast every animation plays (2 = twice as fast, 0 = at
    /// once), for the whole compositor.
    /// Returns the rate in effect.
    pub fn set_animation_speed(&self, speed: f32) -> Result<f32> {
        let (min, max) = (
            Compositor::MinGlobalPlaybackRate()?,
            Compositor::MaxGlobalPlaybackRate()?,
        );
        let rate = if speed > 0.0 { speed.clamp(min, max) } else { max };
        self.compositor.SetGlobalPlaybackRate(rate)?;
        TIME_FACTOR.store((1.0 / rate).to_bits(), std::sync::atomic::Ordering::Relaxed);
        crate::log!("animations: speed {speed}, compositor playback rate {rate}");
        Ok(rate)
    }

    pub fn implicit(&self, visual: &Visual, properties: &[&str], ms: i64) -> Result<()> {
        let c = &self.compositor;
        let collection = c.CreateImplicitAnimationCollection()?;
        let ease = self.ease()?;
        let duration = windows::Foundation::TimeSpan {
            Duration: ms * 10_000,
        };
        for p in properties {
            let target = HSTRING::from(*p);
            // Size is a Vector2, Offset/Scale are Vector3; Opacity and the
            // rotation's angle are scalars (a Vector3 animation of the angle
            // made setting it fail: the tray arrow never turned, the Control
            // Center did not open).
            let anim: KeyFrameAnimation = match *p {
                "Size" => c.CreateVector2KeyFrameAnimation()?.cast()?,
                "Opacity" | "RotationAngleInDegrees" | "RotationAngle" => c.CreateScalarKeyFrameAnimation()?.cast()?,
                _ => c.CreateVector3KeyFrameAnimation()?.cast()?,
            };
            anim.SetTarget(&target)?;
            anim.InsertExpressionKeyFrameWithEasingFunction(1.0, h!("this.FinalValue"), &ease)?;
            anim.SetDuration(duration)?;
            collection.Insert(&target, &anim)?;
        }
        visual.SetImplicitAnimations(&collection)?;
        Ok(())
    }

    /// Binds `object.property` to `expression`, where "frame" refers to `frame`.
    pub fn bind(
        &self,
        object: &CompositionObject,
        property: &str,
        expression: &str,
        frame: &Visual,
    ) -> Result<()> {
        let anim = self
            .compositor
            .CreateExpressionAnimationWithExpression(&HSTRING::from(expression))?;
        anim.SetReferenceParameter(h!("frame"), frame)?;
        object.StartAnimation(&HSTRING::from(property), &anim)
    }
}

pub struct TextBlock {
    pub layout: IDWriteTextLayout,
    pub width: f32,
}

impl TextBlock {
    /// Horizontal ink bounds in DIPs. Exclude the icon font's side
    /// bearings when centering glyphs in the bar's capsules.
    pub fn ink(&self) -> (f32, f32) {
        unsafe {
            let Ok(o) = self.layout.GetOverhangMetrics() else {
                return (0.0, self.width);
            };
            let left = -o.left;
            let right = self.layout.GetMaxWidth() + o.right;
            if right > left { (left.max(0.0), right - left.max(0.0)) } else { (0.0, self.width) }
        }
    }
}

/// Which edges of a glass surface catch the light.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    /// A thin rim all around (dock, panels).
    Rim,
    /// A hairline along the bottom (top bar).
    Bottom,
    /// None here: refracting glass adds its own (`Glass::edge_light`).
    None,
}

/// A frosted-glass surface: the blurred desktop behind the window, a tint,
/// and a light edge. Resizing `frame` resizes everything, on the compositor.
pub struct Glass {
    pub frame: ContainerVisual,
    edge: Option<SpriteVisual>,
    backdrop: SpriteVisual,
}

/// The dock's glass, three ways (`dock.glass`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlassStyle {
    /// Nearly clear, with what shows through made more vivid and a broad
    /// soft sheen along the edges: the closest to Apple's Liquid Glass.
    Liquid,
    /// Frosted with a neutral grey tint and a fine outline.
    Frosted,
    /// Smoked: a dark tint and a bright rim, like the dark macOS dock.
    Smoked,
    /// What is behind, live, frosted and bent at the edges like a lens
    /// (see refraction.rs), with a fine rim of light.
    Refraction,
}

impl GlassStyle {
    pub fn parse(s: &str) -> Self {
        match s {
            "frosted" => Self::Frosted,
            "smoked" => Self::Smoked,
            "refraction" => Self::Refraction,
            _ => Self::Liquid,
        }
    }
}

impl Glass {
    pub fn new(gfx: &Gfx, radius: f32, tint: Color, highlight: f32, edge: Edge) -> Result<Self> {
        let c = &gfx.compositor;
        let frame = c.CreateContainerVisual()?;
        let frame_v: Visual = frame.cast()?;

        if radius > 0.0 {
            let geometry = c.CreateRoundedRectangleGeometry()?;
            geometry.SetCornerRadius(v2(radius, radius))?;
            gfx.bind(&geometry.cast()?, "Size", "frame.Size", &frame_v)?;
            frame.SetClip(&c.CreateGeometricClipWithGeometry(&geometry)?)?;
        }

        let backdrop = c.CreateSpriteVisual()?;
        backdrop.SetRelativeSizeAdjustment(v2(1.0, 1.0))?;
        backdrop.SetBrush(&c.CreateHostBackdropBrush()?)?;
        frame.Children()?.InsertAtTop(&backdrop)?;

        let tint_brush = c.CreateColorBrushWithColor(ui_color(tint))?;
        let tint_v = c.CreateSpriteVisual()?;
        tint_v.SetRelativeSizeAdjustment(v2(1.0, 1.0))?;
        tint_v.SetBrush(&tint_brush)?;
        frame.Children()?.InsertAtTop(&tint_v)?;

        let white = |a: f32| {
            ui_color(Color::rgba(
                255,
                255,
                255,
                (255.0 * a * highlight).round().min(255.0) as u8,
            ))
        };
        let mut edge_line = None;
        match edge {
            Edge::Rim => {
                // Thickness: lit from above, the glass is a touch lighter at
                // the top and a touch darker at the bottom.
                let body = c.CreateLinearGradientBrush()?;
                body.SetStartPoint(v2(0.0, 0.0))?;
                body.SetEndPoint(v2(0.0, 1.0))?;
                let stops = body.ColorStops()?;
                for (at, color) in [
                    (0.0, Color::rgba(255, 255, 255, 34)),
                    (0.42, Color::rgba(255, 255, 255, 0)),
                    (0.62, Color::rgba(0, 0, 0, 0)),
                    (1.0, Color::rgba(0, 0, 0, 18)),
                ] {
                    stops.Append(&c.CreateColorGradientStopWithOffsetAndColor(at, ui_color(color))?)?;
                }
                let body_v = c.CreateSpriteVisual()?;
                body_v.SetRelativeSizeAdjustment(v2(1.0, 1.0))?;
                body_v.SetBrush(&body)?;
                frame.Children()?.InsertAtTop(&body_v)?;

                // Specular rim: light catches the curved edge most at the top
                // left, a little at the bottom right, least on the sides
                // between, as on a glass lens.
                let rim = c.CreateLinearGradientBrush()?;
                rim.SetStartPoint(v2(0.0, 0.0))?;
                rim.SetEndPoint(v2(1.0, 1.0))?;
                let stops = rim.ColorStops()?;
                for (at, a) in [(0.0, 1.9), (0.3, 0.7), (0.7, 0.35), (1.0, 1.2)] {
                    stops.Append(&c.CreateColorGradientStopWithOffsetAndColor(at, white(a))?)?;
                }
                // A second, fainter rim just inside: the far face of the glass.
                let inner = c.CreateColorBrushWithColor(white(0.28))?;
                let shapes = c.CreateShapeVisual()?;
                shapes.SetRelativeSizeAdjustment(v2(1.0, 1.0))?;
                for (inset, brush, width) in [
                    (0.6, rim.cast::<CompositionBrush>()?, 1.2),
                    (2.0, inner.cast::<CompositionBrush>()?, 1.0),
                ] {
                    let r = (radius - inset).max(0.0);
                    let geometry = c.CreateRoundedRectangleGeometry()?;
                    geometry.SetCornerRadius(v2(r, r))?;
                    geometry.SetOffset(v2(inset, inset))?;
                    gfx.bind(
                        &geometry.cast()?,
                        "Size",
                        &format!("frame.Size - Vector2({0}, {0})", 2.0 * inset),
                        &frame_v,
                    )?;
                    let shape = c.CreateSpriteShapeWithGeometry(&geometry)?;
                    shape.SetStrokeBrush(&brush)?;
                    shape.SetStrokeThickness(width)?;
                    shapes.Shapes()?.Append(&shape)?;
                }
                frame.Children()?.InsertAtTop(&shapes)?;
            }
            Edge::None => {}
            Edge::Bottom => {
                let line = c.CreateSpriteVisual()?;
                line.SetRelativeSizeAdjustment(v2(1.0, 0.0))?;
                line.SetRelativeOffsetAdjustment(v3(0.0, 1.0))?;
                line.SetOffset(v3(0.0, -1.0))?;
                line.SetSize(v2(0.0, 1.0))?;
                line.SetBrush(&c.CreateColorBrushWithColor(white(0.22))?)?;
                frame.Children()?.InsertAtTop(&line)?;
                edge_line = Some(line);
            }
        }
        Ok(Self {
            frame,
            edge: edge_line,
            backdrop,
        })
    }

    /// Rimmed glass in one of the dock's styles.
    pub fn styled(
        gfx: &Gfx,
        radius: f32,
        style: GlassStyle,
        highlight: f32,
        scale: f32,
    ) -> Result<Self> {
        if style == GlassStyle::Refraction {
            return Self::liquid(gfx, radius, scale, highlight, Color::rgba(255, 255, 255, 6));
        }
        let (tint, saturation) = match style {
            GlassStyle::Liquid => (Color::rgba(255, 255, 255, 12), 1.7),
            GlassStyle::Frosted => (Color::rgba(140, 140, 150, 40), 1.0),
            GlassStyle::Smoked => (Color::rgba(18, 18, 24, 120), 1.3),
            // The backdrop is replaced by the refracted capture.
            GlassStyle::Refraction => (Color::rgba(255, 255, 255, 8), 1.0),
        };
        let glass = Glass::new(gfx, radius, tint, highlight, Edge::Rim)?;
        if saturation != 1.0 {
            let c = &gfx.compositor;
            // Without effect support the plain blur stays.
            match crate::effects::saturated(c, &c.CreateHostBackdropBrush()?.cast()?, saturation) {
                Ok(brush) => glass.backdrop.SetBrush(&brush)?,
                Err(e) => crate::log!("glass: no saturation effect ({e})"),
            }
        }
        if style == GlassStyle::Liquid {
            glass.sheen(gfx, radius, highlight)?;
        }
        Ok(glass)
    }

    /// Refracting glass: a faint tint and the edge light; the backdrop is
    /// set by `show_through`.
    pub fn liquid(gfx: &Gfx, radius: f32, scale: f32, highlight: f32, tint: Color) -> Result<Self> {
        let glass = Glass::new(gfx, radius, tint, highlight, Edge::None)?;
        glass.edge_light(gfx, radius, scale, highlight)?;
        Ok(glass)
    }

    /// The rim of light along the edge (see `refraction::edge_light`),
    /// drawn once into a nine-grid that follows the frame's size.
    pub fn edge_light(&self, gfx: &Gfx, radius: f32, scale: f32, highlight: f32) -> Result<()> {
        let c = &gfx.compositor;
        let (px, side, inset) = crate::refraction::edge_light(radius, scale, highlight);
        let surface = gfx.surface(side as f32, side as f32)?;
        let bitmap = gfx.bitmap_bgra(&px, side, side)?;
        gfx.draw(&surface, 1.0, |ctx| {
            unsafe {
                ctx.DrawBitmap(
                    &bitmap,
                    None,
                    1.0,
                    D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                    None,
                    None,
                )
            };
            Ok(())
        })?;
        let source = c.CreateSurfaceBrushWithSurface(&surface)?;
        source.SetStretch(CompositionStretch::Fill)?;
        let grid = c.CreateNineGridBrush()?;
        grid.SetSource(&source)?;
        let i = inset as f32;
        grid.SetInsetsWithValues(i, i, i, i)?;
        let sprite = c.CreateSpriteVisual()?;
        sprite.SetRelativeSizeAdjustment(v2(1.0, 1.0))?;
        sprite.SetBrush(&grid)?;
        self.frame.Children()?.InsertAtTop(&sprite)?;
        Ok(())
    }

    /// Shade the backdrop for labels without dulling the rim. A live
    /// surface added by show_through sits below this layer too.
    pub fn shade(&self, gfx: &Gfx, color: Color) -> Result<()> {
        let c = &gfx.compositor;
        let layer = c.CreateSpriteVisual()?;
        layer.SetBrush(&c.CreateColorBrushWithColor(ui_color(color))?)?;
        layer.SetRelativeSizeAdjustment(v2(1., 1.))?;
        self.frame.Children()?.InsertAbove(&layer, &self.backdrop)
    }

    /// Shows `brush` (a surface covering `size` at `origin` of the window)
    /// through the glass, above the frosted backdrop, which still shows
    /// wherever the surface is empty (before its first drawing, or if it
    /// fails). Pinned to the window: whatever the frame's offset, and the
    /// `stage`'s holding it, each pixel shows what lies behind that pixel.
    pub fn show_through(
        &self,
        gfx: &Gfx,
        brush: &CompositionBrush,
        origin: (f32, f32),
        size: (f32, f32),
        stage: Option<&Visual>,
    ) -> Result<SpriteVisual> {
        let c = &gfx.compositor;
        let sprite = c.CreateSpriteVisual()?;
        sprite.SetSize(v2(size.0, size.1))?;
        sprite.SetBrush(brush)?;
        self.frame.Children()?.InsertAbove(&sprite, &self.backdrop)?;
        let anim = c.CreateExpressionAnimationWithExpression(&HSTRING::from(format!(
            "Vector3({}, {}, 0) - frame.Offset{}",
            origin.0,
            origin.1,
            if stage.is_some() { " - stage.Offset" } else { "" }
        )))?;
        anim.SetReferenceParameter(h!("frame"), &self.frame.cast::<Visual>()?)?;
        if let Some(stage) = stage {
            anim.SetReferenceParameter(h!("stage"), stage)?;
        }
        sprite.StartAnimation(h!("Offset"), &anim)?;
        Ok(sprite)
    }

    /// A broad, soft light band inside the edge, brightest at the top left
    /// and the bottom right: how a thick rounded glass edge catches light.
    /// Three widening strokes of fading strength stand in for a blur.
    fn sheen(&self, gfx: &Gfx, radius: f32, highlight: f32) -> Result<()> {
        let c = &gfx.compositor;
        let frame_v: Visual = self.frame.cast()?;
        let shapes = c.CreateShapeVisual()?;
        shapes.SetRelativeSizeAdjustment(v2(1.0, 1.0))?;
        for (width, strength) in [(3.0f32, 0.55f32), (7.0, 0.20), (13.0, 0.08)] {
            let brush = c.CreateLinearGradientBrush()?;
            brush.SetStartPoint(v2(0.0, 0.0))?;
            brush.SetEndPoint(v2(1.0, 1.0))?;
            let stops = brush.ColorStops()?;
            let white = |a: f32| {
                ui_color(Color::rgba(
                    255,
                    255,
                    255,
                    (255.0 * a * strength * highlight * 2.0).round().min(255.0) as u8,
                ))
            };
            for (at, a) in [(0.0, 1.0), (0.35, 0.15), (0.65, 0.1), (1.0, 0.6)] {
                stops.Append(&c.CreateColorGradientStopWithOffsetAndColor(at, white(a))?)?;
            }
            let inset = width / 2.0;
            let r = (radius - inset).max(0.0);
            let geometry = c.CreateRoundedRectangleGeometry()?;
            geometry.SetCornerRadius(v2(r, r))?;
            geometry.SetOffset(v2(inset, inset))?;
            gfx.bind(
                &geometry.cast()?,
                "Size",
                &format!("frame.Size - Vector2({0}, {0})", 2.0 * inset),
                &frame_v,
            )?;
            let shape = c.CreateSpriteShapeWithGeometry(&geometry)?;
            shape.SetStrokeBrush(&brush)?;
            shape.SetStrokeThickness(width)?;
            shapes.Shapes()?.Append(&shape)?;
        }
        self.frame.Children()?.InsertAtTop(&shapes)?;
        Ok(())
    }

    /// Shows or hides the hairline edge (top bar).
    pub fn set_edge_visible(&self, visible: bool) -> Result<()> {
        match &self.edge {
            Some(e) => e.SetOpacity(if visible { 1.0 } else { 0.0 }),
            None => Ok(()),
        }
    }

    pub fn set_bounds(&self, x: f32, y: f32, w: f32, h: f32) -> Result<()> {
        self.frame.SetOffset(v3(x, y))?;
        self.frame.SetSize(v2(w, h))
    }

    /// A soft shadow under the glass and a fine dark outline around it, so
    /// the glass stands out on light backgrounds too (on a white page it
    /// used to vanish: white blur, white tint, white rim). Drawn once into
    /// a nine-grid, its centre left clear so it never darkens the glass,
    /// and bound to the frame's offset and size: it follows every resize
    /// and animation on the compositor. Insert it just below `frame`.
    /// `spread`: how far the shadow reaches, in pixels.
    pub fn shadow(
        &self,
        gfx: &Gfx,
        radius: f32,
        spread: f32,
        scale: f32,
        outline: bool,
    ) -> Result<SpriteVisual> {
        let c = &gfx.compositor;
        let m = spread.max(1.0);
        let dy = (2.0 * scale).round().min(m - 1.0).max(0.0);
        let r = radius.round();
        let (w, h) = (2.0 * (m + r) + 4.0, 2.0 * (m + r) + dy + 4.0);
        let surface = gfx.surface(w, h)?;
        gfx.draw(&surface, 1.0, |ctx| {
            let shape = rect(m, m, w - 2.0 * m, h - 2.0 * m - dy);
            // Stacked rounded rectangles fading outwards: a blur, lower than
            // the glass, as if lit from above.
            let steps = 12;
            for i in 0..steps {
                let t = i as f32 / steps as f32;
                let grow = (m - dy) * (1.0 - t);
                let a = (2.0 + 6.0 * t) as u8;
                let rr = D2D_RECT_F {
                    left: shape.left - grow,
                    top: shape.top - grow + dy,
                    right: shape.right + grow,
                    bottom: shape.bottom + grow + dy,
                };
                fill_rounded(ctx, rr, r + grow, Color::rgba(0, 0, 0, a))?;
            }
            // Clear where the glass is.
            unsafe { ctx.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_COPY) };
            fill_rounded(ctx, shape, r, Color::rgba(0, 0, 0, 0))?;
            unsafe { ctx.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_SOURCE_OVER) };
            // The outline, straddling the edge.
            let edge = D2D_RECT_F {
                left: shape.left - 0.5,
                top: shape.top - 0.5,
                right: shape.right + 0.5,
                bottom: shape.bottom + 0.5,
            };
            if outline {
                stroke_rounded(ctx, edge, r + 0.5, 1.0, Color::rgba(0, 0, 0, 40))?;
            }
            Ok(())
        })?;
        let source = c.CreateSurfaceBrushWithSurface(&surface)?;
        // The default stretch keeps the surface's proportions, which breaks
        // the nine-grid's slicing (nothing showed).
        source.SetStretch(CompositionStretch::Fill)?;
        let grid = c.CreateNineGridBrush()?;
        grid.SetSource(&source)?;
        grid.SetInsetsWithValues(m + r, m + r, m + r, m + r + dy)?;
        let sprite = c.CreateSpriteVisual()?;
        sprite.SetBrush(&grid)?;
        let frame: Visual = self.frame.cast()?;
        gfx.bind(
            &sprite.cast()?,
            "Size",
            &format!("frame.Size + Vector2({}, {})", 2.0 * m, 2.0 * m + dy),
            &frame,
        )?;
        gfx.bind(
            &sprite.cast()?,
            "Offset",
            &format!("frame.Offset - Vector3({m}, {m}, 0)"),
            &frame,
        )?;
        Ok(sprite)
    }
}

/// Draws `text` laid out by `block` at (x, y) in `color`.
pub fn draw_text(
    ctx: &ID2D1DeviceContext,
    block: &TextBlock,
    x: f32,
    y: f32,
    color: Color,
) -> Result<()> {
    unsafe {
        let brush = ctx.CreateSolidColorBrush(&d2d_color(color), None)?;
        ctx.DrawTextLayout(
            Vector2 { X: x, Y: y },
            &block.layout,
            &brush,
            D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
        );
        Ok(())
    }
}

pub fn fill_rounded(
    ctx: &ID2D1DeviceContext,
    r: D2D_RECT_F,
    radius: f32,
    color: Color,
) -> Result<()> {
    unsafe {
        let brush = ctx.CreateSolidColorBrush(&d2d_color(color), None)?;
        ctx.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: r,
                radiusX: radius,
                radiusY: radius,
            },
            &brush,
        );
        Ok(())
    }
}

pub fn stroke_rounded(
    ctx: &ID2D1DeviceContext,
    r: D2D_RECT_F,
    radius: f32,
    width: f32,
    color: Color,
) -> Result<()> {
    unsafe {
        let brush = ctx.CreateSolidColorBrush(&d2d_color(color), None)?;
        ctx.DrawRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: r,
                radiusX: radius,
                radiusY: radius,
            },
            &brush,
            width,
            None,
        );
        Ok(())
    }
}

/// Logs a surface or bitmap of a megabyte or more, and who asked for it:
/// where the memory goes (they live in RAM: WARP draws them).
#[track_caller]
pub fn note_big(what: &str, w: u32, h: u32) {
    let bytes = w as u64 * h as u64 * 4;
    if bytes >= 1 << 20 {
        let at = std::panic::Location::caller();
        crate::log!(
            "memory: {what} {w}x{h} ({:.1} MB) for {}:{}",
            bytes as f64 / (1 << 20) as f64,
            at.file(),
            at.line()
        );
    }
}

/// Scales by `k` and moves by (`dx`, `dy`) on top of the drawing's own
/// transform (which holds where the surface lies in its atlas: replacing
/// it drew elsewhere); returns that transform, to put back.
pub fn push_transform(ctx: &ID2D1DeviceContext, k: f32, dx: f32, dy: f32) -> windows_numerics::Matrix3x2 {
    let mut b = windows_numerics::Matrix3x2::default();
    unsafe {
        ctx.GetTransform(&mut b);
        ctx.SetTransform(&windows_numerics::Matrix3x2 {
            M11: k * b.M11,
            M12: k * b.M12,
            M21: k * b.M21,
            M22: k * b.M22,
            M31: dx * b.M11 + dy * b.M21 + b.M31,
            M32: dx * b.M12 + dy * b.M22 + b.M32,
        });
    }
    b
}
