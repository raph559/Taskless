//! Audio outputs and per-app volume controls for Control Center.
//!
//! - `outputs` lists the active outputs; `set_default_output` makes one
//!   Windows's default for every role, through `IPolicyConfig`, the
//!   undocumented interface Windows's own sound settings use (as do
//!   EarTrumpet and SoundSwitch): there is no public one.
//! - `Mixer` follows the audio sessions on the default output, grouped by
//!   app, with their volume and mute. Windows calls back on threads of its
//!   own when a session comes, goes or changes; the callbacks only post a
//!   message to Taskless's thread. Taskless's own changes carry
//!   `media::ECHO` and do not come back.

// IPolicyConfig's methods keep Windows's names.
#![allow(non_snake_case)]

use super::media::ECHO;
use windows::Win32::Foundation::*;
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::System::Com::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::*;

/// `wParam` of the mixer's message: an app's volume changed elsewhere, or
/// sessions came or went.
pub const MIXER_LEVEL: usize = 0;
pub const MIXER_SESSIONS: usize = 1;

/// What an output is, for its icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceKind {
    Headphones,
    Speakers,
    Display,
    Other,
}

/// An active sound output.
#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub kind: DeviceKind,
    pub default: bool,
}

/// PKEY_Device_FriendlyName.
const FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 14,
};

/// A device's kind from its form factor (`EndpointFormFactor`).
pub fn kind_of(form_factor: u32) -> DeviceKind {
    match form_factor {
        3 | 5 | 6 => DeviceKind::Headphones,
        1 => DeviceKind::Speakers,
        9 => DeviceKind::Display,
        _ => DeviceKind::Other,
    }
}

unsafe fn take(p: PWSTR) -> String {
    unsafe {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as _));
        s
    }
}

/// The active outputs, the default one marked. Needs COM.
pub fn outputs() -> Vec<Device> {
    unsafe {
        let Ok(e): Result<IMMDeviceEnumerator> = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) else {
            return Vec::new();
        };
        let default = e
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .and_then(|d| d.GetId())
            .map(|p| take(p))
            .unwrap_or_default();
        let Ok(all) = e.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) else {
            return Vec::new();
        };
        let n = all.GetCount().unwrap_or(0);
        let mut out: Vec<Device> = (0..n)
            .filter_map(|i| {
                let d = all.Item(i).ok()?;
                let id = take(d.GetId().ok()?);
                let store = d.OpenPropertyStore(STGM_READ).ok()?;
                let name = store.GetValue(&FRIENDLY_NAME).map(|v| v.to_string()).unwrap_or_default();
                let form = store
                    .GetValue(&PKEY_AudioEndpoint_FormFactor)
                    .ok()
                    .and_then(|v| u32::try_from(&v).ok())
                    .unwrap_or(10);
                Some(Device {
                    default: id == default,
                    id,
                    name,
                    kind: kind_of(form),
                })
            })
            .collect();
        out.sort_by_key(|d| d.name.to_lowercase());
        out
    }
}

// The names are Windows's (its vtable's order is what counts).
#[interface("f8679f50-850a-41cf-9c72-430f290290c8")]
unsafe trait IPolicyConfig: IUnknown {
    fn GetMixFormat(&self, device: PCWSTR, format: *mut *mut core::ffi::c_void) -> HRESULT;
    fn GetDeviceFormat(&self, device: PCWSTR, default: i32, format: *mut *mut core::ffi::c_void) -> HRESULT;
    fn ResetDeviceFormat(&self, device: PCWSTR) -> HRESULT;
    fn SetDeviceFormat(&self, device: PCWSTR, endpoint: *mut core::ffi::c_void, mix: *mut core::ffi::c_void) -> HRESULT;
    fn GetProcessingPeriod(&self, device: PCWSTR, default: i32, period: *mut i64, minimum: *mut i64) -> HRESULT;
    fn SetProcessingPeriod(&self, device: PCWSTR, period: *mut i64) -> HRESULT;
    fn GetShareMode(&self, device: PCWSTR, mode: *mut core::ffi::c_void) -> HRESULT;
    fn SetShareMode(&self, device: PCWSTR, mode: *mut core::ffi::c_void) -> HRESULT;
    fn GetPropertyValue(&self, device: PCWSTR, key: *const PROPERTYKEY, value: *mut core::ffi::c_void) -> HRESULT;
    fn SetPropertyValue(&self, device: PCWSTR, key: *const PROPERTYKEY, value: *mut core::ffi::c_void) -> HRESULT;
    fn SetDefaultEndpoint(&self, device: PCWSTR, role: ERole) -> HRESULT;
    fn SetEndpointVisibility(&self, device: PCWSTR, visible: i32) -> HRESULT;
}

/// CPolicyConfigClient.
const POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

/// Makes `id` the default output for every role (what the sound settings
/// do). False if Windows refused.
pub fn set_default_output(id: &str) -> bool {
    unsafe {
        let Ok(policy): Result<IPolicyConfig> = CoCreateInstance(&POLICY_CONFIG, None, CLSCTX_ALL) else {
            crate::log!("sound: no policy config");
            return false;
        };
        let wide = HSTRING::from(id);
        [eConsole, eMultimedia, eCommunications]
            .into_iter()
            .all(|role| policy.SetDefaultEndpoint(PCWSTR(wide.as_ptr()), role).is_ok())
    }
}

fn post(host: isize, message: u32, wp: usize) {
    unsafe {
        let _ = PostMessageW(Some(HWND(host as _)), message, WPARAM(wp), LPARAM(0));
    }
}

#[implement(IAudioSessionEvents)]
struct SessionEvents {
    host: isize,
    message: u32,
}

impl IAudioSessionEvents_Impl for SessionEvents_Impl {
    fn OnDisplayNameChanged(&self, _: &PCWSTR, _: *const GUID) -> Result<()> {
        Ok(())
    }
    fn OnIconPathChanged(&self, _: &PCWSTR, _: *const GUID) -> Result<()> {
        Ok(())
    }
    fn OnSimpleVolumeChanged(&self, _: f32, _: BOOL, context: *const GUID) -> Result<()> {
        if unsafe { context.as_ref() } != Some(&ECHO) {
            post(self.host, self.message, MIXER_LEVEL);
        }
        Ok(())
    }
    fn OnChannelVolumeChanged(&self, _: u32, _: *const f32, _: u32, _: *const GUID) -> Result<()> {
        Ok(())
    }
    fn OnGroupingParamChanged(&self, _: *const GUID, _: *const GUID) -> Result<()> {
        Ok(())
    }
    fn OnStateChanged(&self, _: AudioSessionState) -> Result<()> {
        post(self.host, self.message, MIXER_SESSIONS);
        Ok(())
    }
    fn OnSessionDisconnected(&self, _: AudioSessionDisconnectReason) -> Result<()> {
        post(self.host, self.message, MIXER_SESSIONS);
        Ok(())
    }
}

#[implement(IAudioSessionNotification)]
struct NewSessions {
    host: isize,
    message: u32,
}

impl IAudioSessionNotification_Impl for NewSessions_Impl {
    fn OnSessionCreated(&self, _: Ref<'_, IAudioSessionControl>) -> Result<()> {
        post(self.host, self.message, MIXER_SESSIONS);
        Ok(())
    }
}

/// An app's sound: its sessions together.
#[derive(Clone, Debug, PartialEq)]
pub struct AppVolume {
    /// The app's program (lower case), or "" for the system sounds.
    pub key: String,
    pub exe: String,
    pub name: String,
    pub level: f32,
    pub muted: bool,
    /// Something is playing now.
    pub active: bool,
}

struct Session {
    control: IAudioSessionControl2,
    volume: ISimpleAudioVolume,
    /// What it plays now.
    meter: Option<IAudioMeterInformation>,
    events: IAudioSessionEvents,
    key: String,
    exe: String,
    /// The app's name (read once: it is in the program's file).
    name: String,
    /// The program of the process that started it, when the process has
    /// no window of its own (a helper, not an app it launched).
    parent: Option<String>,
}

/// The audio sessions on the default output. Needs COM on the calling
/// thread; made when the sound card opens, dropped when it closes.
pub struct Mixer {
    manager: IAudioSessionManager2,
    sessions: Vec<Session>,
    host: isize,
    message: u32,
    /// Ends the thread that hears new sessions.
    stop: Option<std::sync::mpsc::Sender<()>>,
}

impl Mixer {
    pub fn open(host: HWND, message: u32) -> Option<Self> {
        unsafe {
            let e: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
            let device = e.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
            let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None).ok()?;
            let mut mixer = Self {
                manager,
                sessions: Vec::new(),
                host: host.0 as isize,
                message,
                stop: None,
            };
            mixer.refresh();
            mixer.stop = hear_new_sessions(host.0 as isize, message);
            Some(mixer)
        }
    }

    /// Lists the sessions again (some came or went).
    pub fn refresh(&mut self) {
        self.forget();
        let Ok(list) = (unsafe { self.manager.GetSessionEnumerator() }) else {
            return;
        };
        let n = unsafe { list.GetCount() }.unwrap_or(0);
        for i in 0..n {
            let Ok(control) = (unsafe { list.GetSession(i) }) else {
                continue;
            };
            if unsafe { control.GetState() }.is_ok_and(|s| s == AudioSessionStateExpired) {
                continue;
            }
            let (Ok(control), Ok(volume)) = (control.cast::<IAudioSessionControl2>(), control.cast::<ISimpleAudioVolume>())
            else {
                continue;
            };
            let system = unsafe { control.IsSystemSoundsSession() } == S_OK;
            let pid = unsafe { control.GetProcessId() }.unwrap_or(0);
            let exe = if system {
                String::new()
            } else {
                match crate::shell::apps::process_path(pid) {
                    Some(p) => p,
                    None => continue,
                }
            };
            // A helper (no window of its own) may belong to the app that
            // started it; an app launched from another (a game from
            // Steam) keeps its own row.
            let parent = (!system && !has_window(pid))
                .then(|| crate::shell::apps::parent_process_path(pid))
                .flatten();
            let name = if system { String::new() } else { crate::shell::apps::program_name(&exe) };
            let events: IAudioSessionEvents = SessionEvents {
                host: self.host,
                message: self.message,
            }
            .into();
            let _ = unsafe { control.RegisterAudioSessionNotification(&events) };
            let meter = control.cast::<IAudioMeterInformation>().ok();
            self.sessions.push(Session {
                meter,
                key: exe.to_lowercase(),
                exe,
                name,
                parent,
                control,
                volume,
                events,
            });
        }
        // Group a helper's audio session with its parent app when the
        // parent also has an audio session.
        let programs: Vec<(String, String, String)> =
            self.sessions.iter().map(|s| (s.key.clone(), s.exe.clone(), s.name.clone())).collect();
        for s in &mut self.sessions {
            if let Some(parent) = s.parent.as_ref().map(|p| p.to_lowercase())
                && parent != s.key
                && let Some((key, exe, name)) = programs.iter().find(|(k, _, _)| *k == parent)
            {
                s.key = key.clone();
                s.exe = exe.clone();
                s.name = name.clone();
            }
        }
    }

    fn forget(&mut self) {
        for s in self.sessions.drain(..) {
            let _ = unsafe { s.control.UnregisterAudioSessionNotification(&s.events) };
        }
    }

    /// The apps with sound, in the order their sessions came; `system`
    /// names the system sounds.
    pub fn apps(&self, system: &str) -> Vec<AppVolume> {
        let mut apps: Vec<AppVolume> = Vec::new();
        for s in &self.sessions {
            let level = unsafe { s.volume.GetMasterVolume() }.unwrap_or(1.0);
            let muted = unsafe { s.volume.GetMute() }.map(|m| m.as_bool()).unwrap_or(false);
            let active = unsafe { s.control.GetState() }.is_ok_and(|st| st == AudioSessionStateActive);
            match apps.iter_mut().find(|a| a.key == s.key) {
                Some(a) => {
                    a.level = a.level.max(level);
                    a.muted &= muted;
                    a.active |= active;
                }
                None => apps.push(AppVolume {
                    key: s.key.clone(),
                    exe: s.exe.clone(),
                    name: if s.exe.is_empty() { system.to_string() } else { s.name.clone() },
                    level,
                    muted,
                    active,
                }),
            }
        }
        apps
    }

    /// The loudest session level per app key, from 0 to 1, for the
    /// Control Center meters.
    pub fn peaks(&self) -> Vec<(String, f32)> {
        let mut out: Vec<(String, f32)> = Vec::new();
        for s in &self.sessions {
            let p = s.meter.as_ref().and_then(|m| unsafe { m.GetPeakValue() }.ok()).unwrap_or(0.0);
            match out.iter_mut().find(|(k, _)| *k == s.key) {
                Some(e) => e.1 = e.1.max(p),
                None => out.push((s.key.clone(), p)),
            }
        }
        out
    }

    /// Sets an app's volume (all its sessions).
    pub fn set_level(&self, key: &str, level: f32) {
        for s in self.sessions.iter().filter(|s| s.key == key) {
            let _ = unsafe { s.volume.SetMasterVolume(level.clamp(0.0, 1.0), &ECHO) };
        }
    }

    pub fn set_muted(&self, key: &str, muted: bool) {
        for s in self.sessions.iter().filter(|s| s.key == key) {
            let _ = unsafe { s.volume.SetMute(muted, &ECHO) };
        }
    }
}

impl Drop for Mixer {
    fn drop(&mut self) {
        self.forget();
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

/// Whether a process shows a window of its own.
fn has_window(pid: u32) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, IsWindowVisible};
    struct Look {
        pid: u32,
        found: bool,
    }
    unsafe extern "system" fn each(hwnd: HWND, data: LPARAM) -> BOOL {
        let look = unsafe { &mut *(data.0 as *mut Look) };
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if pid == look.pid && unsafe { IsWindowVisible(hwnd) }.as_bool() {
            look.found = true;
            return FALSE;
        }
        TRUE
    }
    let mut look = Look { pid, found: false };
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut look as *mut Look as isize));
    }
    look.found
}

/// New sessions are told only to a listener registered from a
/// multithreaded apartment (Windows's rule for
/// `RegisterSessionNotification`): a thread of its own registers one on
/// the default output and waits; dropping the sender ends it.
fn hear_new_sessions(host: isize, message: u32) -> Option<std::sync::mpsc::Sender<()>> {
    let (stop, wait) = std::sync::mpsc::channel::<()>();
    std::thread::Builder::new()
        .name("audio sessions".into())
        .spawn(move || unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let manager = (|| -> Result<IAudioSessionManager2> {
                let e: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
                e.GetDefaultAudioEndpoint(eRender, eConsole)?.Activate(CLSCTX_ALL, None)
            })();
            let Ok(manager) = manager else {
                return;
            };
            // The sessions are listed once before new ones are told.
            let _ = manager.GetSessionEnumerator();
            let listener: IAudioSessionNotification = NewSessions { host, message }.into();
            if manager.RegisterSessionNotification(&listener).is_err() {
                return;
            }
            let _ = wait.recv();
            let _ = manager.UnregisterSessionNotification(&listener);
        })
        .ok()?;
    Some(stop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn form_factors_give_kinds() {
        assert_eq!(kind_of(3), DeviceKind::Headphones);
        assert_eq!(kind_of(5), DeviceKind::Headphones);
        assert_eq!(kind_of(1), DeviceKind::Speakers);
        assert_eq!(kind_of(9), DeviceKind::Display);
        assert_eq!(kind_of(10), DeviceKind::Other);
    }
}
