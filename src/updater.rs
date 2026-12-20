//! Native, event-driven GitHub Releases update checker for Taskless.
//!
//! Uses WinHTTP (`winhttp.dll`) directly on a single short-lived worker thread
//! when asked — no third-party HTTP/JSON crates, no persistent threads, and no
//! polling loops.

use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::Networking::WinHttp::{
    ERROR_WINHTTP_CANNOT_CONNECT, ERROR_WINHTTP_CONNECTION_ERROR, ERROR_WINHTTP_NAME_NOT_RESOLVED,
    ERROR_WINHTTP_SECURE_FAILURE, ERROR_WINHTTP_TIMEOUT, INTERNET_DEFAULT_HTTPS_PORT,
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_ADDREQ_FLAG_REPLACE,
    WINHTTP_DECOMPRESSION_FLAG_DEFLATE, WINHTTP_DECOMPRESSION_FLAG_GZIP, WINHTTP_FLAG_SECURE,
    WINHTTP_DISABLE_REDIRECTS, WINHTTP_OPTION_DECOMPRESSION, WINHTTP_OPTION_DISABLE_FEATURE,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_LOCATION, WINHTTP_QUERY_STATUS_CODE,
    WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow, SW_SHOWNORMAL};
use windows::core::{Error, HSTRING, PCWSTR, w};

pub const REPO_OWNER: &str = "raph559";
pub const REPO_NAME: &str = "Taskless";
pub const LATEST_API_URL: &str = "https://api.github.com/repos/raph559/Taskless/releases/latest";
pub const RELEASES_PREFIX: &str = "https://github.com/raph559/Taskless/";
/// Redirects to the latest published release's page. Not GitHub's API,
/// whose 60 anonymous requests an hour are shared by everyone on the
/// same address.
const LATEST_PAGE_URL: &str = "https://github.com/raph559/Taskless/releases/latest";
pub const AUTO_CHECK_COOLDOWN_SECS: u64 = 6 * 3600;

const HTTP_TIMEOUT_MS: i32 = 8000;
const MAX_RESPONSE_BYTES: usize = 512 * 1024;
const MAX_SUMMARY_CHARS: usize = 140;
const MAX_URL_LEN: usize = 2048;
const MAX_JSON_DEPTH: usize = 64;

const INSTALLER_PREFIX: &str = "Taskless-Setup-";
const INSTALLER_SUFFIX: &str = "-x64.exe";

/// Stable `major.minor.patch` semantic version.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl Version {
    /// Parses a stable `major.minor.patch` version string (with optional
    /// leading `v`/`V` and surrounding whitespace). Rejects prerelease or
    /// build metadata suffixes such as `-rc.1` or `-beta`.
    pub fn parse(s: &str) -> Option<Self> {
        let trimmed = s.trim();
        let body = trimmed
            .strip_prefix('v')
            .or_else(|| trimmed.strip_prefix('V'))
            .unwrap_or(trimmed);
        let mut parts = body.split('.');
        let major = parse_component(parts.next()?)?;
        let minor = parse_component(parts.next()?)?;
        let patch = parse_component(parts.next()?)?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
        })
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

fn parse_component(part: &str) -> Option<u32> {
    if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if part.len() > 1 && part.starts_with('0') {
        return None;
    }
    part.parse::<u32>().ok()
}

/// Metadata for a newer stable GitHub release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub version: String,
    pub tag: String,
    pub release_url: String,
    pub installer_url: Option<String>,
    pub installer_size: Option<u64>,
    pub summary: String,
}

impl ReleaseInfo {
    /// Installer download URL when available, falling back to the release page.
    pub fn download_url(&self) -> &str {
        self.installer_url.as_deref().unwrap_or(&self.release_url)
    }
}

/// Outcome of an update check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheckResult {
    UpToDate { current: String },
    Available(ReleaseInfo),
    Error(String),
}

/// Current update checker UI state, shared by `App` and `Settings`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    UpToDate { current: String },
    Available(ReleaseInfo),
    Error(String),
}

impl From<CheckResult> for UpdateStatus {
    fn from(result: CheckResult) -> Self {
        match result {
            CheckResult::UpToDate { current } => Self::UpToDate { current },
            CheckResult::Available(info) => Self::Available(info),
            CheckResult::Error(msg) => Self::Error(msg),
        }
    }
}

/// Deterministic newer release used by off-screen `--shot settings:general-update`.
#[cfg(any(debug_assertions, test))]
pub fn demo_release(lang: crate::format::Lang) -> ReleaseInfo {
    let summary = match lang {
        crate::format::Lang::Fr => {
            "Panneau horloge et calendrier, graphiques matériel natifs et vérificateur de mises à jour."
        }
        crate::format::Lang::En => {
            "Clock and calendar flyout, native hardware detail graphs, and built-in update checks."
        }
    };
    // The next minor version: always newer than this build.
    let current = Version::parse(current_version()).unwrap_or(Version { major: 0, minor: 0, patch: 0 });
    let next = Version { minor: current.minor + 1, patch: 0, ..current };
    ReleaseInfo {
        version: next.to_string(),
        tag: format!("v{next}"),
        release_url: format!("{RELEASES_PREFIX}releases/tag/v{next}"),
        installer_url: Some(format!("{RELEASES_PREFIX}releases/download/v{next}/{INSTALLER_PREFIX}{next}{INSTALLER_SUFFIX}")),
        installer_size: Some(3_420_000),
        summary: summary.into(),
    }
}

/// The compiled Taskless package version (`CARGO_PKG_VERSION`).
pub fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// Current Unix timestamp in seconds.
pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Returns `true` when an automatic update check is due.
///
/// Checks immediately when no previous check has been recorded
/// (`last_check_unix == 0`), when at least [`AUTO_CHECK_COOLDOWN_SECS`] have
/// elapsed, or when the clock moved backwards (`now_unix < last_check_unix`)
/// so a future timestamp cannot permanently suppress updates.
pub fn should_auto_check(last_check_unix: u64, now_unix: u64) -> bool {
    last_check_unix == 0
        || now_unix < last_check_unix
        || (now_unix - last_check_unix) >= AUTO_CHECK_COOLDOWN_SECS
}

/// Validates that `url` stays strictly within this repository's GitHub URL
/// prefix and contains no control, whitespace, quote, backslash, or path
/// traversal sequences.
pub fn is_safe_release_url(url: &str) -> bool {
    if !url.starts_with(RELEASES_PREFIX) || url.len() > MAX_URL_LEN {
        return false;
    }
    if url
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '\\' | '"'))
    {
        return false;
    }
    let path = url[RELEASES_PREFIX.len()..]
        .split(['?', '#'])
        .next()
        .unwrap_or("");
    !path.split('/').any(|seg| {
        seg == ".."
            || seg.eq_ignore_ascii_case("%2e%2e")
            || seg.eq_ignore_ascii_case(".%2e")
            || seg.eq_ignore_ascii_case("%2e.")
    })
}

/// Opens a validated Taskless GitHub release URL in the default browser.
/// Returns `false` without invoking the shell if `url` fails validation.
pub fn open_url(url: &str) -> bool {
    if !is_safe_release_url(url) {
        return false;
    }
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        let r = ShellExecuteW(
            None,
            w!("open"),
            &HSTRING::from(url),
            None,
            None,
            SW_SHOWNORMAL,
        );
        let ok = (r.0 as isize) > 32;
        if !ok {
            crate::log!("updater: could not open release URL (code {})", r.0 as isize);
        }
        ok
    }
}

/// Parses a GitHub Releases `/releases/latest` JSON payload and compares it
/// against `current`.
pub fn parse_latest_release(json: &str, current: &str) -> CheckResult {
    let Some(current_ver) = Version::parse(current) else {
        return CheckResult::Error("invalid current version".into());
    };
    let current_str = current_ver.to_string();

    let root = match parse_json(json) {
        Ok(value) => value,
        Err(e) => return CheckResult::Error(format!("invalid release JSON: {e}")),
    };
    let Some(obj) = root.as_object() else {
        return CheckResult::Error("release payload is not a JSON object".into());
    };

    if obj_get_bool(obj, "draft") == Some(true) || obj_get_bool(obj, "prerelease") == Some(true) {
        return CheckResult::UpToDate {
            current: current_str,
        };
    }

    let Some(tag) = obj_get_str(obj, "tag_name") else {
        return CheckResult::Error("release payload is missing tag_name".into());
    };
    let Some(latest_ver) = Version::parse(tag) else {
        return CheckResult::Error(format!("unrecognized release tag: {tag}"));
    };

    if latest_ver <= current_ver {
        return CheckResult::UpToDate {
            current: current_str,
        };
    }

    let Some(release_url) = obj_get_str(obj, "html_url") else {
        return CheckResult::Error("release payload is missing html_url".into());
    };
    if !is_safe_release_url(release_url) {
        return CheckResult::Error("release URL failed origin validation".into());
    }

    let mut installer_url = None;
    let mut installer_size = None;
    if let Some(assets) = obj_get_array(obj, "assets") {
        for item in assets {
            let Some(asset) = item.as_object() else {
                continue;
            };
            let Some(name) = obj_get_str(asset, "name") else {
                continue;
            };
            if !is_x64_installer_name(name) {
                continue;
            }
            let Some(download_url) = obj_get_str(asset, "browser_download_url") else {
                continue;
            };
            if !is_safe_release_url(download_url) {
                continue;
            }
            installer_url = Some(download_url.to_string());
            installer_size = obj_get_u64(asset, "size");
            break;
        }
    }

    let summary = obj_get_str(obj, "body")
        .map(extract_summary)
        .unwrap_or_default();

    CheckResult::Available(ReleaseInfo {
        version: latest_ver.to_string(),
        tag: tag.to_string(),
        release_url: release_url.to_string(),
        installer_url,
        installer_size,
        summary,
    })
}

fn is_x64_installer_name(name: &str) -> bool {
    name.strip_prefix(INSTALLER_PREFIX)
        .and_then(|s| s.strip_suffix(INSTALLER_SUFFIX))
        .is_some_and(|mid| !mid.is_empty())
}

/// Fetches the latest GitHub release synchronously using WinHTTP.
pub fn check_now() -> CheckResult {
    match fetch_latest_json() {
        Ok(body) => parse_latest_release(&body, current_version()),
        Err(msg) => match check_by_page() {
            Ok(result) => {
                crate::log!("updater: API unavailable ({msg}), read the releases page instead");
                result
            }
            Err(page) => {
                crate::log!("updater: releases page unavailable too ({page})");
                CheckResult::Error(msg)
            }
        },
    }
}

/// The latest release from where the releases page redirects, without
/// GitHub's API: no notes then, and the installer found by its name.
fn check_by_page() -> Result<CheckResult, String> {
    let page = request(LATEST_PAGE_URL, "HEAD", &[])?;
    let location = page.location.filter(|_| (300..400).contains(&page.status));
    let Some(release_url) = location else {
        classify_http_status(page.status)?;
        return Err("the releases page did not name a release".into());
    };
    let installer = |tag: &str, version: &str| {
        let url = format!("{RELEASES_PREFIX}releases/download/{tag}/{INSTALLER_PREFIX}{version}{INSTALLER_SUFFIX}");
        // Found: a redirect to where GitHub keeps the file.
        request(&url, "HEAD", &[]).ok().filter(|r| (200..400).contains(&r.status)).map(|_| url)
    };
    Ok(release_from_page(&release_url, current_version(), installer))
}

/// What a release page's address says, against `current`. `installer`
/// gives the installer's address for a tag and a version, if it exists.
fn release_from_page(release_url: &str, current: &str, installer: impl Fn(&str, &str) -> Option<String>) -> CheckResult {
    let Some(current_ver) = Version::parse(current) else {
        return CheckResult::Error("invalid current version".into());
    };
    let tag = release_url.rsplit_once("/releases/tag/").map(|(_, t)| t).unwrap_or("");
    let (true, Some(latest)) = (is_safe_release_url(release_url), Version::parse(tag)) else {
        return CheckResult::Error(format!("unexpected release page: {release_url}"));
    };
    if latest <= current_ver {
        return CheckResult::UpToDate { current: current_ver.to_string() };
    }
    let version = latest.to_string();
    CheckResult::Available(ReleaseInfo {
        installer_url: installer(tag, &version).filter(|u| is_safe_release_url(u)),
        installer_size: None,
        version,
        tag: tag.to_string(),
        release_url: release_url.to_string(),
        summary: String::new(),
    })
}

/// Runs [`check_now`] once on a single short-lived `"taskless-updater"` thread
/// and delivers the result to `on_done` before the thread exits.
pub fn check_async<F: FnOnce(CheckResult) + Send + 'static>(on_done: F) {
    let slot = Arc::new(Mutex::new(Some(on_done)));
    let worker_slot = Arc::clone(&slot);
    let spawned = std::thread::Builder::new()
        .name("taskless-updater".into())
        .spawn(move || {
            let result = check_now();
            if let Ok(mut guard) = worker_slot.lock()
                && let Some(callback) = guard.take()
            {
                callback(result);
            }
        });
    if let Err(e) = spawned {
        crate::log!("updater: could not spawn worker thread: {e}");
        if let Ok(mut guard) = slot.lock()
            && let Some(callback) = guard.take()
        {
            callback(CheckResult::Error(format!(
                "could not start update check: {e}"
            )));
        }
    }
}

struct HttpHandle(*mut core::ffi::c_void);

impl HttpHandle {
    fn new(raw: *mut core::ffi::c_void) -> Option<Self> {
        (!raw.is_null()).then_some(Self(raw))
    }

    fn raw(&self) -> *mut core::ffi::c_void {
        self.0
    }
}

impl Drop for HttpHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

fn split_https_url(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("https://")?;
    let slash = rest.find('/')?;
    let host = &rest[..slash];
    let path = &rest[slash..];
    (!host.is_empty() && !path.is_empty()).then_some((host, path))
}

fn classify_http_status(status: u32) -> Result<(), String> {
    match status {
        200 => Ok(()),
        403 | 429 => Err(format!(
            "GitHub API rate limit reached (HTTP {status}); try again later"
        )),
        404 => Err("No published release found (HTTP 404)".into()),
        _ => Err(format!("Update server returned HTTP {status}")),
    }
}

fn format_winhttp_error(err: &Error) -> String {
    let raw = err.code().0 as u32;
    let win32 = if (raw >> 16) == 0x8007 {
        raw & 0xFFFF
    } else {
        raw
    };
    match win32 {
        ERROR_WINHTTP_TIMEOUT => "Update check timed out".into(),
        ERROR_WINHTTP_NAME_NOT_RESOLVED => "Could not resolve GitHub host".into(),
        ERROR_WINHTTP_CANNOT_CONNECT => "Could not connect to GitHub".into(),
        ERROR_WINHTTP_CONNECTION_ERROR => "Connection to GitHub was interrupted".into(),
        ERROR_WINHTTP_SECURE_FAILURE => "TLS verification failed while contacting GitHub".into(),
        _ => format!("Network error: {err}"),
    }
}

fn add_request_header(request: &HttpHandle, header: &str) -> Result<(), String> {
    let wide: Vec<u16> = header.encode_utf16().collect();
    unsafe {
        WinHttpAddRequestHeaders(
            request.raw(),
            &wide,
            WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
        )
    }
    .map_err(|e| format!("could not set request header: {e}"))
}

fn fetch_latest_json() -> Result<String, String> {
    let response = request(
        LATEST_API_URL,
        "GET",
        &["Accept: application/vnd.github+json", "X-GitHub-Api-Version: 2022-11-28"],
    )?;
    classify_http_status(response.status)?;
    String::from_utf8(response.body).map_err(|_| "release response is not valid UTF-8".into())
}

struct Response {
    status: u32,
    /// Where a redirect points (redirects are not followed).
    location: Option<String>,
    body: Vec<u8>,
}

/// One HTTPS request, its redirects not followed.
fn request(url: &str, method: &str, headers: &[&str]) -> Result<Response, String> {
    let (host, path) = split_https_url(url).ok_or_else(|| "invalid update endpoint URL".to_string())?;
    let agent = HSTRING::from(format!(
        "{REPO_NAME}/{} (+https://github.com/{REPO_OWNER}/{REPO_NAME})",
        current_version()
    ));

    let session = HttpHandle::new(unsafe {
        WinHttpOpen(
            &agent,
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        )
    })
    .ok_or_else(|| format_winhttp_error(&Error::from_win32()))?;

    unsafe {
        WinHttpSetTimeouts(
            session.raw(),
            HTTP_TIMEOUT_MS,
            HTTP_TIMEOUT_MS,
            HTTP_TIMEOUT_MS,
            HTTP_TIMEOUT_MS,
        )
    }
    .map_err(|e| format_winhttp_error(&e))?;

    let decompression = (WINHTTP_DECOMPRESSION_FLAG_GZIP | WINHTTP_DECOMPRESSION_FLAG_DEFLATE)
        .to_ne_bytes();
    let _ = unsafe {
        WinHttpSetOption(
            Some(session.raw().cast_const()),
            WINHTTP_OPTION_DECOMPRESSION,
            Some(&decompression),
        )
    };

    let connect = HttpHandle::new(unsafe {
        WinHttpConnect(
            session.raw(),
            &HSTRING::from(host),
            INTERNET_DEFAULT_HTTPS_PORT,
            0,
        )
    })
    .ok_or_else(|| format_winhttp_error(&Error::from_win32()))?;

    let request = HttpHandle::new(unsafe {
        WinHttpOpenRequest(
            connect.raw(),
            &HSTRING::from(method),
            &HSTRING::from(path),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        )
    })
    .ok_or_else(|| format_winhttp_error(&Error::from_win32()))?;

    for header in headers {
        add_request_header(&request, header)?;
    }
    let no_redirects = WINHTTP_DISABLE_REDIRECTS.to_ne_bytes();
    unsafe { WinHttpSetOption(Some(request.raw().cast_const()), WINHTTP_OPTION_DISABLE_FEATURE, Some(&no_redirects)) }
        .map_err(|e| format_winhttp_error(&e))?;

    unsafe { WinHttpSendRequest(request.raw(), None, None, 0, 0, 0) }
        .map_err(|e| format_winhttp_error(&e))?;

    unsafe { WinHttpReceiveResponse(request.raw(), std::ptr::null_mut()) }
        .map_err(|e| format_winhttp_error(&e))?;

    let mut status: u32 = 0;
    let mut status_len = size_of::<u32>() as u32;
    let mut index: u32 = 0;
    unsafe {
        WinHttpQueryHeaders(
            request.raw(),
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut status as *mut u32).cast()),
            &mut status_len,
            &mut index,
        )
    }
    .map_err(|e| format_winhttp_error(&e))?;

    let mut location = [0u16; 1024];
    let mut location_len = size_of_val(&location) as u32;
    let mut index: u32 = 0;
    let location = unsafe {
        WinHttpQueryHeaders(
            request.raw(),
            WINHTTP_QUERY_LOCATION,
            PCWSTR::null(),
            Some(location.as_mut_ptr().cast()),
            &mut location_len,
            &mut index,
        )
    }
    .ok()
    .map(|_| String::from_utf16_lossy(&location[..location_len as usize / 2]));

    let mut body = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        let mut available: u32 = 0;
        unsafe { WinHttpQueryDataAvailable(request.raw(), &mut available) }
            .map_err(|e| format_winhttp_error(&e))?;
        if available == 0 {
            break;
        }
        let mut remaining = available as usize;
        while remaining > 0 {
            let cap_left = MAX_RESPONSE_BYTES.saturating_sub(body.len());
            if cap_left == 0 {
                return Err("release response exceeded 512 KiB limit".into());
            }
            let want = remaining.min(buf.len()).min(cap_left);
            let mut read: u32 = 0;
            unsafe {
                WinHttpReadData(
                    request.raw(),
                    buf.as_mut_ptr().cast(),
                    want as u32,
                    &mut read,
                )
            }
            .map_err(|e| format_winhttp_error(&e))?;
            if read == 0 {
                break;
            }
            body.extend_from_slice(&buf[..read as usize]);
            remaining = remaining.saturating_sub(read as usize);
        }
    }

    Ok(Response { status, location, body })
}

// ---------------------------------------------------------------------------
// Release summary extraction (markdown -> clean single-line headline)
// ---------------------------------------------------------------------------

fn extract_summary(body: &str) -> String {
    for raw_line in body.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || is_horizontal_rule(trimmed) {
            continue;
        }
        let cleaned = clean_markdown_line(trimmed);
        if !cleaned.is_empty() {
            return truncate_chars(&cleaned, MAX_SUMMARY_CHARS);
        }
    }
    String::new()
}

fn is_horizontal_rule(line: &str) -> bool {
    let mut marker: Option<char> = None;
    let mut count = 0usize;
    for ch in line.chars() {
        if ch.is_whitespace() {
            continue;
        }
        if matches!(ch, '-' | '*' | '_') {
            if let Some(m) = marker {
                if ch != m {
                    return false;
                }
            } else {
                marker = Some(ch);
            }
            count += 1;
        } else {
            return false;
        }
    }
    count >= 3
}

fn clean_markdown_line(line: &str) -> String {
    let mut s = line.trim();
    loop {
        let before = s;
        // Blockquote prefix.
        if let Some(rest) = s.strip_prefix('>') {
            s = rest.trim_start();
        }
        // ATX heading prefix (`#`..`######` followed by space or end).
        let hashes = s.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&hashes) {
            let after = &s[hashes..];
            if after.is_empty() {
                return String::new();
            }
            if after.starts_with([' ', '\t']) {
                s = after.trim_start();
            }
        }
        // Unordered list bullet.
        for prefix in ["- ", "* ", "+ "] {
            if let Some(rest) = s.strip_prefix(prefix) {
                s = rest.trim_start();
            }
        }
        // Ordered list prefix (`1. ` or `1) `).
        let digits = s.bytes().take_while(|b| b.is_ascii_digit()).count();
        if digits > 0 {
            let after = &s[digits..];
            if let Some(rest) = after.strip_prefix(". ").or_else(|| after.strip_prefix(") ")) {
                s = rest.trim_start();
            }
        }
        // Task list checkbox.
        for box_prefix in ["[ ] ", "[x] ", "[X] "] {
            if let Some(rest) = s.strip_prefix(box_prefix) {
                s = rest.trim_start();
            }
        }
        if s == before {
            break;
        }
    }

    // Strip optional closing ATX heading hashes (`title ##`).
    let trimmed_hashes = s.trim_end_matches('#');
    if trimmed_hashes.len() < s.len()
        && (trimmed_hashes.is_empty() || trimmed_hashes.ends_with([' ', '\t']))
    {
        s = trimmed_hashes.trim_end();
    }

    let s = strip_images_and_links(s);
    let s = strip_html_tags(&s);
    let s = strip_inline_syntax(&s);
    collapse_whitespace(&s)
}

fn strip_images_and_links(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;

    while i < bytes.len() {
        // Image: `![alt](url)` -> dropped so screenshots don't become the headline.
        if bytes[i] == b'!'
            && i + 1 < bytes.len()
            && bytes[i + 1] == b'['
            && let Some(end) = match_bracket_target(input, i + 1)
        {
            i = end.after_target;
            continue;
        }
        // Link: `[label](url)` or `[label][ref]` -> keep cleaned `label`.
        if bytes[i] == b'['
            && let Some(m) = match_bracket_target(input, i)
        {
            let label = strip_images_and_links(&input[i + 1..m.close_bracket]);
            out.push_str(&label);
            i = m.after_target;
            continue;
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

struct BracketMatch {
    close_bracket: usize,
    after_target: usize,
}

fn match_bracket_target(s: &str, open_bracket: usize) -> Option<BracketMatch> {
    let bytes = s.as_bytes();
    let mut depth = 0usize;
    let mut i = open_bracket;
    let mut close_bracket = None;

    while i < bytes.len() {
        match bytes[i] {
            b'\\' if i + 1 < bytes.len() => i += 2,
            b'[' => {
                depth += 1;
                i += 1;
            }
            b']' => {
                depth -= 1;
                if depth == 0 {
                    close_bracket = Some(i);
                    break;
                }
                i += 1;
            }
            _ => i += 1,
        }
    }

    let close = close_bracket?;
    let next = close + 1;
    if next >= bytes.len() {
        return None;
    }

    let (open_delim, close_delim) = match bytes[next] {
        b'(' => (b'(', b')'),
        b'[' => (b'[', b']'),
        _ => return None,
    };

    let mut d = 0usize;
    let mut j = next;
    while j < bytes.len() {
        match bytes[j] {
            b'\\' if j + 1 < bytes.len() => j += 2,
            b if b == open_delim => {
                d += 1;
                j += 1;
            }
            b if b == close_delim => {
                d -= 1;
                if d == 0 {
                    return Some(BracketMatch {
                        close_bracket: close,
                        after_target: j + 1,
                    });
                }
                j += 1;
            }
            _ => j += 1,
        }
    }
    None
}

fn strip_html_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        if bytes[i] == b'<'
            && i + 1 < bytes.len()
            && (bytes[i + 1].is_ascii_alphabetic() || matches!(bytes[i + 1], b'/' | b'!'))
            && let Some(rel_end) = input[i + 1..].find('>')
        {
            let inside = &input[i + 1..i + 1 + rel_end];
            if !inside.contains('<') {
                i += rel_end + 2;
                continue;
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

fn strip_inline_syntax(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;

    while i < chars.len() {
        let ch = chars[i];
        // Markdown backslash escape (`\*`, `\_`, `\#`, etc.).
        if ch == '\\'
            && i + 1 < chars.len()
            && chars[i + 1].is_ascii_punctuation()
        {
            out.push(chars[i + 1]);
            i += 2;
            continue;
        }
        // Backticks, asterisks, and strikethrough tildes.
        if matches!(ch, '`' | '*') {
            i += 1;
            continue;
        }
        if ch == '~' && i + 1 < chars.len() && chars[i + 1] == '~' {
            i += 2;
            continue;
        }
        // Double underscores `__bold__` are always emphasis; single `_` is
        // kept when inside snake_case identifiers (`hide_native_taskbar`).
        if ch == '_' {
            if i + 1 < chars.len() && chars[i + 1] == '_' {
                i += 2;
                continue;
            }
            let prev_alnum = i > 0 && chars[i - 1].is_alphanumeric();
            let next_alnum = i + 1 < chars.len() && chars[i + 1].is_alphanumeric();
            if !(prev_alnum && next_alnum) {
                i += 1;
                continue;
            }
        }
        out.push(ch);
        i += 1;
    }

    out
}

fn collapse_whitespace(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_space = true;
    for ch in input.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    if max_chars == 0 {
        return String::new();
    }
    let keep = max_chars - 1;
    let cut_byte = s
        .char_indices()
        .nth(keep)
        .map(|(idx, _)| idx)
        .unwrap_or(s.len());
    let prefix = &s[..cut_byte];
    let trimmed = match prefix.rfind(' ') {
        Some(space) if space >= cut_byte / 2 => prefix[..space].trim_end(),
        _ => prefix.trim_end(),
    };
    format!("{trimmed}…")
}

// ---------------------------------------------------------------------------
// Strict minimal RFC 8259 JSON parser (zero external dependencies)
// ---------------------------------------------------------------------------

#[derive(Debug, PartialEq)]
enum JsonValue {
    Null,
    Bool(bool),
    /// Non-negative integer fitting in `u64` is `Some(n)`; negative, floating-point,
    /// or out-of-range valid JSON numbers are preserved as `None`.
    Number(Option<u64>),
    String(String),
    Array(Vec<JsonValue>),
    Object(Vec<(String, JsonValue)>),
}

impl JsonValue {
    fn as_object(&self) -> Option<&[(String, JsonValue)]> {
        match self {
            Self::Object(entries) => Some(entries),
            _ => None,
        }
    }

    fn as_array(&self) -> Option<&[JsonValue]> {
        match self {
            Self::Array(items) => Some(items),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s),
            _ => None,
        }
    }

    fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Number(n) => *n,
            _ => None,
        }
    }
}

fn obj_get<'a>(entries: &'a [(String, JsonValue)], key: &str) -> Option<&'a JsonValue> {
    entries
        .iter()
        .rev()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v)
}

fn obj_get_str<'a>(entries: &'a [(String, JsonValue)], key: &str) -> Option<&'a str> {
    obj_get(entries, key).and_then(JsonValue::as_str)
}

fn obj_get_bool(entries: &[(String, JsonValue)], key: &str) -> Option<bool> {
    obj_get(entries, key).and_then(JsonValue::as_bool)
}

fn obj_get_u64(entries: &[(String, JsonValue)], key: &str) -> Option<u64> {
    obj_get(entries, key).and_then(JsonValue::as_u64)
}

fn obj_get_array<'a>(entries: &'a [(String, JsonValue)], key: &str) -> Option<&'a [JsonValue]> {
    obj_get(entries, key).and_then(JsonValue::as_array)
}

fn parse_json(src: &str) -> Result<JsonValue, String> {
    let mut parser = JsonParser {
        src,
        bytes: src.as_bytes(),
        pos: 0,
        depth: 0,
    };
    parser.skip_ws();
    let value = parser.parse_value()?;
    parser.skip_ws();
    if parser.pos != parser.bytes.len() {
        return Err(format!("unexpected trailing byte at offset {}", parser.pos));
    }
    Ok(value)
}

struct JsonParser<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    depth: usize,
}

impl<'a> JsonParser<'a> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while let Some(b) = self.peek() {
            if matches!(b, b' ' | b'\t' | b'\n' | b'\r') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn parse_value(&mut self) -> Result<JsonValue, String> {
        self.skip_ws();
        let Some(b) = self.peek() else {
            return Err("unexpected end of JSON".into());
        };
        match b {
            b'{' => self.parse_object(),
            b'[' => self.parse_array(),
            b'"' => self.parse_string().map(JsonValue::String),
            b't' => self.expect_literal(b"true", JsonValue::Bool(true)),
            b'f' => self.expect_literal(b"false", JsonValue::Bool(false)),
            b'n' => self.expect_literal(b"null", JsonValue::Null),
            b'-' | b'0'..=b'9' => self.parse_number(),
            _ => Err(format!("unexpected byte 0x{b:02X} at offset {}", self.pos)),
        }
    }

    fn expect_literal(&mut self, literal: &[u8], value: JsonValue) -> Result<JsonValue, String> {
        if self.bytes[self.pos..].starts_with(literal) {
            self.pos += literal.len();
            Ok(value)
        } else {
            Err(format!("invalid literal at offset {}", self.pos))
        }
    }

    fn parse_object(&mut self) -> Result<JsonValue, String> {
        self.depth += 1;
        if self.depth > MAX_JSON_DEPTH {
            return Err("JSON nesting limit exceeded".into());
        }
        self.pos += 1; // '{'
        self.skip_ws();
        let mut entries = Vec::new();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            self.depth -= 1;
            return Ok(JsonValue::Object(entries));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err(format!("expected object key at offset {}", self.pos));
            }
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(format!("expected ':' at offset {}", self.pos));
            }
            self.pos += 1;
            let value = self.parse_value()?;
            entries.push((key, value));
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b'}') => {
                    self.pos += 1;
                    self.depth -= 1;
                    return Ok(JsonValue::Object(entries));
                }
                _ => {
                    return Err(format!("expected ',' or '}}' at offset {}", self.pos));
                }
            }
        }
    }

    fn parse_array(&mut self) -> Result<JsonValue, String> {
        self.depth += 1;
        if self.depth > MAX_JSON_DEPTH {
            return Err("JSON nesting limit exceeded".into());
        }
        self.pos += 1; // '['
        self.skip_ws();
        let mut items = Vec::new();
        if self.peek() == Some(b']') {
            self.pos += 1;
            self.depth -= 1;
            return Ok(JsonValue::Array(items));
        }
        loop {
            let value = self.parse_value()?;
            items.push(value);
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b']') => {
                    self.pos += 1;
                    self.depth -= 1;
                    return Ok(JsonValue::Array(items));
                }
                _ => {
                    return Err(format!("expected ',' or ']' at offset {}", self.pos));
                }
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, String> {
        debug_assert_eq!(self.peek(), Some(b'"'));
        self.pos += 1;
        let mut out = String::new();
        let mut chunk_start = self.pos;

        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            match b {
                b'"' => {
                    out.push_str(&self.src[chunk_start..self.pos]);
                    self.pos += 1;
                    return Ok(out);
                }
                b'\\' => {
                    out.push_str(&self.src[chunk_start..self.pos]);
                    self.pos += 1;
                    self.parse_escape(&mut out)?;
                    chunk_start = self.pos;
                }
                0x00..=0x1F => {
                    return Err(format!(
                        "unescaped control character in string at offset {}",
                        self.pos
                    ));
                }
                _ => {
                    self.pos += 1;
                }
            }
        }
        Err("unterminated JSON string".into())
    }

    fn parse_escape(&mut self, out: &mut String) -> Result<(), String> {
        let Some(esc) = self.peek() else {
            return Err("truncated escape sequence".into());
        };
        self.pos += 1;
        match esc {
            b'"' => out.push('"'),
            b'\\' => out.push('\\'),
            b'/' => out.push('/'),
            b'b' => out.push('\u{0008}'),
            b'f' => out.push('\u{000C}'),
            b'n' => out.push('\n'),
            b'r' => out.push('\r'),
            b't' => out.push('\t'),
            b'u' => {
                let code = self.parse_hex4()?;
                if (0xD800..=0xDBFF).contains(&code) {
                    if !self.bytes[self.pos..].starts_with(b"\\u") {
                        return Err(format!(
                            "unpaired UTF-16 high surrogate at offset {}",
                            self.pos
                        ));
                    }
                    self.pos += 2;
                    let low = self.parse_hex4()?;
                    if !(0xDC00..=0xDFFF).contains(&low) {
                        return Err(format!(
                            "invalid UTF-16 low surrogate at offset {}",
                            self.pos
                        ));
                    }
                    let combined =
                        0x10000 + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                    let ch = char::from_u32(combined)
                        .ok_or_else(|| "invalid Unicode scalar value".to_string())?;
                    out.push(ch);
                } else if (0xDC00..=0xDFFF).contains(&code) {
                    return Err(format!(
                        "unexpected UTF-16 low surrogate at offset {}",
                        self.pos
                    ));
                } else {
                    let ch = char::from_u32(code as u32)
                        .ok_or_else(|| "invalid Unicode scalar value".to_string())?;
                    out.push(ch);
                }
            }
            _ => {
                return Err(format!(
                    "invalid escape sequence '\\{}' at offset {}",
                    esc as char,
                    self.pos - 1
                ));
            }
        }
        Ok(())
    }

    fn parse_hex4(&mut self) -> Result<u16, String> {
        if self.pos + 4 > self.bytes.len() {
            return Err("truncated \\uXXXX escape".into());
        }
        let mut value = 0u16;
        for &b in &self.bytes[self.pos..self.pos + 4] {
            let digit = match b {
                b'0'..=b'9' => (b - b'0') as u16,
                b'a'..=b'f' => (b - b'a' + 10) as u16,
                b'A'..=b'F' => (b - b'A' + 10) as u16,
                _ => {
                    return Err(format!("invalid hex digit in \\uXXXX at offset {}", self.pos));
                }
            };
            value = (value << 4) | digit;
        }
        self.pos += 4;
        Ok(value)
    }

    fn parse_number(&mut self) -> Result<JsonValue, String> {
        let start = self.pos;
        let negative = if self.peek() == Some(b'-') {
            self.pos += 1;
            true
        } else {
            false
        };

        match self.peek() {
            Some(b'0') => {
                self.pos += 1;
                if matches!(self.peek(), Some(b'0'..=b'9')) {
                    return Err(format!("leading zero in number at offset {start}"));
                }
            }
            Some(b'1'..=b'9') => {
                self.pos += 1;
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err(format!("invalid number at offset {start}")),
        }

        let mut is_float = false;
        if self.peek() == Some(b'.') {
            is_float = true;
            self.pos += 1;
            let frac_start = self.pos;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
            if self.pos == frac_start {
                return Err(format!("missing fraction digits at offset {}", self.pos));
            }
        }

        if matches!(self.peek(), Some(b'e' | b'E')) {
            is_float = true;
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            let exp_start = self.pos;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
            if self.pos == exp_start {
                return Err(format!("missing exponent digits at offset {}", self.pos));
            }
        }

        let raw = &self.src[start..self.pos];
        let as_u64 = if !negative && !is_float {
            raw.parse::<u64>().ok()
        } else {
            None
        };
        Ok(JsonValue::Number(as_u64))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Against GitHub itself: `cargo test live_check -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_check() {
        println!("API: {:?}", fetch_latest_json().map(|b| b.len()));
        println!("page: {:?}", check_by_page());
        println!("as an older version: {:?}", release_from_page("https://github.com/raph559/Taskless/releases/tag/v0.2.1", "0.1.0", |tag, v| {
            let url = format!("{RELEASES_PREFIX}releases/download/{tag}/{INSTALLER_PREFIX}{v}{INSTALLER_SUFFIX}");
            request(&url, "HEAD", &[]).ok().filter(|r| (200..400).contains(&r.status)).map(|_| url)
        }));
        println!("check_now: {:?}", check_now());
    }

    #[test]
    fn the_releases_page_names_the_latest_release() {
        let page = "https://github.com/raph559/Taskless/releases/tag/v0.3.0";
        let found = |tag: &str, v: &str| Some(format!("https://github.com/raph559/Taskless/releases/download/{tag}/Taskless-Setup-{v}-x64.exe"));
        match release_from_page(page, "0.2.1", found) {
            CheckResult::Available(info) => {
                assert_eq!((info.version.as_str(), info.tag.as_str(), info.release_url.as_str()), ("0.3.0", "v0.3.0", page));
                assert_eq!(info.download_url(), "https://github.com/raph559/Taskless/releases/download/v0.3.0/Taskless-Setup-0.3.0-x64.exe");
            }
            other => panic!("{other:?}"),
        }
        // Without its installer: the page.
        match release_from_page(page, "0.2.1", |_, _| None) {
            CheckResult::Available(info) => assert_eq!(info.download_url(), page),
            other => panic!("{other:?}"),
        }
        assert!(matches!(release_from_page(page, "0.3.0", found), CheckResult::UpToDate { .. }));
        // Anything but this repository's release pages.
        for bad in ["https://example.com/releases/tag/v9.0.0", "https://github.com/raph559/Taskless/releases", "https://github.com/raph559/Taskless/releases/tag/latest"] {
            assert!(matches!(release_from_page(bad, "0.2.1", found), CheckResult::Error(_)), "{bad}");
        }
        let evil = |_: &str, _: &str| Some("https://example.com/x.exe".to_string());
        match release_from_page(page, "0.2.1", evil) {
            CheckResult::Available(info) => assert_eq!(info.installer_url, None),
            other => panic!("{other:?}"),
        }
    }


    const SAMPLE_RELEASE_JSON: &str = r###"{
        "url": "https://api.github.com/repos/raph559/Taskless/releases/198765432",
        "html_url": "https://github.com/raph559/Taskless/releases/tag/v0.2.2",
        "id": 198765432,
        "tag_name": "v0.2.2",
        "name": "Taskless 0.2.2",
        "draft": false,
        "prerelease": false,
        "created_at": "2026-12-20T18:00:00Z",
        "body": "## Hardware detail panels & \"live\" calendar\r\n\r\n- Added frosted-glass CPU/GPU/RAM/Network panels.\r\n- Built-in updater check.",
        "assets": [
            {
                "id": 1001,
                "name": "Taskless-0.2.2-checksums.txt",
                "size": 128,
                "browser_download_url": "https://github.com/raph559/Taskless/releases/download/v0.2.2/Taskless-0.2.2-checksums.txt"
            },
            {
                "id": 1002,
                "name": "Taskless-Setup-0.2.2-x64.exe",
                "size": 4321987,
                "browser_download_url": "https://github.com/raph559/Taskless/releases/download/v0.2.2/Taskless-Setup-0.2.2-x64.exe"
            }
        ]
    }"###;

    #[test]
    fn version_parse_and_ordering() {
        let v021 = Version::parse("0.2.1").unwrap();
        let v021_prefixed = Version::parse("v0.2.1").unwrap();
        let v021_ws = Version::parse("  V0.2.1\r\n").unwrap();
        let v022 = Version::parse("0.2.2").unwrap();
        let v029 = Version::parse("0.2.9").unwrap();
        let v0210 = Version::parse("0.2.10").unwrap();
        let v100 = Version::parse("1.0.0").unwrap();

        assert_eq!(v021, v021_prefixed);
        assert_eq!(v021, v021_ws);
        assert_eq!(v021.to_string(), "0.2.1");
        assert!(v021 < v022);
        assert!(v029 < v0210);
        assert!(v0210 < v100);

        for invalid in [
            "",
            "   ",
            "0.2",
            "0.2.1.0",
            "vv0.2.1",
            "v 0.2.1",
            "0.2.2-rc.1",
            "v0.2.2-beta",
            "0.2.2-alpha.1",
            "0.2.2+build.42",
            "01.2.3",
            "0.02.1",
            "-0.2.1",
            "+0.2.1",
            "abc",
            "99999999999999999999.0.0",
        ] {
            assert_eq!(Version::parse(invalid), None, "should reject {invalid:?}");
        }
    }

    #[test]
    fn cooldown_boundaries_and_clock_skew() {
        let base = 1_766_259_667;
        // Never checked before.
        assert!(should_auto_check(0, base));
        assert!(should_auto_check(0, 0));
        // Inside 6-hour cooldown window.
        assert!(!should_auto_check(base, base));
        assert!(!should_auto_check(base, base + AUTO_CHECK_COOLDOWN_SECS - 1));
        // At and past 6-hour cooldown boundary.
        assert!(should_auto_check(base, base + AUTO_CHECK_COOLDOWN_SECS));
        assert!(should_auto_check(base, base + AUTO_CHECK_COOLDOWN_SECS + 1));
        // Clock skew (recorded timestamp in the future) does not panic and self-heals.
        assert!(should_auto_check(base + 3600, base));
    }

    #[test]
    fn parses_real_github_release_payload() {
        let result = parse_latest_release(SAMPLE_RELEASE_JSON, "0.2.1");
        assert_eq!(
            result,
            CheckResult::Available(ReleaseInfo {
                version: "0.2.2".into(),
                tag: "v0.2.2".into(),
                release_url: "https://github.com/raph559/Taskless/releases/tag/v0.2.2".into(),
                installer_url: Some(
                    "https://github.com/raph559/Taskless/releases/download/v0.2.2/Taskless-Setup-0.2.2-x64.exe"
                        .into()
                ),
                installer_size: Some(4_321_987),
                summary: r#"Hardware detail panels & "live" calendar"#.into(),
            })
        );
    }

    #[test]
    fn up_to_date_for_same_or_older_version() {
        assert_eq!(
            parse_latest_release(SAMPLE_RELEASE_JSON, "0.2.2"),
            CheckResult::UpToDate {
                current: "0.2.2".into()
            }
        );
        assert_eq!(
            parse_latest_release(SAMPLE_RELEASE_JSON, "0.3.0"),
            CheckResult::UpToDate {
                current: "0.3.0".into()
            }
        );
    }

    #[test]
    fn ignores_draft_and_prerelease() {
        let draft = r#"{
            "tag_name": "v0.9.0",
            "draft": true,
            "prerelease": false,
            "html_url": "https://github.com/raph559/Taskless/releases/tag/v0.9.0"
        }"#;
        assert_eq!(
            parse_latest_release(draft, "0.2.1"),
            CheckResult::UpToDate {
                current: "0.2.1".into()
            }
        );

        let prerelease = r#"{
            "tag_name": "v0.3.0-rc.1",
            "draft": false,
            "prerelease": true,
            "html_url": "https://github.com/raph559/Taskless/releases/tag/v0.3.0-rc.1"
        }"#;
        assert_eq!(
            parse_latest_release(prerelease, "0.2.1"),
            CheckResult::UpToDate {
                current: "0.2.1".into()
            }
        );
    }

    #[test]
    fn missing_installer_asset_falls_back_to_release_page() {
        let json = r#"{
            "tag_name": "v0.2.3",
            "draft": false,
            "prerelease": false,
            "html_url": "https://github.com/raph559/Taskless/releases/tag/v0.2.3",
            "body": null,
            "assets": [
                {
                    "name": "Taskless-0.2.3-portable.zip",
                    "size": 2000000,
                    "browser_download_url": "https://github.com/raph559/Taskless/releases/download/v0.2.3/Taskless-0.2.3-portable.zip"
                }
            ]
        }"#;
        assert_eq!(
            parse_latest_release(json, "0.2.1"),
            CheckResult::Available(ReleaseInfo {
                version: "0.2.3".into(),
                tag: "v0.2.3".into(),
                release_url: "https://github.com/raph559/Taskless/releases/tag/v0.2.3".into(),
                installer_url: None,
                installer_size: None,
                summary: String::new(),
            })
        );
    }

    #[test]
    fn json_escapes_unicode_surrogates_and_nested_structures() {
        let json = r#"{
            "tag_name": "v0.2.5",
            "draft": false,
            "prerelease": false,
            "html_url": "https://github.com/raph559/Taskless/releases/tag/v0.2.5",
            "meta": {
                "nested": [true, false, null, -42, 3.14159, 1.5e-3, 0, {"k": "a\\b\/c\t\b\f"}]
            },
            "body": "![banner](https://example.com/img.png)\n\n> ### **R\u00e9glages** & `hide_native_taskbar` \uD83D\uDE80 [Guide](https://raph559.github.io/Taskless/)",
            "assets": []
        }"#;
        let CheckResult::Available(info) = parse_latest_release(json, "0.2.1") else {
            panic!("expected Available");
        };
        assert_eq!(info.version, "0.2.5");
        assert_eq!(info.summary, "Réglages & hide_native_taskbar 🚀 Guide");
    }

    #[test]
    fn summary_strips_markdown_and_caps_at_140_chars() {
        let long_body = format!(
            "---\n\n- [x] **{}**",
            "améliorations continues de la barre supérieure ".repeat(6)
        );
        let summary = extract_summary(&long_body);
        assert!(summary.chars().count() <= MAX_SUMMARY_CHARS);
        assert!(summary.ends_with('…'));
        assert!(!summary.contains("**"));
        assert!(!summary.starts_with('-'));

        assert_eq!(extract_summary(""), "");
        assert_eq!(extract_summary("   \n---\n***\n"), "");
    }

    #[test]
    fn rejects_unsafe_and_spoofed_urls() {
        assert!(is_safe_release_url(
            "https://github.com/raph559/Taskless/releases/tag/v0.2.2"
        ));
        assert!(is_safe_release_url(
            "https://github.com/raph559/Taskless/releases/download/v0.2.2/Taskless-Setup-0.2.2-x64.exe"
        ));

        for bad in [
            "http://github.com/raph559/Taskless/releases/tag/v0.2.2",
            "https://github.com/raph559/Taskless-evil/releases/tag/v0.2.2",
            "https://github.com@evil.example/raph559/Taskless/releases/tag/v0.2.2",
            "https://evil.example/https://github.com/raph559/Taskless/releases/tag/v0.2.2",
            "https://github.com/raph559/Taskless/releases/tag/v0.2.2 --flag",
            "https://github.com/raph559/Taskless/releases/tag/v0.2.2\r\n",
            "https://github.com/raph559/Taskless/releases/tag/v0.2.2\0",
            "https://github.com/raph559/Taskless/../../other/repo",
            "https://github.com/raph559/Taskless/%2e%2e/other",
            "https://github.com/raph559/Taskless/releases\\evil.exe",
            "https://github.com/raph559/Taskless/releases/\"quoted\"",
            "javascript:alert(1)",
            "file:///C:/Windows/System32/calc.exe",
        ] {
            assert!(!is_safe_release_url(bad), "should reject {bad:?}");
            assert!(!open_url(bad), "open_url must refuse {bad:?}");
        }

        // Spoofed html_url fails the whole release parse.
        let spoofed_release = r#"{
            "tag_name": "v0.2.2",
            "draft": false,
            "prerelease": false,
            "html_url": "https://evil.example/raph559/Taskless/releases/tag/v0.2.2",
            "assets": []
        }"#;
        assert!(matches!(
            parse_latest_release(spoofed_release, "0.2.1"),
            CheckResult::Error(_)
        ));

        // Spoofed installer download URL is rejected while keeping the validated release URL.
        let spoofed_asset = r#"{
            "tag_name": "v0.2.2",
            "draft": false,
            "prerelease": false,
            "html_url": "https://github.com/raph559/Taskless/releases/tag/v0.2.2",
            "assets": [
                {
                    "name": "Taskless-Setup-0.2.2-x64.exe",
                    "size": 12345,
                    "browser_download_url": "https://evil.example/Taskless-Setup-0.2.2-x64.exe"
                }
            ]
        }"#;
        let CheckResult::Available(info) = parse_latest_release(spoofed_asset, "0.2.1") else {
            panic!("expected Available with installer_url stripped");
        };
        assert_eq!(info.installer_url, None);
        assert_eq!(info.installer_size, None);
    }

    #[test]
    fn rejects_malformed_or_truncated_json() {
        for bad in [
            "",
            "   ",
            "{",
            r#"{"tag_name": "v0.2.2""#,
            r#"{"tag_name": "v0.2.2",}"#,
            r#"{"tag_name": "v0.2.2"} trailing"#,
            r#"[]"#,
            r#""just a string""#,
            r#"{"a": 01}"#,
            r#"{"a": 1.}"#,
            r#"{"a": 1e+}"#,
            r#"{"a": "bad\x41escape"}"#,
            r#"{"a": "lone\uD83Dsurrogate"}"#,
            r#"{"a": "lone\uDE80low"}"#,
            "{\"a\": \"raw\nnewline\"}",
        ] {
            assert!(
                matches!(parse_latest_release(bad, "0.2.1"), CheckResult::Error(_)),
                "should fail on {bad:?}"
            );
        }

        // Deeply nested JSON hits depth limit cleanly without stack overflow.
        let deep = format!("{}{}", "[".repeat(100), "]".repeat(100));
        assert!(parse_json(&deep).is_err());
    }

    #[test]
    fn classifies_http_status_and_endpoint_url() {
        assert_eq!(
            split_https_url(LATEST_API_URL),
            Some(("api.github.com", "/repos/raph559/Taskless/releases/latest"))
        );
        assert!(classify_http_status(200).is_ok());
        assert!(classify_http_status(403).unwrap_err().contains("rate limit"));
        assert!(classify_http_status(429).unwrap_err().contains("rate limit"));
        assert!(classify_http_status(404).unwrap_err().contains("404"));
        assert!(classify_http_status(503).unwrap_err().contains("503"));
        assert!(Version::parse(current_version()).is_some());
        assert!(now_unix() > 1_700_000_000);

        for lang in [crate::format::Lang::Fr, crate::format::Lang::En] {
            let demo = demo_release(lang);
            assert!(Version::parse(&demo.version).unwrap() > Version::parse(current_version()).unwrap());
            assert!(is_safe_release_url(&demo.release_url));
            assert!(is_safe_release_url(demo.download_url()));
            assert!(demo.installer_size.is_some_and(|s| s > 0));
            assert!(!demo.summary.trim().is_empty());
        }
    }
}
