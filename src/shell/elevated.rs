//! The admin helper. Windows ignores what a non-elevated process asks of an
//! elevated app's windows (UIPI): Taskless could not restore, close or
//! move Task Manager, nor turn its animations off for a genie. A helper run
//! as administrator does those few things for Taskless.
//!
//! - Installing it is the one step that asks Windows' confirmation:
//!   `taskless.exe --install-admin-helper`, run as administrator, copies
//!   itself to `%ProgramFiles%\Taskless\taskless-admin-helper.exe` (only an
//!   administrator can change it there) and makes a scheduled task that
//!   runs that copy with the user's highest rights, on demand only.
//!   Pointing the task at Taskless's own folder would let any program of
//!   the user replace the file and run as administrator with no prompt.
//! - Taskless starts the task, with no prompt, and talks to the helper
//!   over a named pipe of the session. It trusts only a server running
//!   that installed copy.
//! - The helper serves only programs named taskless.exe, and acts only on
//!   top-level windows of elevated processes: restore, minimize, close, a
//!   plain move, their animations on or off. The name check is no hard
//!   boundary (any program of the user can run code in a taskless.exe):
//!   those five operations are the real limit.
//! - Turning the setting off has the helper delete its task and its copy.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
    TokenUser,
};
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::IO::{CancelIo, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::*;
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::{
    FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    SHGetKnownFolderPath, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

/// The scheduled task that starts the helper.
pub const TASK: &str = "Taskless\\Admin helper";
const HELPER_EXE: &str = "taskless-admin-helper.exe";

/// Bumped when requests change: a helper installed by another version
/// refuses them (turning the setting off and on installs this one).
/// 2: the helper is per-monitor DPI aware (version 1 was not: Windows
/// scaled its moves, and at 125 % Task Manager landed 1.25 times as far
/// from the screen's corner as its genie).
const PROTOCOL: u32 = 2;

const OP_RESTORE: u32 = 1;
const OP_MINIMIZE: u32 = 2;
const OP_CLOSE: u32 = 3;
const OP_MOVE: u32 = 4;
const OP_TRANSITIONS: u32 = 5;
const OP_QUIT: u32 = 6;
const OP_PING: u32 = 7;
const OP_UNINSTALL: u32 = 8;
/// Alt+Tab over elevated windows: the helper's own keyboard hook posts
/// the switcher's steps to Taskless (`hwnd`: its window, `x`: the
/// message, 0 to stop). An older helper answers "not done" and serves
/// the rest as before: the protocol version stays.
const OP_ALT_TAB: u32 = 9;
/// Brings any app window forward (restoring it if minimized): the
/// switcher's choice, with an elevated window in front that Taskless
/// cannot take the front from. The one operation on a normal window.
const OP_FOREGROUND: u32 = 10;

/// Answers: 0 not done, 1 done.
const DONE: u32 = 1;
const WRONG_VERSION: u32 = 0xFFFF_FFFF;

/// What `start` reports to the app (wParam of its message).
pub const STARTED: usize = 1;
/// Could not start this time (it may next time).
pub const FAILED: usize = 0;
/// The helper is missing or the user declined the elevation prompt.
pub const ABSENT: usize = 2;

/// A request, as sent over the pipe: the protocol in the high half of
/// the operation's word.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Request {
    op: u32,
    flags: u32,
    hwnd: u64,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

impl Request {
    fn new(op: u32) -> Self {
        Self {
            op: PROTOCOL << 16 | op,
            ..Default::default()
        }
    }

    fn window(op: u32, hwnd: HWND) -> Self {
        Self {
            hwnd: hwnd.0 as usize as u64,
            ..Self::new(op)
        }
    }

    fn bytes(&self) -> [u8; 32] {
        let mut b = [0u8; 32];
        b[0..4].copy_from_slice(&self.op.to_le_bytes());
        b[4..8].copy_from_slice(&self.flags.to_le_bytes());
        b[8..16].copy_from_slice(&self.hwnd.to_le_bytes());
        b[16..20].copy_from_slice(&self.x.to_le_bytes());
        b[20..24].copy_from_slice(&self.y.to_le_bytes());
        b[24..28].copy_from_slice(&self.w.to_le_bytes());
        b[28..32].copy_from_slice(&self.h.to_le_bytes());
        b
    }

    fn from_bytes(b: &[u8; 32]) -> Self {
        let u = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        let mut hwnd = [0u8; 8];
        hwnd.copy_from_slice(&b[8..16]);
        Self {
            op: u(0),
            flags: u(4),
            hwnd: u64::from_le_bytes(hwnd),
            x: u(16) as i32,
            y: u(20) as i32,
            w: u(24) as i32,
            h: u(28) as i32,
        }
    }
}

fn pipe_name() -> HSTRING {
    let mut session = 0;
    unsafe {
        let _ = ProcessIdToSessionId(GetCurrentProcessId(), &mut session);
    }
    // A test helper must not meet the installed one.
    let test = if test_mode() { "-test" } else { "" };
    HSTRING::from(format!(r"\\.\pipe\TasklessAdminHelper-{session}{test}"))
}

/// `%ProgramFiles%\Taskless`, where only administrators can write.
fn install_dir() -> Option<std::path::PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        Some(std::path::PathBuf::from(s?).join("Taskless"))
    }
}

fn installed_exe() -> Option<String> {
    Some(install_dir()?.join(HELPER_EXE).to_string_lossy().to_lowercase())
}

fn exe_of(pid: u32) -> String {
    super::apps::process_path(pid)
        .unwrap_or_default()
        .to_lowercase()
}

/// Debug builds, `TASKLESS_HELPER_TEST`: the helper runs without being
/// elevated, acts on any window, serves any client, and Taskless trusts
/// any server, to test the pipe with no Windows prompt.
fn test_mode() -> bool {
    cfg!(debug_assertions) && std::env::var_os("TASKLESS_HELPER_TEST").is_some()
}

fn hidden(cmd: &mut std::process::Command) -> &mut std::process::Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW)
}

fn schtasks(args: &[&str]) -> std::result::Result<String, String> {
    match hidden(std::process::Command::new("schtasks.exe").args(args)).output() {
        Ok(out) if out.status.success() => Ok(decode(&out.stdout)),
        Ok(out) => Err(decode(&out.stderr).trim().to_string()),
        Err(e) => Err(e.to_string()),
    }
}

/// Command output, UTF-16 or 8-bit.
fn decode(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes.iter().skip(1).step_by(2).take(32).all(|&b| b == 0) {
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

// ---------------------------------------------------------------- Taskless

struct Client {
    pipe: HANDLE,
    event: HANDLE,
    server: u32,
}

// The handles are only used under the mutex.
unsafe impl Send for Client {}

impl Drop for Client {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.pipe);
            let _ = CloseHandle(self.event);
        }
    }
}

static CLIENT: Mutex<Option<Client>> = Mutex::new(None);
static WANTED: AtomicBool = AtomicBool::new(false);
/// The helper answered for another version: not used until reinstalled.
static STALE: AtomicBool = AtomicBool::new(false);
/// When the task was last started again (ms since boot), to start it at
/// most every ten seconds.
static RESTARTED: AtomicU64 = AtomicU64::new(0);
/// A server that is not the installed helper was reported once.
static FOREIGN: AtomicBool = AtomicBool::new(false);
/// Where the helper's Alt+Tab hook posts (window, message), sent again
/// to a helper connected anew.
static ALT_TAB: Mutex<(isize, u32)> = Mutex::new((0, 0));

fn now_ms() -> u64 {
    unsafe { windows::Win32::System::SystemInformation::GetTickCount64() }
}

/// Whether Taskless uses the helper (`general.manage_admin_windows`).
pub fn set_wanted(on: bool) {
    WANTED.store(on, Ordering::SeqCst);
}

fn connect() -> Option<Client> {
    unsafe {
        let pipe = CreateFileW(
            &pipe_name(),
            (GENERIC_READ | GENERIC_WRITE).0,
            FILE_SHARE_NONE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED,
            None,
        )
        .ok()?;
        let mode = PIPE_READMODE_MESSAGE;
        let _ = SetNamedPipeHandleState(pipe, Some(&mode), None, None);
        let mut server = 0;
        let _ = GetNamedPipeServerProcessId(pipe, &mut server);
        if !test_mode() && Some(exe_of(server)) != installed_exe() {
            if !FOREIGN.swap(true, Ordering::SeqCst) {
                crate::log!(
                    "admin helper: the pipe is served by {:?}, not the installed helper; not used",
                    exe_of(server)
                );
            }
            let _ = CloseHandle(pipe);
            return None;
        }
        let Ok(event) = CreateEventW(None, true, false, None) else {
            let _ = CloseHandle(pipe);
            return None;
        };
        Some(Client {
            pipe,
            event,
            server,
        })
    }
}

/// One request and its answer, or None if the helper did not answer
/// within 400 ms (then the connection is dropped: a stuck helper never
/// holds Taskless's thread for longer).
fn transact(client: &Client, request: Request) -> Option<u32> {
    let mut answer = [0u8; 4];
    unsafe {
        let _ = ResetEvent(client.event);
        let mut ov = OVERLAPPED {
            hEvent: client.event,
            ..Default::default()
        };
        let mut read = 0u32;
        match TransactNamedPipe(
            client.pipe,
            Some(request.bytes().as_ptr().cast()),
            32,
            Some(answer.as_mut_ptr().cast()),
            4,
            &mut read,
            Some(&mut ov),
        ) {
            Ok(()) => {}
            Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => {
                if WaitForSingleObject(client.event, 400) != WAIT_OBJECT_0 {
                    let _ = CancelIo(client.pipe);
                    crate::log!("admin helper: no answer within 400 ms, connection dropped");
                    return None;
                }
            }
            Err(_) => return None,
        }
        GetOverlappedResult(client.pipe, &ov, &mut read, false).ok()?;
        (read == 4).then(|| u32::from_le_bytes(answer))
    }
}

/// Sends a request; true if the helper did it. `before` gets the
/// helper's process id first (to let it take the foreground).
fn call(request: Request, before: impl FnOnce(u32)) -> bool {
    if !WANTED.load(Ordering::SeqCst) || STALE.load(Ordering::SeqCst) {
        return false;
    }
    let Ok(mut guard) = CLIENT.lock() else {
        return false;
    };
    if guard.is_none() {
        *guard = connect();
        if let Some(client) = guard.as_ref() {
            send_alt_tab(client);
        }
    }
    let Some(client) = guard.as_ref() else {
        drop(guard);
        restart_later();
        return false;
    };
    before(client.server);
    let sent = std::time::Instant::now();
    let answer = transact(client, request);
    crate::log!(
        "admin helper: {} {:#x} -> {} in {} µs",
        op_name(request.op & 0xFFFF),
        request.hwnd,
        match answer {
            Some(DONE) => "done",
            Some(WRONG_VERSION) => "wrong version",
            Some(_) => "refused",
            None => "no answer",
        },
        sent.elapsed().as_micros()
    );
    match answer {
        Some(WRONG_VERSION) => {
            STALE.store(true, Ordering::SeqCst);
            crate::log!(
                "admin helper: installed by another version of Taskless; not used \
                 (turn the setting off and on to install this one)"
            );
            false
        }
        Some(answer) => answer == DONE,
        None => {
            // Gone or stuck: connect again next time.
            *guard = None;
            false
        }
    }
}

fn op_name(op: u32) -> &'static str {
    match op {
        OP_RESTORE => "restore",
        OP_MINIMIZE => "minimize",
        OP_CLOSE => "close",
        OP_MOVE => "move",
        OP_TRANSITIONS => "animations",
        OP_QUIT => "quit",
        OP_PING => "ping",
        OP_UNINSTALL => "uninstall",
        OP_ALT_TAB => "alt+tab",
        OP_FOREGROUND => "bring forward",
        _ => "?",
    }
}

/// The helper went away (it quits after a minute without Taskless):
/// start it again, at most every ten seconds, on a thread.
fn restart_later() {
    let now = now_ms();
    let last = RESTARTED.load(Ordering::SeqCst);
    if now.saturating_sub(last) < 10_000 || RESTARTED.swap(now, Ordering::SeqCst) != last {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("taskless-admin-helper".into())
        .spawn(|| {
            if let Err(e) = schtasks(&["/Run", "/TN", TASK]) {
                crate::log!("admin helper: could not start it again: {e}");
            }
        });
}

/// The helper is there to take requests.
pub fn ready() -> bool {
    if !WANTED.load(Ordering::SeqCst) || STALE.load(Ordering::SeqCst) {
        return false;
    }
    let Ok(mut guard) = CLIENT.lock() else {
        return false;
    };
    if guard.is_none() {
        *guard = connect();
    }
    guard.is_some()
}

/// Restores `hwnd` if minimized and brings it to the front.
pub fn restore(hwnd: HWND) -> bool {
    call(Request::window(OP_RESTORE, hwnd), |pid| unsafe {
        // Taskless just had the click: it may hand the foreground on.
        let _ = AllowSetForegroundWindow(pid);
    })
}

pub fn minimize(hwnd: HWND) -> bool {
    call(Request::window(OP_MINIMIZE, hwnd), |_| {})
}

pub fn close(hwnd: HWND) -> bool {
    call(Request::window(OP_CLOSE, hwnd), |_| {})
}

/// `SetWindowPos(hwnd, None, x, y, w, h, flags)`, done by the helper.
pub fn move_window(hwnd: HWND, x: i32, y: i32, w: i32, h: i32, flags: SET_WINDOW_POS_FLAGS) -> bool {
    call(
        Request {
            flags: flags.0,
            x,
            y,
            w,
            h,
            ..Request::window(OP_MOVE, hwnd)
        },
        |_| {},
    )
}

/// Turns the window's own animations on or off.
pub fn set_transitions(hwnd: HWND, on: bool) -> bool {
    call(
        Request {
            flags: (!on) as u32,
            ..Request::window(OP_TRANSITIONS, hwnd)
        },
        |_| {},
    )
}

/// Has the helper hear Alt+Tab over elevated windows and post its steps
/// to `host` as `message` (0: stop). Kept, and sent again to a helper
/// connected later. False if this helper cannot (an older one).
pub fn alt_tab(host: isize, message: u32) -> bool {
    if let Ok(mut t) = ALT_TAB.lock() {
        *t = (host, message);
    }
    let done = call(
        Request {
            x: message as i32,
            hwnd: host as usize as u64,
            ..Request::new(OP_ALT_TAB)
        },
        |_| {},
    );
    if !done && message != 0 && WANTED.load(Ordering::SeqCst) {
        crate::log!(
            "switch: the admin helper did not take Alt+Tab (an older one?); \
             turn the setting off and on to install this one"
        );
    }
    done
}

fn send_alt_tab(client: &Client) {
    let (host, message) = ALT_TAB.lock().map(|t| *t).unwrap_or((0, 0));
    if message != 0 {
        let answer = transact(
            client,
            Request {
                x: message as i32,
                hwnd: host as usize as u64,
                ..Request::new(OP_ALT_TAB)
            },
        );
        crate::log!("admin helper: alt+tab sent again -> {answer:?}");
    }
}

/// Brings `hwnd` forward through the helper (an elevated window is in
/// front).
pub fn bring_forward(hwnd: HWND) -> bool {
    call(Request::window(OP_FOREGROUND, hwnd), |pid| unsafe {
        let _ = AllowSetForegroundWindow(pid);
    })
}

/// Asks the helper to exit (Taskless quits). It stays installed.
pub fn quit() {
    if let Ok(mut guard) = CLIENT.lock()
        && let Some(client) = guard.take()
    {
        let _ = transact(&client, Request::new(OP_QUIT));
    }
}

/// Start the helper on a worker thread and report STARTED, FAILED or
/// ABSENT to `host` via `msg`. When `install` is set, install or update
/// the helper first. Only enabling the setting can prompt for elevation.
/// Startup uses the existing installation.
pub fn start(host: isize, msg: u32, install: bool) {
    STALE.store(false, Ordering::SeqCst);
    let spawned = std::thread::Builder::new()
        .name("taskless-admin-helper".into())
        .spawn(move || {
            let result = start_now(install);
            unsafe {
                let _ = PostMessageW(Some(HWND(host as _)), msg, WPARAM(result), LPARAM(0));
            }
        });
    if let Err(e) = spawned {
        crate::log!("admin helper: {e}");
    }
}

fn is_installed() -> bool {
    let exists = installed_exe().is_some_and(|p| std::path::Path::new(&p).exists());
    exists && schtasks(&["/Query", "/TN", TASK]).is_ok()
}

fn start_now(install: bool) -> usize {
    if test_mode() {
        // A helper started by hand (`--elevated-helper` with the same
        // variable): connect only.
        return if wait_connect() { STARTED } else { FAILED };
    }
    if install {
        // Another version answers WRONG_VERSION: installing again
        // replaces it.
        let current = is_installed() && version_matches();
        if !current {
            match run_installer() {
                Ok(()) => crate::log!("admin helper: installed"),
                Err(e) => {
                    crate::log!("admin helper: {e}");
                    return ABSENT;
                }
            }
        }
    } else if !is_installed() {
        crate::log!("admin helper: not installed (turn the setting off and on to install it)");
        return ABSENT;
    }
    if let Err(e) = schtasks(&["/Run", "/TN", TASK]) {
        crate::log!("admin helper: the task did not start: {e}");
        return FAILED;
    }
    RESTARTED.store(now_ms(), Ordering::SeqCst);
    if !wait_connect() {
        crate::log!("admin helper: started, but did not answer");
        return FAILED;
    }
    STARTED
}

/// Connects (the helper takes a moment to make its pipe) and checks it
/// is this version. Up to five seconds.
fn wait_connect() -> bool {
    for _ in 0..50 {
        if let Some(client) = connect() {
            let answer = transact(&client, Request::new(OP_PING));
            if answer == Some(WRONG_VERSION) {
                STALE.store(true, Ordering::SeqCst);
                crate::log!("admin helper: another version answered");
                return false;
            }
            if answer == Some(DONE) {
                // This version answered: whatever answered before (a helper
                // just replaced) no longer counts.
                STALE.store(false, Ordering::SeqCst);
                if let Ok(mut guard) = CLIENT.lock() {
                    *guard = Some(client);
                }
                return true;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    false
}

/// A running or startable installed helper answers in this version.
fn version_matches() -> bool {
    if schtasks(&["/Run", "/TN", TASK]).is_err() {
        return false;
    }
    let ok = wait_connect();
    if let Ok(mut guard) = CLIENT.lock() {
        *guard = None;
    }
    ok
}

/// Request elevation for `taskless.exe --install-admin-helper`.
fn run_installer() -> std::result::Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let file = HSTRING::from(exe.as_os_str());
    crate::log!("admin helper: installing (Windows asks for confirmation)");
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: w!("--install-admin-helper"),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    unsafe {
        if let Err(e) = ShellExecuteExW(&mut info) {
            return Err(if e.code() == ERROR_CANCELLED.to_hresult() {
                "the owner declined Windows' confirmation; not installed".into()
            } else {
                format!("could not install: {e}")
            });
        }
        let mut code = 1u32;
        if !info.hProcess.is_invalid() {
            WaitForSingleObject(info.hProcess, INFINITE);
            let _ = GetExitCodeProcess(info.hProcess, &mut code);
            let _ = CloseHandle(info.hProcess);
        }
        if code != 0 {
            return Err(format!("the installer failed (exit code {code}), see the log"));
        }
    }
    Ok(())
}

/// The setting went off: the helper deletes its task and its copy. On a
/// thread (it may have to be started first; that asks nothing).
pub fn uninstall() {
    WANTED.store(false, Ordering::SeqCst);
    let _ = std::thread::Builder::new()
        .name("taskless-admin-helper".into())
        .spawn(|| {
            if !is_installed() {
                return;
            }
            let mut client = CLIENT.lock().ok().and_then(|mut g| g.take());
            if client.is_none() && schtasks(&["/Run", "/TN", TASK]).is_ok() {
                for _ in 0..50 {
                    client = connect();
                    if client.is_some() {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
            }
            match client.and_then(|c| transact(&c, Request::new(OP_UNINSTALL))) {
                Some(DONE) => crate::log!("admin helper: uninstalled"),
                _ => crate::log!("admin helper: could not be reached to uninstall it"),
            }
        });
}

// ----------------------------------------------------------- the installer

/// `taskless.exe --install-admin-helper`, run as administrator: copies
/// this program where only administrators can write and makes the task.
pub fn run_install() -> i32 {
    match install() {
        Ok(()) => {
            crate::log!("admin helper installer: done");
            0
        }
        Err(e) => {
            crate::log!("admin helper installer: {e}");
            1
        }
    }
}

fn install() -> std::result::Result<(), String> {
    if !super::apps::process_elevated(unsafe { GetCurrentProcessId() }).unwrap_or(false) {
        return Err("not run as administrator".into());
    }
    let dir = install_dir().ok_or("no Program Files folder")?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
    let target = dir.join(HELPER_EXE);
    // A running helper holds its file: stop it first.
    let _ = schtasks(&["/End", "/TN", TASK]);
    let source = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut copied = Err(String::new());
    for _ in 0..20 {
        copied = std::fs::copy(&source, &target).map(|_| ()).map_err(|e| e.to_string());
        if copied.is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
    copied.map_err(|e| format!("cannot copy to {}: {e}", target.display()))?;
    // The task file goes in the same folder: nothing else may change it
    // before Task Scheduler reads it.
    let xml_path = dir.join("admin-helper-task.xml");
    let mut bytes = vec![0xFF, 0xFE];
    for unit in task_xml(&target.to_string_lossy()).encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    std::fs::write(&xml_path, bytes).map_err(|e| format!("cannot write the task file: {e}"))?;
    let xml = xml_path.to_string_lossy().to_string();
    let made = schtasks(&["/Create", "/TN", TASK, "/XML", &xml, "/F"]);
    let _ = std::fs::remove_file(&xml_path);
    made.map(|_| ()).map_err(|e| format!("the task was not made: {e}"))
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The task: started on demand only (by Taskless), as the signed-in user
/// with their highest rights, without a time limit.
fn task_xml(exe: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Lets Taskless restore, close and animate the windows of apps run as administrator. Started by Taskless.</Description>
  </RegistrationInfo>
  <Principals>
    <Principal id="Author">
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>7</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{}</Command>
      <Arguments>--elevated-helper</Arguments>
    </Exec>
  </Actions>
</Task>
"#,
        xml_escape(exe)
    )
}

// ------------------------------------------------------------------ helper

/// `--elevated-helper`: serves Taskless until it says quit, or until no
/// Taskless has been connected for a minute.
pub fn run_helper() -> i32 {
    // Coordinates in requests are physical pixels, as Taskless sees them:
    // without this, Windows scales a moved window's place by the screen's
    // scale.
    unsafe {
        let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
    }
    let me = unsafe { GetCurrentProcessId() };
    if !test_mode() && !super::apps::process_elevated(me).unwrap_or(false) {
        crate::log!("admin helper: not elevated, exiting");
        return 1;
    }
    let Some(sddl) = security_descriptor() else {
        crate::log!("admin helper: no security descriptor, exiting");
        return 1;
    };
    let mut sd = PSECURITY_DESCRIPTOR::default();
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            &HSTRING::from(sddl),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )
    }
    .is_err()
    {
        crate::log!("admin helper: bad security descriptor, exiting");
        return 1;
    }
    let sa = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: FALSE,
    };
    let pipe = unsafe {
        CreateNamedPipeW(
            &pipe_name(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED,
            PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            64,
            64,
            0,
            Some(&sa),
        )
    };
    if pipe.is_invalid() {
        crate::log!("admin helper: the pipe exists already (another helper), exiting");
        return 0;
    }
    crate::log!("admin helper: ready (process {me})");
    let Ok(event) = (unsafe { CreateEventW(None, true, false, None) }) else {
        return 1;
    };
    let mut served = 0u64;
    let mut uninstall = false;
    loop {
        let Some(client) = wait_client(pipe, event) else {
            crate::log!("admin helper: no Taskless for a minute, exiting after {served} requests");
            break;
        };
        let name = exe_of(client);
        if !test_mode() && !name.ends_with("\\taskless.exe") {
            crate::log!("admin helper: refused {name:?}");
            unsafe {
                let _ = DisconnectNamedPipe(pipe);
            }
            continue;
        }
        let mut quit = false;
        while let Some(request) = read_request(pipe, event) {
            served += 1;
            let answer = if request.op >> 16 != PROTOCOL {
                WRONG_VERSION
            } else {
                match request.op & 0xFFFF {
                    OP_QUIT => {
                        quit = true;
                        DONE
                    }
                    OP_UNINSTALL => {
                        quit = true;
                        uninstall = true;
                        DONE
                    }
                    OP_PING => DONE,
                    OP_ALT_TAB => alt_tab_hook(&request, client) as u32,
                    OP_FOREGROUND => bring_forward_now(&request) as u32,
                    _ => act(&request) as u32,
                }
            };
            if !write_answer(pipe, event, answer) || quit {
                break;
            }
        }
        unsafe {
            let _ = DisconnectNamedPipe(pipe);
        }
        // Taskless went (quit, crashed): its Alt+Tab hook lets keys by.
        super::winkey::start_helper_hook(0, 0);
        if quit {
            crate::log!("admin helper: asked to quit after {served} requests");
            break;
        }
    }
    unsafe {
        let _ = CloseHandle(pipe);
        let _ = CloseHandle(event);
    }
    if uninstall {
        remove_installation();
    }
    0
}

/// Deletes the task, then this program and its folder once it has exited.
fn remove_installation() {
    match schtasks(&["/Delete", "/TN", TASK, "/F"]) {
        Ok(_) => crate::log!("admin helper: task deleted"),
        Err(e) => crate::log!("admin helper: task not deleted: {e}"),
    }
    if test_mode() {
        return;
    }
    let (Ok(exe), Some(dir)) = (std::env::current_exe(), install_dir()) else {
        return;
    };
    // Only the installed copy deletes itself.
    if Some(exe.to_string_lossy().to_lowercase()) != installed_exe() {
        return;
    }
    let script = format!(
        "ping -n 3 127.0.0.1 >nul & del /f /q \"{}\" & rmdir \"{}\"",
        exe.display(),
        dir.display()
    );
    let _ = hidden(std::process::Command::new("cmd.exe").args(["/c", &script])).spawn();
}

/// The pipe's access: the system, administrators and this user (from a
/// non-elevated process: the medium integrity label lets it write).
fn security_descriptor() -> Option<String> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
        let mut buf = vec![0u8; 256];
        let mut len = 0u32;
        let read = GetTokenInformation(
            token,
            TokenUser,
            Some(buf.as_mut_ptr().cast()),
            buf.len() as u32,
            &mut len,
        );
        let _ = CloseHandle(token);
        read.ok()?;
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut sid = PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut sid).ok()?;
        let text = sid.to_string().ok()?;
        let _ = LocalFree(Some(HLOCAL(sid.0.cast())));
        Some(format!("D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;{text})S:(ML;;NW;;;ME)"))
    }
}

/// Waits up to a minute for Taskless; its process id.
fn wait_client(pipe: HANDLE, event: HANDLE) -> Option<u32> {
    unsafe {
        let _ = ResetEvent(event);
        let mut ov = OVERLAPPED {
            hEvent: event,
            ..Default::default()
        };
        match ConnectNamedPipe(pipe, Some(&mut ov)) {
            Ok(()) => {}
            Err(e) if e.code() == ERROR_PIPE_CONNECTED.to_hresult() => {}
            Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => {
                if WaitForSingleObject(event, 60_000) != WAIT_OBJECT_0 {
                    let _ = CancelIo(pipe);
                    return None;
                }
                let mut n = 0;
                GetOverlappedResult(pipe, &ov, &mut n, false).ok()?;
            }
            Err(_) => return None,
        }
        let mut client = 0;
        let _ = GetNamedPipeClientProcessId(pipe, &mut client);
        Some(client)
    }
}

fn read_request(pipe: HANDLE, event: HANDLE) -> Option<Request> {
    let mut buf = [0u8; 32];
    unsafe {
        let _ = ResetEvent(event);
        let mut ov = OVERLAPPED {
            hEvent: event,
            ..Default::default()
        };
        let mut n = 0u32;
        match ReadFile(pipe, Some(&mut buf), None, Some(&mut ov)) {
            Ok(()) => {}
            Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => {}
            Err(_) => return None,
        }
        GetOverlappedResult(pipe, &ov, &mut n, true).ok()?;
        (n == 32).then(|| Request::from_bytes(&buf))
    }
}

fn write_answer(pipe: HANDLE, event: HANDLE, answer: u32) -> bool {
    let bytes = answer.to_le_bytes();
    unsafe {
        let _ = ResetEvent(event);
        let mut ov = OVERLAPPED {
            hEvent: event,
            ..Default::default()
        };
        let mut n = 0u32;
        match WriteFile(pipe, Some(&bytes), None, Some(&mut ov)) {
            Ok(()) => {}
            Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => {}
            Err(_) => return false,
        }
        GetOverlappedResult(pipe, &ov, &mut n, true).is_ok()
    }
}

/// Moves that a request may ask for: no showing, hiding or frame changes.
const MOVE_FLAGS: u32 = SWP_NOSIZE.0
    | SWP_NOMOVE.0
    | SWP_NOZORDER.0
    | SWP_NOACTIVATE.0
    | SWP_ASYNCWINDOWPOS.0
    | SWP_NOOWNERZORDER.0;

/// Does one request, on a top-level window of an elevated app only.
/// Nothing here waits for the app's thread (a hung app must not hold
/// the helper, nor Taskless waiting for its answer).
/// A message the helper may post for Alt+Tab: Taskless's own range
/// (`WM_APP` to 0xBFFF), or 0 to stop.
fn alt_tab_message_ok(message: u32) -> bool {
    message == 0 || (WM_APP..=0xBFFF).contains(&message)
}

/// In the helper: Alt+Tab steps go to a window of the connected
/// Taskless only.
fn alt_tab_hook(r: &Request, client: u32) -> bool {
    let host = HWND(r.hwnd as usize as _);
    let message = r.x as u32;
    if !alt_tab_message_ok(message) {
        return false;
    }
    if message != 0 {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(host, Some(&mut pid)) };
        if pid != client {
            return false;
        }
    }
    super::winkey::start_helper_hook(host.0 as isize, message);
    true
}

/// In the helper: restores and brings forward a top-level app window.
fn bring_forward_now(r: &Request) -> bool {
    let hwnd = HWND(r.hwnd as usize as _);
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool()
            || GetAncestor(hwnd, GA_ROOT) != hwnd
            || !IsWindowVisible(hwnd).as_bool()
        {
            return false;
        }
        // Only to take the front from an elevated window, which Taskless
        // cannot: nothing more than UIPI already lets it do otherwise.
        let mut front = 0;
        GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut front));
        if !test_mode() && !super::apps::process_elevated(front).unwrap_or(false) {
            return false;
        }
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindowAsync(hwnd, SW_RESTORE);
        }
        if !SetForegroundWindow(hwnd).as_bool() {
            // A no-op key of the helper's own: Windows lets the process
            // with the last input take the front.
            super::winkey::nudge();
            return SetForegroundWindow(hwnd).as_bool();
        }
        true
    }
}

fn act(r: &Request) -> bool {
    let hwnd = HWND(r.hwnd as usize as _);
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() || GetAncestor(hwnd, GA_ROOT) != hwnd {
            return false;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if !test_mode() && !super::apps::process_elevated(pid).unwrap_or(false) {
            return false;
        }
        match r.op & 0xFFFF {
            OP_RESTORE => {
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindowAsync(hwnd, SW_RESTORE);
                }
                let _ = SetForegroundWindow(hwnd);
                true
            }
            OP_MINIMIZE => ShowWindowAsync(hwnd, SW_MINIMIZE).as_bool(),
            OP_CLOSE => PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)).is_ok(),
            OP_MOVE => SetWindowPos(
                hwnd,
                None,
                r.x,
                r.y,
                r.w,
                r.h,
                // Always asynchronous, whatever was asked.
                SET_WINDOW_POS_FLAGS(r.flags & MOVE_FLAGS) | SWP_ASYNCWINDOWPOS,
            )
            .is_ok(),
            OP_TRANSITIONS => {
                let off: BOOL = (r.flags != 0).into();
                DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_TRANSITIONS_FORCEDISABLED,
                    (&off as *const BOOL).cast(),
                    size_of::<BOOL>() as u32,
                )
                .is_ok()
            }
            _ => false,
        }
    }
}

/// Debug builds, `taskless --helper-probe <hwnd>`: with the helper
/// started by hand in test mode, sends each request about a window and
/// logs the answers. Prints and returns 0 if all were done.
#[cfg(debug_assertions)]
pub fn probe(hwnd: isize) -> i32 {
    // Physical pixels, as Taskless itself reads them.
    unsafe {
        let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
    }
    set_wanted(true);
    if !wait_connect() {
        crate::log!("helper probe: no helper");
        return 1;
    }
    let h = HWND(hwnd as _);
    let mut r = RECT::default();
    unsafe {
        let _ = GetWindowRect(h, &mut r);
    }
    let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
    let moved = move_window(h, r.left + 40, r.top, 0, 0, flags);
    // The move is asynchronous: give it a moment, then see where it went.
    std::thread::sleep(std::time::Duration::from_millis(200));
    let mut after = RECT::default();
    unsafe {
        let _ = GetWindowRect(h, &mut after);
    }
    crate::log!(
        "helper probe: asked 40 px right, it went {} px right, {} px down",
        after.left - r.left,
        after.top - r.top
    );
    let results = [
        ("transitions off", set_transitions(h, false)),
        ("move 40 px right", moved && after.left - r.left == 40 && after.top == r.top),
        ("move back", move_window(h, r.left, r.top, 0, 0, flags)),
        ("transitions on", set_transitions(h, true)),
        ("a desktop window", move_window(unsafe { GetDesktopWindow() }, 0, 0, 0, 0, flags)),
        ("alt+tab off", alt_tab(0, 0)),
        // The probe can check rejection of a foreign window without
        // changing the foreground application.
        ("alt+tab to another process's window refused", !alt_tab(h.0 as isize, 0x8014)),
    ];
    for (what, done) in &results {
        crate::log!("helper probe: {what}: {}", if *done { "done" } else { "refused" });
    }
    quit();
    // All done but the desktop window, which is not top-level.
    let expected =
        results.iter().take(4).all(|r| r.1) && !results[4].1 && results.iter().skip(5).all(|r| r.1);
    if expected { 0 } else { 1 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alt_tab_message_in_app_range() {
        assert!(alt_tab_message_ok(WM_APP + 20));
        assert!(alt_tab_message_ok(0));
        assert!(!alt_tab_message_ok(WM_CLOSE));
        assert!(!alt_tab_message_ok(WM_KEYDOWN));
        assert!(!alt_tab_message_ok(0xC000));
    }

    #[test]
    fn requests_cross_the_pipe_unchanged() {
        let r = Request {
            flags: 0x4011,
            x: -1920,
            y: 1640,
            ..Request::window(OP_MOVE, HWND(0x27e0b60 as _))
        };
        let back = Request::from_bytes(&r.bytes());
        assert_eq!(back, r);
        assert_eq!(back.op >> 16, PROTOCOL);
        assert_eq!(back.op & 0xFFFF, OP_MOVE);
    }

    #[test]
    fn the_task_starts_the_installed_copy_on_demand() {
        let xml = task_xml(r"C:\Program Files\A & B\taskless-admin-helper.exe");
        assert!(xml.contains(r"<Command>C:\Program Files\A &amp; B\taskless-admin-helper.exe</Command>"));
        assert!(xml.contains("<Arguments>--elevated-helper</Arguments>"));
        assert!(xml.contains("<RunLevel>HighestAvailable</RunLevel>"));
        assert!(xml.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>"));
        assert!(!xml.contains("<Triggers>"));
    }

    #[test]
    fn the_install_folder_is_under_program_files() {
        let dir = install_dir().unwrap().to_string_lossy().to_lowercase();
        assert!(dir.ends_with(r"\program files\taskless"), "{dir}");
    }

    #[test]
    fn command_output_is_read_in_either_encoding() {
        assert_eq!(decode(b"abc"), "abc");
        let wide: Vec<u8> = "abc".encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        assert_eq!(decode(&wide), "abc");
    }

    #[test]
    fn moves_cannot_show_or_hide() {
        assert_eq!(MOVE_FLAGS & SWP_SHOWWINDOW.0, 0);
        assert_eq!(MOVE_FLAGS & SWP_HIDEWINDOW.0, 0);
        assert_eq!(MOVE_FLAGS & SWP_FRAMECHANGED.0, 0);
    }
}
