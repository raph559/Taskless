//! Control each monitor's hardware brightness over DDC/CI, just like
//! the monitor's own buttons.
//!
//! The calls are slow and block, so a thread of its own owns the screens'
//! handles. It reads them on startup, at display changes and when the
//! Control Center opens. Missed probes get a bounded series of retries,
//! with the most recent slider changes handled between attempts.

use std::sync::mpsc;
use std::time::{Duration, Instant};
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::{MONITORINFOF_PRIMARY, PostMessageW};
use windows::core::BOOL;

/// A screen whose brightness can be set.
#[derive(Clone, Debug, PartialEq)]
pub struct Screen {
    /// Opaque. A Windows target path, or a token for this handle alone
    /// if Windows cannot associate a physical monitor with one target.
    pub id: String,
    /// The monitor's friendly name or, as a fallback, its Windows display name.
    pub name: String,
    /// 0 to 1.
    pub level: f32,
    pub primary: bool,
}

enum Command {
    Read,
    Set(String, f32),
}

pub struct Brightness {
    commands: mpsc::Sender<Command>,
    states: mpsc::Receiver<Vec<Screen>>,
}

impl Brightness {
    pub fn start(host: HWND, message: u32) -> Self {
        let (commands, inbox) = mpsc::channel::<Command>();
        let (outbox, states) = mpsc::channel::<Vec<Screen>>();
        let host = host.0 as isize;
        let spawned = std::thread::Builder::new()
            .name("brightness".into())
            .spawn(move || follow(host, message, inbox, outbox));
        if let Err(e) = spawned {
            crate::log!("brightness: no thread ({e})");
        }
        let this = Self { commands, states };
        this.read();
        this
    }

    /// Rediscover physical displays and pick up changes made with their buttons.
    pub fn read(&self) {
        let _ = self.commands.send(Command::Read);
    }

    /// A delayed drag must never follow a row number to a different display.
    pub fn set(&self, screen: &Screen, level: f32) {
        let _ = self.commands.send(Command::Set(screen.id.clone(), level.clamp(0.0, 1.0)));
    }

    pub fn latest(&self) -> Option<Vec<Screen>> {
        self.states.try_iter().last()
    }
}

struct Physical(HANDLE);

impl Drop for Physical {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DestroyPhysicalMonitor(self.0);
            }
        }
    }
}

struct Monitor {
    id: String,
    name: String,
    primary: bool,
    physical: Physical,
}

#[derive(Clone, Copy)]
struct Reading {
    min: u32,
    max: u32,
    level: f32,
}

fn brightness(physical: &Physical) -> Option<Reading> {
    let (mut min, mut cur, mut max) = (0, 0, 0);
    if unsafe { GetMonitorBrightness(physical.0, &mut min, &mut cur, &mut max) } == 0 || max <= min {
        return None;
    }
    Some(Reading { min, max, level: (cur.clamp(min, max) - min) as f32 / (max - min) as f32 })
}

struct Output {
    monitor: Monitor,
    reading: Reading,
    fresh: bool,
}

impl Output {
    fn screen(&self) -> Screen {
        Screen {
            id: self.monitor.id.clone(),
            name: self.monitor.name.clone(),
            primary: self.monitor.primary,
            level: self.reading.level,
        }
    }
}

/// Acknowledge writes too. A scan that finished during a drag may have
/// just published the old value alongside a newly discovered monitor.
/// A disappeared target may have been replaced by an identical model.
fn set_level(outputs: &mut [Output], id: &str, level: f32, write: impl FnOnce(&Physical, u32) -> bool) -> bool {
    let Some(o) = outputs.iter_mut().find(|o| o.monitor.id == id) else { return false };
    let value = o.reading.min + ((o.reading.max - o.reading.min) as f32 * level).round() as u32;
    if write(&o.monitor.physical, value) {
        o.reading.level = level;
    } else {
        crate::log!("brightness: {} refused {value}", o.monitor.name);
    }
    true
}

/// Keep the last reading across missed replies only while the same target
/// is still attached. Never keep a disconnected screen or an old handle.
fn refresh(
    outputs: &mut Vec<Output>,
    monitors: Vec<Monitor>,
    retry: bool,
    mut read: impl FnMut(&Physical) -> Option<Reading>,
) -> bool {
    let mut next = Vec::new();
    let mut partial = false;
    for monitor in monitors {
        let old = outputs.iter().find(|o| o.monitor.id == monitor.id);
        let reading = if let Some(old) = old.filter(|o| retry && o.fresh) {
            Some(old.reading)
        } else {
            read(&monitor.physical)
        };
        partial |= reading.is_none();
        if let Some(r) = reading.or_else(|| old.map(|o| o.reading)) {
            next.push(Output { monitor, reading: r, fresh: reading.is_some() });
        }
    }
    *outputs = next;
    partial
}

/// A monitor can take seconds to wake. Retry just the missed reads with
/// new handles. A permanently non-DDC display must not cause idle polling.
fn delay(attempt: usize, report: bool) -> Option<Duration> {
    // The command-line report waits up to five seconds for one answer.
    if report && attempt >= 4 {
        return None;
    }
    [150, 300, 600, 1200, 2400, 4800].get(attempt).copied().map(Duration::from_millis)
}

fn follow(host: isize, message: u32, inbox: mpsc::Receiver<Command>, outbox: mpsc::Sender<Vec<Screen>>) {
    let mut outputs = Vec::new();
    let mut probe = 0u64;
    let mut attempt = 0;
    let mut deadline: Option<Instant> = None;
    let report = host == 0;
    loop {
        let first = if let Some(at) = deadline {
            match inbox.recv_timeout(at.saturating_duration_since(Instant::now())) {
                Ok(c) => Some(c),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
        } else {
            let Ok(command) = inbox.recv() else { return };
            Some(command)
        };
        let mut read = false;
        let mut levels: Vec<(String, f32)> = Vec::new();
        for c in first.into_iter().chain(inbox.try_iter()) {
            match c {
                Command::Read => read = true,
                Command::Set(id, v) => match levels.iter_mut().find(|(k, _)| *k == id) {
                    Some(l) => l.1 = v,
                    None => levels.push((id, v)),
                },
            }
        }
        let scan = read || deadline.is_some_and(|at| at <= Instant::now());
        let mut notify = false;
        if scan {
            if read {
                attempt = 0;
            }
            probe += 1;
            let (found, incomplete) = monitors(probe);
            let previous: Vec<_> = outputs.iter().map(Output::screen).collect();
            let partial = refresh(&mut outputs, found, !read, brightness) || incomplete;
            deadline = if partial { delay(attempt, report).map(|d| Instant::now() + d) } else { None };
            attempt += 1;
            notify = if report {
                deadline.is_none()
            } else {
                read || previous.into_iter().ne(outputs.iter().map(Output::screen))
            };
            if notify || deadline.is_none() {
                let levels: Vec<_> = outputs.iter().map(|o| (&o.monitor.name, o.reading.level)).collect();
                crate::log!("brightness: {levels:?}, attempt {attempt}, partial {partial}");
            }
        }
        // Resolve queued writes against the *new* set of physical handles.
        for (id, level) in levels {
            notify |= set_level(&mut outputs, &id, level, |physical, value| unsafe {
                SetMonitorBrightness(physical.0, value) != 0
            });
        }
        if notify {
            let _ = outbox.send(outputs.iter().map(Output::screen).collect());
            if !report {
                unsafe {
                    let _ = PostMessageW(Some(HWND(host as _)), message, WPARAM(0), LPARAM(0));
                }
            }
        }
    }
}

/// Physical monitors, primary first, even if DDC/CI isn't awake yet.
fn monitors(probe: u64) -> (Vec<Monitor>, bool) {
    struct Found {
        monitors: Vec<(HMONITOR, String, bool)>,
        incomplete: bool,
    }
    unsafe extern "system" fn each(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        let found = unsafe { &mut *(data.0 as *mut Found) };
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if unsafe { GetMonitorInfoW(monitor, &mut info.monitorInfo) }.as_bool() {
            let end = info.szDevice.iter().position(|&c| c == 0).unwrap_or(info.szDevice.len());
            let device = String::from_utf16_lossy(&info.szDevice[..end]);
            let primary = info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0;
            found.monitors.push((monitor, device, primary));
        } else {
            found.incomplete = true;
        }
        TRUE
    }
    let mut found = Found { monitors: Vec::new(), incomplete: false };
    unsafe {
        let ok = EnumDisplayMonitors(None, None, Some(each), LPARAM(&mut found as *mut Found as isize));
        found.incomplete |= !ok.as_bool() || found.monitors.is_empty();
    }
    found.monitors.sort_by_key(|(_, _, primary)| !primary);
    let targets = display_targets();
    found.incomplete |= targets.iter().any(|t| {
        !found.monitors.iter().any(|(_, device, _)| device.eq_ignore_ascii_case(&t.device))
    });
    let mut monitors = Vec::new();
    for (monitor, device, primary) in found.monitors {
        unsafe {
            let mut count = 0;
            if GetNumberOfPhysicalMonitorsFromHMONITOR(monitor, &mut count).is_err() || count == 0 {
                found.incomplete = true;
                continue;
            }
            let mut physical = vec![PHYSICAL_MONITOR::default(); count as usize];
            if GetPhysicalMonitorsFromHMONITOR(monitor, &mut physical).is_err() {
                found.incomplete = true;
                continue;
            }
            let target = single_target(&targets, &device, count);
            for p in physical {
                let physical = Physical(p.hPhysicalMonitor);
                if physical.0.is_invalid() {
                    found.incomplete = true;
                    continue;
                }
                let name = target.map(|t| t.name.clone())
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| device.trim_start_matches(r"\\.\").to_string());
                let id = target.map(|t| t.path.clone()).unwrap_or_else(|| format!("probe:{probe}:{}", monitors.len()));
                monitors.push(Monitor { id, name, primary, physical });
            }
        }
    }
    // Hot-plug can reassign DISPLAYn between the path query and opening
    // the physical handles. Never publish a mixed set of identities.
    if targets != display_targets() {
        return (Vec::new(), true);
    }
    (monitors, found.incomplete)
}

#[derive(PartialEq, Eq)]
struct Target {
    device: String,
    name: String,
    path: String,
}

/// One source driving multiple targets (clone mode) does not give a
/// reliable association between the physical handles and the paths.
fn single_target<'a>(targets: &'a [Target], device: &str, count: u32) -> Option<&'a Target> {
    let mut matches = targets.iter().filter(|t| t.device.eq_ignore_ascii_case(device));
    let t = matches.next()?;
    if count != 1 || matches.next().is_some() || t.path.is_empty() {
        return None;
    }
    (targets.iter().filter(|p| p.path == t.path).count() == 1).then_some(t)
}

/// Names and physical target paths by their GDI name ("\\.\DISPLAY1").
fn display_targets() -> Vec<Target> {
    let mut out = Vec::new();
    unsafe {
        let (mut np, mut nm) = (0u32, 0u32);
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm) != ERROR_SUCCESS {
            return out;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
        if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut np, paths.as_mut_ptr(), &mut nm, modes.as_mut_ptr(), None) != ERROR_SUCCESS {
            return out;
        }
        for p in paths.iter().take(np as usize) {
            let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
            source.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
            source.header.size = size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
            source.header.adapterId = p.sourceInfo.adapterId;
            source.header.id = p.sourceInfo.id;
            let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
            target.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
            target.header.size = size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32;
            target.header.adapterId = p.targetInfo.adapterId;
            target.header.id = p.targetInfo.id;
            if DisplayConfigGetDeviceInfo(&mut source.header) != 0 {
                continue;
            }
            let text = |w: &[u16]| {
                let end = w.iter().position(|&c| c == 0).unwrap_or(w.len());
                String::from_utf16_lossy(&w[..end])
            };
            // Count even an unidentifiable target sharing this source.
            let known = DisplayConfigGetDeviceInfo(&mut target.header) == 0;
            out.push(Target {
                device: text(&source.viewGdiDeviceName),
                name: if known { text(&target.monitorFriendlyDeviceName) } else { String::new() },
                path: if known { text(&target.monitorDevicePath).to_ascii_lowercase() } else { String::new() },
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // No monitor handles or DDC calls in these tests, including on drop.
    fn pair() -> Vec<Monitor> {
        ["one", "two"].into_iter().map(|id| Monitor {
            id: id.into(),
            name: "Same model".into(),
            primary: id == "one",
            physical: Physical(HANDLE::default()),
        }).collect()
    }

    fn reading(level: f32) -> Option<Reading> {
        Some(Reading { min: 20, max: 100, level })
    }

    #[test]
    fn only_the_missing_screen_is_retried_and_primary_returns_first() {
        let mut outputs = Vec::new();
        let mut replies = [None, reading(0.7)].into_iter();
        assert!(refresh(&mut outputs, pair(), false, |_| replies.next().unwrap()));
        assert_eq!(outputs.len(), 1);
        assert_eq!(outputs[0].monitor.id, "two");
        let mut replies = [reading(0.2)].into_iter();
        assert!(!refresh(&mut outputs, pair(), true, |_| replies.next().unwrap()));
        assert!(outputs[0].screen().primary);
        assert_eq!(outputs[0].reading.level, 0.2);
        assert_eq!(outputs[1].reading.level, 0.7);
    }

    #[test]
    fn reopening_refreshes_both_and_a_transient_miss_keeps_the_last_reading() {
        let mut outputs = Vec::new();
        assert!(!refresh(&mut outputs, pair(), false, |_| reading(0.6)));
        let mut replies = [reading(0.8), None].into_iter();
        assert!(refresh(&mut outputs, pair(), false, |_| replies.next().unwrap()));
        assert_eq!(outputs[0].reading.level, 0.8);
        assert_eq!(outputs[1].reading.level, 0.6);
        assert!(!outputs[1].fresh);
        assert!(!refresh(&mut outputs, pair(), true, |_| reading(0.3)));
        assert_eq!(outputs[0].reading.level, 0.8);
        assert_eq!(outputs[1].reading.level, 0.3);
    }

    #[test]
    fn a_drag_follows_the_target_after_reordering_and_stops_on_disconnect() {
        let mut outputs = Vec::new();
        refresh(&mut outputs, pair(), false, |_| reading(0.6));
        let dragged = outputs[1].screen();
        let mut reversed = pair();
        reversed.reverse();
        refresh(&mut outputs, reversed, false, |_| reading(0.6));
        assert!(set_level(&mut outputs, &dragged.id, 0.25, |_, value| value == 40));
        assert_eq!(outputs[0].reading.level, 0.25);
        assert_eq!(outputs[1].reading.level, 0.6);
        let mut replaced = pair();
        replaced[1].id = "three".into();
        assert!(refresh(&mut outputs, replaced, false, |_| None));
        assert_eq!(outputs.len(), 1);
        set_level(&mut outputs, &dragged.id, 0.5, |_, _| panic!("stale write"));
    }

    #[test]
    fn clones_and_unknown_or_duplicated_paths_never_reuse_an_identity() {
        let target = |device: &str, path: &str| Target { device: device.into(), name: "Same model".into(), path: path.into() };
        let targets = [target("a", "1"), target("b", "2")];
        assert_eq!(single_target(&targets, "B", 1).unwrap().path, "2");
        assert!(single_target(&targets, "a", 2).is_none());
        assert!(single_target(&[target("a", "1"), target("a", "2")], "a", 1).is_none());
        assert!(single_target(&[target("a", "1"), target("b", "1")], "a", 1).is_none());
        assert!(single_target(&[target("a", "")], "a", 1).is_none());
    }

    #[test]
    fn an_unsupported_display_gets_a_bounded_retry_window() {
        let waits = |report| (0..20).map_while(|i| delay(i, report)).collect::<Vec<_>>();
        let normal = waits(false);
        assert_eq!(normal.len(), 6);
        assert!(normal.windows(2).all(|p| p[0] < p[1]));
        assert!(waits(true).iter().sum::<Duration>() < Duration::from_secs(3));
    }
}
