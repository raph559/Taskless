//! The Control Center connections tile shows the active Wi-Fi network
//! and connected Bluetooth devices. Each radio has its own toggle.
//!
//! A thread of its own (Windows.Devices.Radios answers asynchronously)
//! follows the radios' state, Wi-Fi's connections (WLAN notifications)
//! and the connected Bluetooth devices (a device watcher), and posts a
//! message to Taskless's thread when what it shows changes.

use super::bluetooth::display_names;
use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::sync::mpsc;
use windows::Devices::Bluetooth::{BluetoothConnectionStatus, BluetoothDevice, BluetoothLEDevice};
use windows::Devices::Enumeration::{DeviceInformation, DeviceInformationUpdate, DeviceWatcher};
use windows::Devices::Radios::{Radio, RadioKind, RadioState};
use windows::Foundation::TypedEventHandler;
use windows::Win32::Foundation::*;
use windows::Win32::NetworkManagement::WiFi::*;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::*;

/// What the tile shows. `None`: no such radio.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Links {
    pub wifi: Option<bool>,
    /// The network joined.
    pub network: Option<String>,
    pub bluetooth: Option<bool>,
    /// The devices connected, by name.
    pub devices: Vec<String>,
    /// Paired devices and their connection state, requested on opening the list.
    pub paired: Vec<(String, bool)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Wifi,
    Bluetooth,
}

enum Command {
    Refresh,
    NetworksChanged,
    RefreshPaired,
    Toggle(Kind),
}

/// The radios' thread: send it what to turn on or off, take its states.
pub struct Radios {
    commands: mpsc::Sender<Command>,
    states: mpsc::Receiver<Links>,
}

impl Radios {
    pub fn start(host: HWND, message: u32) -> Self {
        let (commands, inbox) = mpsc::channel::<Command>();
        let (outbox, states) = mpsc::channel::<Links>();
        let host = host.0 as isize;
        let again = commands.clone();
        let spawned = std::thread::Builder::new().name("radios".into()).spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            if let Err(e) = follow(host, message, inbox, again, outbox) {
                crate::log!("radios: {e}");
            }
        });
        if let Err(e) = spawned {
            crate::log!("radios: no thread ({e})");
        }
        Self { commands, states }
    }

    /// The latest state sent, if any came since the last call.
    pub fn latest(&self) -> Option<Links> {
        self.states.try_iter().last()
    }

    /// Turns a radio on if off, off if on.
    pub fn toggle(&self, kind: Kind) {
        let _ = self.commands.send(Command::Toggle(kind));
    }

    /// Ask for both classic and LE devices without waiting on the UI thread.
    pub fn refresh_paired(&self) {
        let _ = self.commands.send(Command::RefreshPaired);
    }
}

fn post(host: isize, message: u32) {
    unsafe {
        let _ = PostMessageW(Some(HWND(host as _)), message, WPARAM(0), LPARAM(0));
    }
}

/// A scan or profile edit can change the open list without changing
/// the joined network shown on the tile.
fn networks_changed(event: &L2_NOTIFICATION_DATA) -> bool {
    event.NotificationSource == WLAN_NOTIFICATION_SOURCE_ACM
        && [
            wlan_notification_acm_scan_complete,
            wlan_notification_acm_scan_list_refresh,
            wlan_notification_acm_profile_change,
            wlan_notification_acm_profile_name_change,
            wlan_notification_acm_network_available,
            wlan_notification_acm_network_not_available,
        ]
        .contains(&WLAN_NOTIFICATION_ACM(event.NotificationCode as i32))
}

/// WLAN's notifications come on a thread of its own.
unsafe extern "system" fn wlan_changed(data: *mut L2_NOTIFICATION_DATA, context: *mut core::ffi::c_void) {
    if let Some(tx) = unsafe { (context as *const mpsc::Sender<Command>).as_ref() } {
        let changed = unsafe { data.as_ref() }.is_some_and(networks_changed);
        let _ = tx.send(if changed { Command::NetworksChanged } else { Command::Refresh });
    }
}

fn follow(
    host: isize,
    message: u32,
    inbox: mpsc::Receiver<Command>,
    again: mpsc::Sender<Command>,
    outbox: mpsc::Sender<Links>,
) -> Result<()> {
    let access = Radio::RequestAccessAsync()?.get()?;
    crate::log!("radios: access {access:?}");
    let radios: Vec<Radio> = Radio::GetRadiosAsync()?.get()?.into_iter().collect();
    for r in &radios {
        let tx = again.clone();
        r.StateChanged(&TypedEventHandler::new(move |_, _| {
            let _ = tx.send(Command::Refresh);
            Ok(())
        }))?;
    }
    // Wi-Fi's connections; the sender lives as long as the thread.
    let wlan = unsafe {
        let mut version = 0;
        let mut handle = HANDLE::default();
        if WlanOpenHandle(2, None, &mut version, &mut handle) == 0 {
            let context = Box::into_raw(Box::new(again.clone()));
            let _ = WlanRegisterNotification(
                handle,
                WLAN_NOTIFICATION_SOURCE_ACM,
                false,
                Some(wlan_changed),
                Some(context as *const _),
                None,
                None,
            );
            Some(handle)
        } else {
            None
        }
    };
    // Keep each watcher alive independently. An unavailable LE stack
    // must not prevent classic Bluetooth or Wi-Fi from working.
    let _watchers: Vec<_> = connected_selectors()
        .into_iter()
        .flatten()
        .filter_map(|s| watch_connected(&s, &again).ok())
        .collect();
    let find = |kind: RadioKind| radios.iter().find(|r| r.Kind().is_ok_and(|k| k == kind));
    let mut last: Option<Links> = None;
    let _ = again.send(Command::Refresh);
    while let Ok(command) = inbox.recv() {
        // Keep all three kinds of refresh in a burst, and process toggles
        // in order. A Wi-Fi scan alone needs no Bluetooth enumeration.
        let mut refresh = last.is_none();
        let mut networks_changed = false;
        let mut refresh_paired = false;
        for event in std::iter::once(command).chain(inbox.try_iter()) {
            match event {
                Command::Refresh => refresh = true,
                Command::NetworksChanged => networks_changed = true,
                Command::RefreshPaired => refresh_paired = true,
                Command::Toggle(kind) => {
                    if let Some(r) = find(match kind {
                        Kind::Wifi => RadioKind::WiFi,
                        Kind::Bluetooth => RadioKind::Bluetooth,
                    }) {
                        let on = r.State().is_ok_and(|s| s == RadioState::On);
                        let to = if on { RadioState::Off } else { RadioState::On };
                        let done = r.SetStateAsync(to).and_then(|a| a.get());
                        crate::log!("radios: {kind:?} turned {to:?}: {done:?}");
                    }
                    refresh = true;
                    break;
                }
            }
        }
        let mut links = last.clone().unwrap_or_default();
        if refresh {
            let state = |kind| find(kind).map(|r| r.State().is_ok_and(|s| s == RadioState::On));
            links.wifi = state(RadioKind::WiFi);
            links.network = if links.wifi == Some(true) { wlan.and_then(network) } else { None };
            links.bluetooth = state(RadioKind::Bluetooth);
        }
        if links.bluetooth != Some(true) {
            links.devices.clear();
            links.paired.clear();
        } else if refresh || refresh_paired {
            if refresh_paired {
                let names = device_names([
                    BluetoothDevice::GetDeviceSelectorFromPairingState(true),
                    BluetoothLEDevice::GetDeviceSelectorFromPairingState(true),
                ]);
                links.paired = names.into_iter().map(|name| (name, false)).collect();
            }
            // Opening a list or updating its pairings must not itself
            // trigger another connection change and a second enumeration.
            if refresh {
                links.devices = device_names(connected_selectors());
            }
            links.match_paired();
        }
        if last.as_ref() != Some(&links) || (networks_changed && links.wifi == Some(true)) {
            last = Some(links.clone());
            let _ = outbox.send(links);
            post(host, message);
        }
    }
    Ok(())
}

/// The network a Wi-Fi interface has joined.
fn network(handle: HANDLE) -> Option<String> {
    unsafe {
        let mut list: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
        if WlanEnumInterfaces(handle, None, &mut list) != 0 || list.is_null() {
            return None;
        }
        let n = (*list).dwNumberOfItems as usize;
        let items = std::slice::from_raw_parts((*list).InterfaceInfo.as_ptr(), n);
        let mut found = None;
        for i in items {
            if i.isState != wlan_interface_state_connected {
                continue;
            }
            let mut size = 0u32;
            let mut data: *mut core::ffi::c_void = std::ptr::null_mut();
            if WlanQueryInterface(handle, &i.InterfaceGuid, wlan_intf_opcode_current_connection, None, &mut size, &mut data, None) == 0
                && !data.is_null()
            {
                let attributes = &*(data as *const WLAN_CONNECTION_ATTRIBUTES);
                let ssid = &attributes.wlanAssociationAttributes.dot11Ssid;
                let len = (ssid.uSSIDLength as usize).min(32);
                found = Some(String::from_utf8_lossy(&ssid.ucSSID[..len]).into_owned());
                WlanFreeMemory(data);
                break;
            }
        }
        WlanFreeMemory(list as _);
        found
    }
}

fn connected_selectors() -> [Result<HSTRING>; 2] {
    let status = BluetoothConnectionStatus::Connected;
    [
        BluetoothDevice::GetDeviceSelectorFromConnectionStatus(status),
        BluetoothLEDevice::GetDeviceSelectorFromConnectionStatus(status),
    ]
}

fn watch_connected(selector: &HSTRING, again: &mpsc::Sender<Command>) -> Result<DeviceWatcher> {
    let w = DeviceInformation::CreateWatcherAqsFilter(selector)?;
    let (a, b, c) = (again.clone(), again.clone(), again.clone());
    w.Added(&TypedEventHandler::<DeviceWatcher, DeviceInformation>::new(move |_, _| {
        let _ = a.send(Command::Refresh);
        Ok(())
    }))?;
    w.Removed(&TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(move |_, _| {
        let _ = b.send(Command::Refresh);
        Ok(())
    }))?;
    w.Updated(&TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(move |_, _| {
        let _ = c.send(Command::Refresh);
        Ok(())
    }))?;
    w.Start()?;
    Ok(w)
}

/// Start both queries before waiting for either. A dual-mode device can
/// appear twice even when only one transport is connected.
fn device_names(selectors: [Result<HSTRING>; 2]) -> Vec<String> {
    let queries = selectors.map(|s| s.and_then(|s| DeviceInformation::FindAllAsyncAqsFilter(&s)));
    let names = queries
        .into_iter()
        .flatten()
        .filter_map(|q| q.get().ok())
        .flat_map(|all| all.into_iter())
        .filter_map(|d| d.Name().ok().map(|s| s.to_string()));
    display_names(names)
}

impl Links {
    fn match_paired(&mut self) {
        let active: Vec<_> = self.devices.iter().map(|d| d.to_lowercase()).collect();
        for (name, on) in &mut self.paired {
            *on = active.contains(&name.to_lowercase());
        }
    }
}

/// A Wi-Fi network in reach.
#[derive(Clone, Debug, PartialEq)]
pub struct Network {
    pub ssid: String,
    /// 0 to 100.
    pub signal: u32,
    pub secured: bool,
    /// The profile Windows keeps for it (joined before), by name.
    pub profile: Option<String>,
    pub connected: bool,
}

impl Network {
    /// Keep a temporary connection in the first group too. Joining or
    /// forgetting a saved network still requires its actual profile name.
    pub fn known(&self) -> bool {
        self.connected || self.profile.is_some()
    }

    fn priority(&self) -> (bool, bool, Reverse<u32>) {
        (!self.connected, self.profile.is_none(), Reverse(self.signal))
    }
}

/// Windows may report the same SSID for several adapters or profiles.
/// Use its bytes as the key since an SSID need not be valid UTF-8.
#[derive(Default)]
struct NetworkList(BTreeMap<Vec<u8>, Network>);

impl NetworkList {
    fn insert(&mut self, net: &WLAN_AVAILABLE_NETWORK) {
        let len = net.dot11Ssid.uSSIDLength as usize;
        let Some(ssid) = net.dot11Ssid.ucSSID.get(..len).filter(|s| !s.is_empty()) else {
            return;
        };
        // A saved profile can have a different name from the SSID.
        let profile = if net.dwFlags & WLAN_AVAILABLE_NETWORK_HAS_PROFILE != 0 {
            let name = &net.strProfileName;
            let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
            (end > 0).then(|| String::from_utf16_lossy(&name[..end]))
        } else {
            None
        };
        let entry = Network {
            ssid: String::from_utf8_lossy(ssid).into_owned(),
            signal: net.wlanSignalQuality.min(100),
            secured: net.bSecurityEnabled.as_bool(),
            profile,
            connected: net.dwFlags & WLAN_AVAILABLE_NETWORK_CONNECTED != 0,
        };
        // Select a whole entry. A stronger, open network with the same
        // name must not supply the lock or signal of a saved connection.
        if self.0.get(ssid).is_none_or(|old| entry.priority() < old.priority()) {
            self.0.insert(ssid.to_vec(), entry);
        }
    }

    fn sorted(self) -> Vec<Network> {
        let mut all: Vec<_> = self.0.into_values().collect();
        all.sort_by_key(Network::priority);
        all
    }
}

/// Runs `f` with a WLAN handle and each Wi-Fi interface's id.
fn with_interfaces<T>(f: impl FnOnce(HANDLE, &[GUID]) -> T) -> Option<T> {
    unsafe {
        let mut version = 0;
        let mut handle = HANDLE::default();
        if WlanOpenHandle(2, None, &mut version, &mut handle) != 0 {
            return None;
        }
        let mut list: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
        let mut ids = Vec::new();
        if WlanEnumInterfaces(handle, None, &mut list) == 0 && !list.is_null() {
            let n = (*list).dwNumberOfItems as usize;
            ids = std::slice::from_raw_parts((*list).InterfaceInfo.as_ptr(), n).iter().map(|i| i.InterfaceGuid).collect();
            WlanFreeMemory(list as _);
        }
        let out = f(handle, &ids);
        WlanCloseHandle(handle, None);
        Some(out)
    }
}

/// The networks in reach, one per name: the one joined first, then the
/// known ones, then the others, each by signal. From Windows's last scan
/// (it scans every minute or so; `scan` asks for one now).
pub fn networks() -> Vec<Network> {
    with_interfaces(|handle, ids| {
        let mut all = NetworkList::default();
        for id in ids {
            unsafe {
                let mut list: *mut WLAN_AVAILABLE_NETWORK_LIST = std::ptr::null_mut();
                if WlanGetAvailableNetworkList(handle, id, 0, None, &mut list) != 0 || list.is_null() {
                    continue;
                }
                let n = (*list).dwNumberOfItems as usize;
                for net in std::slice::from_raw_parts((*list).Network.as_ptr(), n) {
                    all.insert(net);
                }
                WlanFreeMemory(list as _);
            }
        }
        all.sorted()
    }).unwrap_or_default()
}

/// Asks the Wi-Fi interfaces to look for networks now.
pub fn scan() {
    with_interfaces(|handle, ids| {
        for id in ids {
            unsafe {
                let _ = WlanScan(handle, id, None, None, None);
            }
        }
    });
}

/// Joins the network Windows keeps the profile `profile` for. False if
/// no interface took it.
pub fn join(profile: &str) -> bool {
    let wide = HSTRING::from(profile);
    with_interfaces(|handle, ids| {
        ids.iter().any(|id| unsafe {
            let params = WLAN_CONNECTION_PARAMETERS {
                wlanConnectionMode: wlan_connection_mode_profile,
                strProfile: PCWSTR(wide.as_ptr()),
                pDot11Ssid: std::ptr::null_mut(),
                pDesiredBssidList: std::ptr::null_mut(),
                dot11BssType: dot11_BSS_type_any,
                dwFlags: 0,
            };
            WlanConnect(handle, id, &params, None) == 0
        })
    })
    .unwrap_or(false)
}

/// Forgets the network Windows keeps the profile `profile` for.
pub fn forget(profile: &str) -> bool {
    let wide = HSTRING::from(profile);
    with_interfaces(|handle, ids| ids.iter().any(|id| unsafe { WlanDeleteProfile(handle, id, PCWSTR(wide.as_ptr()), None) == 0 }))
        .unwrap_or(false)
}

/// Leaves the network joined.
pub fn leave() -> bool {
    with_interfaces(|handle, ids| ids.iter().any(|id| unsafe { WlanDisconnect(handle, id, None) == 0 })).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wifi(ssid: &[u8], signal: u32, profile: Option<&str>, connected: bool) -> WLAN_AVAILABLE_NETWORK {
        let mut net = WLAN_AVAILABLE_NETWORK {
            wlanSignalQuality: signal,
            ..Default::default()
        };
        net.dot11Ssid.uSSIDLength = ssid.len() as u32;
        net.dot11Ssid.ucSSID[..ssid.len()].copy_from_slice(ssid);
        if connected {
            net.dwFlags |= WLAN_AVAILABLE_NETWORK_CONNECTED;
        }
        if let Some(name) = profile {
            net.dwFlags |= WLAN_AVAILABLE_NETWORK_HAS_PROFILE;
            net.bSecurityEnabled = TRUE;
            for (dst, src) in net.strProfileName.iter_mut().zip(name.encode_utf16()) {
                *dst = src;
            }
        }
        net
    }

    #[test]
    fn wifi_keeps_the_active_or_saved_entry_whole_across_adapters() {
        let open = wifi(b"Example", 98, None, false);
        let saved = wifi(b"Example", 53, Some("Work profile"), false);
        let active = wifi(b"Example", 32, Some("Bureau 2"), true);
        for entries in [[open, saved, active], [active, saved, open]] {
            let mut list = NetworkList::default();
            for entry in entries {
                list.insert(&entry);
            }
            let rows = list.sorted();
            assert_eq!(rows.len(), 1);
            let row = &rows[0];
            assert!(row.connected && row.known() && row.secured);
            assert_eq!(row.signal, 32);
            assert_eq!(row.profile.as_deref(), Some("Bureau 2"));
        }
    }

    #[test]
    fn active_then_saved_then_other_networks_by_signal() {
        let mut list = NetworkList::default();
        for net in [
            wifi(b"Other", 84, None, false),
            wifi(b"Saved", 92, None, false),
            wifi(b"Saved", 26, Some("Profil privé"), false),
            wifi(b"Stronger", 61, Some("Stronger"), false),
            wifi(b"Temp", 15, None, true),
            wifi(b"", 100, None, false),
        ] {
            list.insert(&net);
        }
        let rows = list.sorted();
        let names: Vec<_> = rows.iter().map(|n| n.ssid.as_str()).collect();
        assert_eq!(names, ["Temp", "Stronger", "Saved", "Other"]);
        assert!(rows[0].known() && rows[0].profile.is_none());
        assert!(rows[2].secured && rows[2].known());
        assert_eq!(rows[2].profile.as_deref(), Some("Profil privé"));
        assert_eq!(rows[2].signal, 26);
        assert!(!rows[3].known());
    }

    #[test]
    fn different_ssid_bytes_do_not_merge_on_lossy_conversion() {
        let mut list = NetworkList::default();
        list.insert(&wifi(&[0xff], 50, None, false));
        list.insert(&wifi(&[0xfe], 80, Some("Custom"), false));
        assert_eq!(list.sorted().len(), 2);
    }

    #[test]
    fn scan_and_profile_edits_refresh_the_list_without_a_change_of_connection() {
        let changed = |code: WLAN_NOTIFICATION_ACM| networks_changed(&L2_NOTIFICATION_DATA {
            NotificationSource: WLAN_NOTIFICATION_SOURCE_ACM,
            NotificationCode: code.0 as u32,
            ..Default::default()
        });
        assert!(changed(wlan_notification_acm_scan_complete));
        assert!(changed(wlan_notification_acm_scan_list_refresh));
        assert!(changed(wlan_notification_acm_profile_name_change));
        assert!(changed(wlan_notification_acm_profile_change));
        assert!(!changed(wlan_notification_acm_connection_complete));
    }

    #[test]
    fn a_dual_mode_device_uses_the_connection_on_either_transport() {
        let names = display_names(["  Pad  ", "PAD", "", "Key"].into_iter().map(String::from));
        let mut links = Links {
            paired: names.into_iter().map(|name| (name, false)).collect(),
            devices: vec!["PAD".into()],
            ..Default::default()
        };
        links.match_paired();
        assert_eq!(links.paired, [("Key".into(), false), ("Pad".into(), true)]);
        links.devices.clear();
        links.match_paired();
        assert!(links.paired.iter().all(|(_, active)| !active));
    }
}
