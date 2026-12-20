//! Small Win32 helpers shared by the bar, the dock and the shell glue.

use std::io::Write;
use windows::Win32::Foundation::*;
use windows::Win32::Devices::Display::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

/// Debug builds keep separate logs so test runs cannot rotate away
/// the current or previous release log.
const LOG: &str = if cfg!(debug_assertions) {
    "taskless-debug.log"
} else {
    "taskless.log"
};
const OLD_LOG: &str = if cfg!(debug_assertions) {
    "taskless-debug.old.log"
} else {
    "taskless.old.log"
};

/// Appends a line to `%LOCALAPPDATA%\Taskless\taskless.log`.
pub fn log(msg: &str) {
    let dir = crate::config::state_dir();
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(LOG))
    {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        let _ = writeln!(f, "[{}.{:03}] {msg}", t.as_secs(), t.subsec_millis());
    }
}

#[macro_export]
macro_rules! log {
    ($($t:tt)*) => { $crate::win::log(&format!($($t)*)) };
}

/// Starts a fresh log, keeping the previous run as taskless.old.log.
pub fn rotate_log() {
    let dir = crate::config::state_dir();
    let _ = std::fs::rename(dir.join(LOG), dir.join(OLD_LOG));
}

#[derive(Clone, Debug, PartialEq)]
pub struct Monitor {
    pub handle: HMONITOR,
    /// Device name such as \\.\DISPLAY1, stable while the display is attached.
    pub name: String,
    pub rect: RECT,
    pub work: RECT,
    pub primary: bool,
    /// Pixels per DIP (1.25 at 120 DPI).
    pub scale: f32,
}

fn display_string(s: &[u16]) -> String {
    let len = s.iter().position(|&v| v == 0).unwrap_or(s.len());
    String::from_utf16_lossy(&s[..len])
}

/// GDI display numbers are session-local. Match the active source to its
/// physical target for both the monitor selector and HDR measurements.
pub fn display_path(device: &str) -> Option<DISPLAYCONFIG_PATH_INFO> {
    unsafe {
        let (mut np, mut nm) = (0u32, 0u32);
        GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm)
            .ok()
            .ok()?;
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
        QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut np,
            paths.as_mut_ptr(),
            &mut nm,
            modes.as_mut_ptr(),
            None,
        )
        .ok()
        .ok()?;
        for p in &paths[..np as usize] {
            let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
            source.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
            source.header.size = size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
            source.header.adapterId = p.sourceInfo.adapterId;
            source.header.id = p.sourceInfo.id;
            if DisplayConfigGetDeviceInfo(&mut source.header) != 0
                || display_string(&source.viewGdiDeviceName) != device
            {
                continue;
            }
            return Some(*p);
        }
        None
    }
}

impl Monitor {
    pub fn number(&self) -> String {
        self.name.rsplit("DISPLAY").next().unwrap_or(&self.name).to_string()
    }

    /// Only resolve this on a topology change or when building a menu.
    /// The interface path survives changes to the GDI number, position
    /// and scale. Remote displays may expose only the GDI name.
    pub fn display_info(&self) -> (String, String) {
        let mut id = self.name.to_lowercase();
        let mut label = format!("DISPLAY{}", self.number());
        if let Some(path) = display_path(&self.name) {
            let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
            target.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
            target.header.size = size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32;
            target.header.adapterId = path.targetInfo.adapterId;
            target.header.id = path.targetInfo.id;
            if unsafe { DisplayConfigGetDeviceInfo(&mut target.header) } == 0 {
                let path = display_string(&target.monitorDevicePath);
                let name = display_string(&target.monitorFriendlyDeviceName);
                if !path.is_empty() {
                    id = path.to_lowercase();
                }
                if !name.trim().is_empty() {
                    label = name;
                }
            }
        }
        (id, label)
    }

    pub fn display_id(&self) -> String {
        self.display_info().0
    }

}

pub fn monitors() -> Vec<Monitor> {
    unsafe extern "system" fn each(handle: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        let out = unsafe { &mut *(data.0 as *mut Vec<Monitor>) };
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if unsafe { GetMonitorInfoW(handle, &mut info.monitorInfo) }.as_bool() {
            let (mut dx, mut dy) = (96u32, 96u32);
            let _ = unsafe { GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) };
            let len = info
                .szDevice
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(info.szDevice.len());
            out.push(Monitor {
                handle,
                name: String::from_utf16_lossy(&info.szDevice[..len]),
                rect: info.monitorInfo.rcMonitor,
                work: info.monitorInfo.rcWork,
                primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
                scale: dx as f32 / 96.0,
            });
        }
        TRUE
    }
    let mut out: Vec<Monitor> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(each), LPARAM(&mut out as *mut _ as isize));
    }
    out.sort_by_key(|m| (!m.primary, m.rect.left, m.rect.top));
    out
}

pub fn register_class(name: PCWSTR, proc: WNDPROC) -> Result<()> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: proc,
            hInstance: instance.into(),
            lpszClassName: name,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            // The logo embedded by build.rs (resource 1), if it is there.
            hIcon: LoadIconW(Some(instance.into()), PCWSTR(1 as _)).unwrap_or_default(),
            ..Default::default()
        };
        if RegisterClassExW(&wc) == 0 {
            return Err(Error::from_win32());
        }
        Ok(())
    }
}

/// A borderless, non-activating, always-on-top window whose pixels come
/// only from the compositor. It never steals focus from the user's apps.
pub fn create_surface_window(class: PCWSTR, title: &str, r: RECT) -> Result<HWND> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            class,
            &HSTRING::from(title),
            WS_POPUP,
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            None,
            None,
            Some(instance.into()),
            None,
        )
    }
}

/// Debug builds: windows open far from every screen, for `shot.rs`.
#[cfg(debug_assertions)]
pub static OUT_OF_SIGHT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// `r`, or out of sight when taking pictures of the interface.
fn placed(r: RECT) -> RECT {
    #[cfg(debug_assertions)]
    if OUT_OF_SIGHT.load(std::sync::atomic::Ordering::Relaxed) {
        return RECT {
            left: r.left + 12_000,
            right: r.right + 12_000,
            ..r
        };
    }
    r
}

/// A borderless, always-on-top window that can take the focus (menus,
/// which need the keyboard and must close when another window is clicked).
pub fn create_menu_window(class: PCWSTR, r: RECT) -> Result<HWND> {
    let r = placed(r);
    unsafe {
        let instance = GetModuleHandleW(None)?;
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            class,
            w!("Taskless Menu"),
            WS_POPUP,
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            None,
            None,
            Some(instance.into()),
            None,
        )
    }
}

/// A borderless, always-on-top window that never takes the focus (the
/// dock's window previews, opened on hover).
pub fn create_peek_window(class: PCWSTR, r: RECT) -> Result<HWND> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            class,
            w!("Taskless Previews"),
            WS_POPUP,
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            None,
            None,
            Some(instance.into()),
            None,
        )
    }
}

/// A borderless, always-on-top window for the Alt+Tab switcher. When
/// `activate` is true it can take the focus so games and raw-input apps stop
/// receiving mouse and keyboard input behind it; debug demos pass false.
pub fn create_switcher_window(class: PCWSTR, r: RECT, activate: bool) -> Result<HWND> {
    let r = placed(r);
    let mut ex = WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
    if !activate {
        ex |= WS_EX_NOACTIVATE;
    }
    unsafe {
        let instance = GetModuleHandleW(None)?;
        CreateWindowExW(
            ex,
            class,
            w!("Taskless Switcher"),
            WS_POPUP,
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            None,
            None,
            Some(instance.into()),
            None,
        )
    }
}

/// The settings window: a normal top-level window (it takes the focus,
/// shows in Alt+Tab, is not topmost) whose client area covers it all
/// (`WM_NCCALCSIZE`), so DWM gives it Windows 11's rounded corners and
/// shadow while the compositor draws everything inside.
pub fn create_settings_window(class: PCWSTR, title: &str, r: RECT) -> Result<HWND> {
    let r = placed(r);
    unsafe {
        let instance = GetModuleHandleW(None)?;
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP,
            class,
            &HSTRING::from(title),
            WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            None,
            None,
            Some(instance.into()),
            None,
        )
    }
}

/// An invisible top-level window that receives broadcasts (display changes,
/// explorer restarts) that message-only windows never see.
pub fn create_host_window(class: PCWSTR) -> Result<HWND> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class,
            w!("Taskless"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        )
    }
}

pub fn x_lparam(lp: LPARAM) -> i32 {
    (lp.0 & 0xFFFF) as i16 as i32
}

pub fn y_lparam(lp: LPARAM) -> i32 {
    ((lp.0 >> 16) & 0xFFFF) as i16 as i32
}

pub fn rect_wh(r: &RECT) -> (i32, i32) {
    (r.right - r.left, r.bottom - r.top)
}

/// `rows` rows of screen pixels from `y` down, as opaque BGRA, top-down.
pub fn capture_rows(left: i32, y: i32, width: i32, rows: i32) -> Option<Vec<u8>> {
    if width <= 0 || rows <= 0 {
        return None;
    }
    unsafe {
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -rows,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let result = CreateDIBSection(Some(mem), &info, DIB_RGB_COLORS, &mut bits, None, 0)
            .ok()
            .and_then(|dib| {
                let old = SelectObject(mem, HGDIOBJ(dib.0));
                let ok = BitBlt(mem, 0, 0, width, rows, Some(screen), left, y, SRCCOPY).is_ok();
                let mut px =
                    std::slice::from_raw_parts(bits as *const u8, (width * rows) as usize * 4)
                        .to_vec();
                // The screen has no alpha channel: make every pixel opaque.
                px.as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .for_each(|p| p[3] = 255);
                SelectObject(mem, old);
                let _ = DeleteObject(HGDIOBJ(dib.0));
                ok.then_some(px)
            });
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        result
    }
}

/// Reduces a block of `rows` BGRA rows to one row: each column takes its
/// median pixel by brightness, so a band only a few pixels tall (a window's
/// top edge, a tab's border) does not decide the column's color.
pub fn column_medians(px: &[u8], width: usize, rows: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(width * 4);
    let mut column: Vec<[u8; 4]> = Vec::with_capacity(rows);
    for x in 0..width {
        column.clear();
        for y in 0..rows {
            let i = (y * width + x) * 4;
            column.push([px[i], px[i + 1], px[i + 2], px[i + 3]]);
        }
        column.sort_by_key(|p| p[0] as u32 * 29 + p[1] as u32 * 150 + p[2] as u32 * 77);
        out.extend_from_slice(&column[rows / 2]);
    }
    out
}

/// Per-channel median of BGRA pixels, sampled every few pixels.
pub fn median_color(bgra: &[u8]) -> crate::config::Color {
    let mut ch: [Vec<u8>; 3] = Default::default();
    for p in bgra.as_chunks::<4>().0.iter().step_by(3) {
        ch[0].push(p[2]);
        ch[1].push(p[1]);
        ch[2].push(p[0]);
    }
    let mid = |v: &mut Vec<u8>| {
        v.sort_unstable();
        v.get(v.len() / 2).copied().unwrap_or(0)
    };
    let (r, g, b) = (mid(&mut ch[0]), mid(&mut ch[1]), mid(&mut ch[2]));
    crate::config::Color::rgba(r, g, b, 255)
}

/// Sets the clickable area of a window to the union of `rects`; clicks
/// outside fall through to the windows below.
pub fn set_hit_regions(hwnd: HWND, rects: &[RECT]) {
    unsafe {
        let mut region: Option<HRGN> = None;
        for r in rects {
            let part = CreateRectRgn(r.left, r.top, r.right, r.bottom);
            match region {
                None => region = Some(part),
                Some(acc) => {
                    CombineRgn(Some(acc), Some(acc), Some(part), RGN_OR);
                    let _ = DeleteObject(HGDIOBJ(part.0));
                }
            }
        }
        // The system owns the region after this call.
        let _ = SetWindowRgn(hwnd, region, false);
    }
}

/// Logs the process's private memory (commit) at `stage`: where it goes.
pub fn memory_mark(stage: &str) {
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
    let mut c = PROCESS_MEMORY_COUNTERS_EX {
        cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        ..Default::default()
    };
    let ok = unsafe {
        GetProcessMemoryInfo(
            windows::Win32::System::Threading::GetCurrentProcess(),
            (&mut c as *mut PROCESS_MEMORY_COUNTERS_EX).cast(),
            c.cb,
        )
    }
    .is_ok();
    if ok {
        crate::log!("memory: {:.1} MB private {stage}", c.PrivateUsage as f64 / (1 << 20) as f64);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn column_median_ignores_a_thin_top_band() {
        // 2 columns, 8 rows: a light 3-row band at the top, dark below.
        let mut px = Vec::new();
        for y in 0..8 {
            for _ in 0..2 {
                let v = if y < 3 { 90 } else { 30 };
                px.extend_from_slice(&[v, v, v, 255]);
            }
        }
        let row = column_medians(&px, 2, 8);
        assert_eq!(&row[..4], &[30, 30, 30, 255]);
    }

    #[test]
    fn median_ignores_a_few_bright_text_pixels() {
        // A dark title bar with some white text: still dark.
        let mut px = Vec::new();
        for i in 0..300 {
            let v = if i % 10 == 0 { 255 } else { 20 };
            px.extend_from_slice(&[v, v, v, 255]);
        }
        let c = median_color(&px);
        assert_eq!((c.r, c.g, c.b), (20, 20, 20));
    }

    #[test]
    fn switcher_window_only_sets_noactivate_when_requested() {
        unsafe extern "system" fn plain(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
            unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
        }
        let class = w!("TasklessSwitcherFlagTest");
        let _ = register_class(class, Some(plain));
        let off = RECT { left: 12_000, top: 0, right: 12_200, bottom: 200 };
        let focused = create_switcher_window(class, off, true).expect("activating switcher");
        let passive = create_switcher_window(class, off, false).expect("non-activating switcher");
        let ex_focused = unsafe { GetWindowLongPtrW(focused, GWL_EXSTYLE) as u32 };
        let ex_passive = unsafe { GetWindowLongPtrW(passive, GWL_EXSTYLE) as u32 };
        unsafe {
            let _ = DestroyWindow(focused);
            let _ = DestroyWindow(passive);
        }
        assert_eq!(ex_focused & WS_EX_NOACTIVATE.0, 0);
        assert_ne!(ex_passive & WS_EX_NOACTIVATE.0, 0);
        assert_ne!(ex_focused & WS_EX_TOPMOST.0, 0);
        assert_ne!(ex_focused & WS_EX_TOOLWINDOW.0, 0);
    }
}

