//! Records the primary screen for a moment, to see a short animation (a
//! window minimizing into the dock): every frame the compositor sends,
//! reduced eight times, laid out on one contact sheet.
//!
//! `cargo run --example screen_record -- <milliseconds> <out.bmp> [every]`
//! (`every`: keep one frame in so many; the sheet holds 60.)
//! The frames are 8-bit (an HDR screen comes out converted): good for
//! seeing where things move, not for judging colors.
//!
//! `SCREEN_RECORD_CROP=x,y,w,h` also saves that area of each kept frame
//! at full size, next to the sheet (`<out>.crop<n>.bmp`), to judge edges,
//! with the times in `<out>.times.txt` (ms). `SCREEN_RECORD_MAX=<n>` keeps
//! up to n frames (60 by default; the sheet shows the first 60), and
//! `SCREEN_RECORD_HALF=1` keeps the crops at half size (for videos).

use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::UI::HiDpi::*;
use windows::core::*;

const STEP: usize = 8;
const COLUMNS: usize = 6;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let ms: u64 = args.first().and_then(|a| a.parse().ok()).unwrap_or(800);
    let out = args.get(1).cloned().unwrap_or_else(|| "record.bmp".into());
    let every: usize = args.get(2).and_then(|a| a.parse().ok()).unwrap_or(1).max(1);
    let mut seen = 0usize;
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        let adapter = factory.EnumAdapters1(0)?;
        let output: IDXGIOutput5 = adapter.EnumOutputs(0)?.cast()?;
        let mut device = None;
        let mut context = None;
        D3D11CreateDevice(
            &adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            Default::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
        let (device, context): (ID3D11Device, ID3D11DeviceContext) =
            (device.unwrap(), context.unwrap());
        let dup = output.DuplicateOutput1(&device, 0, &[DXGI_FORMAT_B8G8R8A8_UNORM])?;
        let desc = dup.GetDesc();
        let (w, h) = (desc.ModeDesc.Width as usize, desc.ModeDesc.Height as usize);
        let staging_desc = D3D11_TEXTURE2D_DESC {
            Width: w as u32,
            Height: h as u32,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_STAGING,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..Default::default()
        };
        let mut staging = None;
        device.CreateTexture2D(&staging_desc, None, Some(&mut staging))?;
        let staging = staging.unwrap();
        let (tw, th) = (w / STEP, h / STEP);
        let mut frames: Vec<(u128, Vec<u8>)> = Vec::new();
        let crop: Option<[usize; 4]> = std::env::var("SCREEN_RECORD_CROP").ok().and_then(|v| {
            let n: Vec<usize> = v.split(',').filter_map(|p| p.trim().parse().ok()).collect();
            (n.len() == 4).then(|| [n[0], n[1], n[2].min(w - n[0]), n[3].min(h - n[1])])
        });
        let mut crops: Vec<Vec<u8>> = Vec::new();
        let start = std::time::Instant::now();
        let max: usize = std::env::var("SCREEN_RECORD_MAX")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(60);
        let half = std::env::var("SCREEN_RECORD_HALF").is_ok();
        while start.elapsed().as_millis() < ms as u128 && frames.len() < max {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut resource = None;
            if dup.AcquireNextFrame(50, &mut info, &mut resource).is_err() {
                continue;
            }
            if info.LastPresentTime != 0 && {
                seen += 1;
                (seen - 1).is_multiple_of(every)
            } {
                let texture: ID3D11Texture2D = resource.unwrap().cast()?;
                context.CopyResource(&staging, &texture);
                let mut map = D3D11_MAPPED_SUBRESOURCE::default();
                context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
                let mut thumb = vec![0u8; tw * th * 4];
                for y in 0..th {
                    let row = (map.pData as *const u8).add(y * STEP * map.RowPitch as usize);
                    for x in 0..tw {
                        let p = row.add(x * STEP * 4);
                        let i = (y * tw + x) * 4;
                        thumb[i..i + 4].copy_from_slice(std::slice::from_raw_parts(p, 4));
                    }
                }
                if let Some([cx, cy, cw, ch]) = crop {
                    let step = if half { 2 } else { 1 };
                    let (pw, ph) = (cw / step, ch / step);
                    let mut part = vec![0u8; pw * ph * 4];
                    for y in 0..ph {
                        let row = (map.pData as *const u8)
                            .add((cy + y * step) * map.RowPitch as usize + cx * 4);
                        for x in 0..pw {
                            let p = row.add(x * step * 4);
                            let i = (y * pw + x) * 4;
                            part[i..i + 4].copy_from_slice(std::slice::from_raw_parts(p, 4));
                        }
                    }
                    crops.push(part);
                }
                context.Unmap(&staging, 0);
                frames.push((start.elapsed().as_millis(), thumb));
            }
            let _ = dup.ReleaseFrame();
        }
        println!("{} frames in {} ms", frames.len(), start.elapsed().as_millis());
        let rows = frames.len().min(60).div_ceil(COLUMNS).max(1);
        let (sw, sh) = (tw * COLUMNS, th * rows);
        let mut sheet = vec![0u8; sw * sh * 4];
        for (n, (at, thumb)) in frames.iter().enumerate().take(60) {
            let (cx, cy) = ((n % COLUMNS) * tw, (n / COLUMNS) * th);
            for y in 0..th {
                let dst = ((cy + y) * sw + cx) * 4;
                sheet[dst..dst + tw * 4].copy_from_slice(&thumb[y * tw * 4..(y + 1) * tw * 4]);
            }
            println!("frame {n}: {at} ms");
        }
        write_bmp(&out, sw, sh, &sheet);
        if let Some([_, _, cw, ch]) = crop {
            let step = if half { 2 } else { 1 };
            for (n, part) in crops.iter().enumerate() {
                write_bmp(&format!("{out}.crop{n:03}.bmp"), cw / step, ch / step, part);
            }
            let times: Vec<String> = frames.iter().map(|(at, _)| at.to_string()).collect();
            let _ = std::fs::write(format!("{out}.times.txt"), times.join("\n"));
        }
        println!("saved {out} ({sw}x{sh})");
    }
    Ok(())
}

fn write_bmp(path: &str, w: usize, h: usize, bgra: &[u8]) {
    let size = 54 + w * h * 4;
    let mut f = Vec::with_capacity(size);
    f.extend_from_slice(b"BM");
    f.extend_from_slice(&(size as u32).to_le_bytes());
    f.extend_from_slice(&0u32.to_le_bytes());
    f.extend_from_slice(&54u32.to_le_bytes());
    f.extend_from_slice(&40u32.to_le_bytes());
    f.extend_from_slice(&(w as i32).to_le_bytes());
    f.extend_from_slice(&(-(h as i32)).to_le_bytes());
    f.extend_from_slice(&1u16.to_le_bytes());
    f.extend_from_slice(&32u16.to_le_bytes());
    f.extend_from_slice(&[0u8; 24]);
    f.extend_from_slice(bgra);
    let _ = std::fs::write(path, f);
}
