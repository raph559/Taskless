//! Connect and disconnect paired audio devices from the Bluetooth list
//! in Control Center.
//!
//! Windows has no public call to connect a paired device. Its audio
//! driver takes two requests on the KS filter behind each Bluetooth audio
//! endpoint, "reconnect once" and "disconnect once" (KSPROPSETID_BtAudio),
//! which Windows sound settings also use. Enumerate both active and
//! disconnected endpoints backed by Bluetooth filters and display the
//! device names supplied by Windows.
//!
//! Nearby, unpaired devices are discovered separately, only for the open
//! Bluetooth list. No audio request or pairing is made during discovery.

use std::collections::BTreeMap;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use windows::Devices::Bluetooth::{BluetoothDevice, BluetoothLEDevice};
use windows::Devices::Enumeration::{DeviceInformation, DeviceInformationKind, DeviceInformationUpdate, DeviceWatcher};
use windows::Foundation::{IPropertyValue, TypedEventHandler};
use windows::Win32::Foundation::{HWND, LPARAM, PROPERTYKEY, WPARAM};
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::KernelStreaming::{IKsControl, KSIDENTIFIER, KSIDENTIFIER_0, KSIDENTIFIER_0_0, KSPROPERTY_TYPE_GET};
use windows::Win32::System::Com::*;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::*;
use windows_collections::IIterable;

/// KSPROPSETID_BtAudio, and its two requests.
const BT_AUDIO: GUID = GUID::from_u128(0x7fa06c40_b8f6_4c7e_8556_e8c33a12e54d);
const ONESHOT_RECONNECT: u32 = 0;
const ONESHOT_DISCONNECT: u32 = 1;

/// PKEY_DeviceInterface_FriendlyName: the device's own name.
const DEVICE_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x026e516e_b814_414b_83cd_856d6fef4822),
    pid: 2,
};

/// A Bluetooth audio device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioDevice {
    pub name: String,
    pub connected: bool,
}

/// Whether an endpoint's connector leads to a Bluetooth audio device
/// (classic audio or hands-free), connected or not.
fn is_bluetooth(device: &IMMDevice) -> bool {
    unsafe {
        let Ok(topology) = device.Activate::<IDeviceTopology>(CLSCTX_ALL, None) else {
            return false;
        };
        let Ok(id) = topology.GetConnector(0).and_then(|c| c.GetDeviceIdConnectedTo()) else {
            return false;
        };
        let path = id.to_string().unwrap_or_default().to_uppercase();
        CoTaskMemFree(Some(id.0 as _));
        path.contains("BTHENUM") || path.contains("BTHHFENUM")
    }
}

/// Open the KS filter through its device while the radio is on.
///
/// Querying the filter part for IKsControl returns E_NOINTERFACE for
/// disconnected speakers, which would prevent reconnection.
fn filter(device: &IMMDevice) -> Option<IKsControl> {
    filter_steps(device).ok()
}

/// The KS filter, or which step failed (the report shows it).
fn filter_steps(device: &IMMDevice) -> std::result::Result<IKsControl, String> {
    unsafe {
        let topology: IDeviceTopology = device.Activate(CLSCTX_ALL, None).map_err(|e| format!("topology: {e}"))?;
        let connector = topology.GetConnector(0).map_err(|e| format!("connector: {e}"))?;
        let other = connector.GetConnectedTo().map_err(|e| format!("connected to: {e}"))?;
        let part: IPart = other.cast().map_err(|e| format!("part: {e}"))?;
        let filter_topology = part.GetTopologyObject().map_err(|e| format!("filter topology: {e}"))?;
        let id = filter_topology.GetDeviceId().map_err(|e| format!("filter id: {e}"))?;
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|e| format!("enumerator: {e}"))?;
        let filter_device = enumerator.GetDevice(PCWSTR(id.0));
        CoTaskMemFree(Some(id.0 as _));
        let filter_device = filter_device.map_err(|e| format!("filter device: {e}"))?;
        filter_device.Activate::<IKsControl>(CLSCTX_ALL, None).map_err(|e| format!("filter device activate: {e}"))
    }
}

/// Every endpoint, connected or not.
fn endpoints() -> Vec<IMMDevice> {
    unsafe {
        let Ok(e): Result<IMMDeviceEnumerator> = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) else {
            return Vec::new();
        };
        let Ok(all) = e.EnumAudioEndpoints(eAll, DEVICE_STATE(DEVICE_STATE_ACTIVE.0 | DEVICE_STATE_UNPLUGGED.0 | DEVICE_STATE_NOTPRESENT.0)) else {
            return Vec::new();
        };
        (0..all.GetCount().unwrap_or(0)).filter_map(|i| all.Item(i).ok()).collect()
    }
}

fn name_of(device: &IMMDevice) -> Option<String> {
    unsafe {
        let store = device.OpenPropertyStore(STGM_READ).ok()?;
        let name = store.GetValue(&DEVICE_NAME).ok()?.to_string();
        (!name.is_empty()).then_some(name)
    }
}

/// Every endpoint's name, state and the device its connector leads to,
/// for `taskless --bluetooth-report`.
pub fn report() -> Vec<String> {
    endpoints()
        .iter()
        .map(|d| unsafe {
            let state = d.GetState().map(|s| s.0).unwrap_or(0);
            let path = d
                .Activate::<IDeviceTopology>(CLSCTX_ALL, None)
                .and_then(|t| t.GetConnector(0))
                .and_then(|c| c.GetDeviceIdConnectedTo())
                .map(|p| {
                    let s = p.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(p.0 as _));
                    s
                })
                .unwrap_or_else(|e| format!("({e})"));
            let ks = if is_bluetooth(d) {
                format!("  KS filter: {}", filter_steps(d).map(|_| "yes".to_string()).unwrap_or_else(|e| e))
            } else {
                String::new()
            };
            format!(
                "{:<40} state {state}{ks}  {}",
                name_of(d).unwrap_or_default(),
                path.chars().take(70).collect::<String>()
            )
        })
        .collect()
}

/// The Bluetooth audio devices, by name, connected when one of their
/// endpoints is. Needs COM; reads drivers, so not on a thread that draws.
pub fn audio_devices() -> Vec<AudioDevice> {
    let mut out: Vec<AudioDevice> = Vec::new();
    for d in endpoints() {
        if !is_bluetooth(&d) {
            continue;
        }
        let Some(name) = name_of(&d) else {
            continue;
        };
        let connected = unsafe { d.GetState() }.is_ok_and(|s| s == DEVICE_STATE_ACTIVE);
        match out.iter_mut().find(|a| a.name == name) {
            Some(a) => a.connected |= connected,
            None => out.push(AudioDevice { name, connected }),
        }
    }
    out.sort_by_key(|a| (!a.connected, a.name.to_lowercase()));
    out
}

/// Asks the device named `name` to connect, or to disconnect. False if
/// no endpoint of it took the request.
pub fn set_connected(name: &str, connect: bool) -> bool {
    let mut done = false;
    let mut seen = 0;
    for d in endpoints() {
        if name_of(&d).as_deref() != Some(name) || !is_bluetooth(&d) {
            continue;
        }
        seen += 1;
        let state = unsafe { d.GetState() }.map(|s| s.0).unwrap_or(0);
        let Some(ks) = filter(&d) else {
            crate::log!("bluetooth: {name}: an endpoint (state {state}) has no KS filter to ask");
            continue;
        };
        let request = KSIDENTIFIER {
            Anonymous: KSIDENTIFIER_0 {
                Anonymous: KSIDENTIFIER_0_0 {
                    Set: BT_AUDIO,
                    Id: if connect { ONESHOT_RECONNECT } else { ONESHOT_DISCONNECT },
                    Flags: KSPROPERTY_TYPE_GET,
                },
            },
        };
        let mut returned = 0u32;
        let asked = unsafe {
            ks.KsProperty(&request, size_of::<KSIDENTIFIER>() as u32, std::ptr::null_mut(), 0, &mut returned)
        };
        crate::log!(
            "bluetooth: {} {name} through an endpoint (state {state}): {}",
            if connect { "connect" } else { "disconnect" },
            match &asked {
                Ok(()) => "asked".to_string(),
                Err(e) => format!("refused ({e})"),
            }
        );
        done |= asked.is_ok();
    }
    if seen == 0 {
        crate::log!("bluetooth: no Bluetooth audio endpoint named {name}");
    }
    done
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Nearby {
    pub names: Vec<String>,
    pub searching: bool,
    /// False if neither classic nor LE discovery could run.
    pub available: bool,
}

enum Event {
    Added(DeviceInformation),
    Updated(DeviceInformationUpdate),
    Removed(HSTRING),
    Stopped,
    Cancel,
}

/// One bounded scan per opening. Dropping it cancels the watchers without
/// waiting on the UI thread. A later opening has its own result channel.
pub struct Discovery {
    events: mpsc::Sender<Event>,
    results: mpsc::Receiver<Nearby>,
}

impl Discovery {
    pub fn start(host: HWND, message: u32) -> Self {
        let host = host.0 as isize;
        let (events, inbox) = mpsc::channel();
        let (out, results) = mpsc::channel();
        let publish = move |state: Nearby| {
            if out.send(state).is_ok() {
                unsafe {
                    let _ = PostMessageW(Some(HWND(host as _)), message, WPARAM(0), LPARAM(0));
                }
            }
        };
        let failure = publish.clone();
        let tx = events.clone();
        let started = std::thread::Builder::new().name("bluetooth-discovery".into()).spawn(move || {
            if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_err() {
                publish(Nearby::default());
                return;
            }
            scan(tx, inbox, publish);
            unsafe { RoUninitialize() };
        });
        if started.is_err() {
            failure(Nearby::default());
        }
        Self { events, results }
    }

    pub fn latest(&self) -> Option<Nearby> {
        self.results.try_iter().last()
    }
}

impl Drop for Discovery {
    fn drop(&mut self) {
        let _ = self.events.send(Event::Cancel);
    }
}

const PRESENT: &str = "System.Devices.Aep.IsPresent";

fn watch(selector: HSTRING, events: &mpsc::Sender<Event>) -> Result<DeviceWatcher> {
    let properties: IIterable<HSTRING> = vec![HSTRING::from(PRESENT)].into();
    let w = DeviceInformation::CreateWatcherWithKindAqsFilterAndAdditionalProperties(
        &selector, &properties, DeviceInformationKind::AssociationEndpoint,
    )?;
    let tx = events.clone();
    w.Added(&TypedEventHandler::<DeviceWatcher, DeviceInformation>::new(move |_, d| {
        let _ = tx.send(Event::Added(d.ok()?.clone()));
        Ok(())
    }))?;
    let tx = events.clone();
    w.Updated(&TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(move |_, u| {
        let _ = tx.send(Event::Updated(u.ok()?.clone()));
        Ok(())
    }))?;
    let tx = events.clone();
    w.Removed(&TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(move |_, u| {
        let _ = tx.send(Event::Removed(u.ok()?.Id()?));
        Ok(())
    }))?;
    let tx = events.clone();
    w.Stopped(&TypedEventHandler::new(move |_, _| {
        let _ = tx.send(Event::Stopped);
        Ok(())
    }))?;
    w.Start()?;
    Ok(w)
}

/// Windows may initially report a cached endpoint, or an endpoint for
/// which no name has been received yet. Follow updates to both properties.
fn nearby_name(d: &DeviceInformation) -> Option<String> {
    let present = d.Properties().ok()?.Lookup(&HSTRING::from(PRESENT)).ok()?.cast::<IPropertyValue>().ok()?;
    if !present.GetBoolean().ok()? || d.Pairing().ok()?.IsPaired().ok()? {
        return None;
    }
    Some(d.Name().ok()?.to_string())
}

/// A dual-mode device can advertise the same name on classic and LE.
pub(super) fn display_names(names: impl Iterator<Item = String>) -> Vec<String> {
    let mut sorted = BTreeMap::new();
    for name in names {
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if !name.is_empty() {
            sorted.entry(name.to_lowercase()).or_insert(name);
        }
    }
    sorted.into_values().collect()
}

fn scan(tx: mpsc::Sender<Event>, inbox: mpsc::Receiver<Event>, publish: impl Fn(Nearby)) {
    // The list may have closed before the apartment was ready.
    if matches!(inbox.try_recv(), Ok(Event::Cancel)) {
        return;
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    let watchers: Vec<_> = [
        BluetoothDevice::GetDeviceSelectorFromPairingState(false),
        BluetoothLEDevice::GetDeviceSelectorFromPairingState(false),
    ].into_iter().flatten().filter_map(|s| watch(s, &tx).ok()).collect();
    let mut active = watchers.len();
    // Only re-read the properties of the device which changed.
    let mut devices = BTreeMap::<HSTRING, (DeviceInformation, Option<String>)>::new();
    let mut state = Nearby { names: Vec::new(), searching: active > 0, available: active > 0 };
    if state.searching {
        publish(state.clone());
    }
    while active > 0 && Instant::now() < deadline {
        let Ok(event) = inbox.recv_timeout(deadline.saturating_duration_since(Instant::now())) else { break };
        match event {
            Event::Added(d) => {
                if let Ok(id) = d.Id() {
                    let name = nearby_name(&d);
                    devices.insert(id, (d, name));
                }
            }
            Event::Updated(u) => {
                let Ok(id) = u.Id() else { continue };
                let Some((d, name)) = devices.get_mut(&id) else { continue };
                if d.Update(&u).is_err() { continue; }
                let next = nearby_name(d);
                if *name == next { continue; }
                *name = next;
            }
            Event::Removed(id) => {
                devices.remove(&id);
            }
            Event::Stopped => active -= 1,
            Event::Cancel => break,
        }
        let names = display_names(devices.values().filter_map(|(_, name)| name.clone()));
        if state.names != names {
            state.names = names;
            publish(state.clone());
        }
    }
    for watcher in watchers {
        let _ = watcher.Stop();
    }
    state.searching = false;
    state.available = active > 0;
    publish(state);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearby_names_are_sorted_deduplicated_and_single_line() {
        let names = ["  Studio \n One", "", "Arc", "   ", "studio one ", "Vinyl\t2"];
        assert_eq!(display_names(names.into_iter().map(str::to_string)), ["Arc", "Studio One", "Vinyl 2"]);
    }

    #[test]
    fn closing_a_list_cancels_its_scan_and_results_are_coalesced() {
        let (events, inbox) = mpsc::channel();
        let (tx, results) = mpsc::channel();
        let scan = Discovery { events, results };
        tx.send(Nearby { names: Vec::new(), searching: true, available: true }).unwrap();
        let finished = Nearby { names: vec!["Studio".into()], searching: false, available: true };
        tx.send(finished.clone()).unwrap();
        assert_eq!(scan.latest(), Some(finished));
        assert_eq!(scan.latest(), None);
        drop(scan);
        assert!(matches!(inbox.try_recv(), Ok(Event::Cancel)));
        assert!(tx.send(Nearby::default()).is_err());
    }
}
