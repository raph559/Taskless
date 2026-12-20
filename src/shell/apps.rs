//! Who an app is (its AppUserModelID and/or program path), what it is called,
//! what it looks like, and how to start or bring it forward.

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{DeleteObject, HGDIOBJ};
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

/// Identity of an app as seen from one of its windows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Identity {
    pub aumid: Option<String>,
    pub exe: Option<String>,
}

impl Identity {
    /// Stable key used to group windows and remember recent apps.
    pub fn key(&self) -> String {
        match (&self.aumid, &self.exe) {
            (Some(a), _) => format!("aumid:{}", a.to_lowercase()),
            (None, Some(e)) => format!("path:{}", e.to_lowercase()),
            (None, None) => String::new(),
        }
    }

    /// True when both describe the same app: the same AppUserModelID, the
    /// same program, or a program and its launcher.
    pub fn same_app(&self, other: &Identity) -> bool {
        if let (Some(a), Some(b)) = (&self.aumid, &other.aumid)
            && a.eq_ignore_ascii_case(b)
        {
            return true;
        }
        match (&self.exe, &other.exe) {
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b) || launches(a, b) || launches(b, a),
            _ => false,
        }
    }
}

/// Match identical paths, a program and its launcher, or the same
/// executable in sibling version directories. After an update this keeps the running app and its recent
/// entry together. Distinct installation folders can still contain unrelated
/// programs with the same executable name, such as `game.exe`.
pub fn same_program(a: &str, b: &str) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a.eq_ignore_ascii_case(b) || launches(a, b) || launches(b, a) {
        return true;
    }
    let (a, b) = (std::path::Path::new(a), std::path::Path::new(b));
    let same = |x: Option<&std::ffi::OsStr>, y: Option<&std::ffi::OsStr>| match (x, y) {
        (Some(x), Some(y)) => x.eq_ignore_ascii_case(y),
        _ => false,
    };
    let (Some(da), Some(db)) = (a.parent(), b.parent()) else {
        return false;
    };
    same(a.file_name(), b.file_name())
        && same(da.parent().map(|g| g.as_os_str()), db.parent().map(|g| g.as_os_str()))
        && is_version_folder(da)
        && is_version_folder(db)
}

/// A folder named after a version: "app-1.0.9274", "1.2.3".
fn is_version_folder(dir: &std::path::Path) -> bool {
    dir.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .is_some_and(|n| {
            n.as_bytes()
                .windows(3)
                .any(|w| w[0].is_ascii_digit() && w[1] == b'.' && w[2].is_ascii_digit())
        })
}

/// Whether `launcher` is the program an updater keeps above its version
/// folders: `Chat\Chat.exe` starts `Chat\app-1.0.9275\Chat.exe`. A
/// shortcut names the first, its windows belong to the second.
fn launches(launcher: &str, program: &str) -> bool {
    let (l, p) = (std::path::Path::new(launcher), std::path::Path::new(program));
    let (Some(home), Some(folder)) = (l.parent(), p.parent()) else {
        return false;
    };
    let same = |a: Option<&std::ffi::OsStr>, b: Option<&std::ffi::OsStr>| {
        a.zip(b).is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
    };
    same(l.file_name(), p.file_name())
        && same(Some(home.as_os_str()), folder.parent().map(|f| f.as_os_str()))
        && is_version_folder(folder)
}

/// The program a shortcut to `target` starts. Squirrel's shortcuts start
/// its updater and name the app in `--processStart`.
fn started_program(target: &str, args: &str) -> String {
    let named = args.split_once("--processStart").and_then(|(_, rest)| {
        // Not "--processStartAndWait".
        let rest = rest.strip_prefix(['=', ' '])?.trim_start();
        match rest.strip_prefix('"') {
            Some(quoted) => quoted.split('"').next(),
            None => rest.split_whitespace().next(),
        }
    });
    named
        .filter(|n| n.to_lowercase().ends_with(".exe") && !n.contains(['\\', '/', ':']))
        .and_then(|n| Some(std::path::Path::new(target).parent()?.join(n)))
        .map_or_else(|| target.to_string(), |p| p.to_string_lossy().into_owned())
}

/// For a program in a version folder that an updater manages: its latest
/// version of the same series, and the launcher naming them all. Updates
/// delete the folder of the version that was pinned. None for versions
/// installed side by side, which are separate apps.
fn updated_program(path: &str) -> Option<(String, String)> {
    let program = std::path::Path::new(path);
    let (file, folder) = (program.file_name()?, program.parent()?);
    let home = folder.parent()?;
    if !is_version_folder(folder) || !home.join("Update.exe").is_file() {
        return None;
    }
    // "app-1.0.9275": its series and its numbers.
    let parts = |name: &str| {
        let at = name.find(|c: char| c.is_ascii_digit()).unwrap_or(name.len());
        let numbers: Vec<u64> = name[at..]
            .split(|c: char| !c.is_ascii_digit())
            .filter_map(|n| n.parse().ok())
            .collect();
        (name[..at].to_lowercase(), numbers)
    };
    let series = parts(&folder.file_name()?.to_string_lossy()).0;
    let latest = std::fs::read_dir(home)
        .ok()?
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|dir| is_version_folder(dir) && dir.join(file).is_file())
        .filter_map(|dir| {
            let (prefix, numbers) = parts(&dir.file_name()?.to_string_lossy());
            (prefix == series).then_some((numbers, dir))
        })
        .max()?
        .1;
    Some((
        latest.join(file).to_string_lossy().into_owned(),
        home.join(file).to_string_lossy().into_owned(),
    ))
}

/// Everything the dock needs to show and start an app.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppInfo {
    pub identity: Identity,
    pub name: String,
    /// Passed to ShellExecute to start the app.
    pub launch: String,
    /// Shell parsing name whose icon represents the app.
    pub icon: String,
}

const APPS_FOLDER: &str = "shell:AppsFolder\\";
const EXPLORER_AUMID: &str = "Microsoft.Windows.Explorer";

/// Shell surfaces that can look like apps for a moment (Start, Search, the
/// lock screen, the touch keyboard). They never belong in the dock.
pub fn is_shell_app(key: &str) -> bool {
    const SHELL: &[&str] = &[
        "startmenuexperiencehost",
        "microsoftwindows.client.cbs",
        "shellexperiencehost",
        "searchhost",
        "textinputhost",
        "lockapp",
        "inputapp",
    ];
    let key = key.to_lowercase();
    SHELL.iter().any(|s| key.contains(s))
}

/// A window's title, used to name apps whose program is a generic helper.
pub fn window_title(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetWindowTextW(hwnd, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..n])
}

/// Some apps run their windows from a helper process ("Steam Client
/// WebHelper"); the window title names them better.
pub fn better_name(name: &str, title: &str) -> String {
    let lower = name.to_lowercase();
    let generic = name.is_empty() || lower.contains("helper") || lower.contains("host");
    if generic && !title.trim().is_empty() && title.chars().count() <= 32 {
        title.trim().to_string()
    } else {
        name.to_string()
    }
}

/// Resolves a pinned entry: a shortcut, a program, or an AppsFolder item.
pub fn resolve_entry(entry: &str) -> Option<AppInfo> {
    let entry = entry.trim();
    let lower = entry.to_lowercase();
    if lower.starts_with(&APPS_FOLDER.to_lowercase()) {
        let aumid = entry[APPS_FOLDER.len()..].to_string();
        let name = display_name(entry).unwrap_or_else(|| aumid.clone());
        return Some(AppInfo {
            identity: Identity {
                aumid: Some(aumid),
                exe: None,
            },
            name,
            launch: entry.to_string(),
            icon: entry.to_string(),
        });
    }
    let mut path = expand_env(entry);
    let mut exe = path.clone();
    if lower.ends_with(".exe")
        && let Some((latest, launcher)) = updated_program(&path)
    {
        (path, exe) = (latest, launcher);
    }
    if !std::path::Path::new(&path).exists() {
        return None;
    }
    if lower.ends_with(".lnk") {
        let (exe, aumid) = read_shortcut(&path).unwrap_or_default();
        let name = std::path::Path::new(&path)
            .file_stem()?
            .to_string_lossy()
            .into_owned();
        return Some(AppInfo {
            identity: Identity { aumid, exe },
            name,
            launch: path.clone(),
            icon: path,
        });
    }
    let name = file_description(&path).unwrap_or_else(|| stem(&path));
    Some(AppInfo {
        identity: Identity {
            aumid: None,
            exe: Some(exe),
        },
        name,
        launch: path.clone(),
        icon: path,
    })
}

/// Builds the app info for a running window's identity.
pub fn describe(identity: &Identity) -> AppInfo {
    if let Some(aumid) = &identity.aumid {
        let item = format!("{APPS_FOLDER}{aumid}");
        if let Some(name) = display_name(&item) {
            return AppInfo {
                identity: identity.clone(),
                name,
                launch: item.clone(),
                icon: item,
            };
        }
    }
    let exe = identity.exe.clone().unwrap_or_default();
    AppInfo {
        identity: identity.clone(),
        name: file_description(&exe).unwrap_or_else(|| stem(&exe)),
        launch: exe.clone(),
        icon: exe,
    }
}

/// File Explorer, as its windows are identified (the Recycle Bin opens in
/// one).
pub fn explorer_identity() -> Identity {
    Identity {
        aumid: Some(EXPLORER_AUMID.to_string()),
        exe: None,
    }
}

pub fn window_identity(hwnd: HWND) -> Identity {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    let mut exe = process_path(pid);
    // Some apps draw their windows from a helper process installed below the
    // app's own folder (Steam's steamwebhelper.exe, started by steam.exe).
    // The app is the parent: that is what to launch, name and show.
    if let Some(parent) = exe.as_deref().and_then(|e| owning_app(pid, e)) {
        exe = Some(parent);
    }
    let mut aumid = window_aumid(hwnd);
    // Store apps draw inside a frame owned by ApplicationFrameHost; the app
    // itself is the process behind the frame's CoreWindow child.
    if exe
        .as_deref()
        .is_some_and(|e| e.to_lowercase().ends_with("\\applicationframehost.exe"))
        && let Some(child_pid) = core_window_pid(hwnd, pid)
    {
        exe = process_path(child_pid).or(exe);
        aumid = aumid.or_else(|| process_aumid(child_pid));
    }
    if aumid.is_none() {
        aumid = process_aumid(pid);
    }
    // File Explorer windows have no explicit ID, but the File Explorer pin
    // uses this one, so give it to them for the two to match.
    if aumid.is_none()
        && exe
            .as_deref()
            .is_some_and(|e| e.to_lowercase().ends_with("\\windows\\explorer.exe"))
    {
        aumid = Some(EXPLORER_AUMID.to_string());
    }
    Identity { aumid, exe }
}

/// The parent process's program, when the parent lives in a folder above
/// `exe`'s folder (and outside Windows itself).
fn owning_app(pid: u32, exe: &str) -> Option<String> {
    let parent = process_path(parent_pid(pid)?)?;
    is_helper_of(exe, &parent).then_some(parent)
}

/// True when `child` is installed in a subfolder of `parent`'s folder, the
/// layout of an app and its helper processes. A launcher's own library of
/// apps is not: Steam starts its games from `steamapps` below its folder,
/// and they are apps of their own.
pub fn is_helper_of(child: &str, parent: &str) -> bool {
    let dir = |p: &str| {
        std::path::Path::new(p)
            .parent()
            .map(|d| d.to_string_lossy().to_lowercase())
    };
    let (Some(child_dir), Some(parent_dir)) = (dir(child), dir(parent)) else {
        return false;
    };
    let windir = std::env::var("WINDIR")
        .unwrap_or_else(|_| r"C:\Windows".into())
        .to_lowercase();
    let below = format!("{parent_dir}\\");
    !parent_dir.starts_with(&windir)
        && child_dir != parent_dir
        && child_dir.starts_with(&below)
        && !child_dir[below.len()..].starts_with("steamapps\\")
}

/// The program of a process's parent.
pub fn parent_process_path(pid: u32) -> Option<String> {
    process_path(parent_pid(pid)?)
}

fn parent_pid(pid: u32) -> Option<u32> {
    use windows::Win32::System::Diagnostics::ToolHelp::*;
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = None;
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        while more {
            if entry.th32ProcessID == pid {
                found = Some(entry.th32ParentProcessID);
                break;
            }
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
        found.filter(|&p| p != 0 && p != pid)
    }
}

fn window_aumid(hwnd: HWND) -> Option<String> {
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(hwnd).ok()?;
        store_string(&store, &PKEY_AppUserModel_ID)
    }
}

fn store_string(store: &IPropertyStore, key: &PROPERTYKEY) -> Option<String> {
    unsafe {
        let value = store.GetValue(key).ok()?;
        let s = PropVariantToStringAlloc(&value).ok()?;
        let out = s.to_string().ok();
        CoTaskMemFree(Some(s.0 as _));
        out.filter(|s| !s.is_empty())
    }
}

pub fn process_path(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok =
            QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(h);
        ok.ok()?;
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    }
}

/// The AppUserModelID of a packaged (Store/MSIX) process.
fn process_aumid(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let status = GetApplicationUserModelId(h, &mut len, Some(PWSTR(buf.as_mut_ptr())));
        let _ = CloseHandle(h);
        if status != ERROR_SUCCESS || len == 0 {
            return None;
        }
        Some(String::from_utf16_lossy(&buf[..len as usize - 1]))
    }
}

fn core_window_pid(frame: HWND, frame_pid: u32) -> Option<u32> {
    struct Search {
        frame_pid: u32,
        found: Option<u32>,
    }
    unsafe extern "system" fn each(hwnd: HWND, data: LPARAM) -> BOOL {
        let s = unsafe { &mut *(data.0 as *mut Search) };
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if pid != s.frame_pid {
            s.found = Some(pid);
            return FALSE;
        }
        TRUE
    }
    let mut s = Search {
        frame_pid,
        found: None,
    };
    unsafe {
        let _ = EnumChildWindows(Some(frame), Some(each), LPARAM(&mut s as *mut _ as isize));
    }
    s.found
}

fn read_shortcut(path: &str) -> Option<(Option<String>, Option<String>)> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        link.cast::<IPersistFile>()
            .ok()?
            .Load(&HSTRING::from(path), STGM_READ)
            .ok()?;
        let mut buf = [0u16; 1024];
        let exe = link
            .GetPath(&mut buf, std::ptr::null_mut(), 0)
            .ok()
            .map(|_| {
                String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(0)])
            })
            .filter(|s| !s.is_empty());
        let mut args = [0u16; 1024];
        let args = match link.GetArguments(&mut args) {
            Ok(()) => String::from_utf16_lossy(&args[..args.iter().position(|&c| c == 0).unwrap_or(0)]),
            Err(_) => String::new(),
        };
        let exe = exe.map(|e| started_program(&e, &args));
        let aumid = link
            .cast::<IPropertyStore>()
            .ok()
            .and_then(|s| store_string(&s, &PKEY_AppUserModel_ID));
        Some((exe, aumid))
    }
}

fn display_name(parsing: &str) -> Option<String> {
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(parsing), None).ok()?;
        let name = item.GetDisplayName(SIGDN_NORMALDISPLAY).ok()?;
        let out = name.to_string().ok();
        CoTaskMemFree(Some(name.0 as _));
        out
    }
}

/// The "File description" from a program's version resource, which is the
/// friendly name Windows shows ("Google Chrome" for chrome.exe).
fn file_description(exe: &str) -> Option<String> {
    unsafe {
        let path = HSTRING::from(exe);
        let size = GetFileVersionInfoSizeW(&path, None);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(&path, None, size, data.as_mut_ptr().cast()).ok()?;
        let mut ptr = std::ptr::null_mut();
        let mut len = 0u32;
        if !VerQueryValueW(
            data.as_ptr().cast(),
            w!("\\VarFileInfo\\Translation"),
            &mut ptr,
            &mut len,
        )
        .as_bool()
            || len < 4
        {
            return None;
        }
        let lang = *(ptr as *const u16);
        let codepage = *(ptr as *const u16).add(1);
        let key = HSTRING::from(format!(
            "\\StringFileInfo\\{lang:04x}{codepage:04x}\\FileDescription"
        ));
        if !VerQueryValueW(data.as_ptr().cast(), &key, &mut ptr, &mut len).as_bool() || len == 0 {
            return None;
        }
        let text = std::slice::from_raw_parts(ptr as *const u16, len as usize);
        let end = text.iter().position(|&c| c == 0).unwrap_or(text.len());
        Some(String::from_utf16_lossy(&text[..end]).trim().to_string()).filter(|s| !s.is_empty())
    }
}

/// A program's name for people: its file description ("Discord"), else
/// its file name without the extension.
pub fn program_name(exe: &str) -> String {
    file_description(exe).unwrap_or_else(|| stem(exe))
}

fn stem(path: &str) -> String {
    std::path::Path::new(path)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn expand_env(s: &str) -> String {
    if !s.contains('%') {
        return s.to_string();
    }
    unsafe {
        let src = HSTRING::from(s);
        let mut buf = vec![0u16; 2048];
        let n =
            windows::Win32::System::Environment::ExpandEnvironmentStringsW(&src, Some(&mut buf));
        if n == 0 || n as usize > buf.len() {
            return s.to_string();
        }
        String::from_utf16_lossy(&buf[..n as usize - 1])
    }
}

/// Shortcuts pinned to the Windows taskbar, oldest pin first.
pub fn taskbar_pins() -> Vec<String> {
    let Some(appdata) = std::env::var_os("APPDATA") else {
        return Vec::new();
    };
    let dir = std::path::PathBuf::from(appdata)
        .join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar");
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut pins: Vec<(std::time::SystemTime, String)> = entries
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.path()
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("lnk"))
        })
        .map(|e| {
            let t = e
                .metadata()
                .and_then(|m| m.created())
                .unwrap_or(std::time::UNIX_EPOCH);
            (t, e.path().to_string_lossy().into_owned())
        })
        .collect();
    pins.sort();
    pins.into_iter().map(|(_, p)| p).collect()
}

/// The icon for a shell parsing name as a 32-bpp bitmap of `px` pixels.
/// The caller owns the returned HBITMAP.
pub fn icon_bitmap(source: &str, px: i32) -> Option<windows::Win32::Graphics::Gdi::HBITMAP> {
    // Store apps: the shell draws their logo on a colored "plate" (the
    // tile background). Their packages ship an unplated logo; use it.
    if let Some(logo) = source
        .strip_prefix(APPS_FOLDER)
        .or_else(|| source.strip_prefix("shell:appsfolder\\"))
        .and_then(packaged_logo)
    {
        return image_bitmap(&logo, px, true);
    }
    // A program: its own icon, read from the file at the size asked. The
    // shell's image for some (Gigabyte's GCC.exe, which ships a 256 px
    // icon) was a small icon inside a framed square.
    if let Some(bitmap) = exe_icon(source, px) {
        return Some(bitmap);
    }
    image_bitmap(source, px, false)
}

/// The icon a program file carries, drawn at `px` into a 32-bpp
/// (premultiplied) bitmap. None for anything but an existing .exe.
fn exe_icon(path: &str, px: i32) -> Option<windows::Win32::Graphics::Gdi::HBITMAP> {
    use windows::Win32::Graphics::Gdi::*;
    if !path.to_lowercase().ends_with(".exe") || !std::path::Path::new(path).is_file() {
        return None;
    }
    unsafe {
        let mut icon = HICON::default();
        SHDefExtractIconW(
            &HSTRING::from(path),
            0,
            0,
            Some(&mut icon),
            None,
            px as u32 & 0xFFFF,
        )
        .ok()
        .ok()?;
        if icon.is_invalid() {
            return None;
        }
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: px,
                biHeight: -px,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let out = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
            .ok()
            .and_then(|dib| {
                let old = SelectObject(dc, HGDIOBJ(dib.0));
                let drawn = DrawIconEx(dc, 0, 0, icon, px, px, 0, None, DI_NORMAL).is_ok();
                SelectObject(dc, old);
                let _ = GdiFlush();
                // For icons without an alpha channel, use the mask to
                // recover visible pixels. The shell fallback can add a frame.
                let px_data =
                    std::slice::from_raw_parts(bits as *const u8, (px * px * 4) as usize);
                let visible = px_data.as_chunks::<4>().0.iter().any(|p| p[3] != 0);
                if drawn && (visible || alpha_from_mask(dc, icon, px, &info, bits)) {
                    Some(dib)
                } else {
                    let _ = DeleteObject(HGDIOBJ(dib.0));
                    None
                }
            });
        let _ = DeleteDC(dc);
        ReleaseDC(None, screen);
        let _ = DestroyIcon(icon);
        out
    }
}

/// Gives `bits` (an icon drawn with no alpha channel, `px` square) the
/// alpha its 1-bit mask describes: opaque where the mask is black. True if
/// any pixel shows.
unsafe fn alpha_from_mask(
    dc: windows::Win32::Graphics::Gdi::HDC,
    icon: HICON,
    px: i32,
    info: &windows::Win32::Graphics::Gdi::BITMAPINFO,
    bits: *mut core::ffi::c_void,
) -> bool {
    use windows::Win32::Graphics::Gdi::*;
    let n = (px * px * 4) as usize;
    unsafe {
        let mut mask_bits = std::ptr::null_mut();
        let Ok(mask) = CreateDIBSection(Some(dc), info, DIB_RGB_COLORS, &mut mask_bits, None, 0)
        else {
            return false;
        };
        // White (hidden) wherever the mask does not draw.
        std::ptr::write_bytes(mask_bits as *mut u8, 0xFF, n);
        let old = SelectObject(dc, HGDIOBJ(mask.0));
        let drawn = DrawIconEx(dc, 0, 0, icon, px, px, 0, None, DI_MASK).is_ok();
        SelectObject(dc, old);
        let _ = GdiFlush();
        let mut shown = false;
        if drawn {
            let mask_px = std::slice::from_raw_parts(mask_bits as *const u8, n);
            let color = std::slice::from_raw_parts_mut(bits as *mut u8, n);
            for (c, m) in color
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(mask_px.as_chunks::<4>().0)
            {
                if m[0] < 128 {
                    c[3] = 255;
                    shown = true;
                } else {
                    c.fill(0);
                }
            }
        }
        let _ = DeleteObject(HGDIOBJ(mask.0));
        shown
    }
}

/// The image for a shell item: its icon, or for an image file, the image.
fn image_bitmap(
    source: &str,
    px: i32,
    picture: bool,
) -> Option<windows::Win32::Graphics::Gdi::HBITMAP> {
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(source), None).ok()?;
        let factory: IShellItemImageFactory = item.cast().ok()?;
        let flags = if picture {
            SIIGBF_THUMBNAILONLY
        } else {
            SIIGBF_ICONONLY
        } | SIIGBF_BIGGERSIZEOK;
        factory.GetImage(SIZE { cx: px, cy: px }, flags).ok()
    }
}

/// Path of the logo of a packaged app (`Family!AppId`) among those its
/// manifest declares (app icon, tile logos): see [`best_logo`].
pub fn packaged_logo(aumid: &str) -> Option<String> {
    let (family, app_id) = aumid.split_once('!')?;
    let install = package_path(family)?;
    let root = std::path::Path::new(&install);
    let manifest = std::fs::read_to_string(root.join("AppxManifest.xml")).ok()?;
    let mut candidates: Vec<(String, u32, bool)> = Vec::new();
    for (logo, base) in manifest_logos(&manifest, app_id) {
        let logo_path = root.join(logo.replace('/', "\\"));
        let (Some(dir), Some(stem)) = (logo_path.parent(), logo_path.file_stem()) else {
            continue;
        };
        let stem = stem.to_string_lossy().to_lowercase();
        let ext = logo_path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for name in entries
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
        {
            if let Some((px, unplated)) = logo_variant(&name, &stem, &ext, base) {
                candidates.push((dir.join(&name).to_string_lossy().into_owned(), px, unplated));
            }
        }
    }
    best_logo(candidates)
}

/// The logo to show among `(path, px, unplated)` candidates: the largest
/// unplated one of at least [`SHARP_UNPLATED`] pixels, else the largest.
/// Unplated variants come first because tile logos may carry their plate in
/// the file itself: Spotify's 1240 px tile is an opaque green square with a
/// small logo, its 256 px unplated icon the real one. A small unplated icon
/// would be blurred in the dock, so PowerShell (48 px at most) keeps its
/// transparent 150 px tile.
pub fn best_logo(candidates: Vec<(String, u32, bool)>) -> Option<String> {
    candidates
        .into_iter()
        .max_by_key(|(_, px, unplated)| (*unplated && *px >= SHARP_UNPLATED, *px))
        .map(|(path, _, _)| path)
}

const SHARP_UNPLATED: u32 = 128;

fn package_path(family: &str) -> Option<String> {
    use windows::Win32::Storage::Packaging::Appx::{
        GetPackagePathByFullName, GetPackagesByPackageFamily,
    };
    unsafe {
        let family = HSTRING::from(family);
        let (mut count, mut len) = (0u32, 0u32);
        let _ = GetPackagesByPackageFamily(&family, &mut count, None, &mut len, None);
        if count == 0 || len == 0 {
            return None;
        }
        let mut names = vec![PWSTR::null(); count as usize];
        let mut buffer = vec![0u16; len as usize];
        if GetPackagesByPackageFamily(
            &family,
            &mut count,
            Some(names.as_mut_ptr()),
            &mut len,
            Some(PWSTR(buffer.as_mut_ptr())),
        ) != ERROR_SUCCESS
        {
            return None;
        }
        let full = names.first()?.to_string().ok()?;
        let mut plen = 0u32;
        let _ = GetPackagePathByFullName(&HSTRING::from(full.as_str()), &mut plen, None);
        let mut path = vec![0u16; plen as usize];
        if GetPackagePathByFullName(
            &HSTRING::from(full.as_str()),
            &mut plen,
            Some(PWSTR(path.as_mut_ptr())),
        ) != ERROR_SUCCESS
        {
            return None;
        }
        Some(String::from_utf16_lossy(
            &path[..plen.saturating_sub(1) as usize],
        ))
    }
}

/// The logos application `app_id` declares in an AppxManifest.xml, with
/// each one's nominal size in pixels at 100 % scale.
pub fn manifest_logos(manifest: &str, app_id: &str) -> Vec<(String, u32)> {
    let Some(start) = manifest.find(&format!("Id=\"{app_id}\"")) else {
        return Vec::new();
    };
    let rest = &manifest[start..];
    let rest = &rest[..rest.find("</Application>").unwrap_or(rest.len())];
    [
        ("Square44x44Logo", 44),
        ("Square150x150Logo", 150),
        ("Square310x310Logo", 310),
    ]
    .iter()
    .filter_map(|(attr, base)| {
        let key = format!("{attr}=\"");
        let at = rest.find(&key)? + key.len();
        let end = rest[at..].find('"')?;
        Some((rest[at..at + end].to_string(), *base))
    })
    .collect()
}

/// If `name` is a variant of the logo `stem.ext` (plain, `targetsize-N`,
/// `scale-S`, `altform-unplated`), its size in pixels and whether it is
/// unplated. High-contrast and light-theme variants are skipped.
pub fn logo_variant(name: &str, stem: &str, ext: &str, base: u32) -> Option<(u32, bool)> {
    let l = name.to_lowercase();
    if !(l.starts_with(&format!("{stem}.")) && l.ends_with(&format!(".{ext}"))) {
        return None;
    }
    if l.contains("contrast-") || l.contains("lightunplated") {
        return None;
    }
    let mut px = base;
    for part in l.split(['.', '_']) {
        if let Some(n) = part
            .strip_prefix("targetsize-")
            .and_then(|v| v.parse::<u32>().ok())
        {
            px = n;
        } else if let Some(s) = part
            .strip_prefix("scale-")
            .and_then(|v| v.parse::<u32>().ok())
        {
            px = base * s / 100;
        }
    }
    Some((px, l.contains("altform-unplated")))
}

pub fn free_bitmap(b: windows::Win32::Graphics::Gdi::HBITMAP) {
    unsafe {
        let _ = DeleteObject(HGDIOBJ(b.0));
    }
}

/// An app of Windows's "All apps" list (`shell:AppsFolder`), Store apps
/// included: its name, and the target that starts it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartApp {
    pub name: String,
    pub target: String,
    /// The shell item whose icon shows it.
    pub icon: String,
}

/// Windows's "All apps", sorted by name, without the uninstallers and
/// documentation links some installers add. Needs COM on the calling
/// thread; takes some tens of milliseconds.
pub fn start_apps() -> Vec<StartApp> {
    let mut apps = Vec::new();
    unsafe {
        let Ok(folder) =
            SHGetKnownFolderItem::<IShellItem>(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)
        else {
            return apps;
        };
        let Ok(items) = folder.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems) else {
            return apps;
        };
        loop {
            let mut one = [None];
            let mut fetched = 0u32;
            if items.Next(&mut one, Some(&mut fetched)).is_err() || fetched == 0 {
                break;
            }
            let Some(item) = one[0].take() else { break };
            let text = |kind| {
                item.GetDisplayName(kind).ok().map(|p| {
                    let s = p.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(p.0 as *const _));
                    s
                })
            };
            let (Some(name), Some(parsing)) = (text(SIGDN_NORMALDISPLAY), text(SIGDN_PARENTRELATIVEPARSING))
            else {
                continue;
            };
            if keeps_in_start(&name, &parsing) {
                let target = format!("{APPS_FOLDER}{parsing}");
                apps.push(StartApp {
                    name,
                    icon: target.clone(),
                    target,
                });
            }
        }
    }
    apps.sort_by_key(|a| a.name.to_lowercase());
    apps.dedup_by(|a, b| a.name == b.name && a.target == b.target);
    apps
}

/// Not an app to launch: an uninstaller, a readme, a web link.
fn keeps_in_start(name: &str, parsing: &str) -> bool {
    let n = name.to_lowercase();
    let p = parsing.to_lowercase();
    let documents = [
        ".url", ".txt", ".chm", ".pdf", ".htm", ".html", ".rtf", ".ini", ".log", ".md", ".hlp",
    ];
    !(name.trim().is_empty()
        || n.contains("uninstall")
        || n.contains("désinstall")
        || n.contains("desinstall")
        || p.contains("uninst")
        || n.starts_with("readme")
        || documents.iter().any(|d| p.ends_with(d))
        || p.starts_with("http:")
        || p.starts_with("https:"))
}

pub fn launch(target: &str) {
    try_launch(target);
}

/// Starts `target`. Returns false if the shell refused.
pub fn try_launch(target: &str) -> bool {
    unsafe {
        // Taskless never takes the focus, so Windows would not let the app it
        // starts come to the front: the window would open behind the current
        // one, invisible without a taskbar. The click gave us the right to
        // pass the foreground on.
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        // Launch in the program's directory, as Explorer does. Some apps
        // resolve assets relative to their working directory on startup.
        let path = std::path::Path::new(target);
        let folder = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
            .then(|| path.parent())
            .flatten()
            .filter(|p| p.is_absolute())
            .map(|p| HSTRING::from(p.as_os_str()));
        let r = ShellExecuteW(
            None,
            w!("open"),
            &HSTRING::from(target),
            None,
            folder.as_ref().map(|f| PCWSTR(f.as_ptr())).unwrap_or(PCWSTR::null()),
            SW_SHOWNORMAL,
        );
        let ok = (r.0 as isize) > 32;
        if !ok {
            crate::log!("could not launch {target:?} (code {})", r.0 as isize);
        }
        ok
    }
}

/// Open File Explorer at its default location (This PC or Home).
/// Use its "Open in new window" command because Windows 11 can otherwise
/// reuse an existing window and open the folder in a tab.
pub fn new_explorer_window() -> bool {
    use windows::Win32::System::Registry::*;
    use windows::Win32::UI::Shell::Common::ITEMIDLIST;
    unsafe {
        let mut launch_to = 0u32;
        let mut size = size_of::<u32>() as u32;
        let _ = RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced"),
            w!("LaunchTo"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut launch_to as *mut u32).cast()),
            Some(&mut size),
        );
        let place = if launch_to == 1 {
            w!("shell:::{20D04FE0-3AEA-1069-A2D8-08002B30309D}")
        } else {
            w!("shell:::{f874310e-b6b7-47dc-bc84-b9e6b38f5903}")
        };
        let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
        let parsed = SHParseDisplayName(place, None, &mut pidl, 0, None).is_ok();
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_IDLIST | SEE_MASK_FLAG_NO_UI,
            lpVerb: w!("opennewwindow"),
            lpIDList: pidl.cast(),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        let ok = parsed && ShellExecuteExW(&mut info).is_ok();
        if !pidl.is_null() {
            windows::Win32::System::Com::CoTaskMemFree(Some(pidl as *const _));
        }
        if ok {
            return true;
        }
        crate::log!("new File Explorer window: its command was refused, explorer /n instead");
        try_launch_with("explorer.exe", "/n")
    }
}

/// `try_launch` with arguments.
pub fn try_launch_with(target: &str, args: &str) -> bool {
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        let r = ShellExecuteW(
            None,
            w!("open"),
            &HSTRING::from(target),
            &HSTRING::from(args),
            None,
            SW_SHOWNORMAL,
        );
        (r.0 as isize) > 32
    }
}

/// Brings a window to the front, restoring it if minimized.
/// Whether `window` belongs to an elevated process (run as
/// administrator, like Task Manager) while Taskless is not. Windows then
/// ignores what Taskless asks of it (UIPI): moves, restores, closes,
/// turning its animations off.
pub fn is_elevated(window: HWND) -> bool {
    static OURS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *OURS.get_or_init(|| process_elevated(unsafe { GetCurrentProcessId() }).unwrap_or(false)) {
        return false;
    }
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
    pid != 0 && process_elevated(pid).unwrap_or(false)
}

/// Whether Windows refuses Taskless on `window` (an elevated app's) and
/// the admin helper is not there to do it instead.
pub fn is_restricted(window: HWND) -> bool {
    is_elevated(window) && !super::elevated::ready()
}

/// An always-on-top window (Task Manager's option).
pub fn always_on_top(window: HWND) -> bool {
    unsafe { GetWindowLongW(window, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0 }
}

/// Keep native minimize and restore animations for restricted windows
/// and elevated always-on-top windows. An elevated window can appear
/// above the genie while its contents are still blank, even when Taskless
/// tries to raise the animation overlay.
pub fn keeps_own_animations(window: HWND) -> bool {
    is_restricted(window) || (is_elevated(window) && always_on_top(window))
}

pub fn process_elevated(pid: u32) -> Option<bool> {
    use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut token = HANDLE::default();
        let opened = OpenProcessToken(process, TOKEN_QUERY, &mut token).is_ok();
        let _ = CloseHandle(process);
        if !opened {
            return None;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut len = 0u32;
        let read = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut _ as *mut _),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        );
        let _ = CloseHandle(token);
        read.ok()?;
        Some(elevation.TokenIsElevated != 0)
    }
}

pub fn activate(hwnd: HWND) {
    if is_elevated(hwnd) && super::elevated::restore(hwnd) {
        return;
    }
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
            if IsIconic(hwnd).as_bool() {
                // Refused (an elevated window): the switch Alt+Tab makes.
                SwitchToThisWindow(hwnd, true);
                crate::log!(
                    "restore of window {:?} refused{}, switched to it: {}",
                    hwnd.0,
                    if is_elevated(hwnd) { " (an elevated app)" } else { "" },
                    if IsIconic(hwnd).as_bool() { "still minimized" } else { "restored" }
                );
            }
        }
        if !SetForegroundWindow(hwnd).as_bool() {
            // Windows only lets the process that received the last input
            // change the foreground; a no-op key event makes that us.
            tap_key(VK_MENU);
            if !SetForegroundWindow(hwnd).as_bool() {
                crate::log!("could not bring window {:?} to the front", hwnd.0);
            }
        }
    }
}

pub fn minimize(hwnd: HWND) {
    if is_elevated(hwnd) && super::elevated::minimize(hwnd) {
        return;
    }
    unsafe {
        let _ = ShowWindow(hwnd, SW_MINIMIZE);
    }
}

pub fn close(hwnd: HWND) {
    if is_elevated(hwnd) {
        if super::elevated::close(hwnd) {
            return;
        }
        crate::log!(
            "close of window {:?}: an elevated app, Windows will ignore it \
             (the admin helper is off)",
            hwnd.0
        );
    }
    unsafe {
        let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

fn key(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                dwFlags: if up {
                    KEYEVENTF_KEYUP
                } else {
                    KEYBD_EVENT_FLAGS(0)
                },
                ..Default::default()
            },
        },
    }
}

pub fn tap_key(vk: VIRTUAL_KEY) {
    unsafe {
        SendInput(&[key(vk, false), key(vk, true)], size_of::<INPUT>() as i32);
    }
}

/// Presses a Windows-key shortcut, e.g. Win+A for Quick Settings.
pub fn win_shortcut(vk: Option<VIRTUAL_KEY>) {
    let mut inputs = vec![key(VK_LWIN, false)];
    if let Some(vk) = vk {
        inputs.push(key(vk, false));
        inputs.push(key(vk, true));
    }
    inputs.push(key(VK_LWIN, true));
    unsafe {
        SendInput(&inputs, size_of::<INPUT>() as i32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_leaves_out_uninstallers_and_documents() {
        assert!(keeps_in_start("Steam", "{7C5A40EF}\\Steam\\steam.exe"));
        assert!(keeps_in_start("Calculatrice", "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"));
        assert!(!keeps_in_start("Uninstall Foo", "C:\\Foo\\unins000.exe"));
        assert!(!keeps_in_start("Désinstaller Bar", "C:\\Bar\\remove.exe"));
        assert!(!keeps_in_start("Foo Help", "C:\\Foo\\help.chm"));
        assert!(!keeps_in_start("Foo website", "https://foo.example/"));
    }

    fn id(aumid: Option<&str>, exe: Option<&str>) -> Identity {
        Identity {
            aumid: aumid.map(String::from),
            exe: exe.map(String::from),
        }
    }

    #[test]
    fn one_program_across_version_folders() {
        let old = r"C:\Users\me\AppData\Local\Discord\app-1.0.9274\Discord.exe";
        let new = r"C:\Users\me\AppData\Local\Discord\phoenix-2.0.101652\Discord.exe";
        assert!(same_program(old, new));
        assert!(same_program(new, &new.to_lowercase()));
        // Two games' programs, in folders that are not versions.
        assert!(!same_program(
            r"C:\Steam\steamapps\common\A\game.exe",
            r"C:\Steam\steamapps\common\B\game.exe"
        ));
        // Another program in a version folder.
        assert!(!same_program(old, r"C:\Users\me\AppData\Local\Discord\app-1.0.9274\Update.exe"));
        // Version folders of two installs.
        assert!(!same_program(old, r"C:\Other\Discord\app-1.0.9275\Discord.exe"));
        assert!(!same_program("shell:AppsFolder\\steam://rungameid/123456", old));
        assert!(!same_program("", ""));
    }

    #[test]
    fn same_app_by_aumid_or_path() {
        let discord_pin = id(
            Some("com.squirrel.Discord.Discord"),
            Some(r"C:\U\Discord\Update.exe"),
        );
        let discord_win = id(
            Some("com.squirrel.discord.discord"),
            Some(r"C:\U\Discord\app-1\Discord.exe"),
        );
        assert!(discord_pin.same_app(&discord_win));
        let chrome_pin = id(
            None,
            Some(r"C:\Program Files\Google\Chrome\Application\chrome.exe"),
        );
        let chrome_win = id(
            Some("Chrome"),
            Some(r"c:\program files\google\chrome\application\CHROME.EXE"),
        );
        assert!(chrome_pin.same_app(&chrome_win));
        assert!(!chrome_pin.same_app(&discord_win));
    }

    #[test]
    fn a_launcher_is_the_program_it_keeps_in_version_folders() {
        let launcher = id(Some("com.squirrel.Chat.Chat"), Some(r"C:\U\Chat\Chat.exe"));
        let window = id(None, Some(r"C:\U\Chat\app-1.0.9275\chat.exe"));
        assert!(launcher.same_app(&window));
        assert!(window.same_app(&launcher));
        assert!(same_program(r"C:\U\Chat\Chat.exe", r"C:\U\Chat\app-1.0.9275\Chat.exe"));
        // Another program of that folder, a folder that is not a version,
        // one further down, and two versions installed side by side.
        for (a, b) in [
            (r"C:\U\Chat\Chat.exe", r"C:\U\Chat\app-1.0.9275\Helper.exe"),
            (r"C:\U\Chat\Chat.exe", r"C:\U\Chat\bin\Chat.exe"),
            (r"C:\U\Chat\Chat.exe", r"C:\U\Chat\app-1.0.9275\bin\Chat.exe"),
            (r"C:\P\Paint 4.2\paint.exe", r"C:\P\Paint 5.2\paint.exe"),
        ] {
            assert!(!id(None, Some(a)).same_app(&id(None, Some(b))), "{a} {b}");
        }
    }

    #[test]
    fn a_shortcut_to_an_updater_names_the_program_it_starts() {
        let update = r"C:\U\Chat\Update.exe";
        assert_eq!(started_program(update, "--processStart Chat.exe"), r"C:\U\Chat\Chat.exe");
        assert_eq!(
            started_program(update, r#"--processStart "My Chat.exe" --process-start-args "-x""#),
            r"C:\U\Chat\My Chat.exe"
        );
        assert_eq!(started_program(update, "--processStart=Chat.exe"), r"C:\U\Chat\Chat.exe");
        // No program named, or a path instead of a name: left alone.
        for args in ["", "--uninstall", "--processStart", r"--processStart ..\x.exe"] {
            assert_eq!(started_program(update, args), update);
        }
    }

    #[test]
    fn a_pinned_version_follows_its_updates() {
        let root = std::env::temp_dir().join(format!("taskless-pin-{}", std::process::id()));
        let exe = |folder: &str| root.join(folder).join("Chat.exe");
        let add = |folder: &str| {
            std::fs::create_dir_all(root.join(folder)).unwrap();
            std::fs::write(exe(folder), "").unwrap();
        };
        let text = |p: std::path::PathBuf| p.to_string_lossy().into_owned();
        add("app-1.0.99");
        add("app-1.0.100");
        add("other-2.0.1");
        // Without an updater these are separate installs.
        assert_eq!(updated_program(&text(exe("app-1.0.99"))), None);
        std::fs::write(root.join("Update.exe"), "").unwrap();
        let newest = Some((text(exe("app-1.0.100")), text(root.join("Chat.exe"))));
        assert_eq!(updated_program(&text(exe("app-1.0.99"))), newest);
        assert_eq!(updated_program(&text(exe("app-1.0.100"))), newest);
        // Its folder removed by the update.
        assert_eq!(updated_program(&text(exe("app-1.0.2"))), newest);
        let pin = resolve_entry(&text(exe("app-1.0.2"))).unwrap();
        assert_eq!(pin.launch, text(exe("app-1.0.100")));
        assert!(pin.identity.same_app(&id(None, Some(&text(exe("app-1.0.100"))))));
        // Nothing left to start.
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(updated_program(&text(exe("app-1.0.2"))), None);
        assert!(resolve_entry(&text(exe("app-1.0.2"))).is_none());
    }

    #[test]
    fn helpers_live_below_their_app() {
        let steam = r"C:\Program Files (x86)\Steam\steam.exe";
        let helper = r"C:\Program Files (x86)\Steam\bin\cef\cef.win64\steamwebhelper.exe";
        assert!(is_helper_of(helper, steam));
        assert!(!is_helper_of(steam, helper));
        // Same folder: siblings, not app and helper.
        assert!(!is_helper_of(r"C:\A\b.exe", r"C:\A\a.exe"));
        // A prefix that is not a parent folder.
        assert!(!is_helper_of(r"C:\Apps2\x\b.exe", r"C:\Apps\a.exe"));
        // A game launched from the Steam library gets its own dock entry.
        assert!(!is_helper_of(
            r"C:\Program Files (x86)\Steam\steamapps\common\Skyport\skyport64.exe",
            steam
        ));
        assert!(!is_helper_of(
            r"C:\Program Files (x86)\Steam\SteamApps\common\Overwatch\Overwatch.exe",
            steam
        ));
        // Windows itself never owns an app.
        let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into());
        assert!(!is_helper_of(
            &format!(r"{windir}\System32\notepad.exe"),
            &format!(r"{windir}\explorer.exe")
        ));
    }

    #[test]
    fn unplated_logos_win_over_larger_tiles() {
        let c = |p: &str, px, un| (p.to_string(), px, un);
        assert_eq!(
            best_logo(vec![
                c("tile-1240", 1240, false),
                c("icon-256", 256, true),
                c("icon-48", 48, true),
            ]),
            Some("icon-256".into())
        );
        assert_eq!(
            best_logo(vec![c("tile-600", 600, false), c("icon-176", 176, false)]),
            Some("tile-600".into())
        );
        assert_eq!(
            best_logo(vec![c("tile-150", 150, false), c("icon-48", 48, true)]),
            Some("tile-150".into())
        );
    }

    #[test]
    fn logo_variants_have_sizes() {
        let v = |n: &str, stem: &str, base| logo_variant(n, stem, "png", base);
        assert_eq!(
            v("Square44x44Logo.png", "square44x44logo", 44),
            Some((44, false))
        );
        assert_eq!(
            v(
                "Square44x44Logo.targetsize-256_altform-unplated.png",
                "square44x44logo",
                44
            ),
            Some((256, true))
        );
        assert_eq!(
            v("Square150x150Logo.scale-200.png", "square150x150logo", 150),
            Some((300, false))
        );
        assert_eq!(
            v(
                "Square44x44Logo.targetsize-256_contrast-black.png",
                "square44x44logo",
                44
            ),
            None
        );
        assert_eq!(
            v(
                "Square44x44Logo.targetsize-256_altform-lightunplated.png",
                "square44x44logo",
                44
            ),
            None
        );
        assert_eq!(v("StoreLogo.png", "square44x44logo", 44), None);
    }

    #[test]
    fn reads_the_logos_of_the_right_application() {
        let manifest = r#"<Applications><Application Id="Other"><uap:VisualElements Square44x44Logo="A\o.png"/></Application>
            <Application Id="App" Executable="pwsh.exe"><uap:VisualElements Square150x150Logo="Assets\Square150x150Logo.png" Square44x44Logo="Assets\Square44x44Logo.png"/></Application></Applications>"#;
        assert_eq!(
            manifest_logos(manifest, "App"),
            vec![
                ("Assets\\Square44x44Logo.png".to_string(), 44),
                ("Assets\\Square150x150Logo.png".to_string(), 150)
            ]
        );
    }

    #[test]
    fn key_prefers_aumid() {
        assert_eq!(id(Some("App.X"), Some("C:\\x.exe")).key(), "aumid:app.x");
        assert_eq!(id(None, Some("C:\\X.exe")).key(), "path:c:\\x.exe");
    }
}
