//! The sound output and what is playing, for the Control Center.
//!
//! - `Output`: the default output's volume and mute (Core Audio). Windows
//!   calls back on a thread of its own when they change, or when the
//!   default output changes; the callbacks only post a message to
//!   Taskless's thread. Changes Taskless makes carry `ECHO`, so they do not
//!   come back while a slider is dragged.
//! - `Media`: the media session Windows reports (the app playing, its
//!   title, artist, cover and state; the System Media Transport Controls).
//!   A thread of its own asks for it, follows its events and sends each
//!   new state to Taskless's thread, which also sends it the buttons.

use std::sync::mpsc;
use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::Media::Audio::Endpoints::*;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::*;

/// The event context of Taskless's own volume changes.
pub const ECHO: GUID = GUID::from_u128(0x5a1c_7e55_0c0d_4c11_9a7e_7a5c_1e55_0001);

/// `wParam` of the output's message: its volume or mute changed, or the
/// default output did.
pub const OUTPUT_LEVEL: usize = 0;
pub const OUTPUT_DEVICE: usize = 1;

fn post(host: isize, message: u32, wp: usize) {
    unsafe {
        let _ = PostMessageW(Some(HWND(host as _)), message, WPARAM(wp), LPARAM(0));
    }
}

#[implement(IAudioEndpointVolumeCallback)]
struct LevelCallback {
    host: isize,
    message: u32,
}

impl IAudioEndpointVolumeCallback_Impl for LevelCallback_Impl {
    fn OnNotify(&self, data: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        if unsafe { data.as_ref() }.is_some_and(|d| d.guidEventContext != ECHO) {
            post(self.host, self.message, OUTPUT_LEVEL);
        }
        Ok(())
    }
}

#[implement(IMMNotificationClient)]
struct DeviceCallback {
    host: isize,
    message: u32,
}

impl IMMNotificationClient_Impl for DeviceCallback_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> Result<()> {
        Ok(())
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, role: ERole, _: &PCWSTR) -> Result<()> {
        if flow == eRender && role == eConsole {
            post(self.host, self.message, OUTPUT_DEVICE);
        }
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}

/// The default sound output. Needs COM on the calling thread.
pub struct Output {
    pub name: String,
    volume: IAudioEndpointVolume,
    /// What it plays now, for the Control Center's meter.
    meter: Option<IAudioMeterInformation>,
    level_callback: IAudioEndpointVolumeCallback,
    enumerator: IMMDeviceEnumerator,
    device_callback: IMMNotificationClient,
}

impl Output {
    /// The default output, its changes posted to `host` as `message`
    /// (`wParam`: `OUTPUT_LEVEL` or `OUTPUT_DEVICE`). None without one.
    pub fn open(host: HWND, message: u32) -> Option<Self> {
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
            let device_callback: IMMNotificationClient = DeviceCallback {
                host: host.0 as isize,
                message,
            }
            .into();
            let _ = enumerator.RegisterEndpointNotificationCallback(&device_callback);
            let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
            // PKEY_Device_FriendlyName.
            let key = PROPERTYKEY {
                fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
                pid: 14,
            };
            let name = device
                .OpenPropertyStore(STGM_READ)
                .and_then(|store| store.GetValue(&key))
                .map(|v| v.to_string())
                .unwrap_or_default();
            let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None).ok()?;
            let meter: Option<IAudioMeterInformation> = device.Activate(CLSCTX_ALL, None).ok();
            let level_callback: IAudioEndpointVolumeCallback = LevelCallback {
                host: host.0 as isize,
                message,
            }
            .into();
            volume.RegisterControlChangeNotify(&level_callback).ok()?;
            Some(Self {
                name,
                volume,
                meter,
                level_callback,
                enumerator,
                device_callback,
            })
        }
    }

    /// How loud it plays now (0 to 1, the peak of the last moment).
    pub fn peak(&self) -> f32 {
        self.meter.as_ref().and_then(|m| unsafe { m.GetPeakValue() }.ok()).unwrap_or(0.0)
    }

    /// The volume (0 to 1) and whether it is muted.
    pub fn level(&self) -> (f32, bool) {
        unsafe {
            (
                self.volume.GetMasterVolumeLevelScalar().unwrap_or(0.0),
                self.volume.GetMute().map(|m| m.as_bool()).unwrap_or(false),
            )
        }
    }

    pub fn set_level(&self, v: f32) {
        unsafe {
            let _ = self.volume.SetMasterVolumeLevelScalar(v.clamp(0.0, 1.0), &ECHO);
        }
    }

    pub fn set_muted(&self, muted: bool) {
        unsafe {
            let _ = self.volume.SetMute(muted, &ECHO);
        }
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        unsafe {
            let _ = self.volume.UnregisterControlChangeNotify(&self.level_callback);
            let _ = self
                .enumerator
                .UnregisterEndpointNotificationCallback(&self.device_callback);
        }
    }
}

/// The bar's sound glyph (Segoe Fluent Icons) for a volume and mute.
pub fn glyph(level: f32, muted: bool) -> char {
    if muted {
        '\u{E74F}'
    } else if level <= 0.001 {
        '\u{E992}'
    } else if level < 0.34 {
        '\u{E993}'
    } else if level < 0.67 {
        '\u{E994}'
    } else {
        '\u{E995}'
    }
}

/// What is playing, as the Control Center shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct NowPlaying {
    pub title: String,
    pub artist: String,
    /// Display name of the app providing the media session.
    pub source: String,
    /// Windows app ID or executable name for the source.
    pub source_id: String,
    pub playing: bool,
    /// Where it is (ms) at `at`, and how long it lasts (ms; 0: unknown).
    pub position: i64,
    pub duration: i64,
    pub at: std::time::Instant,
    /// The cover's mean color (for the card's tint).
    pub tint: Option<(u8, u8, u8)>,
    pub can_previous: bool,
    pub can_next: bool,
    /// The cover, `side` pixels square, premultiplied BGRA.
    pub cover: Option<(u32, Vec<u8>)>,
}

/// A button of the media row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Previous,
    PlayPause,
    Next,
}

enum Command {
    Refresh,
    Press(Button),
    /// Go to this point (ms).
    Seek(i64),
}

impl NowPlaying {
    /// Where it is now (ms): it moves on while playing.
    pub fn position_now(&self) -> i64 {
        let moved = if self.playing { self.at.elapsed().as_millis() as i64 } else { 0 };
        let p = self.position + moved;
        if self.duration > 0 { p.clamp(0, self.duration) } else { p.max(0) }
    }
}

/// "m:ss" (or "h:mm:ss") for `ms`.
pub fn clock(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// Derive a display name from an executable path or an app ID.
/// Both `music.exe` and `ExampleMusic_abc!Music` yield `Music`.
pub fn source_name(aumid: &str) -> String {
    let base = aumid.rsplit('!').next().unwrap_or(aumid);
    let base = base.rsplit('\\').next().unwrap_or(base);
    let base = base.strip_suffix(".exe").or_else(|| base.strip_suffix(".EXE")).unwrap_or(base);
    let mut c = base.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// The media session's thread: send it the buttons, take its states.
pub struct Media {
    commands: mpsc::Sender<Command>,
    states: mpsc::Receiver<Option<NowPlaying>>,
}

/// The cover's side in pixels (drawn at 48 DIPs, up to 2x).
const COVER: u32 = 96;

impl Media {
    /// Starts the thread; each new state is posted to `host` as `message`.
    pub fn start(host: HWND, message: u32) -> Self {
        let (commands, inbox) = mpsc::channel::<Command>();
        let (outbox, states) = mpsc::channel::<Option<NowPlaying>>();
        let host = host.0 as isize;
        let again = commands.clone();
        let spawned = std::thread::Builder::new()
            .name("media session".into())
            .spawn(move || {
                unsafe {
                    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                }
                if let Err(e) = follow(host, message, inbox, again, outbox) {
                    crate::log!("media: {e}");
                }
            });
        if let Err(e) = spawned {
            crate::log!("media: no thread ({e})");
        }
        Self { commands, states }
    }

    /// The latest state sent, if any came since the last call.
    pub fn latest(&self) -> Option<Option<NowPlaying>> {
        self.states.try_iter().last()
    }

    pub fn press(&self, button: Button) {
        let _ = self.commands.send(Command::Press(button));
    }

    /// Goes to `ms` in what is playing.
    pub fn seek(&self, ms: i64) {
        let _ = self.commands.send(Command::Seek(ms));
    }
}

fn follow(
    host: isize,
    message: u32,
    inbox: mpsc::Receiver<Command>,
    again: mpsc::Sender<Command>,
    outbox: mpsc::Sender<Option<NowPlaying>>,
) -> Result<()> {
    let manager = Manager::RequestAsync()?.get()?;
    let tx = again.clone();
    manager.CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
        let _ = tx.send(Command::Refresh);
        Ok(())
    }))?;
    let tx = again.clone();
    manager.SessionsChanged(&TypedEventHandler::new(move |_, _| {
        let _ = tx.send(Command::Refresh);
        Ok(())
    }))?;
    // The session followed and its event tokens.
    let mut followed: Option<(Session, i64, i64, i64)> = None;
    let mut last: Option<Option<NowPlaying>> = None;
    let _ = again.send(Command::Refresh);
    while let Ok(command) = inbox.recv() {
        // Coalesce before taking the snapshot. A session closing while we
        // attach its handlers must still wake the worker to clear the card.
        if matches!(command, Command::Refresh) {
            while let Ok(c) = inbox.try_recv() {
                if !matches!(c, Command::Refresh) {
                    let _ = again.send(c);
                    break;
                }
            }
        }
        let current = manager.GetCurrentSession().ok();
        match command {
            Command::Seek(ms) => {
                if let Some(s) = &current {
                    let _ = s.TryChangePlaybackPositionAsync(ms * 10_000);
                }
            }
            Command::Press(button) => {
                if let Some(s) = &current {
                    let _ = match button {
                        Button::Previous => s.TrySkipPreviousAsync(),
                        Button::PlayPause => s.TryTogglePlayPauseAsync(),
                        Button::Next => s.TrySkipNextAsync(),
                    };
                }
            }
            Command::Refresh => {
                // Follow the current session's own events.
                let same = match (&followed, &current) {
                    (Some((a, _, _, _)), Some(b)) => a == b,
                    (None, None) => true,
                    _ => false,
                };
                if !same {
                    if let Some((s, a, b, t)) = followed.take() {
                        let _ = s.RemoveMediaPropertiesChanged(a);
                        let _ = s.RemovePlaybackInfoChanged(b);
                        let _ = s.RemoveTimelinePropertiesChanged(t);
                    }
                    if let Some(s) = &current {
                        let (t1, t2, t3) = (again.clone(), again.clone(), again.clone());
                        let a = s.MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
                            let _ = t1.send(Command::Refresh);
                            Ok(())
                        }))?;
                        let b = s.PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
                            let _ = t2.send(Command::Refresh);
                            Ok(())
                        }))?;
                        // A seek, or the app telling where it is.
                        let t = s.TimelinePropertiesChanged(&TypedEventHandler::new(move |_, _| {
                            let _ = t3.send(Command::Refresh);
                            Ok(())
                        }))?;
                        followed = Some((s.clone(), a, b, t));
                    }
                }
                let state = current.as_ref().and_then(|s| read(s).ok());
                if last.as_ref() != Some(&state) {
                    last = Some(state.clone());
                    let _ = outbox.send(state);
                    post(host, message, 0);
                }
            }
        }
    }
    Ok(())
}

fn read(s: &Session) -> Result<NowPlaying> {
    let info = s.GetPlaybackInfo()?;
    let controls = info.Controls()?;
    let props = s.TryGetMediaPropertiesAsync()?.get()?;
    let cover = props.Thumbnail().ok().and_then(|t| cover(&t).ok());
    let playing = info.PlaybackStatus()? == Status::Playing;
    // Where it is: the position the app last told, moved on since then
    // while playing.
    let (mut position, mut duration) = (0i64, 0i64);
    if let Ok(t) = s.GetTimelineProperties() {
        let ms = |span: windows::Foundation::TimeSpan| span.Duration / 10_000;
        let start = t.StartTime().map(ms).unwrap_or(0);
        duration = t.EndTime().map(ms).unwrap_or(0) - start;
        position = t.Position().map(ms).unwrap_or(0) - start;
        if playing && let Ok(updated) = t.LastUpdatedTime() {
            let now = unsafe { windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime() };
            let now = ((now.dwHighDateTime as i64) << 32) | now.dwLowDateTime as i64;
            let since = (now - updated.UniversalTime) / 10_000;
            if (0..6 * 3600 * 1000).contains(&since) {
                position += since;
            }
        }
        if duration > 0 {
            position = position.clamp(0, duration);
        }
    }
    let tint = cover.as_ref().map(|(_, px)| mean_color(px));
    Ok(NowPlaying {
        title: props.Title().map(|h| h.to_string()).unwrap_or_default(),
        artist: props.Artist().map(|h| h.to_string()).unwrap_or_default(),
        source: s.SourceAppUserModelId().map(|h| source_name(&h.to_string())).unwrap_or_default(),
        source_id: s.SourceAppUserModelId().map(|h| h.to_string()).unwrap_or_default(),
        playing,
        position,
        duration: duration.max(0),
        at: std::time::Instant::now(),
        tint,
        can_previous: controls.IsPreviousEnabled().unwrap_or(true),
        can_next: controls.IsNextEnabled().unwrap_or(true),
        cover,
    })
}

/// The mean color of premultiplied BGRA pixels (the opaque ones).
fn mean_color(px: &[u8]) -> (u8, u8, u8) {
    let (mut r, mut g, mut b, mut n) = (0u64, 0u64, 0u64, 0u64);
    for p in px.as_chunks::<4>().0 {
        if p[3] > 200 {
            b += p[0] as u64;
            g += p[1] as u64;
            r += p[2] as u64;
            n += 1;
        }
    }
    if n == 0 {
        return (40, 40, 48);
    }
    ((r / n) as u8, (g / n) as u8, (b / n) as u8)
}

/// The cover, cropped square in the middle and scaled to `COVER` pixels.
fn cover(reference: &windows::Storage::Streams::IRandomAccessStreamReference) -> Result<(u32, Vec<u8>)> {
    unsafe {
        let stream = reference.OpenReadAsync()?.get()?;
        let stream: IStream = windows::Win32::System::WinRT::CreateStreamOverRandomAccessStream(&stream)?;
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let decoder = factory.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
        let frame = decoder.GetFrame(0)?;
        let (mut w, mut h) = (0u32, 0u32);
        frame.GetSize(&mut w, &mut h)?;
        let side = w.min(h).max(1);
        let clipper = factory.CreateBitmapClipper()?;
        let crop = WICRect {
            X: ((w - side) / 2) as i32,
            Y: ((h - side) / 2) as i32,
            Width: side as i32,
            Height: side as i32,
        };
        clipper.Initialize(&frame, &crop)?;
        let scaler = factory.CreateBitmapScaler()?;
        scaler.Initialize(&clipper, COVER, COVER, WICBitmapInterpolationModeFant)?;
        let converter = factory.CreateFormatConverter()?;
        converter.Initialize(
            &scaler,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        let mut pixels = vec![0u8; (COVER * COVER * 4) as usize];
        converter.CopyPixels(std::ptr::null(), COVER * 4, &mut pixels)?;
        Ok((COVER, pixels))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clocks_and_names() {
        assert_eq!(clock(0), "0:00");
        assert_eq!(clock(83_400), "1:23");
        assert_eq!(clock(3_725_000), "1:02:05");
        assert_eq!(source_name("player.exe"), "Player");
        assert_eq!(source_name("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"), "Spotify");
        assert_eq!(source_name("C:\\Apps\\vlc.exe"), "Vlc");
    }

    #[test]
    fn mean_color_skips_clear_pixels() {
        assert_eq!(mean_color(&[10, 20, 30, 255, 0, 0, 0, 0]), (30, 20, 10));
        assert_eq!(mean_color(&[0, 0, 0, 0]), (40, 40, 48));
    }

    #[test]
    fn glyph_follows_level_and_mute() {
        assert_eq!(glyph(0.5, true), '\u{E74F}');
        assert_eq!(glyph(0.0, false), '\u{E992}');
        assert_eq!(glyph(0.2, false), '\u{E993}');
        assert_eq!(glyph(0.5, false), '\u{E994}');
        assert_eq!(glyph(0.9, false), '\u{E995}');
    }
}
