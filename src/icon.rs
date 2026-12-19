//! App icons: fetched large from the shell, cleaned up (alpha, padding),
//! and drawn with high-quality filtering at the exact sizes the dock shows.

use crate::gfx::{self, Gfx};
use crate::shell::apps;
use windows::UI::Composition::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::core::*;

/// Size requested from the shell: the "jumbo" icon most apps ship.
const SOURCE_PX: i32 = 256;

#[derive(Clone)]
pub struct IconImage {
    pub bitmap: ID2D1Bitmap1,
    /// Part of the bitmap holding the icon (some apps only ship a small icon,
    /// which the shell centres in a large empty square).
    pub src: D2D_RECT_F,
}

/// Loads the icon of a shell item (path, shortcut or AppsFolder entry).
pub fn load(gfx: &Gfx, source: &str) -> Option<IconImage> {
    let Some(hbm) = apps::icon_bitmap(source, SOURCE_PX) else {
        crate::log!("icon {source}: the shell returned no image");
        return None;
    };
    let pixels = read_pixels(hbm);
    apps::free_bitmap(hbm);
    let Some((mut px, w, h)) = pixels else {
        crate::log!("icon {source}: could not read the bitmap");
        return None;
    };
    let fixed = premultiply_if_needed(&mut px);
    let (x0, y0, x1, y1) = content_square(&px, w, h);
    let rounded = round_if_square(&mut px, w, (x0, y0, x1, y1));
    crate::log!(
        "icon {source}: {w}x{h}, alpha fixed: {fixed}, content {}x{}{}",
        x1 - x0,
        y1 - y0,
        if rounded { ", corners rounded" } else { "" }
    );
    from_pixels(
        gfx,
        &Pixels {
            px,
            w,
            h,
            content: (x0, y0, x1, y1),
        },
    )
    .map_err(|e| crate::log!("icon {source}: {e}"))
    .ok()
}

/// An icon read from the shell and cleaned up, not yet a bitmap: made on
/// any thread (with COM), turned into an `IconImage` on the UI thread.
pub struct Pixels {
    /// Premultiplied, top-down BGRA.
    pub px: Vec<u8>,
    pub w: usize,
    pub h: usize,
    /// The part holding the icon (left, top, right, bottom).
    pub content: (usize, usize, usize, usize),
}

/// The icon of a shell item at about `size` pixels, cleaned up as `load`
/// does; quiet (for long lists).
pub fn pixels(source: &str, size: i32) -> Option<Pixels> {
    let hbm = apps::icon_bitmap(source, size)?;
    let read = read_pixels(hbm);
    apps::free_bitmap(hbm);
    let (mut px, w, h) = read?;
    premultiply_if_needed(&mut px);
    let content = content_square(&px, w, h);
    round_if_square(&mut px, w, content);
    Some(Pixels { px, w, h, content })
}

/// The bitmap of icon pixels (UI thread).
#[track_caller]
pub fn from_pixels(gfx: &Gfx, p: &Pixels) -> Result<IconImage> {
    crate::gfx::note_big("icon", p.w as u32, p.h as u32);
    let props = D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
        colorContext: std::mem::ManuallyDrop::new(None),
    };
    let bitmap = unsafe {
        gfx.resources.CreateBitmap(
            D2D_SIZE_U {
                width: p.w as u32,
                height: p.h as u32,
            },
            Some(p.px.as_ptr().cast()),
            (p.w * 4) as u32,
            &props,
        )
    }?;
    let (x0, y0, x1, y1) = p.content;
    Ok(IconImage {
        bitmap,
        src: D2D_RECT_F {
            left: x0 as f32,
            top: y0 as f32,
            right: x1 as f32,
            bottom: y1 as f32,
        },
    })
}

/// Top-down 32-bit BGRA pixels of a bitmap.
fn read_pixels(hbm: HBITMAP) -> Option<(Vec<u8>, usize, usize)> {
    unsafe {
        let mut bm = BITMAP::default();
        if GetObjectW(
            HGDIOBJ(hbm.0),
            size_of::<BITMAP>() as i32,
            Some(&mut bm as *mut _ as _),
        ) == 0
        {
            return None;
        }
        let (w, h) = (
            bm.bmWidth.max(0) as usize,
            bm.bmHeight.unsigned_abs() as usize,
        );
        if w == 0 || h == 0 {
            return None;
        }
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut px = vec![0u8; w * h * 4];
        let dc = GetDC(None);
        let lines = GetDIBits(
            dc,
            hbm,
            0,
            h as u32,
            Some(px.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, dc);
        (lines == h as i32).then_some((px, w, h))
    }
}

/// The shell does not say whether its alpha is premultiplied. Premultiplied
/// pixels never have a color channel above alpha, so any such pixel means
/// straight alpha, which is converted here. A bitmap with no alpha at all is
/// made opaque. Returns true if the pixels were changed.
pub fn premultiply_if_needed(px: &mut [u8]) -> bool {
    if px.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
        px.as_chunks_mut::<4>()
            .0
            .iter_mut()
            .for_each(|p| p[3] = 255);
        return true;
    }
    // One unit of slack absorbs rounding in premultiplied sources.
    let straight = px
        .as_chunks::<4>()
        .0
        .iter()
        .any(|p| p[0].max(p[1]).max(p[2]) as u16 > p[3] as u16 + 1);
    if straight {
        for p in px.as_chunks_mut::<4>().0 {
            let a = p[3] as u32;
            for c in &mut p[..3] {
                *c = ((*c as u32 * a + 127) / 255) as u8;
            }
        }
    }
    straight
}

/// The square to sample: the whole bitmap, unless the visible pixels fill
/// less than 60% of it (a small icon centred in a big canvas), in which case
/// a square around them with a little margin.
pub fn content_square(px: &[u8], w: usize, h: usize) -> (usize, usize, usize, usize) {
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for y in 0..h {
        for x in 0..w {
            if px[(y * w + x) * 4 + 3] > 8 {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
            }
        }
    }
    if x1 <= x0 || y1 <= y0 {
        return (0, 0, w, h);
    }
    let side = (x1 - x0).max(y1 - y0);
    if side as f32 >= w.min(h) as f32 * 0.6 {
        return (0, 0, w, h);
    }
    let side = ((side as f32 * 1.12).ceil() as usize).min(w.min(h));
    let cx = (x0 + x1) / 2;
    let cy = (y0 + y1) / 2;
    let left = cx.saturating_sub(side / 2).min(w - side);
    let top = cy.saturating_sub(side / 2).min(h - side);
    (left, top, left + side, top + side)
}

/// An icon's corner radius when Taskless rounds it, as a share of its side
/// (macOS app icons' squircle is about this).
const ROUND: f32 = 0.225;

/// Round icons whose pixels fill all four corners, including opaque
/// bitmaps. The input is premultiplied and `square` marks the displayed
/// area. Returns true if the corners were rounded.
pub fn round_if_square(px: &mut [u8], w: usize, square: (usize, usize, usize, usize)) -> bool {
    let (x0, y0, x1, y1) = square;
    if x1 <= x0 + 8 || y1 <= y0 + 8 {
        return false;
    }
    let alpha = |x: usize, y: usize| px[(y * w + x) * 4 + 3];
    // Its corners, and a pixel in from each: all opaque.
    let corners = [(x0, y0), (x1 - 1, y0), (x0, y1 - 1), (x1 - 1, y1 - 1)];
    let inward = |(x, y): (usize, usize)| {
        let nx = if x == x0 { x + 1 } else { x - 1 };
        let ny = if y == y0 { y + 1 } else { y - 1 };
        (nx, ny)
    };
    if !corners.iter().all(|&c| alpha(c.0, c.1) >= 250 && {
        let (nx, ny) = inward(c);
        alpha(nx, ny) >= 250
    }) {
        return false;
    }
    let side = (x1 - x0).min(y1 - y0) as f32;
    let r = side * ROUND;
    let (left, top, right, bottom) = (x0 as f32, y0 as f32, x1 as f32, y1 as f32);
    for y in y0..y1 {
        for x in x0..x1 {
            // Pixel centre, and the nearest point the corner arcs are
            // centred on.
            let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
            let ax = cx.clamp(left + r, right - r);
            let ay = cy.clamp(top + r, bottom - r);
            let d = ((cx - ax).powi(2) + (cy - ay).powi(2)).sqrt();
            let cover = (r - d + 0.5).clamp(0.0, 1.0);
            if cover < 1.0 {
                let i = (y * w + x) * 4;
                for c in &mut px[i..i + 4] {
                    *c = (*c as f32 * cover).round() as u8;
                }
            }
        }
    }
    true
}

/// A brush showing a square image drawn at exactly `px` pixels.
///
/// (Mipmapped surfaces would allow smooth scaling from one image, but
/// `CompositionSurfaceBrush` rejects them in Win32 apps, so the dock
/// cross-fades between a rest-size and a magnified-size image instead.)
pub fn surface_brush(
    gfx: &Gfx,
    px: u32,
    paint: impl Fn(&ID2D1DeviceContext, f32) -> Result<()>,
) -> Result<CompositionSurfaceBrush> {
    let surface = gfx.surface(px as f32, px as f32)?;
    gfx.draw(&surface, 1.0, |ctx| paint(ctx, px as f32))?;
    let brush = gfx.compositor.CreateSurfaceBrushWithSurface(&surface)?;
    brush.SetBitmapInterpolationMode(CompositionBitmapInterpolationMode::Linear)?;
    Ok(brush)
}

/// Draws an icon image to fill a `size` square.
pub fn paint(ctx: &ID2D1DeviceContext, image: &IconImage, size: f32) {
    unsafe {
        ctx.DrawBitmap(
            &image.bitmap,
            Some(&gfx::rect(0.0, 0.0, size, size)),
            1.0,
            D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
            Some(&image.src),
            None,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn straight_alpha_is_premultiplied() {
        let mut px = vec![200, 100, 50, 128, 0, 0, 0, 0];
        assert!(premultiply_if_needed(&mut px));
        assert_eq!(px, vec![100, 50, 25, 128, 0, 0, 0, 0]);
    }

    #[test]
    fn premultiplied_pixels_are_left_alone() {
        let mut px = vec![100, 50, 25, 128, 255, 255, 255, 255];
        assert!(!premultiply_if_needed(&mut px));
        assert_eq!(px, vec![100, 50, 25, 128, 255, 255, 255, 255]);
    }

    #[test]
    fn missing_alpha_becomes_opaque() {
        let mut px = vec![10, 20, 30, 0];
        assert!(premultiply_if_needed(&mut px));
        assert_eq!(px[3], 255);
    }

    fn canvas(w: usize, h: usize, rect: (usize, usize, usize, usize)) -> Vec<u8> {
        let mut px = vec![0u8; w * h * 4];
        for y in rect.1..rect.3 {
            for x in rect.0..rect.2 {
                px[(y * w + x) * 4 + 3] = 255;
            }
        }
        px
    }

    #[test]
    fn square_tiles_get_round_corners() {
        let w = 64;
        let mut px = canvas(w, w, (0, 0, 64, 64));
        assert!(round_if_square(&mut px, w, (0, 0, 64, 64)));
        let a = |px: &[u8], x: usize, y: usize| px[(y * w + x) * 4 + 3];
        assert_eq!(a(&px, 0, 0), 0, "corner cut");
        assert_eq!(a(&px, 63, 63), 0, "corner cut");
        assert_eq!(a(&px, 32, 0), 255, "edge kept");
        assert_eq!(a(&px, 32, 32), 255, "middle kept");
        // Already shaped (transparent corners): left alone.
        let mut shaped = canvas(w, w, (6, 6, 58, 58));
        let before = shaped.clone();
        assert!(!round_if_square(&mut shaped, w, (0, 0, 64, 64)));
        assert_eq!(shaped, before);
    }

    #[test]
    fn full_icons_use_the_whole_bitmap() {
        let px = canvas(256, 256, (10, 10, 246, 246));
        assert_eq!(content_square(&px, 256, 256), (0, 0, 256, 256));
    }

    #[test]
    fn small_icon_in_big_canvas_is_cropped() {
        let px = canvas(256, 256, (112, 112, 144, 144));
        let (x0, y0, x1, y1) = content_square(&px, 256, 256);
        assert_eq!(x1 - x0, y1 - y0);
        assert!(x0 <= 112 && x1 >= 144 && y0 <= 112 && y1 >= 144);
        assert!(x1 - x0 < 48);
    }
}
