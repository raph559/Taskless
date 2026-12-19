//! Reads, without changing anything, what the Control Center will show:
//! the default output's volume and mute, its name, and the media session
//! Windows reports (title, artist, playing or not), then listens 10 s for
//! changes to both and prints them.
//!
//! `cargo run --example media_probe`

use std::sync::mpsc;
use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
};
use windows::Win32::Media::Audio::Endpoints::*;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::core::*;

#[implement(IAudioEndpointVolumeCallback)]
struct VolumeEcho(mpsc::Sender<String>);

impl IAudioEndpointVolumeCallback_Impl for VolumeEcho_Impl {
    fn OnNotify(&self, data: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        if let Some(d) = unsafe { data.as_ref() } {
            let _ = self.0.send(format!(
                "volume event: {:.0} %, muted {}",
                d.fMasterVolume * 100.0,
                d.bMuted.as_bool()
            ));
        }
        Ok(())
    }
}

fn describe(s: &Session) -> String {
    let app = s.SourceAppUserModelId().map(|h| h.to_string()).unwrap_or_default();
    let status = s
        .GetPlaybackInfo()
        .and_then(|p| p.PlaybackStatus())
        .map(|st| format!("{st:?}"))
        .unwrap_or_default();
    let props = s.TryGetMediaPropertiesAsync().and_then(|op| op.get());
    let (title, artist, thumb) = match props {
        Ok(p) => (
            p.Title().map(|h| h.to_string()).unwrap_or_default(),
            p.Artist().map(|h| h.to_string()).unwrap_or_default(),
            p.Thumbnail().is_ok(),
        ),
        Err(e) => (format!("(no properties: {e})"), String::new(), false),
    };
    format!("{app}: \"{title}\" by \"{artist}\", {status}, thumbnail {thumb}")
}

fn main() -> Result<()> {
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
    let (tx, rx) = mpsc::channel::<String>();

    let enumerator: IMMDeviceEnumerator = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
    let device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole)? };
    // PKEY_Device_FriendlyName ({a45c254e-df1c-4efd-8020-67d146a850e0}, 14).
    let key = windows::Win32::Foundation::PROPERTYKEY {
        fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
        pid: 14,
    };
    let name = unsafe {
        device
            .OpenPropertyStore(STGM_READ)
            .and_then(|store| store.GetValue(&key))
            .map(|v| v.to_string())
            .unwrap_or_default()
    };
    let volume: IAudioEndpointVolume = unsafe { device.Activate(CLSCTX_ALL, None)? };
    let level = unsafe { volume.GetMasterVolumeLevelScalar()? };
    let muted = unsafe { volume.GetMute()?.as_bool() };
    println!("output: {name}, {:.0} %, muted {muted}", level * 100.0);
    let echo: IAudioEndpointVolumeCallback = VolumeEcho(tx.clone()).into();
    unsafe { volume.RegisterControlChangeNotify(&echo)? };

    let manager = Manager::RequestAsync()?.get()?;
    match manager.GetCurrentSession() {
        Ok(s) => println!("current session: {}", describe(&s)),
        Err(_) => println!("current session: none"),
    }
    if let Ok(all) = manager.GetSessions() {
        for s in all {
            println!("  session: {}", describe(&s));
        }
    }
    let t = tx.clone();
    manager.CurrentSessionChanged(&TypedEventHandler::new(move |m: Ref<Manager>, _| {
        let what = m
            .as_ref()
            .and_then(|m| m.GetCurrentSession().ok())
            .map(|s| describe(&s))
            .unwrap_or_else(|| "none".into());
        let _ = t.send(format!("current session changed: {what}"));
        Ok(())
    }))?;
    if let Ok(s) = manager.GetCurrentSession() {
        let t = tx.clone();
        s.MediaPropertiesChanged(&TypedEventHandler::new(move |s: Ref<Session>, _| {
            if let Some(s) = s.as_ref() {
                let _ = t.send(format!("properties changed: {}", describe(s)));
            }
            Ok(())
        }))?;
        let t = tx.clone();
        s.PlaybackInfoChanged(&TypedEventHandler::new(move |s: Ref<Session>, _| {
            if let Some(s) = s.as_ref() {
                let _ = t.send(format!("playback changed: {}", describe(s)));
            }
            Ok(())
        }))?;
    }

    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while let Some(left) = end.checked_duration_since(std::time::Instant::now()) {
        if let Ok(line) = rx.recv_timeout(left) {
            println!("{line}");
        }
    }
    unsafe { volume.UnregisterControlChangeNotify(&echo)? };
    Ok(())
}
