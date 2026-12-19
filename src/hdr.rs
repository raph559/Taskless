//! HDR screens. With HDR on, the compositor shows ordinary (SDR) content,
//! the bar included, scaled up to the "SDR content brightness" white level,
//! but some apps draw HDR themselves and are not scaled (Chromium-based
//! browsers such as Opera GX). GDI, which the bar uses to sample the window
//! below, returns each window's own colors either way, so it cannot tell the
//! two apart: over Opera on a 480-nit SDR white the bar came out six times
//! brighter than the window it was copying.
//!
//! The fix: measure once per app what the display really shows (desktop
//! duplication, on a worker thread, as it needs a GPU device) against what
//! GDI reads, keep that gain, and paint the bar with colors that come out at
//! the same light.

use crate::win;
use serde::{Deserialize, Serialize};
use std::sync::mpsc::Sender;
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

/// How a window's GDI colors relate to the light the display gives them,
/// and how the bar's own colors do: both relative to plain sRGB at 80 nits.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tone {
    /// Display light / GDI light for the window below (scRGB units).
    pub gain: f32,
    /// The same for the bar: the screen's SDR white level / 80 nits.
    pub white: f32,
}

impl Tone {
    /// True when GDI colors already come out right in the bar.
    pub fn is_identity(&self) -> bool {
        (self.gain / self.white - 1.0).abs() < 0.04
    }

    /// Rewrites BGRA pixels read by GDI so that, painted in the bar, they
    /// give the light the window shows.
    pub fn apply(&self, px: &mut [u8]) {
        if self.is_identity() {
            return;
        }
        let ratio = self.gain / self.white;
        let table: Vec<u8> = (0..=255u8)
            .map(|v| linear_to_srgb(srgb_to_linear(v) * ratio))
            .collect();
        for p in px.as_chunks_mut::<4>().0 {
            for c in &mut p[..3] {
                *c = table[*c as usize];
            }
        }
    }
}

pub fn srgb_to_linear(v: u8) -> f32 {
    let c = v as f32 / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

pub fn linear_to_srgb(l: f32) -> u8 {
    let l = l.clamp(0.0, 1.0);
    let c = if l <= 0.0031308 {
        l * 12.92
    } else {
        1.055 * l.powf(1.0 / 2.4) - 0.055
    };
    (c * 255.0).round() as u8
}

/// The SDR white level of a screen in HDR mode, as a multiple of 80 nits
/// (6.0 for 480 nits); None when the screen is not in HDR mode.
pub fn sdr_white(device: &str) -> Option<f32> {
    let p = win::display_path(device)?;
    unsafe {
        let mut color = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO::default();
        color.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO;
        color.header.size = size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>() as u32;
        color.header.adapterId = p.targetInfo.adapterId;
        color.header.id = p.targetInfo.id;
        // Bit 1: advanced color (HDR) enabled.
        if DisplayConfigGetDeviceInfo(&mut color.header) != 0
            || color.Anonymous.value & 2 == 0
        {
            return None;
        }
        let mut white = DISPLAYCONFIG_SDR_WHITE_LEVEL::default();
        white.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL;
        white.header.size = size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>() as u32;
        white.header.adapterId = p.targetInfo.adapterId;
        white.header.id = p.targetInfo.id;
        if DisplayConfigGetDeviceInfo(&mut white.header) != 0 || white.SDRWhiteLevel == 0 {
            return None;
        }
        // 1000 = 80 nits.
        Some(white.SDRWhiteLevel as f32 / 1000.0)
    }
}

fn wide(s: &[u16]) -> String {
    let len = s.iter().position(|&c| c == 0).unwrap_or(s.len());
    String::from_utf16_lossy(&s[..len])
}

/// A finished measurement: the app it was for and its gain, if one could be
/// taken (the window may have changed, or the screen showed only black).
pub struct Measured {
    pub app: String,
    /// The window's dominant color as GDI read it, and its gain.
    pub seen: Option<([u8; 3], f32)>,
}

/// Measures, on a worker thread, how bright the display shows `rect` (a
/// block of the window `hwnd`, belonging to `app`) compared with what GDI
/// reads there. Calls `done` with the result. Costs a GPU device for a
/// fraction of a second, so the caller keeps the result per app.
pub fn measure(
    device: String,
    white: f32,
    rect: RECT,
    hwnd: HWND,
    app: String,
    tx: Sender<Measured>,
    notify: impl FnOnce() + Send + 'static,
) {
    let hwnd = hwnd.0 as isize;
    std::thread::spawn(move || {
        let seen = match gain_at(&device, rect, HWND(hwnd as _)) {
            Ok(Ok((gain, color))) => {
                let reliable = gain.reliable(white);
                crate::log!(
                    "hdr: {app}: GDI {color:?}, per-pixel gain {:.2} (10% {:.2}, 25% {:.2}, \
                     75% {:.2}, 90% {:.2}, {} px){}",
                    gain.median,
                    gain.low,
                    gain.q1,
                    gain.q3,
                    gain.high,
                    gain.pixels,
                    if reliable { "" } else { ": unreliable, not kept" }
                );
                reliable.then_some((color, gain.median))
            }
            Ok(Err(why)) => {
                crate::log!("hdr: {app}: {why}");
                None
            }
            Err(e) => {
                crate::log!("hdr: {app}: {e}");
                None
            }
        };
        if tx.send(Measured { app, seen }).is_ok() {
            notify();
        }
    });
}

/// The gain at `rect` and the dominant color GDI read there (as the bar
/// computes it), or why there is none.
fn gain_at(
    device: &str,
    rect: RECT,
    hwnd: HWND,
) -> Result<std::result::Result<(Gain, [u8; 3]), &'static str>> {
    let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
    if w <= 0 || h <= 0 {
        return Ok(Err("empty area"));
    }
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        let mut found = None;
        let mut a = 0;
        'adapters: while let Ok(adapter) = factory.EnumAdapters1(a) {
            a += 1;
            let mut o = 0;
            while let Ok(output) = adapter.EnumOutputs(o) {
                o += 1;
                let desc = output.GetDesc()?;
                if wide(&desc.DeviceName) == device {
                    found = Some((adapter, output, desc.DesktopCoordinates));
                    break 'adapters;
                }
            }
        }
        let Some((adapter, output, origin)) = found else {
            return Ok(Err("no such output"));
        };
        let mut d3d = None;
        let mut context = None;
        D3D11CreateDevice(
            &adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_SINGLETHREADED,
            None,
            D3D11_SDK_VERSION,
            Some(&mut d3d),
            None,
            Some(&mut context),
        )?;
        let (d3d, context) = (d3d.unwrap(), context.unwrap());
        let output: IDXGIOutput5 = output.cast()?;
        // FP16 gets the composed image as it is (scRGB: linear, 1.0 = 80
        // nits) rather than a copy squeezed into 8 bits.
        let dup = output.DuplicateOutput1(&d3d, 0, &[DXGI_FORMAT_R16G16B16A16_FLOAT])?;
        // A new duplication starts with an empty frame: wait for one the
        // compositor presents (the bar's own stats redraw at least every few
        // seconds).
        let mut frame = None;
        for _ in 0..40 {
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
            return Ok(Err("no frame presented within 4 s"));
        };
        let texture: ID3D11Texture2D = frame.cast()?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        texture.GetDesc(&mut desc);
        if desc.Format != DXGI_FORMAT_R16G16B16A16_FLOAT {
            let _ = dup.ReleaseFrame();
            return Ok(Err("frame not in FP16"));
        }
        desc.Width = w as u32;
        desc.Height = h as u32;
        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        desc.MiscFlags = 0;
        let mut staging = None;
        d3d.CreateTexture2D(&desc, None, Some(&mut staging))?;
        let staging = staging.unwrap();
        let (x, y) = (rect.left - origin.left, rect.top - origin.top);
        let area = D3D11_BOX {
            left: x as u32,
            top: y as u32,
            front: 0,
            right: (x + w) as u32,
            bottom: (y + h) as u32,
            back: 1,
        };
        context.CopySubresourceRegion(&staging, 0, 0, 0, 0, &texture, 0, Some(&area));
        let _ = dup.ReleaseFrame();
        drop(dup);
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
        let mut shown = Vec::with_capacity((w * h) as usize * 3);
        for row in 0..h as usize {
            let line = (map.pData as *const u8).add(row * map.RowPitch as usize) as *const u16;
            for i in 0..(w as usize * 4) {
                if i % 4 != 3 {
                    shown.push(half(*line.add(i)));
                }
            }
        }
        context.Unmap(&staging, 0);
        // What GDI reads there now, right after the frame.
        let Some(read) = win::capture_rows(rect.left, rect.top, w, h) else {
            return Ok(Err("GDI capture failed"));
        };
        // The window must still be the one asked about.
        let center = POINT {
            x: (rect.left + rect.right) / 2,
            y: (rect.top + rect.bottom) / 2,
        };
        if GetAncestor(WindowFromPoint(center), GA_ROOT) != hwnd {
            return Ok(Err("the window changed"));
        }
        let columns = win::column_medians(&read, w as usize, h as usize);
        let c = win::median_color(&columns);
        Ok(gain(&shown, &read)
            .map(|g| (g, [c.r, c.g, c.b]))
            .ok_or("too dark to compare"))
    }
}

/// One thing learned about an app on an HDR screen: when GDI reads this
/// dominant color under the bar, the display shows it at this gain.
///
/// Opera GX switches between two ways of drawing with no window event, and
/// looks the same on screen either way: GDI then reads (13, 9, 7) at 6x, or
/// (43, 34, 30) at 1x. Keyed by the color read, both are kept, so a switch
/// needs no new measurement once both have been seen.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Seen {
    pub app: String,
    pub color: [u8; 3],
    pub gain: f32,
}

/// How far (summed R+G+B) a color may be from a learned one and still be
/// taken for it.
const SAME_COLOR: u32 = 6;
/// Colors kept per app, oldest dropped first.
const PER_APP: usize = 8;

fn close(a: [u8; 3], b: [u8; 3]) -> bool {
    (0..3).map(|i| a[i].abs_diff(b[i]) as u32).sum::<u32>() <= SAME_COLOR
}

/// The gain learned for this app at this color.
pub fn lookup(seen: &[Seen], app: &str, color: [u8; 3]) -> Option<f32> {
    seen.iter()
        .rev()
        .find(|s| s.app == app && close(s.color, color))
        .map(|s| s.gain)
}

/// The app's most recently learned gain, whatever the color.
pub fn latest(seen: &[Seen], app: &str) -> Option<f32> {
    seen.iter().rev().find(|s| s.app == app).map(|s| s.gain)
}

/// Whether the app draws HDR itself at least sometimes (a gain other than
/// the SDR white), so its colors are worth watching.
pub fn varies(seen: &[Seen], app: &str, white: f32) -> bool {
    seen.iter()
        .any(|s| s.app == app && (s.gain / white - 1.0).abs() > 0.04)
}

/// Records a measurement, newest last. Returns true if anything changed.
pub fn record(seen: &mut Vec<Seen>, app: &str, color: [u8; 3], gain: f32) -> bool {
    let before = seen.clone();
    seen.retain(|s| !(s.app == app && close(s.color, color)));
    seen.push(Seen {
        app: app.to_string(),
        color,
        gain,
    });
    while seen.iter().filter(|s| s.app == app).count() > PER_APP {
        if let Some(i) = seen.iter().position(|s| s.app == app) {
            seen.remove(i);
        }
    }
    if seen.len() > 256 {
        seen.remove(0);
    }
    *seen != before
}

/// Per-pixel display light over GDI light across a block.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gain {
    /// The typical pixel's: what the bar uses.
    pub median: f32,
    /// The 10th and 90th percentiles, logged to show how uniform it was.
    pub low: f32,
    pub high: f32,
    /// The quartiles, which must agree for the median to be trusted.
    pub q1: f32,
    pub q3: f32,
    /// Pixels bright enough to compare.
    pub pixels: usize,
}

impl Gain {
    /// Whether the measurement can be kept. The middle half of the pixels
    /// must agree (a window that changed between the two reads, or an
    /// animation, scatters them), and the gain must be one an app's
    /// ordinary interface can have: between plain 80-nit sRGB (an app
    /// drawing HDR itself) and the screen's SDR white (an ordinary app).
    /// G Hub once read 14x, scattered from 5x to 15x.
    pub fn reliable(&self, white: f32) -> bool {
        self.q3 <= self.q1 * 1.2 && self.median >= 0.8 && self.median <= white * 1.15
    }
}

/// The gain of each pixel of a block, and their median. `shown` is scRGB
/// (R, G, B per pixel), `read` is GDI BGRA for the same pixels. A median,
/// not one ratio of sums: a window can hold parts the compositor treats
/// differently (Opera GX's background at 1x, a few brighter bits at 6x),
/// and summed, those few bright pixels pulled Opera to 1.37x. The bar
/// continues the background, which is what most pixels are. None when too
/// few pixels are bright enough to compare (8-bit steps near black make
/// their ratio meaningless; black needs no conversion anyway).
pub fn gain(shown: &[f32], read: &[u8]) -> Option<Gain> {
    // Pixels darker than about sRGB 4 on average are left out.
    let floor = 3.0 * srgb_to_linear(4);
    let mut gains: Vec<f32> = shown
        .as_chunks::<3>()
        .0
        .iter()
        .zip(read.as_chunks::<4>().0)
        .filter_map(|(s, r)| {
            let from_gdi: f32 = [r[2], r[1], r[0]].map(srgb_to_linear).iter().sum();
            let display: f32 = s.iter().sum();
            (from_gdi >= floor && display.is_finite()).then(|| display / from_gdi)
        })
        .collect();
    if gains.len() < 32 {
        return None;
    }
    gains.sort_by(f32::total_cmp);
    let at = |q: f32| gains[((gains.len() - 1) as f32 * q) as usize];
    Some(Gain {
        median: at(0.5),
        low: at(0.1),
        high: at(0.9),
        q1: at(0.25),
        q3: at(0.75),
        pixels: gains.len(),
    })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn srgb_round_trips() {
        for v in 0..=255u8 {
            assert_eq!(linear_to_srgb(srgb_to_linear(v)), v);
        }
    }

    #[test]
    fn an_hdr_app_is_darkened_to_its_real_light() {
        // Measured on a 480-nit SDR white: Opera GX's (43,34,30) is shown at
        // 1x, the bar at 6x. (13,9,7) in the bar gives Opera's light.
        let tone = Tone {
            gain: 1.0,
            white: 6.0,
        };
        let mut px = vec![30, 34, 43, 255];
        tone.apply(&mut px);
        assert_eq!(px, vec![7, 9, 13, 255]);
    }

    #[test]
    fn an_ordinary_app_is_left_alone() {
        let tone = Tone {
            gain: 6.0,
            white: 6.0,
        };
        let mut px = vec![30, 34, 43, 255];
        tone.apply(&mut px);
        assert_eq!(px, vec![30, 34, 43, 255]);
    }

    #[test]
    fn gain_compares_display_with_gdi() {
        let read = [30, 34, 43, 255].repeat(64);
        let l = [43u8, 34, 30].map(srgb_to_linear);
        let shown: Vec<f32> = (0..64).flat_map(|_| l.map(|v| v * 6.0)).collect();
        assert!((gain(&shown, &read).unwrap().median - 6.0).abs() < 1e-3);
        // Black reads give no answer.
        assert_eq!(gain(&[0.0; 192], &[0, 0, 0, 255].repeat(64)), None);
    }

    #[test]
    fn a_few_brighter_parts_do_not_set_the_gain() {
        // Opera GX: background at 1x, a few lighter pixels shown at 6x.
        let mut read = Vec::new();
        let mut shown = Vec::new();
        for i in 0..100 {
            let (v, g) = if i < 85 { (43u8, 1.0) } else { (200u8, 6.0) };
            read.extend_from_slice(&[v, v, v, 255]);
            shown.extend([srgb_to_linear(v) * g; 3]);
        }
        let gain = gain(&shown, &read).unwrap();
        assert!((gain.median - 1.0).abs() < 1e-3, "{gain:?}");
        assert!((gain.high - 6.0).abs() < 1e-3, "{gain:?}");
    }

    #[test]
    fn scattered_or_implausible_gains_are_not_kept() {
        let g = |q1, median, q3| Gain {
            median,
            low: q1,
            high: q3,
            q1,
            q3,
            pixels: 100,
        };
        assert!(g(1.0, 1.0, 1.0).reliable(6.0));
        assert!(g(6.0, 6.0, 6.0).reliable(6.0));
        assert!(!g(5.04, 14.15, 14.6).reliable(6.0));
        assert!(!g(14.0, 14.15, 14.3).reliable(6.0));
    }

    #[test]
    fn opera_s_two_modes_are_both_remembered() {
        let opera = "opera.exe";
        let mut seen = Vec::new();
        assert!(record(&mut seen, opera, [13, 9, 7], 6.0));
        assert!(record(&mut seen, opera, [43, 34, 30], 1.0));
        assert_eq!(lookup(&seen, opera, [13, 9, 7]), Some(6.0));
        assert_eq!(lookup(&seen, opera, [44, 34, 31]), Some(1.0));
        assert_eq!(lookup(&seen, opera, [90, 90, 90]), None);
        assert_eq!(latest(&seen, opera), Some(1.0));
        assert!(varies(&seen, opera, 6.0));
        // The same color again changes nothing.
        assert!(!record(&mut seen, opera, [43, 34, 30], 1.0));
        // An ordinary app does not vary.
        record(&mut seen, "t3.exe", [3, 3, 3], 6.0);
        assert!(!varies(&seen, "t3.exe", 6.0));
    }

    #[test]
    fn colors_per_app_are_capped() {
        let mut seen = Vec::new();
        for i in 0..20u8 {
            record(&mut seen, "a", [i * 10, 0, 0], 6.0);
        }
        assert_eq!(seen.len(), PER_APP);
        assert_eq!(lookup(&seen, "a", [190, 0, 0]), Some(6.0));
        assert_eq!(lookup(&seen, "a", [0, 0, 0]), None);
    }

    #[test]
    fn half_floats_decode() {
        assert_eq!(half(0x3c00), 1.0);
        assert_eq!(half(0x0000), 0.0);
        assert!((half(0x2e66) - 0.1).abs() < 1e-3);
    }
}
