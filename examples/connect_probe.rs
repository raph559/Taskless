//! Reads, changing nothing, what the Control Center's connection and
//! brightness tiles would show: the radios (Wi-Fi, Bluetooth) and their
//! state, the Wi-Fi networks in reach, the paired Bluetooth devices and
//! whether they are connected, and each screen's brightness over DDC/CI.
//!
//! `cargo run --example connect_probe`

use windows::Devices::Bluetooth::{BluetoothConnectionStatus, BluetoothDevice};
use windows::Devices::Enumeration::DeviceInformation;
use windows::Devices::Radios::Radio;
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::NetworkManagement::WiFi::*;
use windows::core::*;

fn main() -> Result<()> {
    radios()?;
    wifi();
    bluetooth()?;
    brightness();
    Ok(())
}

fn radios() -> Result<()> {
    let access = Radio::RequestAccessAsync()?.get()?;
    println!("radio access: {access:?}");
    for r in Radio::GetRadiosAsync()?.get()? {
        println!("radio {:?} '{}': {:?}", r.Kind()?, r.Name()?, r.State()?);
    }
    Ok(())
}

fn wifi() {
    unsafe {
        let mut version = 0;
        let mut handle = HANDLE::default();
        if WlanOpenHandle(2, None, &mut version, &mut handle) != 0 {
            println!("wifi: no WLAN service");
            return;
        }
        let mut list: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
        if WlanEnumInterfaces(handle, None, &mut list) == 0 && !list.is_null() {
            let n = (*list).dwNumberOfItems as usize;
            let items = std::slice::from_raw_parts((*list).InterfaceInfo.as_ptr(), n);
            for i in items {
                let name = String::from_utf16_lossy(&i.strInterfaceDescription);
                println!("wifi interface '{}' state {:?}", name.trim_end_matches('\0'), i.isState);
                let mut nets: *mut WLAN_AVAILABLE_NETWORK_LIST = std::ptr::null_mut();
                if WlanGetAvailableNetworkList(handle, &i.InterfaceGuid, 0, None, &mut nets) == 0 && !nets.is_null() {
                    let m = (*nets).dwNumberOfItems as usize;
                    let all = std::slice::from_raw_parts((*nets).Network.as_ptr(), m);
                    for net in all.iter().take(12) {
                        let len = net.dot11Ssid.uSSIDLength as usize;
                        let ssid = String::from_utf8_lossy(&net.dot11Ssid.ucSSID[..len.min(32)]);
                        println!(
                            "  '{}' {}% secured {} profile {} connected {}",
                            ssid,
                            net.wlanSignalQuality,
                            net.bSecurityEnabled.as_bool(),
                            net.dwFlags & WLAN_AVAILABLE_NETWORK_HAS_PROFILE != 0,
                            net.dwFlags & WLAN_AVAILABLE_NETWORK_CONNECTED != 0
                        );
                    }
                    WlanFreeMemory(nets as _);
                }
            }
            WlanFreeMemory(list as _);
        }
        WlanCloseHandle(handle, None);
    }
}

fn bluetooth() -> Result<()> {
    let selector = BluetoothDevice::GetDeviceSelectorFromPairingState(true)?;
    for d in DeviceInformation::FindAllAsyncAqsFilter(&selector)?.get()? {
        let connected = BluetoothDevice::FromIdAsync(&d.Id()?)
            .and_then(|a| a.get())
            .and_then(|b| b.ConnectionStatus())
            .map(|s| s == BluetoothConnectionStatus::Connected);
        println!("bluetooth '{}' connected {:?}", d.Name()?, connected);
    }
    Ok(())
}

fn brightness() {
    unsafe extern "system" fn each(monitor: HMONITOR, _: HDC, _: *mut RECT, _: LPARAM) -> BOOL {
        unsafe {
            let mut count = 0;
            if GetNumberOfPhysicalMonitorsFromHMONITOR(monitor, &mut count).is_err() || count == 0 {
                println!("screen {monitor:?}: no physical monitor");
                return TRUE;
            }
            let mut physical = vec![PHYSICAL_MONITOR::default(); count as usize];
            if GetPhysicalMonitorsFromHMONITOR(monitor, &mut physical).is_ok() {
                for p in &physical {
                    let description = p.szPhysicalMonitorDescription;
                    let name = String::from_utf16_lossy(&description);
                    let (mut min, mut cur, mut max) = (0, 0, 0);
                    let start = std::time::Instant::now();
                    let handle = p.hPhysicalMonitor;
                    let ok = GetMonitorBrightness(handle, &mut min, &mut cur, &mut max) != 0;
                    println!(
                        "screen '{}': brightness {} ({min}..{max}, now {cur}) in {} ms",
                        name.trim_end_matches('\0'),
                        if ok { "readable" } else { "not readable" },
                        start.elapsed().as_millis()
                    );
                }
                let _ = DestroyPhysicalMonitors(&physical);
            }
            TRUE
        }
    }
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(each), LPARAM(0));
    }
}
