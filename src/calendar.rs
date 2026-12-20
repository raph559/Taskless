//! Native frosted-glass Clock & Calendar flyout panel.
//!
//! Opens below the top-bar clock using the same frosted glass material,
//! specular edge light, outer shadow, and `Motion::Panels` timing as
//! `src/hardware.rs` and `src/control.rs`.
//!
//! Event-driven only: zero polling loops and zero internal timers. Live time
//! and world clocks refresh when `App` calls `update()` on its existing clock
//! tick; hover pills glide on the compositor without redrawing the surface.

use crate::config::{Color, Config};
use crate::format::Lang;
use crate::gfx::{self, Edge, Gfx, Glass, TextBlock, v2, v3};
use crate::motion::Motion;
use std::collections::HashMap;
use std::sync::OnceLock;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::*;
use windows::Win32::Foundation::*;
use windows::Win32::Globalization::{GetDateFormatEx, GetTimeFormatEx, TIME_FORMAT_FLAGS};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_OPEN, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetKeyState, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VIRTUAL_KEY,
    VK_ESCAPE, VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE,
    VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, GetForegroundWindow, GetWindowRect, SW_SHOW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE,
    SWP_NOZORDER, SetForegroundWindow, SetWindowPos, ShowWindow,
};
use windows::core::*;
use windows_numerics::Vector3;

/// Duration of the panel's closing animation in milliseconds (scaled by `Motion::Panels`).
pub const CLOSE_MS: i64 = 120;

const OPEN_MS: i64 = 190;
const HOVER_MS: i64 = 110;
/// A month's days slide in from the side it comes from, as the last
/// month's slide away, over this distance (DIPs).
const MONTH_IN_MS: i64 = 260;
const MONTH_OUT_MS: i64 = 180;
const MONTH_SLIDE: f32 = 34.0;
const WHEEL_STEP: i32 = 120;
const MAX_WORLD_CLOCKS: usize = 8;

/// Panel geometry in DIPs, aligned with `src/hardware.rs`.
const W: f32 = 328.0;
const PX: f32 = 16.0;
const CW: f32 = W - 2.0 * PX;
const PT: f32 = 14.0;
const PB: f32 = 12.0;
const RADIUS: f32 = 18.0;
const MODULE_R: f32 = 12.0;
const SHADOW: f32 = 22.0;
const GAP: f32 = 8.0;
const SECTION_GAP: f32 = 10.0;

const HERO_TIME_H: f32 = 36.0;
const HERO_DATE_H: f32 = 18.0;
const HERO_TZ_H: f32 = 15.0;

const CAL_PAD_X: f32 = 10.0;
const CAL_PAD_TOP: f32 = 10.0;
const CAL_PAD_BOT: f32 = 10.0;
const CAL_HDR_H: f32 = 26.0;
const NAV_BTN: f32 = 26.0;
const NAV_GAP: f32 = 4.0;
const TODAY_PILL_H: f32 = 22.0;
const TODAY_PILL_W_FR: f32 = 78.0;
const TODAY_PILL_W_EN: f32 = 52.0;
const WEEKDAY_H: f32 = 20.0;
const WEEK_COL_W: f32 = 24.0;
const WEEK_GAP: f32 = 6.0;
const DAY_ROWS: usize = 6;
const DAY_COLS: usize = 7;
const DAY_ROW_H: f32 = 30.0;
const DAY_CIRCLE: f32 = 28.0;
/// A month's or a year's pill in the zoomed-out views, and the room
/// around its name.
const PICK_H: f32 = 30.0;
const PICK_PAD: f32 = 14.0;
/// The month shown in the zoomed-out view, when it is not the one picked.
const TODAY_TEXT: Color = Color::rgba(96, 165, 250, 255);

const WC_PAD_X: f32 = 12.0;
const WC_PAD_TOP: f32 = 9.0;
const WC_PAD_BOT: f32 = 6.0;
const WC_HDR_H: f32 = 18.0;
const WC_ROW_H: f32 = 40.0;

const FOOTER_H: f32 = 32.0;
const FOOTER_GAP: f32 = 8.0;

/// Glass material and WCAG AA dark-glass palette.
const TILE_TINT: Color = Color::rgba(24, 26, 34, 195);
const MODULE_BG: Color = Color::rgba(255, 255, 255, 13);
const MODULE_BORDER: Color = Color::rgba(255, 255, 255, 18);
const DIVIDER: Color = Color::rgba(255, 255, 255, 16);
const DAY_CURRENT: Color = Color::rgba(255, 255, 255, 235);
const DAY_ADJACENT: Color = Color::rgba(255, 255, 255, 70);
const WEEK_NUM_COLOR: Color = Color::rgba(255, 255, 255, 120);
/// Cobalt system blue: white text on #2563EB yields 5.17:1 (WCAG AA normal text).
const TODAY_BLUE: Color = Color::rgba(37, 99, 235, 255);
const TODAY_BLUE_RIM: Color = Color::rgba(147, 197, 253, 140);
const TODAY_PILL_BG: Color = Color::rgba(37, 99, 235, 62);
const TODAY_PILL_BORDER: Color = Color::rgba(147, 197, 253, 120);
const TODAY_PILL_TEXT: Color = Color::rgba(219, 234, 254, 255);
const SELECTED_RING: Color = Color::rgba(255, 255, 255, 165);
const SELECTED_FILL: Color = Color::rgba(255, 255, 255, 22);

/// Segoe Fluent Icons glyphs matching `src/app.rs`.
const ICON_NOTIFICATIONS: &str = "\u{E7E7}";
const ICON_DATETIME: &str = "\u{E787}";

const VK_T: VIRTUAL_KEY = VIRTUAL_KEY(b'T' as u16);

type Rect = (f32, f32, f32, f32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Date {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

impl Default for Date {
    fn default() -> Self {
        Self {
            year: 1970,
            month: 1,
            day: 1,
        }
    }
}

impl Date {
    fn sanitized(self) -> Self {
        let year = self.year.clamp(1, 9999);
        let month = self.month.clamp(1, 12);
        let day = self.day.clamp(1, days_in_month(year, month));
        Self { year, month, day }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorldClock {
    pub label: String,
    pub time: String,
    pub delta: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Data {
    pub time_text: String,
    pub date_text: String,
    pub timezone_label: String,
    pub today: Date,
    pub world_clocks: Vec<WorldClock>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    None,
    OpenNotifications,
    OpenDateTimeSettings,
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DayCell {
    date: Date,
    in_month: bool,
    is_today: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hit {
    Today,
    PrevMonth,
    NextMonth,
    Day(usize),
    /// The month's or the year's name: zooms out.
    Title,
    /// A month or a year of the zoomed-out views, by place (0 to 11).
    Pick(usize),
    Notifications,
    DateTimeSettings,
}

/// What the calendar card shows: a month's days, a year's months, or a
/// decade's years with one on each side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Zoom {
    Days,
    Months,
    Years,
}

/// The years shown around `year`: its decade, one more on each side.
fn decade_start(year: i32) -> i32 {
    year - year.rem_euclid(10) - 1
}

/// The title of a zoomed-out view.
fn zoom_title(zoom: Zoom, year: i32, month: u32, lang: Lang) -> String {
    match zoom {
        Zoom::Days => format_month_year(year, month, lang),
        Zoom::Months => year.to_string(),
        Zoom::Years => format!("{} – {}", decade_start(year) + 1, decade_start(year) + 10),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Focus {
    Today,
    PrevMonth,
    NextMonth,
    Notifications,
    DateTimeSettings,
}

// Civil calendar math (proleptic Gregorian, Howard Hinnant's algorithms).

fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let y = year as i64 - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = month as i64;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> Date {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = y + i64::from(m <= 2);
    Date {
        year: year as i32,
        month: m as u32,
        day: d as u32,
    }
}

/// Day of week with 0 = Monday .. 6 = Sunday (1970-01-01 was Thursday = 3).
fn weekday_mon0(date: Date) -> u32 {
    (days_from_civil(date.year, date.month, date.day) + 3).rem_euclid(7) as u32
}

/// Day of week with 0 = Sunday .. 6 = Saturday.
fn weekday_sun0(date: Date) -> u32 {
    (days_from_civil(date.year, date.month, date.day) + 4).rem_euclid(7) as u32
}

/// ISO-8601 week number (1..=53). Every ISO week belongs to the year of its Thursday.
fn iso_week_number(date: Date) -> u32 {
    let z = days_from_civil(date.year, date.month, date.day);
    let dow_mon0 = (z + 3).rem_euclid(7);
    let thu_z = z + (3 - dow_mon0);
    let thu = civil_from_days(thu_z);
    let jan1_z = days_from_civil(thu.year, 1, 1);
    ((thu_z - jan1_z) / 7 + 1) as u32
}

fn step_month(year: i32, month: u32, delta: i32) -> (i32, u32) {
    let total = year as i64 * 12 + (month.clamp(1, 12) as i64 - 1) + delta as i64;
    let next_year = total.div_euclid(12).clamp(1, 9999) as i32;
    let next_month = (total.rem_euclid(12) + 1) as u32;
    (next_year, next_month)
}

fn week_starts_monday(lang: Lang) -> bool {
    lang == Lang::Fr
}

/// Builds the 6x7 day grid and per-row ISO week numbers for `(year, month)`.
fn build_month_grid(
    year: i32,
    month: u32,
    today: Date,
    lang: Lang,
) -> ([DayCell; DAY_ROWS * DAY_COLS], [u32; DAY_ROWS]) {
    let year = year.clamp(1, 9999);
    let month = month.clamp(1, 12);
    let first = Date {
        year,
        month,
        day: 1,
    };
    let leading = if week_starts_monday(lang) {
        weekday_mon0(first)
    } else {
        weekday_sun0(first)
    };
    let start_z = days_from_civil(year, month, 1) - leading as i64;
    let cells = std::array::from_fn(|idx| {
        let date = civil_from_days(start_z + idx as i64);
        DayCell {
            date,
            in_month: date.year == year && date.month == month,
            is_today: date == today,
        }
    });
    // Index 3 of each row is Thursday (Mon-first) or Wednesday (Sun-first),
    // which belongs to the row's owning ISO week in both conventions.
    let weeks = std::array::from_fn(|row| iso_week_number(cells[row * DAY_COLS + 3].date));
    (cells, weeks)
}

// Localization helpers.

fn weekday_headers(lang: Lang) -> [&'static str; 7] {
    match lang {
        Lang::Fr => ["L", "M", "M", "J", "V", "S", "D"],
        Lang::En => ["S", "M", "T", "W", "T", "F", "S"],
    }
}

fn week_column_header(lang: Lang) -> &'static str {
    match lang {
        Lang::Fr => "S",
        Lang::En => "W",
    }
}

fn month_name(month: u32, lang: Lang) -> &'static str {
    const FR: [&str; 12] = [
        "Janvier",
        "Février",
        "Mars",
        "Avril",
        "Mai",
        "Juin",
        "Juillet",
        "Août",
        "Septembre",
        "Octobre",
        "Novembre",
        "Décembre",
    ];
    const EN: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let idx = month.clamp(1, 12) as usize - 1;
    match lang {
        Lang::Fr => FR[idx],
        Lang::En => EN[idx],
    }
}

fn weekday_full_name(sun0: u32, lang: Lang) -> &'static str {
    const FR: [&str; 7] = [
        "Dimanche", "Lundi", "Mardi", "Mercredi", "Jeudi", "Vendredi", "Samedi",
    ];
    const EN: [&str; 7] = [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ];
    let idx = (sun0 % 7) as usize;
    match lang {
        Lang::Fr => FR[idx],
        Lang::En => EN[idx],
    }
}

fn format_month_year(year: i32, month: u32, lang: Lang) -> String {
    format!("{} {year}", month_name(month, lang))
}

fn format_full_date_fallback(date: Date, lang: Lang) -> String {
    let date = date.sanitized();
    let dow = weekday_full_name(weekday_sun0(date), lang);
    let m = month_name(date.month, lang);
    match lang {
        Lang::Fr => format!("{dow} {} {} {}", date.day, m.to_lowercase(), date.year),
        Lang::En => format!("{dow}, {m} {}, {}", date.day, date.year),
    }
}

fn today_button_label(lang: Lang) -> &'static str {
    match lang {
        Lang::Fr => "Aujourd’hui",
        Lang::En => "Today",
    }
}

fn world_clocks_title(lang: Lang) -> &'static str {
    match lang {
        Lang::Fr => "Horloges mondiales",
        Lang::En => "World clocks",
    }
}

fn notifications_label(_lang: Lang) -> &'static str {
    "Notifications"
}

fn datetime_settings_label(lang: Lang) -> &'static str {
    match lang {
        Lang::Fr => "Date et heure",
        Lang::En => "Date & time",
    }
}

fn capitalize_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

// Windows timezone FFI (zero extra crates, zero Cargo.toml edits).

const TIME_ZONE_ID_STANDARD: u32 = 1;
const TIME_ZONE_ID_DAYLIGHT: u32 = 2;
const TIME_ZONE_ID_INVALID: u32 = 0xFFFF_FFFF;

#[repr(C)]
#[derive(Clone, Copy)]
struct DynamicTimeZoneInformation {
    bias: i32,
    standard_name: [u16; 32],
    standard_date: SYSTEMTIME,
    standard_bias: i32,
    daylight_name: [u16; 32],
    daylight_date: SYSTEMTIME,
    daylight_bias: i32,
    time_zone_key_name: [u16; 128],
    dynamic_daylight_time_disabled: u8,
}

impl Default for DynamicTimeZoneInformation {
    fn default() -> Self {
        Self {
            bias: 0,
            standard_name: [0; 32],
            standard_date: SYSTEMTIME::default(),
            standard_bias: 0,
            daylight_name: [0; 32],
            daylight_date: SYSTEMTIME::default(),
            daylight_bias: 0,
            time_zone_key_name: [0; 128],
            dynamic_daylight_time_disabled: 0,
        }
    }
}

type GetDynamicTzFn = unsafe extern "system" fn(*mut DynamicTimeZoneInformation) -> u32;
type EnumDynamicTzFn = unsafe extern "system" fn(u32, *mut DynamicTimeZoneInformation) -> u32;
type SystemTimeToTzLocalExFn =
    unsafe extern "system" fn(*const DynamicTimeZoneInformation, *const SYSTEMTIME, *mut SYSTEMTIME) -> BOOL;

struct TzApi {
    get_dynamic: Option<GetDynamicTzFn>,
    enum_dynamic: Option<EnumDynamicTzFn>,
    to_tz_local_ex: Option<SystemTimeToTzLocalExFn>,
}

fn wide_z(slice: &[u16]) -> String {
    let len = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    String::from_utf16_lossy(&slice[..len])
}

unsafe fn lookup_proc(dlls: &[PCWSTR], proc_name: PCSTR) -> Option<*const ()> {
    for &dll in dlls {
        let module = unsafe { GetModuleHandleW(dll) }
            .or_else(|_| unsafe { LoadLibraryW(dll) })
            .ok();
        if let Some(m) = module
            && let Some(fp) = unsafe { GetProcAddress(m, proc_name) }
        {
            return Some(fp as *const ());
        }
    }
    None
}

fn tz_api() -> &'static TzApi {
    static API: OnceLock<TzApi> = OnceLock::new();
    API.get_or_init(|| unsafe {
        let k32_first = [w!("kernel32.dll"), w!("kernelbase.dll"), w!("advapi32.dll")];
        let enum_dlls = [w!("kernelbase.dll"), w!("advapi32.dll"), w!("kernel32.dll")];
        TzApi {
            get_dynamic: lookup_proc(&k32_first, s!("GetDynamicTimeZoneInformation"))
                .map(|p| std::mem::transmute::<*const (), GetDynamicTzFn>(p)),
            enum_dynamic: lookup_proc(&enum_dlls, s!("EnumDynamicTimeZoneInformation"))
                .map(|p| std::mem::transmute::<*const (), EnumDynamicTzFn>(p)),
            to_tz_local_ex: lookup_proc(&k32_first, s!("SystemTimeToTzSpecificLocalTimeEx"))
                .map(|p| std::mem::transmute::<*const (), SystemTimeToTzLocalExFn>(p)),
        }
    })
}

struct TzCatalog {
    entries: Vec<DynamicTimeZoneInformation>,
    by_key: HashMap<String, usize>,
    by_name: HashMap<String, usize>,
}

/// Enumerates Windows timezones once and caches them in memory for zero per-tick registry I/O.
fn tz_catalog() -> &'static TzCatalog {
    static CATALOG: OnceLock<TzCatalog> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let mut entries = Vec::new();
        let mut by_key = HashMap::new();
        let mut by_name = HashMap::new();
        if let Some(enum_fn) = tz_api().enum_dynamic {
            let mut idx = 0u32;
            loop {
                let mut info = DynamicTimeZoneInformation::default();
                let rc = unsafe { enum_fn(idx, &mut info) };
                if rc == ERROR_NO_MORE_ITEMS.0 {
                    break;
                }
                if rc == 0 {
                    let pos = entries.len();
                    let key = wide_z(&info.time_zone_key_name).trim().to_ascii_lowercase();
                    let std_n = wide_z(&info.standard_name).trim().to_ascii_lowercase();
                    let dst_n = wide_z(&info.daylight_name).trim().to_ascii_lowercase();
                    if !key.is_empty() {
                        by_key.entry(key).or_insert(pos);
                    }
                    if !std_n.is_empty() {
                        by_name.entry(std_n).or_insert(pos);
                    }
                    if !dst_n.is_empty() {
                        by_name.entry(dst_n).or_insert(pos);
                    }
                    entries.push(info);
                } else if idx > 1024 {
                    break;
                }
                idx += 1;
            }
        }
        TzCatalog {
            entries,
            by_key,
            by_name,
        }
    })
}

fn utc_to_tz_local(tz: Option<&DynamicTimeZoneInformation>, utc: &SYSTEMTIME) -> Option<SYSTEMTIME> {
    let f = tz_api().to_tz_local_ex?;
    let mut out = SYSTEMTIME::default();
    let ptr = match tz {
        Some(t) => t as *const DynamicTimeZoneInformation,
        None => std::ptr::null(),
    };
    let ok = unsafe { f(ptr, utc, &mut out) };
    ok.as_bool().then_some(out)
}

fn format_utc_offset(offset_minutes: i32) -> String {
    if offset_minutes == 0 {
        return "UTC".into();
    }
    let sign = if offset_minutes > 0 { '+' } else { '-' };
    let abs = offset_minutes.abs();
    let h = abs / 60;
    let m = abs % 60;
    if m == 0 {
        format!("UTC{sign}{h}")
    } else {
        format!("UTC{sign}{h}:{m:02}")
    }
}

type IcuIanaFn = unsafe extern "C" fn(*const u16, i32, *const u8, *mut u16, i32, *mut i32) -> i32;
type IcuOpenFn = unsafe extern "C" fn(*const u16, i32, *const u8, i32, *mut i32) -> *mut core::ffi::c_void;
type IcuNameFn =
    unsafe extern "C" fn(*const core::ffi::c_void, i32, *const u8, *mut u16, i32, *mut i32) -> i32;
type IcuCloseFn = unsafe extern "C" fn(*mut core::ffi::c_void);

/// A Windows time zone's name for people, in `locale`: "heure normale
/// d’Europe centrale" for "Romance Standard Time". Windows names its zones
/// by registry key, in English, whatever its language: the ICU it ships
/// (Windows 10 1903 and later) has the real names. None without it.
fn zone_name(key: &str, daylight: bool, locale: &str) -> Option<String> {
    struct Icu {
        iana: IcuIanaFn,
        open: IcuOpenFn,
        name: IcuNameFn,
        close: IcuCloseFn,
    }
    static ICU: OnceLock<Option<Icu>> = OnceLock::new();
    let icu = ICU
        .get_or_init(|| unsafe {
            let dll = [w!("icu.dll")];
            Some(Icu {
                iana: std::mem::transmute::<*const (), IcuIanaFn>(lookup_proc(&dll, s!("ucal_getTimeZoneIDForWindowsID"))?),
                open: std::mem::transmute::<*const (), IcuOpenFn>(lookup_proc(&dll, s!("ucal_open"))?),
                name: std::mem::transmute::<*const (), IcuNameFn>(lookup_proc(&dll, s!("ucal_getTimeZoneDisplayName"))?),
                close: std::mem::transmute::<*const (), IcuCloseFn>(lookup_proc(&dll, s!("ucal_close"))?),
            })
        })
        .as_ref()?;
    let key: Vec<u16> = key.encode_utf16().collect();
    let locale: Vec<u8> = locale.replace('-', "_").bytes().chain([0]).collect();
    let mut zone = [0u16; 64];
    let mut status = 0;
    unsafe {
        let n = (icu.iana)(key.as_ptr(), key.len() as i32, std::ptr::null(), zone.as_mut_ptr(), zone.len() as i32, &mut status);
        if status > 0 || n <= 0 {
            return None;
        }
        let calendar = (icu.open)(zone.as_ptr(), n, locale.as_ptr(), 0, &mut status);
        if status > 0 || calendar.is_null() {
            return None;
        }
        let mut name = [0u16; 128];
        // UCAL_STANDARD or UCAL_DST.
        let kind = if daylight { 2 } else { 0 };
        let n = (icu.name)(calendar, kind, locale.as_ptr(), name.as_mut_ptr(), name.len() as i32, &mut status);
        (icu.close)(calendar);
        (status <= 0 && n > 0).then(|| String::from_utf16_lossy(&name[..n as usize]))
    }
}

fn local_timezone_label(locale: &str) -> String {
    let Some(get_fn) = tz_api().get_dynamic else {
        return String::new();
    };
    let mut info = DynamicTimeZoneInformation::default();
    let state = unsafe { get_fn(&mut info) };
    if state == TIME_ZONE_ID_INVALID {
        return String::new();
    }
    let (name, effective_bias) = match state {
        TIME_ZONE_ID_DAYLIGHT => (
            wide_z(&info.daylight_name),
            info.bias + info.daylight_bias,
        ),
        TIME_ZONE_ID_STANDARD => (
            wide_z(&info.standard_name),
            info.bias + info.standard_bias,
        ),
        _ => (wide_z(&info.standard_name), info.bias),
    };
    let key = wide_z(&info.time_zone_key_name);
    let name = zone_name(&key, state == TIME_ZONE_ID_DAYLIGHT, locale)
        .map(|n| capitalize_first(&n))
        .unwrap_or(name);
    // Windows Bias satisfies UTC = local + bias, so UTC offset is -effective_bias.
    let utc = format_utc_offset(-effective_bias);
    let name = name.trim();
    if name.is_empty() {
        utc
    } else if name.to_ascii_uppercase().contains("UTC") {
        name.to_string()
    } else {
        format!("{name} ({utc})")
    }
}

/// Strips common diacritics to match aliases like "Montréal"/"Montreal" and "Dubaï"/"Dubai".
fn normalize_lookup(raw: &str) -> String {
    raw.trim()
        .chars()
        .map(|c| match c {
            'é' | 'è' | 'ê' | 'ë' | 'É' | 'È' | 'Ê' | 'Ë' => 'e',
            'à' | 'â' | 'ä' | 'á' | 'ã' | 'À' | 'Â' | 'Ä' | 'Á' | 'Ã' => 'a',
            'î' | 'ï' | 'í' | 'ì' | 'Î' | 'Ï' | 'Í' | 'Ì' => 'i',
            'ô' | 'ö' | 'ó' | 'ò' | 'õ' | 'Ô' | 'Ö' | 'Ó' | 'Ò' | 'Õ' => 'o',
            'û' | 'ü' | 'ù' | 'ú' | 'Û' | 'Ü' | 'Ù' | 'Ú' => 'u',
            'ç' | 'Ç' => 'c',
            'ñ' | 'Ñ' => 'n',
            _ => c.to_ascii_lowercase(),
        })
        .collect()
}

/// Maps common city names and IANA identifiers to Windows timezone key names and display labels.
fn city_alias(norm: &str) -> Option<(&'static str, &'static str)> {
    Some(match norm {
        "new york" | "nyc" | "america/new_york" => ("Eastern Standard Time", "New York"),
        "montreal" | "america/montreal" => ("Eastern Standard Time", "Montreal"),
        "toronto" | "america/toronto" => ("Eastern Standard Time", "Toronto"),
        "boston" => ("Eastern Standard Time", "Boston"),
        "miami" => ("Eastern Standard Time", "Miami"),
        "washington" => ("Eastern Standard Time", "Washington"),
        "ottawa" => ("Eastern Standard Time", "Ottawa"),
        "chicago" | "america/chicago" => ("Central Standard Time", "Chicago"),
        "dallas" => ("Central Standard Time", "Dallas"),
        "houston" => ("Central Standard Time", "Houston"),
        "mexico" | "mexico city" | "america/mexico_city" => {
            ("Central Standard Time (Mexico)", "Mexico City")
        }
        "denver" | "america/denver" => ("Mountain Standard Time", "Denver"),
        "phoenix" | "america/phoenix" => ("US Mountain Standard Time", "Phoenix"),
        "los angeles" | "la" | "america/los_angeles" => ("Pacific Standard Time", "Los Angeles"),
        "san francisco" | "sf" => ("Pacific Standard Time", "San Francisco"),
        "seattle" => ("Pacific Standard Time", "Seattle"),
        "vancouver" | "america/vancouver" => ("Pacific Standard Time", "Vancouver"),
        "honolulu" | "hawaii" | "pacific/honolulu" => ("Hawaiian Standard Time", "Honolulu"),
        "anchorage" | "alaska" | "america/anchorage" => ("Alaskan Standard Time", "Anchorage"),
        "sao paulo" | "america/sao_paulo" => ("E. South America Standard Time", "São Paulo"),
        "buenos aires" | "america/argentina/buenos_aires" => {
            ("Argentina Standard Time", "Buenos Aires")
        }
        "santiago" | "america/santiago" => ("Pacific SA Standard Time", "Santiago"),
        "bogota" | "america/bogota" => ("SA Pacific Standard Time", "Bogota"),
        "lima" | "america/lima" => ("SA Pacific Standard Time", "Lima"),
        "utc" | "etc/utc" => ("UTC", "UTC"),
        "gmt" => ("GMT Standard Time", "GMT"),
        "london" | "europe/london" => ("GMT Standard Time", "London"),
        "londres" => ("GMT Standard Time", "Londres"),
        "dublin" | "europe/dublin" => ("GMT Standard Time", "Dublin"),
        "lisbon" | "europe/lisbon" => ("GMT Standard Time", "Lisbon"),
        "lisbonne" => ("GMT Standard Time", "Lisbonne"),
        "paris" | "europe/paris" => ("Romance Standard Time", "Paris"),
        "brussels" | "europe/brussels" => ("Romance Standard Time", "Brussels"),
        "bruxelles" => ("Romance Standard Time", "Bruxelles"),
        "madrid" | "europe/madrid" => ("Romance Standard Time", "Madrid"),
        "copenhagen" | "europe/copenhagen" => ("Romance Standard Time", "Copenhagen"),
        "copenhague" => ("Romance Standard Time", "Copenhague"),
        "berlin" | "europe/berlin" => ("W. Europe Standard Time", "Berlin"),
        "amsterdam" | "europe/amsterdam" => ("W. Europe Standard Time", "Amsterdam"),
        "rome" | "europe/rome" => ("W. Europe Standard Time", "Rome"),
        "zurich" | "europe/zurich" => ("W. Europe Standard Time", "Zurich"),
        "geneva" => ("W. Europe Standard Time", "Geneva"),
        "geneve" => ("W. Europe Standard Time", "Genève"),
        "vienna" | "europe/vienna" => ("W. Europe Standard Time", "Vienna"),
        "vienne" => ("W. Europe Standard Time", "Vienne"),
        "stockholm" | "europe/stockholm" => ("W. Europe Standard Time", "Stockholm"),
        "oslo" | "europe/oslo" => ("W. Europe Standard Time", "Oslo"),
        "munich" => ("W. Europe Standard Time", "Munich"),
        "warsaw" | "europe/warsaw" => ("Central European Standard Time", "Warsaw"),
        "varsovie" => ("Central European Standard Time", "Varsovie"),
        "prague" | "europe/prague" => ("Central Europe Standard Time", "Prague"),
        "budapest" | "europe/budapest" => ("Central Europe Standard Time", "Budapest"),
        "athens" | "europe/athens" => ("GTB Standard Time", "Athens"),
        "athenes" => ("GTB Standard Time", "Athènes"),
        "helsinki" | "europe/helsinki" => ("FLE Standard Time", "Helsinki"),
        "kyiv" | "kiev" | "europe/kyiv" => ("FLE Standard Time", "Kyiv"),
        "istanbul" | "europe/istanbul" => ("Turkey Standard Time", "Istanbul"),
        "moscow" | "europe/moscow" => ("Russian Standard Time", "Moscow"),
        "moscou" => ("Russian Standard Time", "Moscou"),
        "cairo" | "africa/cairo" => ("Egypt Standard Time", "Cairo"),
        "le caire" => ("Egypt Standard Time", "Le Caire"),
        "johannesburg" | "africa/johannesburg" => ("South Africa Standard Time", "Johannesburg"),
        "jerusalem" | "tel aviv" | "asia/jerusalem" => ("Israel Standard Time", "Jerusalem"),
        "dubai" | "abu dhabi" | "asia/dubai" => ("Arabian Standard Time", "Dubai"),
        "mumbai" | "delhi" | "new delhi" | "bangalore" | "bengaluru" | "kolkata" | "india"
        | "asia/kolkata" => ("India Standard Time", "India"),
        "bangkok" | "asia/bangkok" => ("SE Asia Standard Time", "Bangkok"),
        "jakarta" | "asia/jakarta" => ("SE Asia Standard Time", "Jakarta"),
        "singapore" | "asia/singapore" => ("Singapore Standard Time", "Singapore"),
        "singapour" => ("Singapore Standard Time", "Singapour"),
        "beijing" | "shanghai" | "asia/shanghai" => ("China Standard Time", "Shanghai"),
        "pekin" => ("China Standard Time", "Pékin"),
        "hong kong" | "asia/hong_kong" => ("China Standard Time", "Hong Kong"),
        "taipei" | "asia/taipei" => ("Taipei Standard Time", "Taipei"),
        "tokyo" | "osaka" | "kyoto" | "asia/tokyo" => ("Tokyo Standard Time", "Tokyo"),
        "seoul" | "asia/seoul" => ("Korea Standard Time", "Seoul"),
        "sydney" | "australia/sydney" => ("AUS Eastern Standard Time", "Sydney"),
        "melbourne" | "australia/melbourne" => ("AUS Eastern Standard Time", "Melbourne"),
        "auckland" | "pacific/auckland" => ("New Zealand Standard Time", "Auckland"),
        _ => return None,
    })
}

fn clean_tz_key_label(key: &str) -> String {
    let trimmed = key.trim();
    if let Some(prefix) = trimmed.strip_suffix(" Standard Time")
        && !prefix.trim().is_empty()
    {
        return prefix.trim().to_string();
    }
    trimmed.to_string()
}

fn resolve_world_clock_tz(entry: &str) -> Option<(String, DynamicTimeZoneInformation)> {
    let trimmed = entry.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (custom_label, raw) = match trimmed.split_once('=') {
        Some((lbl, zone)) => {
            let lbl = lbl.trim();
            let zone = zone.trim();
            if zone.is_empty() {
                return None;
            }
            ((!lbl.is_empty()).then_some(lbl), zone)
        }
        None => (None, trimmed),
    };
    let catalog = tz_catalog();
    let norm = normalize_lookup(raw);

    if let Some((win_key, canonical_label)) = city_alias(&norm)
        && let Some(&idx) = catalog.by_key.get(&win_key.to_ascii_lowercase())
    {
        // Preserve custom label or user's spelling (e.g. "Londres", "Montréal", "Dubaï")
        // unless it's an IANA path or all-lowercase.
        let label = match custom_label {
            Some(lbl) => lbl.to_string(),
            None if raw.contains('/') || !raw.chars().any(char::is_uppercase) => {
                canonical_label.to_string()
            }
            None => raw.to_string(),
        };
        return Some((label, catalog.entries[idx]));
    }

    let raw_lower = raw.to_ascii_lowercase();
    if let Some(&idx) = catalog.by_key.get(&raw_lower) {
        let info = catalog.entries[idx];
        let label = custom_label.map(str::to_string).unwrap_or_else(|| {
            let key = wide_z(&info.time_zone_key_name);
            clean_tz_key_label(&key)
        });
        return Some((label, info));
    }
    if let Some(&idx) = catalog.by_name.get(&raw_lower) {
        let info = catalog.entries[idx];
        let label = custom_label.map(str::to_string).unwrap_or_else(|| {
            let key = wide_z(&info.time_zone_key_name);
            clean_tz_key_label(&key)
        });
        return Some((label, info));
    }
    None
}

fn format_relative_delta(local: &SYSTEMTIME, target: &SYSTEMTIME, lang: Lang) -> String {
    let local_day = days_from_civil(local.wYear as i32, local.wMonth as u32, local.wDay as u32);
    let target_day = days_from_civil(target.wYear as i32, target.wMonth as u32, target.wDay as u32);
    let day_diff = target_day - local_day;
    let local_min = local_day * 1440 + local.wHour as i64 * 60 + local.wMinute as i64;
    let target_min = target_day * 1440 + target.wHour as i64 * 60 + target.wMinute as i64;
    let diff_min = target_min - local_min;

    let day_label = match (day_diff, lang) {
        (-1, Lang::Fr) => "Hier".to_string(),
        (-1, Lang::En) => "Yesterday".to_string(),
        (0, Lang::Fr) => "Aujourd’hui".to_string(),
        (0, Lang::En) => "Today".to_string(),
        (1, Lang::Fr) => "Demain".to_string(),
        (1, Lang::En) => "Tomorrow".to_string(),
        (d, Lang::Fr) => format!("{d:+} j"),
        (d, Lang::En) => format!("{d:+}d"),
    };

    let sign = if diff_min < 0 { "-" } else { "+" };
    let abs = diff_min.abs();
    let hours = abs / 60;
    let mins = abs % 60;
    match (mins, lang) {
        (0, Lang::Fr) => format!("{day_label}, {sign}{hours} h"),
        (0, Lang::En) => format!("{day_label}, {sign}{hours}h"),
        (m, Lang::Fr) => format!("{day_label}, {sign}{hours} h {m:02}"),
        (m, Lang::En) => format!("{day_label}, {sign}{hours}h{m:02}"),
    }
}

fn effective_locale(locale: &str, lang: Lang) -> &str {
    let trimmed = locale.trim();
    if !trimmed.is_empty() {
        trimmed
    } else if lang == Lang::Fr {
        "fr-FR"
    } else {
        "en-US"
    }
}

fn world_clock_time_format(time_format: &str) -> &'static str {
    let is_12h = (time_format.contains('h') && !time_format.contains('H')) || time_format.contains("tt");
    if is_12h { "h:mm tt" } else { "HH:mm" }
}

fn format_system_time(st: &SYSTEMTIME, locale: &str, time_format: &str) -> String {
    let picture = if time_format.trim().is_empty() {
        "HH:mm"
    } else {
        time_format.trim()
    };
    let mut buf = [0u16; 64];
    let n = unsafe {
        GetTimeFormatEx(
            &HSTRING::from(locale),
            TIME_FORMAT_FLAGS(0),
            Some(st),
            &HSTRING::from(picture),
            Some(&mut buf),
        )
    };
    if n > 1 {
        String::from_utf16_lossy(&buf[..(n - 1) as usize])
    } else if picture.contains('s') {
        format!("{:02}:{:02}:{:02}", st.wHour, st.wMinute, st.wSecond)
    } else {
        format!("{:02}:{:02}", st.wHour, st.wMinute)
    }
}

fn format_system_date(st: &SYSTEMTIME, locale: &str, lang: Lang) -> String {
    let picture = match lang {
        Lang::Fr => "dddd d MMMM yyyy",
        Lang::En => "dddd, MMMM d, yyyy",
    };
    let mut buf = [0u16; 128];
    let n = unsafe {
        GetDateFormatEx(
            &HSTRING::from(locale),
            Default::default(),
            Some(st),
            &HSTRING::from(picture),
            Some(&mut buf),
            None,
        )
    };
    if n > 1 {
        capitalize_first(&String::from_utf16_lossy(&buf[..(n - 1) as usize]))
    } else {
        let date = Date {
            year: st.wYear as i32,
            month: st.wMonth as u32,
            day: st.wDay as u32,
        };
        format_full_date_fallback(date, lang)
    }
}

/// Reads current local system time and computes real DST-aware world clocks.
pub fn collect_data(locale: &str, time_format: &str, world_clocks: &[String], lang: Lang) -> Data {
    let utc = unsafe { GetSystemTime() };
    // Derive local time from the same UTC snapshot as world clocks to prevent minute-boundary skew.
    let local = utc_to_tz_local(None, &utc).unwrap_or_else(|| unsafe { GetLocalTime() });
    let loc = effective_locale(locale, lang);
    let time_text = format_system_time(&local, loc, time_format);
    let date_text = format_system_date(&local, loc, lang);
    let timezone_label = local_timezone_label(loc);
    let today = Date {
        year: local.wYear as i32,
        month: local.wMonth as u32,
        day: local.wDay as u32,
    }
    .sanitized();

    let wc_fmt = world_clock_time_format(time_format);
    let mut clocks = Vec::with_capacity(world_clocks.len().min(MAX_WORLD_CLOCKS));
    for entry in world_clocks.iter().take(MAX_WORLD_CLOCKS) {
        let Some((label, tz)) = resolve_world_clock_tz(entry) else {
            continue;
        };
        let Some(target) = utc_to_tz_local(Some(&tz), &utc) else {
            continue;
        };
        let time = format_system_time(&target, loc, wc_fmt);
        let delta = format_relative_delta(&local, &target, lang);
        clocks.push(WorldClock { label, time, delta });
    }

    Data {
        time_text,
        date_text,
        timezone_label,
        today,
        world_clocks: clocks,
    }
}

// Layout and hit-testing (shared by Direct2D rendering and pointer/keyboard handling).

#[derive(Clone, Debug, PartialEq)]
struct Layout {
    height: f32,
    hero_time: Rect,
    hero_date: Rect,
    hero_tz: Option<Rect>,
    calendar_card: Rect,
    cal_title: Rect,
    today_pill: Option<Rect>,
    prev_btn: Rect,
    next_btn: Rect,
    weekday_y: f32,
    week_col_x: f32,
    week_sep_x: f32,
    grid_x: f32,
    day_col_w: f32,
    grid_y: f32,
    day_cells: [Rect; DAY_ROWS * DAY_COLS],
    world_clocks_card: Option<Rect>,
    world_clocks_title: Option<Rect>,
    world_clock_rows: Vec<Rect>,
    notifications_btn: Rect,
    datetime_btn: Rect,
}

fn inside(r: Rect, x: f32, y: f32) -> bool {
    x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3
}

/// Under the card's header: what changes with the month or the zoom.
fn page_area(l: &Layout) -> Rect {
    (
        l.calendar_card.0 + CAL_PAD_X,
        l.weekday_y,
        l.calendar_card.2 - 2.0 * CAL_PAD_X,
        l.grid_y + DAY_ROWS as f32 * DAY_ROW_H - l.weekday_y,
    )
}

/// The twelve months or years of a zoomed-out view, 3 by 4, each in a
/// cell that takes its clicks.
fn pick_cells(l: &Layout) -> [Rect; 12] {
    let (x, y, w, h) = page_area(l);
    let (cw, ch) = (w / 3.0, h / 4.0);
    std::array::from_fn(|i| {
        let (col, row) = ((i % 3) as f32, (i / 3) as f32);
        (x + col * cw, y + row * ch, cw, ch)
    })
}

/// A pill `text_w` wide plus its padding, centred in `cell`.
fn pick_pill(cell: Rect, text_w: f32) -> Rect {
    let w = (text_w + 2.0 * PICK_PAD).min(cell.2 - 8.0);
    (cell.0 + (cell.2 - w) / 2.0, cell.1 + (cell.3 - PICK_H) / 2.0, w, PICK_H)
}

/// A month's short name: "Janv.", "Sept.", "May".
fn month_short(month: u32, lang: Lang) -> &'static str {
    const FR: [&str; 12] = ["Janv.", "Févr.", "Mars", "Avr.", "Mai", "Juin", "Juil.", "Août", "Sept.", "Oct.", "Nov.", "Déc."];
    const EN: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let i = month.clamp(1, 12) as usize - 1;
    if lang == Lang::Fr { FR[i] } else { EN[i] }
}

/// Where to draw `block` for its ink to sit at the centre of `r`: digits
/// sit high in their line box, and "1" is narrower than its advance.
fn ink_centred(block: &TextBlock, r: Rect) -> (f32, f32) {
    let (mut left, mut top, mut w, mut h) = (0.0, 0.0, block.width, r.3);
    unsafe {
        if let Ok(o) = block.layout.GetOverhangMetrics() {
            let (right, bottom) = (block.layout.GetMaxWidth() + o.right, block.layout.GetMaxHeight() + o.bottom);
            if right > -o.left && bottom > -o.top {
                (left, top, w, h) = (-o.left, -o.top, right + o.left, bottom + o.top);
            }
        }
    }
    (r.0 + (r.2 - w) / 2.0 - left, r.1 + (r.3 - h) / 2.0 - top)
}

fn day_circle_rect(cell: Rect) -> Rect {
    (
        cell.0 + (cell.2 - DAY_CIRCLE) / 2.0,
        cell.1 + (cell.3 - DAY_CIRCLE) / 2.0,
        DAY_CIRCLE,
        DAY_CIRCLE,
    )
}

fn compute_layout(
    has_tz: bool,
    show_today_pill: bool,
    world_clock_count: usize,
    lang: Lang,
) -> Layout {
    let mut y = PT;
    let hero_time = (PX, y, CW, HERO_TIME_H);
    y += HERO_TIME_H + 1.0;
    let hero_date = (PX, y, CW, HERO_DATE_H);
    y += HERO_DATE_H;
    let hero_tz = if has_tz {
        y += 1.0;
        let r = (PX, y, CW, HERO_TZ_H);
        y += HERO_TZ_H;
        Some(r)
    } else {
        None
    };

    y += SECTION_GAP;
    let cal_inner_x = PX + CAL_PAD_X;
    let cal_inner_w = CW - 2.0 * CAL_PAD_X;
    let cal_top = y;
    let hdr_y = cal_top + CAL_PAD_TOP;

    let next_btn = (cal_inner_x + cal_inner_w - NAV_BTN, hdr_y, NAV_BTN, NAV_BTN);
    let prev_btn = (next_btn.0 - NAV_GAP - NAV_BTN, hdr_y, NAV_BTN, NAV_BTN);
    let today_pill = if show_today_pill {
        let pw = match lang {
            Lang::Fr => TODAY_PILL_W_FR,
            Lang::En => TODAY_PILL_W_EN,
        };
        Some((
            prev_btn.0 - 6.0 - pw,
            hdr_y + (CAL_HDR_H - TODAY_PILL_H) / 2.0,
            pw,
            TODAY_PILL_H,
        ))
    } else {
        None
    };
    let title_right = today_pill.map_or(prev_btn.0, |p| p.0) - 8.0;
    let cal_title = (
        cal_inner_x + 2.0,
        hdr_y,
        (title_right - (cal_inner_x + 2.0)).max(24.0),
        CAL_HDR_H,
    );

    let weekday_y = hdr_y + CAL_HDR_H + 8.0;
    let week_col_x = cal_inner_x;
    let week_sep_x = cal_inner_x + WEEK_COL_W + WEEK_GAP / 2.0;
    let grid_x = cal_inner_x + WEEK_COL_W + WEEK_GAP;
    let day_col_w = (cal_inner_w - WEEK_COL_W - WEEK_GAP) / DAY_COLS as f32;
    let grid_y = weekday_y + WEEKDAY_H + 4.0;
    let day_cells = std::array::from_fn(|idx| {
        let row = idx / DAY_COLS;
        let col = idx % DAY_COLS;
        (
            grid_x + col as f32 * day_col_w,
            grid_y + row as f32 * DAY_ROW_H,
            day_col_w,
            DAY_ROW_H,
        )
    });

    let cal_h = (grid_y + DAY_ROWS as f32 * DAY_ROW_H + CAL_PAD_BOT) - cal_top;
    let calendar_card = (PX, cal_top, CW, cal_h);
    y = cal_top + cal_h;

    let mut world_clocks_card = None;
    let mut world_clocks_title = None;
    let mut world_clock_rows = Vec::new();
    let wc_count = world_clock_count.min(MAX_WORLD_CLOCKS);
    if wc_count > 0 {
        y += SECTION_GAP;
        let card_top = y;
        let title_r = (
            PX + WC_PAD_X,
            card_top + WC_PAD_TOP,
            CW - 2.0 * WC_PAD_X,
            WC_HDR_H,
        );
        let rows_y = card_top + WC_PAD_TOP + WC_HDR_H + 4.0;
        for i in 0..wc_count {
            world_clock_rows.push((
                PX + WC_PAD_X,
                rows_y + i as f32 * WC_ROW_H,
                CW - 2.0 * WC_PAD_X,
                WC_ROW_H,
            ));
        }
        let card_h = WC_PAD_TOP + WC_HDR_H + 4.0 + wc_count as f32 * WC_ROW_H + WC_PAD_BOT;
        world_clocks_card = Some((PX, card_top, CW, card_h));
        world_clocks_title = Some(title_r);
        y = card_top + card_h;
    }

    y += SECTION_GAP;
    let btn_w = (CW - FOOTER_GAP) / 2.0;
    let notifications_btn = (PX, y, btn_w, FOOTER_H);
    let datetime_btn = (PX + btn_w + FOOTER_GAP, y, btn_w, FOOTER_H);
    let height = y + FOOTER_H + PB;

    Layout {
        height,
        hero_time,
        hero_date,
        hero_tz,
        calendar_card,
        cal_title,
        today_pill,
        prev_btn,
        next_btn,
        weekday_y,
        week_col_x,
        week_sep_x,
        grid_x,
        day_col_w,
        grid_y,
        day_cells,
        world_clocks_card,
        world_clocks_title,
        world_clock_rows,
        notifications_btn,
        datetime_btn,
    }
}

impl Layout {
    fn hit_test(&self, x: f32, y: f32) -> Option<Hit> {
        if let Some(pill) = self.today_pill
            && inside(pill, x, y)
        {
            return Some(Hit::Today);
        }
        if inside(self.prev_btn, x, y) {
            return Some(Hit::PrevMonth);
        }
        if inside(self.next_btn, x, y) {
            return Some(Hit::NextMonth);
        }
        for (idx, &cell) in self.day_cells.iter().enumerate() {
            if inside(cell, x, y) {
                return Some(Hit::Day(idx));
            }
        }
        if inside(self.notifications_btn, x, y) {
            return Some(Hit::Notifications);
        }
        if inside(self.datetime_btn, x, y) {
            return Some(Hit::DateTimeSettings);
        }
        None
    }

    /// `hit_test` for the view shown, `title_w` being its title's width.
    fn hit_at(&self, x: f32, y: f32, zoom: Zoom, title_w: f32) -> Option<Hit> {
        let title = (self.cal_title.0 - 6.0, self.cal_title.1, title_w + 12.0, self.cal_title.3);
        if zoom != Zoom::Years && inside(title, x, y) {
            return Some(Hit::Title);
        }
        match (zoom, self.hit_test(x, y)) {
            (Zoom::Days, hit) => hit,
            (_, Some(Hit::Day(_))) | (_, None) => {
                pick_cells(self).iter().position(|&c| inside(c, x, y)).map(Hit::Pick)
            }
            (_, hit) => hit,
        }
    }

    fn focus_rect(&self, focus: Focus) -> Option<(Rect, f32)> {
        match focus {
            Focus::Today => self.today_pill.map(|r| (r, TODAY_PILL_H / 2.0)),
            Focus::PrevMonth => Some((self.prev_btn, 7.0)),
            Focus::NextMonth => Some((self.next_btn, 7.0)),
            Focus::Notifications => Some((self.notifications_btn, 9.0)),
            Focus::DateTimeSettings => Some((self.datetime_btn, 9.0)),
        }
    }
}

fn place_window(anchor: POINT, work: RECT, height_dip: f32, s: f32) -> (RECT, i32, i32) {
    let pw = (W * s).round() as i32;
    let ph = (height_dip * s).round() as i32;
    let m = (SHADOW * s).round() as i32;
    let gap = (GAP * s).round() as i32;
    let edge = (8.0 * s).round() as i32;

    let max_x = (work.right - pw - edge).max(work.left + edge);
    let max_y = (work.bottom - ph - edge).max(work.top + edge);
    let x = (anchor.x - pw / 2).clamp(work.left + edge, max_x);
    let y = (anchor.y + gap).clamp(work.top + edge, max_y);
    let rect = RECT {
        left: x - m,
        top: y - m,
        right: x + pw + m,
        bottom: y + ph + m,
    };
    (rect, x, y)
}

// Direct2D and DirectWrite helpers.

struct Formats {
    hero_time: IDWriteTextFormat,
    hero_date: IDWriteTextFormat,
    hero_tz: IDWriteTextFormat,
    month_title: IDWriteTextFormat,
    today_pill: IDWriteTextFormat,
    weekday: IDWriteTextFormat,
    week_num: IDWriteTextFormat,
    day_normal: IDWriteTextFormat,
    pick: IDWriteTextFormat,
    day_today: IDWriteTextFormat,
    section: IDWriteTextFormat,
    city: IDWriteTextFormat,
    delta: IDWriteTextFormat,
    world_time: IDWriteTextFormat,
    footer_icon: IDWriteTextFormat,
    tabular: IDWriteTypography,
}

impl Formats {
    fn new(gfx: &Gfx, config: &Config) -> Result<Self> {
        let font = &config.theme.font;
        let icon = &config.theme.icon_font;
        let tabular = unsafe {
            let t = gfx.dwrite.CreateTypography()?;
            t.AddFontFeature(DWRITE_FONT_FEATURE {
                nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
                parameter: 1,
            })?;
            t
        };
        Ok(Self {
            hero_time: gfx.text_format(font, 32.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
            hero_date: gfx.text_format(font, 13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
            hero_tz: gfx.text_format(font, 11.0, DWRITE_FONT_WEIGHT_NORMAL)?,
            month_title: gfx.text_format(font, 13.5, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
            today_pill: gfx.text_format(font, 11.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
            weekday: gfx.text_format(font, 11.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
            week_num: gfx.text_format(font, 10.5, DWRITE_FONT_WEIGHT_NORMAL)?,
            day_normal: gfx.text_format(font, 12.0, DWRITE_FONT_WEIGHT_NORMAL)?,
            pick: gfx.text_format(font, 13.0, DWRITE_FONT_WEIGHT_NORMAL)?,
            day_today: gfx.text_format(font, 12.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
            section: gfx.text_format(font, 11.5, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
            city: gfx.text_format(font, 13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
            delta: gfx.text_format(font, 11.0, DWRITE_FONT_WEIGHT_NORMAL)?,
            world_time: gfx.text_format(font, 17.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
            footer_icon: gfx.text_format(icon, 12.5, DWRITE_FONT_WEIGHT_NORMAL)?,
            tabular,
        })
    }

    fn text(
        &self,
        gfx: &Gfx,
        text: &str,
        format: &IDWriteTextFormat,
        height: f32,
        tabular: bool,
    ) -> Result<TextBlock> {
        unsafe {
            let wide = gfx::wide(text);
            let layout = gfx.dwrite.CreateTextLayout(&wide, format, 10_000.0, height)?;
            if tabular && !wide.is_empty() {
                layout.SetTypography(
                    &self.tabular,
                    DWRITE_TEXT_RANGE {
                        startPosition: 0,
                        length: wide.len() as u32,
                    },
                )?;
            }
            let mut m = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut m)?;
            Ok(TextBlock {
                layout,
                width: m.widthIncludingTrailingWhitespace.ceil(),
            })
        }
    }

    fn trimmed(
        &self,
        gfx: &Gfx,
        text: &str,
        format: &IDWriteTextFormat,
        max_w: f32,
        height: f32,
        tabular: bool,
    ) -> Result<TextBlock> {
        unsafe {
            let wide = gfx::wide(text);
            let layout = gfx
                .dwrite
                .CreateTextLayout(&wide, format, max_w.max(1.0), height)?;
            let sign = gfx.dwrite.CreateEllipsisTrimmingSign(format)?;
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            };
            layout.SetTrimming(&trimming, &sign)?;
            layout.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            layout.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            if tabular && !wide.is_empty() {
                layout.SetTypography(
                    &self.tabular,
                    DWRITE_TEXT_RANGE {
                        startPosition: 0,
                        length: wide.len() as u32,
                    },
                )?;
            }
            let mut m = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut m)?;
            Ok(TextBlock {
                layout,
                width: m.widthIncludingTrailingWhitespace.min(max_w),
            })
        }
    }
}

fn d2d_rect(r: Rect) -> D2D_RECT_F {
    gfx::rect(r.0, r.1, r.2, r.3)
}

fn draw_module_card(ctx: &ID2D1DeviceContext, r: Rect) -> Result<()> {
    gfx::fill_rounded(ctx, d2d_rect(r), MODULE_R, MODULE_BG)?;
    gfx::stroke_rounded(
        ctx,
        gfx::rect(r.0 + 0.5, r.1 + 0.5, r.2 - 1.0, r.3 - 1.0),
        MODULE_R - 0.5,
        1.0,
        MODULE_BORDER,
    )
}

fn draw_line(
    ctx: &ID2D1DeviceContext,
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    width: f32,
    color: Color,
) -> Result<()> {
    unsafe {
        let brush = ctx.CreateSolidColorBrush(&gfx::d2d_color(color), None)?;
        ctx.DrawLine(v2(x1, y1), v2(x2, y2), &brush, width, None);
    }
    Ok(())
}

fn draw_circle(ctx: &ID2D1DeviceContext, r: Rect, fill: Color, stroke: Option<Color>) -> Result<()> {
    let cx = r.0 + r.2 / 2.0;
    let cy = r.1 + r.3 / 2.0;
    let rad = (r.2.min(r.3)) / 2.0;
    unsafe {
        if fill.a > 0 {
            let brush = ctx.CreateSolidColorBrush(&gfx::d2d_color(fill), None)?;
            ctx.FillEllipse(
                &D2D1_ELLIPSE {
                    point: v2(cx, cy),
                    radiusX: rad,
                    radiusY: rad,
                },
                &brush,
            );
        }
        if let Some(sc) = stroke {
            let brush = ctx.CreateSolidColorBrush(&gfx::d2d_color(sc), None)?;
            ctx.DrawEllipse(
                &D2D1_ELLIPSE {
                    point: v2(cx, cy),
                    radiusX: (rad - 0.5).max(0.5),
                    radiusY: (rad - 0.5).max(0.5),
                },
                &brush,
                1.0,
                None,
            );
        }
    }
    Ok(())
}

/// Draws a crisp rounded-cap chevron centered in `r`, pointing left (`dir < 0`) or right (`dir > 0`).
fn draw_chevron(ctx: &ID2D1DeviceContext, r: Rect, dir: f32, color: Color) -> Result<()> {
    let cx = r.0 + r.2 / 2.0;
    let cy = r.1 + r.3 / 2.0;
    let half_w = 2.4;
    let half_h = 4.5;
    let tip_x = cx + dir.signum() * half_w;
    let tail_x = cx - dir.signum() * half_w;
    unsafe {
        let factory = ctx.GetFactory()?;
        let geo = factory.CreatePathGeometry()?;
        let sink = geo.Open()?;
        sink.BeginFigure(v2(tail_x, cy - half_h), D2D1_FIGURE_BEGIN_HOLLOW);
        sink.AddLine(v2(tip_x, cy));
        sink.AddLine(v2(tail_x, cy + half_h));
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
        sink.Close()?;

        let stroke_style = factory.CreateStrokeStyle(
            &D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                miterLimit: 10.0,
                ..Default::default()
            },
            None,
        )?;
        let brush = ctx.CreateSolidColorBrush(&gfx::d2d_color(color), None)?;
        ctx.DrawGeometry(&geo, &brush, 1.5, &stroke_style);
    }
    Ok(())
}

fn rounded_clip(
    gfx: &Gfx,
    visual: &Visual,
    radius: f32,
) -> Result<CompositionRoundedRectangleGeometry> {
    let c = &gfx.compositor;
    let geometry = c.CreateRoundedRectangleGeometry()?;
    geometry.SetCornerRadius(v2(radius, radius))?;
    gfx.bind(&geometry.cast()?, "Size", "frame.Size", visual)?;
    visual.SetClip(&c.CreateGeometricClipWithGeometry(&geometry)?)?;
    Ok(geometry)
}

fn span(ms: i64) -> windows::Foundation::TimeSpan {
    Motion::Panels.span(ms)
}

// CalendarPanel

pub struct CalendarPanel {
    pub hwnd: HWND,
    /// The window that had foreground focus before the panel opened.
    pub previous: HWND,
    lang: Lang,
    text: Color,
    s: f32,
    anchor_y: i32,
    work: RECT,
    window_at: (i32, i32),
    data: Data,
    view_year: i32,
    view_month: u32,
    zoom: Zoom,
    /// The title's width, for its hover and clicks.
    title_w: f32,
    /// The zoomed-out view's pills, for their hover.
    pick_pills: [Rect; 12],
    selected: Option<Date>,
    cells: [DayCell; DAY_ROWS * DAY_COLS],
    weeks: [u32; DAY_ROWS],
    layout: Layout,
    hovered: Option<Hit>,
    hover_pill_target: Option<Rect>,
    pointer: Option<(i32, i32)>,
    tracking: bool,
    wheel_accum: i32,
    focus: Focus,
    kb_focus_visible: bool,
    root: ContainerVisual,
    glass: Glass,
    content_box: ContainerVisual,
    hover_pill: SpriteVisual,
    hover_clip: CompositionRoundedRectangleGeometry,
    content: SpriteVisual,
    surface: CompositionDrawingSurface,
    /// The month's days, two pages to slide one over the other, clipped
    /// to their area. `front` is the one shown.
    days: ContainerVisual,
    pages: [(SpriteVisual, CompositionDrawingSurface); 2],
    front: usize,
    formats: Formats,
    _target: DesktopWindowTarget,
}

impl CalendarPanel {
    pub fn open(
        gfx: &Gfx,
        class: PCWSTR,
        config: &Config,
        lang: Lang,
        anchor: POINT,
        data: &Data,
    ) -> Result<Self> {
        let previous = unsafe { GetForegroundWindow() };
        let monitor = unsafe { MonitorFromPoint(anchor, MONITOR_DEFAULTTONEAREST) };
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) };
        let s = dx.max(96) as f32 / 96.0;
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        unsafe {
            let _ = GetMonitorInfoW(monitor, &mut info);
        }
        let work = if info.rcWork.right > info.rcWork.left && info.rcWork.bottom > info.rcWork.top {
            info.rcWork
        } else {
            info.rcMonitor
        };

        let mut data = data.clone();
        data.today = data.today.sanitized();
        let view_year = data.today.year;
        let view_month = data.today.month;
        let (cells, weeks) = build_month_grid(view_year, view_month, data.today, lang);
        let layout = compute_layout(
            !data.timezone_label.trim().is_empty(),
            false,
            data.world_clocks.len(),
            lang,
        );
        let (window, _panel_x, _panel_y) = place_window(anchor, work, layout.height, s);
        let raw_window_left = window.left;
        #[cfg(debug_assertions)]
        let out_of_sight = crate::win::OUT_OF_SIGHT.load(std::sync::atomic::Ordering::Relaxed);
        #[cfg(not(debug_assertions))]
        let out_of_sight = false;

        let hwnd = crate::win::create_menu_window(class, window)?;
        let mut actual = window;
        unsafe {
            let _ = GetWindowRect(hwnd, &mut actual);
        }
        let (target, root) = gfx.target(hwnd)?;
        let c = &gfx.compositor;
        let px = |v: f32| (v * s).round();
        let (pw, ph, m) = (px(W), px(layout.height), px(SHADOW));
        let r = RADIUS * s;
        let highlight = config.theme.glass_highlight;
        let text = config.theme.text;

        let glass = Glass::new(gfx, r, TILE_TINT, highlight, Edge::None)?;
        glass.edge_light(gfx, r, s, highlight)?;
        glass.set_bounds(m, m, pw, ph)?;
        let shadow = glass.shadow(gfx, r, m, s, true)?;
        root.Children()?.InsertAtTop(&shadow)?;
        root.Children()?.InsertAtTop(&glass.frame)?;

        let content_box = c.CreateContainerVisual()?;
        content_box.SetOffset(v3(m, m))?;
        content_box.SetSize(v2(pw, ph))?;
        rounded_clip(gfx, &content_box.cast()?, r)?;
        root.Children()?.InsertAtTop(&content_box)?;

        let hover_pill = c.CreateSpriteVisual()?;
        hover_pill.SetBrush(&c.CreateColorBrushWithColor(gfx::ui_color(
            text.with_alpha(0.13),
        ))?)?;
        let hover_clip = rounded_clip(gfx, &hover_pill.cast()?, 9.0 * s)?;
        hover_pill.SetOpacity(0.0)?;
        gfx.implicit(
            &hover_pill.cast()?,
            &["Offset", "Size", "Opacity"],
            Motion::Panels.ms(HOVER_MS),
        )?;
        content_box.Children()?.InsertAtTop(&hover_pill)?;

        let surface = gfx.surface(pw, ph)?;
        let content = gfx.sprite(&surface)?;
        content_box.Children()?.InsertAtTop(&content)?;
        let days = c.CreateContainerVisual()?;
        days.SetClip(&c.CreateInsetClip()?)?;
        content_box.Children()?.InsertAtTop(&days)?;
        let page = || -> Result<(SpriteVisual, CompositionDrawingSurface)> {
            let surface = gfx.surface(1.0, 1.0)?;
            let visual = gfx.sprite(&surface)?;
            days.Children()?.InsertAtTop(&visual)?;
            Ok((visual, surface))
        };
        let pages = [page()?, page()?];
        pages[1].0.SetOpacity(0.0)?;

        let formats = Formats::new(gfx, config)?;

        let mut this = Self {
            hwnd,
            previous,
            lang,
            text,
            s,
            anchor_y: anchor.y,
            work,
            window_at: (actual.left, actual.top),
            data,
            view_year,
            view_month,
            zoom: Zoom::Days,
            title_w: 0.0,
            pick_pills: [(0.0, 0.0, 0.0, 0.0); 12],
            selected: None,
            cells,
            weeks,
            layout,
            hovered: None,
            hover_pill_target: None,
            pointer: None,
            tracking: false,
            wheel_accum: 0,
            focus: Focus::PrevMonth,
            kb_focus_visible: false,
            root: root.clone(),
            glass,
            content_box,
            hover_pill,
            hover_clip,
            content,
            surface,
            days,
            pages,
            front: 0,
            formats,
            _target: target,
        };
        this.redraw(gfx)?;

        let pivot_x = ((anchor.x - raw_window_left) as f32).clamp(m, m + pw);
        root.SetCenterPoint(Vector3 {
            X: pivot_x,
            Y: m,
            Z: 0.0,
        })?;
        root.SetOpacity(0.0)?;
        root.SetScale(Vector3 {
            X: 0.94,
            Y: 0.94,
            Z: 1.0,
        })?;
        root.SetOffset(v3(0.0, -8.0 * s))?;
        let ease = gfx.ease()?;

        let fade = c.CreateScalarKeyFrameAnimation()?;
        fade.InsertKeyFrameWithEasingFunction(1.0, 1.0, &ease)?;
        fade.SetDuration(span(OPEN_MS * 2 / 3))?;
        root.StartAnimation(h!("Opacity"), &fade)?;

        let grow = c.CreateVector3KeyFrameAnimation()?;
        grow.InsertKeyFrameWithEasingFunction(
            1.0,
            Vector3 {
                X: 1.0,
                Y: 1.0,
                Z: 1.0,
            },
            &ease,
        )?;
        grow.SetDuration(span(OPEN_MS))?;
        root.StartAnimation(h!("Scale"), &grow)?;

        let slide = c.CreateVector3KeyFrameAnimation()?;
        slide.InsertKeyFrameWithEasingFunction(1.0, v3(0.0, 0.0), &ease)?;
        slide.SetDuration(span(OPEN_MS))?;
        root.StartAnimation(h!("Offset"), &slide)?;

        unsafe {
            if out_of_sight {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            } else {
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = SetForegroundWindow(hwnd);
                if GetForegroundWindow() != hwnd {
                    crate::shell::winkey::nudge();
                    let _ = SetForegroundWindow(hwnd);
                }
                let _ = SetFocus(Some(hwnd));
            }
        }
        Ok(this)
    }

    pub fn update(&mut self, gfx: &Gfx, data: &Data) -> Result<()> {
        let mut next = data.clone();
        next.today = next.today.sanitized();
        if self.data == next {
            return Ok(());
        }
        let was_viewing_today =
            self.view_year == self.data.today.year && self.view_month == self.data.today.month;
        self.data = next;
        if was_viewing_today {
            self.view_year = self.data.today.year;
            self.view_month = self.data.today.month;
        }
        self.rebuild_grid_and_layout(gfx)?;
        self.redraw(gfx)
    }

    pub fn on_mouse_move(&mut self, gfx: &Gfx, x_px: i32, y_px: i32) -> Result<()> {
        if !self.tracking {
            let mut t = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.hwnd,
                dwHoverTime: 0,
            };
            unsafe {
                let _ = TrackMouseEvent(&mut t);
            }
            self.tracking = true;
        }
        self.pointer = Some((x_px, y_px));
        let (x, y) = self.to_dips(x_px, y_px);

        let hit = self.layout.hit_at(x, y, self.zoom, self.title_w);
        self.set_hovered(hit)?;

        if self.kb_focus_visible {
            self.kb_focus_visible = false;
            self.redraw(gfx)?;
        }
        Ok(())
    }

    pub fn on_mouse_leave(&mut self, _gfx: &Gfx) -> Result<()> {
        self.tracking = false;
        self.pointer = None;
        self.set_hovered(None)
    }

    pub fn on_wheel(&mut self, gfx: &Gfx, delta: i16) -> Result<()> {
        let delta = delta as i32;
        if delta == 0 {
            return Ok(());
        }
        if (self.wheel_accum > 0 && delta < 0) || (self.wheel_accum < 0 && delta > 0) {
            self.wheel_accum = 0;
        }
        self.wheel_accum += delta;
        let steps = self.wheel_accum / WHEEL_STEP;
        if steps == 0 {
            return Ok(());
        }
        self.wheel_accum -= steps * WHEEL_STEP;
        // Wheel up (positive) goes back to previous month; wheel down (negative) advances to next.
        self.navigate_month(gfx, -steps.clamp(-1, 1))
    }

    pub fn on_click(&mut self, gfx: &Gfx, x_px: i32, y_px: i32) -> Result<Action> {
        let (x, y) = self.to_dips(x_px, y_px);
        match self.layout.hit_at(x, y, self.zoom, self.title_w) {
            Some(Hit::Title) => {
                let out = if self.zoom == Zoom::Days { Zoom::Months } else { Zoom::Years };
                self.zoom_to(gfx, out)?;
                Ok(Action::None)
            }
            Some(Hit::Pick(i)) => {
                if self.zoom == Zoom::Months {
                    self.view_month = i as u32 + 1;
                    self.zoom_to(gfx, Zoom::Days)?;
                } else {
                    self.view_year = decade_start(self.view_year) + i as i32;
                    self.zoom_to(gfx, Zoom::Months)?;
                }
                Ok(Action::None)
            }
            Some(Hit::Today) => {
                self.jump_today(gfx)?;
                Ok(Action::None)
            }
            Some(Hit::PrevMonth) => {
                self.navigate_month(gfx, -1)?;
                Ok(Action::None)
            }
            Some(Hit::NextMonth) => {
                self.navigate_month(gfx, 1)?;
                Ok(Action::None)
            }
            Some(Hit::Day(idx)) => {
                let cell = self.cells[idx];
                if !cell.in_month {
                    let from = (self.view_year, self.view_month);
                    self.view_year = cell.date.year;
                    self.view_month = cell.date.month;
                    self.selected = if cell.is_today { None } else { Some(cell.date) };
                    self.rebuild_grid_and_layout(gfx)?;
                    self.slide_month(gfx, from)?;
                } else {
                    self.selected = if cell.is_today || self.selected == Some(cell.date) {
                        None
                    } else {
                        Some(cell.date)
                    };
                    self.redraw(gfx)?;
                }
                Ok(Action::None)
            }
            Some(Hit::Notifications) => Ok(Action::OpenNotifications),
            Some(Hit::DateTimeSettings) => Ok(Action::OpenDateTimeSettings),
            None => Ok(Action::None),
        }
    }

    pub fn on_key(&mut self, gfx: &Gfx, vk: VIRTUAL_KEY) -> Result<Action> {
        match vk {
            VK_ESCAPE if self.zoom != Zoom::Days => {
                self.zoom_to(gfx, Zoom::Days)?;
                Ok(Action::None)
            }
            VK_ESCAPE => Ok(Action::Close),
            VK_LEFT | VK_PRIOR => {
                self.navigate_month(gfx, -1)?;
                Ok(Action::None)
            }
            VK_RIGHT | VK_NEXT => {
                self.navigate_month(gfx, 1)?;
                Ok(Action::None)
            }
            VK_HOME | VK_T => {
                self.jump_today(gfx)?;
                Ok(Action::None)
            }
            VK_TAB => {
                let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                let stops = self.focus_stops();
                let next = if !self.kb_focus_visible {
                    if shift {
                        *stops.last().unwrap_or(&Focus::PrevMonth)
                    } else {
                        stops[0]
                    }
                } else {
                    let pos = stops.iter().position(|&f| f == self.focus).unwrap_or(0);
                    if shift {
                        stops[(pos + stops.len() - 1) % stops.len()]
                    } else {
                        stops[(pos + 1) % stops.len()]
                    }
                };
                self.kb_focus_visible = true;
                self.focus = next;
                self.redraw(gfx)?;
                Ok(Action::None)
            }
            VK_RETURN | VK_SPACE => {
                if !self.kb_focus_visible {
                    return Ok(Action::None);
                }
                match self.focus {
                    Focus::Today => {
                        self.jump_today(gfx)?;
                        Ok(Action::None)
                    }
                    Focus::PrevMonth => {
                        self.navigate_month(gfx, -1)?;
                        Ok(Action::None)
                    }
                    Focus::NextMonth => {
                        self.navigate_month(gfx, 1)?;
                        Ok(Action::None)
                    }
                    Focus::Notifications => Ok(Action::OpenNotifications),
                    Focus::DateTimeSettings => Ok(Action::OpenDateTimeSettings),
                }
            }
            _ => Ok(Action::None),
        }
    }

    /// Converts a panel point in DIPs into window client pixels.
    #[cfg(debug_assertions)]
    pub fn window_point(&self, x_dip: f32, y_dip: f32) -> (i32, i32) {
        let m = self.px(SHADOW);
        (
            (x_dip * self.s + m).round() as i32,
            (y_dip * self.s + m).round() as i32,
        )
    }

    pub fn close(&mut self, gfx: &Gfx) -> Result<()> {
        unsafe {
            let _ = EnableWindow(self.hwnd, false);
        }
        let c = &gfx.compositor;
        let ease = gfx.ease()?;

        let fade = c.CreateScalarKeyFrameAnimation()?;
        fade.InsertKeyFrameWithEasingFunction(1.0, 0.0, &ease)?;
        fade.SetDuration(span(CLOSE_MS))?;
        self.root.StartAnimation(h!("Opacity"), &fade)?;

        let shrink = c.CreateVector3KeyFrameAnimation()?;
        shrink.InsertKeyFrameWithEasingFunction(
            1.0,
            Vector3 {
                X: 0.94,
                Y: 0.94,
                Z: 1.0,
            },
            &ease,
        )?;
        shrink.SetDuration(span(CLOSE_MS))?;
        self.root.StartAnimation(h!("Scale"), &shrink)?;

        let rise = c.CreateVector3KeyFrameAnimation()?;
        rise.InsertKeyFrameWithEasingFunction(1.0, v3(0.0, -6.0 * self.s), &ease)?;
        rise.SetDuration(span(CLOSE_MS))?;
        self.root.StartAnimation(h!("Offset"), &rise)
    }

    pub fn destroy(&mut self) {
        if !self.hwnd.is_invalid() {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
            self.hwnd = HWND::default();
        }
    }

    fn px(&self, v: f32) -> f32 {
        (v * self.s).round()
    }

    fn to_dips(&self, x_px: i32, y_px: i32) -> (f32, f32) {
        let m = self.px(SHADOW);
        ((x_px as f32 - m) / self.s, (y_px as f32 - m) / self.s)
    }

    fn is_viewing_today_month(&self) -> bool {
        self.view_year == self.data.today.year && self.view_month == self.data.today.month
    }

    fn focus_stops(&self) -> Vec<Focus> {
        let mut stops = Vec::with_capacity(5);
        if self.layout.today_pill.is_some() {
            stops.push(Focus::Today);
        }
        stops.push(Focus::PrevMonth);
        stops.push(Focus::NextMonth);
        stops.push(Focus::Notifications);
        stops.push(Focus::DateTimeSettings);
        stops
    }

    fn navigate_month(&mut self, gfx: &Gfx, delta: i32) -> Result<()> {
        // A year at a time among the months, ten among the years.
        let delta = match self.zoom {
            Zoom::Days => delta,
            Zoom::Months => delta * 12,
            Zoom::Years => delta * 120,
        };
        let (y, m) = step_month(self.view_year, self.view_month, delta);
        if (y, m) == (self.view_year, self.view_month) {
            return Ok(());
        }
        let from = (self.view_year, self.view_month);
        self.view_year = y;
        self.view_month = m;
        self.rebuild_grid_and_layout(gfx)?;
        self.slide_month(gfx, from)
    }

    fn jump_today(&mut self, gfx: &Gfx) -> Result<()> {
        let changed = !self.is_viewing_today_month() || self.selected.is_some() || self.zoom != Zoom::Days;
        if !changed {
            return Ok(());
        }
        let from = (self.view_year, self.view_month);
        self.view_year = self.data.today.year;
        self.view_month = self.data.today.month;
        self.selected = None;
        if self.zoom != Zoom::Days {
            return self.zoom_to(gfx, Zoom::Days);
        }
        self.rebuild_grid_and_layout(gfx)?;
        if from == (self.view_year, self.view_month) {
            self.redraw(gfx)
        } else {
            self.slide_month(gfx, from)
        }
    }

    fn rebuild_grid_and_layout(&mut self, gfx: &Gfx) -> Result<()> {
        let (cells, weeks) = build_month_grid(
            self.view_year,
            self.view_month,
            self.data.today,
            self.lang,
        );
        self.cells = cells;
        self.weeks = weeks;
        let next = compute_layout(
            !self.data.timezone_label.trim().is_empty(),
            !self.is_viewing_today_month() || self.zoom != Zoom::Days,
            self.data.world_clocks.len(),
            self.lang,
        );
        let height_changed = (next.height - self.layout.height).abs() >= 0.5;
        self.layout = next;
        if self.focus == Focus::Today && self.layout.today_pill.is_none() {
            self.focus = Focus::PrevMonth;
        }
        if height_changed {
            let (pw, ph, m) = (self.px(W), self.px(self.layout.height), self.px(SHADOW));
            let edge = (8.0 * self.s).round() as i32;
            let gap = (GAP * self.s).round() as i32;
            let max_y = (self.work.bottom - ph as i32 - edge).max(self.work.top + edge);
            let y = (self.anchor_y + gap).clamp(self.work.top + edge, max_y);
            self.window_at.1 = y - m as i32;

            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    None,
                    self.window_at.0,
                    self.window_at.1,
                    (pw + 2.0 * m) as i32,
                    (ph + 2.0 * m) as i32,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                );
            }
            self.glass.frame.SetSize(v2(pw, ph))?;
            self.content_box.SetSize(v2(pw, ph))?;
            self.surface = gfx.surface(pw, ph)?;
            let brush = gfx
                .compositor
                .CreateSurfaceBrushWithSurface(&self.surface)?;
            self.content.SetBrush(&brush)?;
            self.content.SetSize(v2(pw, ph))?;
        }
        if let Some((x_px, y_px)) = self.pointer {
            let (x, y) = self.to_dips(x_px, y_px);
            let hit = self.layout.hit_at(x, y, self.zoom, self.title_w);
            self.set_hovered(hit)?;
        }
        Ok(())
    }

    fn set_hovered(&mut self, hit: Option<Hit>) -> Result<()> {
        self.hovered = hit;
        let pill_target = match hit {
            Some(Hit::Today) => self.layout.today_pill.map(|r| (r, TODAY_PILL_H / 2.0)),
            Some(Hit::PrevMonth) => Some((self.layout.prev_btn, 7.0)),
            Some(Hit::NextMonth) => Some((self.layout.next_btn, 7.0)),
            Some(Hit::Day(idx)) => {
                let cell = self.cells[idx];
                // Keep today's solid blue badge clean without stacking a translucent pill behind it.
                if cell.in_month && cell.is_today {
                    None
                } else {
                    Some((day_circle_rect(self.layout.day_cells[idx]), DAY_CIRCLE / 2.0))
                }
            }
            Some(Hit::Title) => {
                let t = self.layout.cal_title;
                Some(((t.0 - 6.0, t.1, self.title_w + 12.0, t.3), 7.0))
            }
            Some(Hit::Pick(i)) => Some((self.pick_pills[i], PICK_H / 2.0)),
            Some(Hit::Notifications) => Some((self.layout.notifications_btn, 9.0)),
            Some(Hit::DateTimeSettings) => Some((self.layout.datetime_btn, 9.0)),
            None => None,
        };
        let next_rect = pill_target.map(|(r, _)| r);
        if next_rect == self.hover_pill_target {
            return Ok(());
        }
        let was_visible = self.hover_pill_target.is_some();
        self.hover_pill_target = next_rect;

        match pill_target {
            Some((r, radius)) => {
                let offset = v3(self.px(r.0), self.px(r.1));
                let size = v2(self.px(r.2), self.px(r.3));
                self.hover_clip
                    .SetCornerRadius(v2(radius * self.s, radius * self.s))?;
                if !was_visible {
                    let implicit = self.hover_pill.ImplicitAnimations()?;
                    self.hover_pill.SetImplicitAnimations(None)?;
                    self.hover_pill.SetOffset(offset)?;
                    self.hover_pill.SetSize(size)?;
                    self.hover_pill.SetImplicitAnimations(&implicit)?;
                } else {
                    self.hover_pill.SetOffset(offset)?;
                    self.hover_pill.SetSize(size)?;
                }
                self.hover_pill.SetOpacity(1.0)
            }
            None => self.hover_pill.SetOpacity(0.0),
        }
    }

    /// The month shown changed from `from`: the new days come in from
    /// its side (the right for a later month) on the back page while the
    /// old ones slide the other way and fade, then the pages swap.
    fn slide_month(&mut self, gfx: &Gfx, from: (i32, u32)) -> Result<()> {
        let later = (self.view_year, self.view_month) > from;
        self.front = 1 - self.front;
        self.redraw(gfx)?;
        for (visual, _) in &self.pages {
            visual.StopAnimation(h!("Scale"))?;
            visual.SetScale(Vector3 { X: 1.0, Y: 1.0, Z: 1.0 })?;
        }
        let c = &gfx.compositor;
        let ease = gfx.ease()?;
        let d = (MONTH_SLIDE * self.s).round() * if later { 1.0 } else { -1.0 };
        let (incoming, outgoing) = (&self.pages[self.front].0, &self.pages[1 - self.front].0);
        let enter = c.CreateVector3KeyFrameAnimation()?;
        enter.InsertKeyFrame(0.0, v3(d, 0.0))?;
        enter.InsertKeyFrameWithEasingFunction(1.0, v3(0.0, 0.0), &ease)?;
        enter.SetDuration(span(MONTH_IN_MS))?;
        incoming.StartAnimation(h!("Offset"), &enter)?;
        let show = c.CreateScalarKeyFrameAnimation()?;
        show.InsertKeyFrame(0.0, 0.0)?;
        show.InsertKeyFrameWithEasingFunction(1.0, 1.0, &ease)?;
        show.SetDuration(span(MONTH_IN_MS))?;
        incoming.StartAnimation(h!("Opacity"), &show)?;
        let leave = c.CreateVector3KeyFrameAnimation()?;
        leave.InsertExpressionKeyFrame(0.0, h!("this.StartingValue"))?;
        leave.InsertKeyFrameWithEasingFunction(1.0, v3(-d, 0.0), &ease)?;
        leave.SetDuration(span(MONTH_OUT_MS))?;
        outgoing.StartAnimation(h!("Offset"), &leave)?;
        let hide = c.CreateScalarKeyFrameAnimation()?;
        hide.InsertExpressionKeyFrame(0.0, h!("this.StartingValue"))?;
        hide.InsertKeyFrameWithEasingFunction(1.0, 0.0, &ease)?;
        hide.SetDuration(span(MONTH_OUT_MS))?;
        outgoing.StartAnimation(h!("Opacity"), &hide)
    }

    /// Zooms out to the months or years, or back in: the new view grows
    /// from small (zooming in) or settles from large (zooming out) as the
    /// old one goes the other way and fades.
    fn zoom_to(&mut self, gfx: &Gfx, zoom: Zoom) -> Result<()> {
        let inward = (zoom as u8) < (self.zoom as u8);
        self.zoom = zoom;
        self.rebuild_grid_and_layout(gfx)?;
        self.front = 1 - self.front;
        self.redraw(gfx)?;
        // The title's width changed with it.
        if let Some((x_px, y_px)) = self.pointer {
            let (x, y) = self.to_dips(x_px, y_px);
            self.set_hovered(self.layout.hit_at(x, y, self.zoom, self.title_w))?;
        }
        let c = &gfx.compositor;
        let ease = gfx.ease()?;
        let scale = |v: f32| Vector3 { X: v, Y: v, Z: 1.0 };
        let (from, to) = if inward { (0.86, 1.12) } else { (1.12, 0.86) };
        let area = page_area(&self.layout);
        let centre = v3((area.2 * self.s / 2.0).round(), (area.3 * self.s / 2.0).round());
        let (incoming, outgoing) = (&self.pages[self.front].0, &self.pages[1 - self.front].0);
        for v in [incoming, outgoing] {
            v.StopAnimation(h!("Offset"))?;
            v.SetOffset(v3(0.0, 0.0))?;
            v.SetCenterPoint(centre)?;
        }
        let grow = c.CreateVector3KeyFrameAnimation()?;
        grow.InsertKeyFrame(0.0, scale(from))?;
        grow.InsertKeyFrameWithEasingFunction(1.0, scale(1.0), &ease)?;
        grow.SetDuration(span(MONTH_IN_MS))?;
        incoming.StartAnimation(h!("Scale"), &grow)?;
        let show = c.CreateScalarKeyFrameAnimation()?;
        show.InsertKeyFrame(0.0, 0.0)?;
        show.InsertKeyFrameWithEasingFunction(1.0, 1.0, &ease)?;
        show.SetDuration(span(MONTH_IN_MS))?;
        incoming.StartAnimation(h!("Opacity"), &show)?;
        let shrink = c.CreateVector3KeyFrameAnimation()?;
        shrink.InsertExpressionKeyFrame(0.0, h!("this.StartingValue"))?;
        shrink.InsertKeyFrameWithEasingFunction(1.0, scale(to), &ease)?;
        shrink.SetDuration(span(MONTH_OUT_MS))?;
        outgoing.StartAnimation(h!("Scale"), &shrink)?;
        let hide = c.CreateScalarKeyFrameAnimation()?;
        hide.InsertExpressionKeyFrame(0.0, h!("this.StartingValue"))?;
        hide.InsertKeyFrameWithEasingFunction(1.0, 0.0, &ease)?;
        hide.SetDuration(span(MONTH_OUT_MS))?;
        outgoing.StartAnimation(h!("Opacity"), &hide)
    }

    /// The front page: the month's days, or the months or years to pick
    /// from, drawn into it, the clip and pages sized to their area.
    fn draw_days(&mut self, gfx: &Gfx) -> Result<()> {
        let s = self.s;
        let area = page_area(&self.layout);
        let (ox, oy) = ((area.0 * s).round(), (area.1 * s).round());
        let (w, h) = ((area.2 * s).ceil(), (area.3 * s).ceil());
        self.days.SetOffset(v3(ox, oy))?;
        self.days.SetSize(v2(w, h))?;
        let (visual, surface) = &mut self.pages[self.front];
        if surface.Size()?.Width != w || surface.Size()?.Height != h {
            *surface = gfx.surface(w, h)?;
            visual.SetBrush(&gfx.compositor.CreateSurfaceBrushWithSurface(&*surface)?)?;
            visual.SetSize(v2(w, h))?;
        }
        let surface = surface.clone();
        let (ox, oy) = (ox / s, oy / s);
        if self.zoom != Zoom::Days {
            return self.draw_picks(gfx, &surface, (ox, oy));
        }
        let f = &self.formats;
        let layout = &self.layout;
        let lang = self.lang;
        let muted = self.text.with_alpha(0.75);
        let week_hdr = f.text(gfx, week_column_header(lang), &f.weekday, WEEKDAY_H, false)?;
        let weekday_blocks: Vec<TextBlock> = weekday_headers(lang)
            .iter()
            .map(|label| f.text(gfx, label, &f.weekday, WEEKDAY_H, false))
            .collect::<Result<_>>()?;
        let week_num_blocks: Vec<TextBlock> = self
            .weeks
            .iter()
            .map(|w| f.text(gfx, &w.to_string(), &f.week_num, DAY_ROW_H, true))
            .collect::<Result<_>>()?;
        let day_blocks: Vec<TextBlock> = self
            .cells
            .iter()
            .map(|cell| {
                let fmt = if cell.is_today && cell.in_month { &f.day_today } else { &f.day_normal };
                f.text(gfx, &cell.date.day.to_string(), fmt, DAY_ROW_H, true)
            })
            .collect::<Result<_>>()?;
        let at = |r: Rect| (r.0 - ox, r.1 - oy, r.2, r.3);
        gfx.draw(&surface, s, |ctx| {
            // Weekday header row + week column header.
            let (wx, wy, _, _) = at((layout.week_col_x, layout.weekday_y, WEEK_COL_W, WEEKDAY_H));
            gfx::draw_text(ctx, &week_hdr, wx + (WEEK_COL_W - week_hdr.width) / 2.0, wy, WEEK_NUM_COLOR)?;
            for (col, block) in weekday_blocks.iter().enumerate() {
                let x = layout.grid_x + col as f32 * layout.day_col_w + (layout.day_col_w - block.width) / 2.0;
                gfx::draw_text(ctx, block, x - ox, wy, muted)?;
            }
            let hdr_sep_y = (layout.grid_y - 2.0).round() + 0.5 - oy;
            let card = layout.calendar_card;
            draw_line(ctx, card.0 + CAL_PAD_X - ox, hdr_sep_y, card.0 + card.2 - CAL_PAD_X - ox, hdr_sep_y, 1.0, Color::rgba(255, 255, 255, 14))?;
            let sep_x = layout.week_sep_x.round() + 0.5 - ox;
            let bottom = layout.grid_y + DAY_ROWS as f32 * DAY_ROW_H - 2.0 - oy;
            draw_line(ctx, sep_x, wy + 2.0, sep_x, bottom, 1.0, Color::rgba(255, 255, 255, 14))?;
            // ISO week numbers, on the days' line.
            for (row, block) in week_num_blocks.iter().enumerate() {
                let cell = at((layout.week_col_x, layout.grid_y + row as f32 * DAY_ROW_H, WEEK_COL_W, DAY_ROW_H));
                let (x, y) = ink_centred(block, cell);
                gfx::draw_text(ctx, block, x, y, WEEK_NUM_COLOR)?;
            }
            // 6x7 day grid.
            for ((cell, &rect), block) in self.cells.iter().zip(&layout.day_cells).zip(&day_blocks) {
                let circle = at(day_circle_rect(rect));
                let is_selected = self.selected == Some(cell.date) && !cell.is_today;
                if cell.is_today && cell.in_month {
                    draw_circle(ctx, circle, TODAY_BLUE, Some(TODAY_BLUE_RIM))?;
                } else if cell.is_today {
                    draw_circle(ctx, circle, Color::rgba(0, 0, 0, 0), Some(TODAY_BLUE_RIM))?;
                } else if is_selected {
                    draw_circle(ctx, circle, SELECTED_FILL, Some(SELECTED_RING))?;
                }
                let fg = if cell.is_today && cell.in_month {
                    Color::rgba(255, 255, 255, 255)
                } else if cell.in_month {
                    DAY_CURRENT
                } else {
                    DAY_ADJACENT
                };
                let (x, y) = ink_centred(block, circle);
                gfx::draw_text(ctx, block, x, y, fg)?;
            }
            Ok(())
        })
    }

    /// The twelve months of the year shown, or twelve years around its
    /// decade, to pick from.
    fn draw_picks(&mut self, gfx: &Gfx, surface: &CompositionDrawingSurface, (ox, oy): (f32, f32)) -> Result<()> {
        let f = &self.formats;
        let today = self.data.today;
        let first = decade_start(self.view_year);
        // Its name, then whether it is in the decade, today's, the one shown.
        let picks: Vec<(String, bool, bool, bool)> = (0..12)
            .map(|i| match self.zoom {
                Zoom::Months => {
                    let m = i as u32 + 1;
                    let label = month_short(m, self.lang).to_string();
                    (label, true, self.view_year == today.year && m == today.month, m == self.view_month)
                }
                _ => {
                    let y = first + i;
                    (y.to_string(), (1..=10).contains(&i), y == today.year, y == self.view_year)
                }
            })
            .collect();
        let cells = pick_cells(&self.layout);
        // One line box for all, so that every name sits on the same
        // baseline whatever its letters.
        let blocks = picks
            .iter()
            .zip(&cells)
            .map(|((label, ..), cell)| f.trimmed(gfx, label, &f.pick, cell.2 - 8.0, PICK_H, true))
            .collect::<Result<Vec<_>>>()?;
        let pills: [Rect; 12] = std::array::from_fn(|i| pick_pill(cells[i], blocks[i].width));
        gfx.draw(surface, self.s, |ctx| {
            for ((pill, (_, inside, today, shown)), block) in pills.iter().zip(&picks).zip(&blocks) {
                let r = (pill.0 - ox, pill.1 - oy, pill.2, pill.3);
                if *shown {
                    gfx::fill_rounded(ctx, d2d_rect(r), PICK_H / 2.0, TODAY_BLUE)?;
                }
                let color = match (*shown, *today, *inside) {
                    (true, ..) => Color::rgba(255, 255, 255, 255),
                    (false, true, _) => TODAY_TEXT,
                    (false, false, true) => DAY_CURRENT,
                    (false, false, false) => DAY_ADJACENT,
                };
                gfx::draw_text(ctx, block, r.0 + (r.2 - block.width) / 2.0, r.1, color)?;
            }
            Ok(())
        })?;
        self.pick_pills = pills;
        Ok(())
    }

    fn redraw(&mut self, gfx: &Gfx) -> Result<()> {
        self.draw_days(gfx)?;
        let s = self.s;
        let lang = self.lang;
        let text = self.text;
        let sec = text.with_alpha(0.86);
        let muted = text.with_alpha(0.75);
        let layout = &self.layout;
        let f = &self.formats;

        let time_str = if self.data.time_text.trim().is_empty() {
            "00:00"
        } else {
            self.data.time_text.trim()
        };
        let date_str = if self.data.date_text.trim().is_empty() {
            format_full_date_fallback(self.data.today, lang)
        } else {
            self.data.date_text.trim().to_string()
        };
        let hero_time = f.trimmed(gfx, time_str, &f.hero_time, layout.hero_time.2, HERO_TIME_H, true)?;
        let hero_date = f.trimmed(gfx, &date_str, &f.hero_date, layout.hero_date.2, HERO_DATE_H, false)?;
        let hero_tz = layout
            .hero_tz
            .map(|r| f.trimmed(gfx, self.data.timezone_label.trim(), &f.hero_tz, r.2, HERO_TZ_H, false))
            .transpose()?;

        let month_title_s = zoom_title(self.zoom, self.view_year, self.view_month, lang);
        let month_title = f.trimmed(
            gfx,
            &month_title_s,
            &f.month_title,
            layout.cal_title.2,
            CAL_HDR_H,
            false,
        )?;
        self.title_w = month_title.width;
        let layout = &self.layout;
        let today_pill_block = layout
            .today_pill
            .map(|r| f.text(gfx, today_button_label(lang), &f.today_pill, r.3, false))
            .transpose()?;

        let wc_title_block = layout
            .world_clocks_title
            .map(|r| f.text(gfx, world_clocks_title(lang), &f.section, r.3, false))
            .transpose()?;
        let mut wc_row_blocks = Vec::with_capacity(self.layout.world_clock_rows.len());
        for (wc, &r) in self.data.world_clocks.iter().zip(&self.layout.world_clock_rows) {
            let time_b = f.text(gfx, &wc.time, &f.world_time, r.3, true)?;
            let left_max = (r.2 - time_b.width - 12.0).max(24.0);
            let city_b = f.trimmed(gfx, &wc.label, &f.city, left_max, 18.0, false)?;
            let delta_b = f.trimmed(gfx, &wc.delta, &f.delta, left_max, 15.0, true)?;
            wc_row_blocks.push((r, city_b, delta_b, time_b));
        }

        let notif_icon = f.text(gfx, ICON_NOTIFICATIONS, &f.footer_icon, FOOTER_H, false)?;
        let notif_label = f.trimmed(
            gfx,
            notifications_label(lang),
            &f.section,
            layout.notifications_btn.2 - 34.0,
            FOOTER_H,
            false,
        )?;
        let dt_icon = f.text(gfx, ICON_DATETIME, &f.footer_icon, FOOTER_H, false)?;
        let dt_label = f.trimmed(
            gfx,
            datetime_settings_label(lang),
            &f.section,
            layout.datetime_btn.2 - 34.0,
            FOOTER_H,
            false,
        )?;

        gfx.draw(&self.surface, s, |ctx| {
            // 1. Live Clock & Date hero.
            gfx::draw_text(ctx, &hero_time, layout.hero_time.0, layout.hero_time.1, text)?;
            gfx::draw_text(ctx, &hero_date, layout.hero_date.0, layout.hero_date.1, sec)?;
            if let (Some(r), Some(tz)) = (layout.hero_tz, &hero_tz) {
                gfx::draw_text(ctx, tz, r.0, r.1, muted)?;
            }

            // 2. Monthly Calendar card.
            draw_module_card(ctx, layout.calendar_card)?;
            gfx::draw_text(
                ctx,
                &month_title,
                layout.cal_title.0,
                layout.cal_title.1,
                text,
            )?;

            if let (Some(r), Some(lbl)) = (layout.today_pill, &today_pill_block) {
                let rad = r.3 / 2.0;
                gfx::fill_rounded(ctx, d2d_rect(r), rad, TODAY_PILL_BG)?;
                gfx::stroke_rounded(
                    ctx,
                    gfx::rect(r.0 + 0.5, r.1 + 0.5, r.2 - 1.0, r.3 - 1.0),
                    rad - 0.5,
                    1.0,
                    TODAY_PILL_BORDER,
                )?;
                gfx::draw_text(ctx, lbl, r.0 + (r.2 - lbl.width) / 2.0, r.1, TODAY_PILL_TEXT)?;
            }

            for (btn, dir) in [(layout.prev_btn, -1.0), (layout.next_btn, 1.0)] {
                gfx::fill_rounded(ctx, d2d_rect(btn), 7.0, Color::rgba(255, 255, 255, 10))?;
                gfx::stroke_rounded(
                    ctx,
                    gfx::rect(btn.0 + 0.5, btn.1 + 0.5, btn.2 - 1.0, btn.3 - 1.0),
                    6.5,
                    1.0,
                    Color::rgba(255, 255, 255, 22),
                )?;
                draw_chevron(ctx, btn, dir, text)?;
            }

            // 3. Optional World Clocks card.
            if let (Some(card), Some(title_r), Some(title_b)) = (
                layout.world_clocks_card,
                layout.world_clocks_title,
                &wc_title_block,
            ) {
                draw_module_card(ctx, card)?;
                gfx::draw_text(ctx, title_b, title_r.0, title_r.1, sec)?;
                for (i, (r, city_b, delta_b, time_b)) in wc_row_blocks.iter().enumerate() {
                    if i > 0 {
                        let sy = r.1.round() + 0.5;
                        draw_line(ctx, r.0, sy, r.0 + r.2, sy, 1.0, DIVIDER)?;
                    }
                    gfx::draw_text(ctx, city_b, r.0, r.1 + 4.0, text)?;
                    gfx::draw_text(ctx, delta_b, r.0, r.1 + 21.0, muted)?;
                    gfx::draw_text(ctx, time_b, r.0 + r.2 - time_b.width, r.1, text)?;
                }
            }

            // 4. Footer actions row.
            for (btn, icon, label) in [
                (layout.notifications_btn, &notif_icon, &notif_label),
                (layout.datetime_btn, &dt_icon, &dt_label),
            ] {
                gfx::fill_rounded(ctx, d2d_rect(btn), 9.0, Color::rgba(255, 255, 255, 12))?;
                gfx::stroke_rounded(
                    ctx,
                    gfx::rect(btn.0 + 0.5, btn.1 + 0.5, btn.2 - 1.0, btn.3 - 1.0),
                    8.5,
                    1.0,
                    Color::rgba(255, 255, 255, 26),
                )?;
                let (icon_left, icon_w) = icon.ink();
                let gap = 6.0;
                let total_w = icon_w + gap + label.width;
                let start_x = btn.0 + (btn.2 - total_w) / 2.0;
                gfx::draw_text(ctx, icon, start_x - icon_left, btn.1, sec)?;
                gfx::draw_text(ctx, label, start_x + icon_w + gap, btn.1, text)?;
            }

            // Keyboard focus ring (visible only during keyboard navigation).
            if self.kb_focus_visible
                && let Some((focus_r, radius)) = layout.focus_rect(self.focus)
            {
                gfx::stroke_rounded(
                    ctx,
                    gfx::rect(
                        focus_r.0 - 1.0,
                        focus_r.1 - 1.0,
                        focus_r.2 + 2.0,
                        focus_r.3 + 2.0,
                    ),
                    radius + 1.0,
                    1.5,
                    Color::rgba(255, 255, 255, 220),
                )?;
            }

            Ok(())
        })
    }
}

/// Deterministic dataset with 3 world clocks for off-screen `--shot calendar` previews.
#[cfg(any(debug_assertions, test))]
pub fn demo_data(lang: Lang) -> Data {
    let today = Date {
        year: 2026,
        month: 12,
        day: 20,
    };
    match lang {
        Lang::Fr => Data {
            time_text: "20:42".into(),
            date_text: "Dimanche 20 décembre 2026".into(),
            timezone_label: "Europe centrale (UTC+1)".into(),
            today,
            world_clocks: vec![
                WorldClock {
                    label: "New York".into(),
                    time: "14:42".into(),
                    delta: "Aujourd’hui, -6 h".into(),
                },
                WorldClock {
                    label: "Londres".into(),
                    time: "19:42".into(),
                    delta: "Aujourd’hui, -1 h".into(),
                },
                WorldClock {
                    label: "Tokyo".into(),
                    time: "04:42".into(),
                    delta: "Demain, +8 h".into(),
                },
            ],
        },
        Lang::En => Data {
            time_text: "20:42".into(),
            date_text: "Sunday, December 20, 2026".into(),
            timezone_label: "Central European Time (UTC+1)".into(),
            today,
            world_clocks: vec![
                WorldClock {
                    label: "New York".into(),
                    time: "14:42".into(),
                    delta: "Today, -6h".into(),
                },
                WorldClock {
                    label: "London".into(),
                    time: "19:42".into(),
                    delta: "Today, -1h".into(),
                },
                WorldClock {
                    label: "Tokyo".into(),
                    time: "04:42".into(),
                    delta: "Tomorrow, +8h".into(),
                },
            ],
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(year: u16, month: u16, day: u16, hour: u16, minute: u16) -> SYSTEMTIME {
        SYSTEMTIME {
            wYear: year,
            wMonth: month,
            wDay: day,
            wHour: hour,
            wMinute: minute,
            ..Default::default()
        }
    }

    fn assert_inside_panel(r: Rect, height: f32) {
        assert!(r.0 >= 0.0, "left negative: {r:?}");
        assert!(r.1 >= 0.0, "top negative: {r:?}");
        assert!(r.2 > 0.0 && r.3 > 0.0, "empty rect: {r:?}");
        assert!(r.0 + r.2 <= W + 0.01, "exceeds panel width {W}: {r:?}");
        assert!(
            r.1 + r.3 <= height + 0.01,
            "exceeds panel height {height}: {r:?}"
        );
    }

    fn assert_layout_sound(l: &Layout) {
        assert_inside_panel(l.hero_time, l.height);
        assert_inside_panel(l.hero_date, l.height);
        if let Some(tz) = l.hero_tz {
            assert_inside_panel(tz, l.height);
        }
        assert_inside_panel(l.calendar_card, l.height);
        assert_inside_panel(l.cal_title, l.height);
        if let Some(pill) = l.today_pill {
            assert_inside_panel(pill, l.height);
            assert!(
                l.cal_title.0 + l.cal_title.2 <= pill.0 + 0.01,
                "title overlaps Today pill"
            );
            assert!(
                pill.0 + pill.2 <= l.prev_btn.0 + 0.01,
                "Today pill overlaps prev button"
            );
        }
        assert_inside_panel(l.prev_btn, l.height);
        assert_inside_panel(l.next_btn, l.height);
        assert!(l.prev_btn.0 + l.prev_btn.2 <= l.next_btn.0 + 0.01);
        for &cell in &l.day_cells {
            assert_inside_panel(cell, l.height);
        }
        if let Some(card) = l.world_clocks_card {
            assert_inside_panel(card, l.height);
        }
        if let Some(title) = l.world_clocks_title {
            assert_inside_panel(title, l.height);
        }
        for &row in &l.world_clock_rows {
            assert_inside_panel(row, l.height);
        }
        assert_inside_panel(l.notifications_btn, l.height);
        assert_inside_panel(l.datetime_btn, l.height);
        assert!(
            l.notifications_btn.0 + l.notifications_btn.2 <= l.datetime_btn.0 + 0.01,
            "footer buttons overlap"
        );
        assert!(
            (l.notifications_btn.1 + l.notifications_btn.3 + PB - l.height).abs() < 0.01,
            "footer must anchor panel bottom"
        );
    }

    #[test]
    fn leap_years_and_february_lengths() {
        assert!(is_leap_year(2000));
        assert!(!is_leap_year(1900));
        assert!(!is_leap_year(2100));
        assert!(is_leap_year(2024));
        assert!(!is_leap_year(2025));
        assert!(!is_leap_year(2026));
        assert!(is_leap_year(2028));

        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2026, 2), 28);
        assert_eq!(days_in_month(2000, 2), 29);
        assert_eq!(days_in_month(1900, 2), 28);
        assert_eq!(days_in_month(2026, 4), 30);
        assert_eq!(days_in_month(2026, 12), 31);

        // Leap day roundtrip and weekday (2024-02-29 was Thursday).
        let leap_day = Date {
            year: 2024,
            month: 2,
            day: 29,
        };
        assert_eq!(
            civil_from_days(days_from_civil(2024, 2, 29)),
            leap_day
        );
        assert_eq!(weekday_mon0(leap_day), 3);

        // Feb 2024 grid contains Feb 29 inside the month; Feb 2026 ends on Feb 28.
        let (cells_24, _) = build_month_grid(2024, 2, leap_day, Lang::Fr);
        assert!(cells_24.iter().any(|c| c.date == leap_day && c.in_month && c.is_today));
        let (cells_26, _) = build_month_grid(2026, 2, Date { year: 2026, month: 2, day: 15 }, Lang::Fr);
        assert!(!cells_26.iter().any(|c| c.date.month == 2 && c.date.day == 29));
        assert!(cells_26.iter().any(|c| c.date == Date { year: 2026, month: 2, day: 28 } && c.in_month));
    }

    #[test]
    fn weekday_start_differs_between_french_and_english() {
        assert_eq!(weekday_headers(Lang::Fr), ["L", "M", "M", "J", "V", "S", "D"]);
        assert_eq!(weekday_headers(Lang::En), ["S", "M", "T", "W", "T", "F", "S"]);

        // Dec 1, 2026 is a Tuesday.
        let today = Date {
            year: 2026,
            month: 12,
            day: 20,
        };
        let (fr_cells, fr_weeks) = build_month_grid(2026, 12, today, Lang::Fr);
        // Monday-first: row 0 starts on Mon Nov 30, Dec 1 is column 1.
        assert_eq!(fr_cells[0].date, Date { year: 2026, month: 11, day: 30 });
        assert!(!fr_cells[0].in_month);
        assert_eq!(fr_cells[1].date, Date { year: 2026, month: 12, day: 1 });
        assert!(fr_cells[1].in_month);
        // Sun Dec 20 is at row 2, col 6 (index 20).
        assert_eq!(fr_cells[20].date, today);
        assert!(fr_cells[20].is_today);
        assert_eq!(fr_weeks, [49, 50, 51, 52, 53, 1]);

        let (en_cells, en_weeks) = build_month_grid(2026, 12, today, Lang::En);
        // Sunday-first: row 0 starts on Sun Nov 29, Dec 1 is column 2.
        assert_eq!(en_cells[0].date, Date { year: 2026, month: 11, day: 29 });
        assert!(!en_cells[0].in_month);
        assert_eq!(en_cells[2].date, Date { year: 2026, month: 12, day: 1 });
        assert!(en_cells[2].in_month);
        // Sun Dec 20 is at row 3, col 0 (index 21).
        assert_eq!(en_cells[21].date, today);
        assert!(en_cells[21].is_today);
        assert_eq!(en_weeks, [49, 50, 51, 52, 53, 1]);
    }

    #[test]
    fn iso_week_numbers_handle_year_boundaries() {
        // 2015 had 53 ISO weeks; Jan 1..3 2016 still belong to 2015-W53.
        assert_eq!(iso_week_number(Date { year: 2015, month: 12, day: 31 }), 53);
        assert_eq!(iso_week_number(Date { year: 2016, month: 1, day: 1 }), 53);
        assert_eq!(iso_week_number(Date { year: 2016, month: 1, day: 3 }), 53);
        assert_eq!(iso_week_number(Date { year: 2016, month: 1, day: 4 }), 1);

        // Dec 30..31 2019 belong to 2020-W01.
        assert_eq!(iso_week_number(Date { year: 2019, month: 12, day: 29 }), 52);
        assert_eq!(iso_week_number(Date { year: 2019, month: 12, day: 30 }), 1);
        assert_eq!(iso_week_number(Date { year: 2019, month: 12, day: 31 }), 1);
        assert_eq!(iso_week_number(Date { year: 2020, month: 1, day: 1 }), 1);

        // 2020 leap year had 53 ISO weeks; Jan 1..3 2021 are 2020-W53.
        assert_eq!(iso_week_number(Date { year: 2020, month: 12, day: 31 }), 53);
        assert_eq!(iso_week_number(Date { year: 2021, month: 1, day: 1 }), 53);
        assert_eq!(iso_week_number(Date { year: 2021, month: 1, day: 4 }), 1);

        // 2026 starts on Thursday -> 53 ISO weeks.
        assert_eq!(iso_week_number(Date { year: 2026, month: 1, day: 1 }), 1);
        assert_eq!(iso_week_number(Date { year: 2026, month: 12, day: 20 }), 51);
        assert_eq!(iso_week_number(Date { year: 2026, month: 12, day: 31 }), 53);
        assert_eq!(iso_week_number(Date { year: 2027, month: 1, day: 3 }), 53);
        assert_eq!(iso_week_number(Date { year: 2027, month: 1, day: 4 }), 1);
    }

    #[test]
    fn zooming_out_shows_the_year_then_its_decade() {
        assert_eq!(decade_start(2026), 2019);
        assert_eq!(decade_start(2020), 2019);
        assert_eq!(decade_start(2019), 2009);
        assert_eq!(zoom_title(Zoom::Months, 2026, 12, Lang::Fr), "2026");
        assert_eq!(zoom_title(Zoom::Years, 2026, 12, Lang::Fr), "2020 – 2029");
        let l = compute_layout(true, true, 0, Lang::Fr);
        let cells = pick_cells(&l);
        let area = page_area(&l);
        for (i, c) in cells.iter().enumerate() {
            assert!(c.0 >= area.0 && c.0 + c.2 <= area.0 + area.2 + 0.01 && c.1 >= area.1 && c.1 + c.3 <= area.1 + area.3 + 0.01, "{i}");
            let centre = (c.0 + c.2 / 2.0, c.1 + c.3 / 2.0);
            assert_eq!(l.hit_at(centre.0, centre.1, Zoom::Months, 80.0), Some(Hit::Pick(i)));
            assert!(matches!(l.hit_at(centre.0, centre.1, Zoom::Days, 80.0), Some(Hit::Day(_)) | None));
        }
        let t = l.cal_title;
        assert_eq!(l.hit_at(t.0 + 10.0, t.1 + 10.0, Zoom::Days, 80.0), Some(Hit::Title));
        assert_eq!(l.hit_at(t.0 + 10.0, t.1 + 10.0, Zoom::Years, 80.0), None);
        assert_eq!(l.hit_at(t.0 + 120.0, t.1 + 10.0, Zoom::Days, 80.0), None);
    }

    #[test]
    fn time_zones_have_their_names_for_people() {
        // Only where Windows ships ICU (1903 and later).
        if let Some(fr) = zone_name("Romance Standard Time", false, "fr-FR") {
            assert!(fr.contains("Europe centrale"), "{fr}");
            let summer = zone_name("Romance Standard Time", true, "fr-FR").unwrap();
            assert!(summer.contains("été"), "{summer}");
            let en = zone_name("Pacific Standard Time", false, "en-US").unwrap();
            assert_eq!(en, "Pacific Standard Time");
            let en = zone_name("Romance Standard Time", false, "en-US").unwrap();
            assert!(en.contains("Central European"), "{en}");
        }
        assert_eq!(zone_name("No Such Zone", false, "fr-FR"), None);
    }

    #[test]
    fn step_month_wraps_across_years() {
        assert_eq!(step_month(2026, 12, 1), (2027, 1));
        assert_eq!(step_month(2026, 1, -1), (2025, 12));
        assert_eq!(step_month(2026, 6, 1), (2026, 7));
        assert_eq!(step_month(2026, 6, -1), (2026, 5));
        assert_eq!(step_month(2026, 12, -12), (2025, 12));
        assert_eq!(step_month(2026, 1, 13), (2027, 2));
    }

    #[test]
    fn windows_dynamic_tz_struct_size_and_dst_conversion() {
        assert_eq!(size_of::<DynamicTimeZoneInformation>(), 432);
        assert!(!tz_catalog().entries.is_empty(), "Windows TZ catalog should populate");

        // Common city aliases and raw Windows timezone keys all resolve cleanly.
        for name in [
            "New York",
            "London",
            "Londres",
            "Tokyo",
            "Paris",
            "Sydney",
            "Los Angeles",
            "San Francisco",
            "Berlin",
            "Singapore",
            "Seoul",
            "Dubai",
            "Montreal",
            "Montréal",
            "UTC",
            "Eastern Standard Time",
            "Tokyo Standard Time",
            "GMT Standard Time",
            "Pacific Standard Time",
            "Central European Standard Time",
        ] {
            assert!(
                resolve_world_clock_tz(name).is_some(),
                "expected timezone resolution for {name:?}"
            );
        }
        assert!(resolve_world_clock_tz("NotARealTimezone123").is_none());
        assert!(resolve_world_clock_tz("   ").is_none());

        // Verify real DST-aware conversions in both northern winter (Jan) and summer (Jul).
        let winter_utc = st(2026, 1, 15, 12, 0);
        let summer_utc = st(2026, 7, 15, 12, 0);

        let (_, ny_tz) = resolve_world_clock_tz("New York").unwrap();
        let ny_w = utc_to_tz_local(Some(&ny_tz), &winter_utc).unwrap();
        let ny_s = utc_to_tz_local(Some(&ny_tz), &summer_utc).unwrap();
        assert_eq!((ny_w.wHour, ny_w.wMinute), (7, 0)); // EST = UTC-5
        assert_eq!((ny_s.wHour, ny_s.wMinute), (8, 0)); // EDT = UTC-4

        let (_, paris_tz) = resolve_world_clock_tz("Paris").unwrap();
        let paris_w = utc_to_tz_local(Some(&paris_tz), &winter_utc).unwrap();
        let paris_s = utc_to_tz_local(Some(&paris_tz), &summer_utc).unwrap();
        assert_eq!((paris_w.wHour, paris_w.wMinute), (13, 0)); // CET = UTC+1
        assert_eq!((paris_s.wHour, paris_s.wMinute), (14, 0)); // CEST = UTC+2

        let (_, sydney_tz) = resolve_world_clock_tz("Sydney").unwrap();
        let syd_w = utc_to_tz_local(Some(&sydney_tz), &winter_utc).unwrap();
        let syd_s = utc_to_tz_local(Some(&sydney_tz), &summer_utc).unwrap();
        assert_eq!((syd_w.wHour, syd_w.wMinute), (23, 0)); // AEDT = UTC+11 in Jan
        assert_eq!((syd_s.wHour, syd_s.wMinute), (22, 0)); // AEST = UTC+10 in Jul

        let (_, tokyo_tz) = resolve_world_clock_tz("Tokyo").unwrap();
        let tok_w = utc_to_tz_local(Some(&tokyo_tz), &winter_utc).unwrap();
        let tok_s = utc_to_tz_local(Some(&tokyo_tz), &summer_utc).unwrap();
        assert_eq!((tok_w.wHour, tok_w.wMinute), (21, 0)); // JST = UTC+9 year-round
        assert_eq!((tok_s.wHour, tok_s.wMinute), (21, 0));
    }

    #[test]
    fn relative_delta_formatting_handles_days_and_half_hours() {
        let paris = st(2026, 12, 20, 20, 42);
        let ny = st(2026, 12, 20, 14, 42);
        let tokyo = st(2026, 12, 21, 4, 42);
        let paris_morning = st(2026, 12, 20, 6, 42);
        let honolulu_prev_eve = st(2026, 12, 19, 19, 42);
        let india = st(2026, 12, 21, 1, 12);

        assert_eq!(format_relative_delta(&paris, &ny, Lang::Fr), "Aujourd’hui, -6 h");
        assert_eq!(format_relative_delta(&paris, &ny, Lang::En), "Today, -6h");
        assert_eq!(format_relative_delta(&paris, &tokyo, Lang::Fr), "Demain, +8 h");
        assert_eq!(format_relative_delta(&paris, &tokyo, Lang::En), "Tomorrow, +8h");
        assert_eq!(
            format_relative_delta(&paris_morning, &honolulu_prev_eve, Lang::Fr),
            "Hier, -11 h"
        );
        assert_eq!(
            format_relative_delta(&paris_morning, &honolulu_prev_eve, Lang::En),
            "Yesterday, -11h"
        );
        assert_eq!(format_relative_delta(&paris, &india, Lang::Fr), "Demain, +4 h 30");
        assert_eq!(format_relative_delta(&paris, &india, Lang::En), "Tomorrow, +4h30");
        assert_eq!(format_relative_delta(&paris, &paris, Lang::Fr), "Aujourd’hui, +0 h");
        assert_eq!(format_relative_delta(&paris, &paris, Lang::En), "Today, +0h");
    }

    #[test]
    fn world_clock_labels_and_formats_behave_consistently() {
        assert_eq!(resolve_world_clock_tz("Londres").unwrap().0, "Londres");
        assert_eq!(resolve_world_clock_tz("tokyo").unwrap().0, "Tokyo");
        assert_eq!(resolve_world_clock_tz("America/New_York").unwrap().0, "New York");
        assert_eq!(resolve_world_clock_tz("Eastern Standard Time").unwrap().0, "Eastern");
        assert_eq!(resolve_world_clock_tz("Tokyo Standard Time").unwrap().0, "Tokyo");
        assert_eq!(resolve_world_clock_tz("UTC").unwrap().0, "UTC");
        assert_eq!(world_clock_time_format("HH:mm"), "HH:mm");
        assert_eq!(world_clock_time_format("HH:mm:ss"), "HH:mm");
        assert_eq!(world_clock_time_format("h:mm tt"), "h:mm tt");
        assert_eq!(world_clock_time_format("h:mm:ss tt"), "h:mm tt");
    }

    #[test]
    fn collect_data_reads_live_clock_and_skips_invalid_world_clocks() {
        let clocks = vec![
            "New York".to_string(),
            "NotATimezone".to_string(),
            "Tokyo Standard Time".to_string(),
        ];
        let data = collect_data("fr-FR", "HH:mm", &clocks, Lang::Fr);
        assert!(!data.time_text.is_empty());
        assert!(!data.date_text.is_empty());
        assert!(data.today.year >= 2020);
        assert!((1..=12).contains(&data.today.month));
        assert!((1..=31).contains(&data.today.day));
        assert_eq!(data.world_clocks.len(), 2);
        assert_eq!(data.world_clocks[0].label, "New York");
        assert_eq!(data.world_clocks[1].label, "Tokyo");
        assert!(!data.world_clocks[0].time.is_empty());
        assert!(!data.world_clocks[0].delta.is_empty());
    }

    #[test]
    fn layout_heights_and_hit_testing_with_and_without_world_clocks() {
        let compact = compute_layout(true, false, 0, Lang::Fr);
        assert_layout_sound(&compact);
        assert!(compact.world_clocks_card.is_none());
        assert!(compact.today_pill.is_none());

        let with_three = compute_layout(true, true, 3, Lang::Fr);
        assert_layout_sound(&with_three);
        assert!(with_three.world_clocks_card.is_some());
        assert_eq!(with_three.world_clock_rows.len(), 3);
        assert!(with_three.today_pill.is_some());
        assert!(with_three.height > compact.height + 140.0);

        let en_no_tz = compute_layout(false, true, 1, Lang::En);
        assert_layout_sound(&en_no_tz);
        assert!(en_no_tz.hero_tz.is_none());

        // Hit-testing every interactive control.
        let pill = with_three.today_pill.unwrap();
        assert_eq!(
            with_three.hit_test(pill.0 + pill.2 / 2.0, pill.1 + pill.3 / 2.0),
            Some(Hit::Today)
        );
        assert_eq!(
            with_three.hit_test(
                with_three.prev_btn.0 + with_three.prev_btn.2 / 2.0,
                with_three.prev_btn.1 + with_three.prev_btn.3 / 2.0
            ),
            Some(Hit::PrevMonth)
        );
        assert_eq!(
            with_three.hit_test(
                with_three.next_btn.0 + with_three.next_btn.2 / 2.0,
                with_three.next_btn.1 + with_three.next_btn.3 / 2.0
            ),
            Some(Hit::NextMonth)
        );
        for (i, &cell) in with_three.day_cells.iter().enumerate() {
            assert_eq!(
                with_three.hit_test(cell.0 + cell.2 / 2.0, cell.1 + cell.3 / 2.0),
                Some(Hit::Day(i))
            );
        }
        assert_eq!(
            with_three.hit_test(
                with_three.notifications_btn.0 + with_three.notifications_btn.2 / 2.0,
                with_three.notifications_btn.1 + with_three.notifications_btn.3 / 2.0
            ),
            Some(Hit::Notifications)
        );
        assert_eq!(
            with_three.hit_test(
                with_three.datetime_btn.0 + with_three.datetime_btn.2 / 2.0,
                with_three.datetime_btn.1 + with_three.datetime_btn.3 / 2.0
            ),
            Some(Hit::DateTimeSettings)
        );
        assert_eq!(with_three.hit_test(-5.0, 20.0), None);
        assert_eq!(with_three.hit_test(W + 5.0, 20.0), None);
        assert_eq!(with_three.hit_test(100.0, with_three.height + 5.0), None);
    }

    #[test]
    fn demo_data_and_copy_stay_clean_in_both_locales() {
        for lang in [Lang::Fr, Lang::En] {
            let d = demo_data(lang);
            assert_eq!(d.world_clocks.len(), 3);
            assert_eq!(d.today, Date { year: 2026, month: 12, day: 20 });
            for text in [
                d.time_text.as_str(),
                d.date_text.as_str(),
                d.timezone_label.as_str(),
                today_button_label(lang),
                world_clocks_title(lang),
                notifications_label(lang),
                datetime_settings_label(lang),
            ] {
                assert!(!text.contains('—'), "em dash found in {text:?}");
            }
            for wc in &d.world_clocks {
                assert!(!wc.label.contains('—'));
                assert!(!wc.delta.contains('—'));
            }
        }
        assert_eq!(format_full_date_fallback(Date { year: 2026, month: 12, day: 20 }, Lang::Fr), "Dimanche 20 décembre 2026");
        assert_eq!(format_full_date_fallback(Date { year: 2026, month: 12, day: 20 }, Lang::En), "Sunday, December 20, 2026");
        assert_eq!(format_utc_offset(0), "UTC");
        assert_eq!(format_utc_offset(60), "UTC+1");
        assert_eq!(format_utc_offset(-300), "UTC-5");
        assert_eq!(format_utc_offset(330), "UTC+5:30");
    }

    #[test]
    fn place_window_clamps_to_monitor_work_area() {
        let work = RECT {
            left: 0,
            top: 38,
            right: 1920,
            bottom: 1080,
        };
        // Clock anchor near top-right edge clamps cleanly inside work.right.
        let (rect, x, y) = place_window(POINT { x: 1890, y: 38 }, work, 408.0, 1.0);
        assert!(x + W as i32 <= work.right - 8);
        assert!(y >= work.top + 8);
        assert_eq!(rect.left, x - SHADOW as i32);
        assert_eq!(rect.top, y - SHADOW as i32);
    }

    #[test]
    fn world_clock_supports_label_equals_zone_syntax() {
        let (label, tz) = resolve_world_clock_tz("Paris=Romance Standard Time")
            .expect("documented Label=TimeZone syntax must resolve");
        assert_eq!(label, "Paris");
        assert_eq!(wide_z(&tz.time_zone_key_name), "Romance Standard Time");

        let (label2, tz2) = resolve_world_clock_tz("  Bureau = Tokyo  ")
            .expect("Label=City alias must resolve");
        assert_eq!(label2, "Bureau");
        assert_eq!(wide_z(&tz2.time_zone_key_name), "Tokyo Standard Time");

        let (label3, _) = resolve_world_clock_tz("Home=America/New_York")
            .expect("Label=IANA alias must resolve");
        assert_eq!(label3, "Home");

        let (fallback_lbl, _) = resolve_world_clock_tz("=Tokyo")
            .expect("empty label before '=' should fall back to canonical label");
        assert_eq!(fallback_lbl, "Tokyo");

        assert!(resolve_world_clock_tz("Paris=").is_none());
        assert!(resolve_world_clock_tz("Paris=No Such Zone 999").is_none());
    }
}
