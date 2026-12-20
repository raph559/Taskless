//! GPU load and memory for every vendor through the Windows "GPU Engine" and
//! "GPU Adapter Memory" counters, plus temperature, power, fan and clock for
//! NVIDIA cards through NVML when the driver ships it.

use crate::GpuStats;
use crate::pdh::{Counter, Query};
use std::collections::HashMap;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1,
};

const INTEGRATED_LIMIT: u64 = 1 << 30;

struct Adapter {
    luid: String,
    name: String,
    integrated: bool,
    dedicated_total: u64,
    nvml: Option<nvml::Device>,
}

pub struct Gpu {
    adapters: Vec<Adapter>,
    counters: Option<(Query, Counter, Option<Counter>)>,
    nvml: Option<nvml::Nvml>,
}

impl Gpu {
    pub fn new() -> Self {
        let nvml = nvml::Nvml::load();
        let mut adapters = list_adapters();
        if let Some(lib) = &nvml {
            let devices = lib.devices();
            for adapter in &mut adapters {
                adapter.nvml = devices
                    .iter()
                    .find(|(name, _)| names_match(name, &adapter.name))
                    .map(|(_, d)| *d);
            }
        }
        // Discrete cards first: they are the ones worth a spot in the bar.
        adapters.sort_by_key(|a| a.integrated);
        let counters = Query::new().and_then(|q| {
            let engine = q.add(r"\GPU Engine(*)\Utilization Percentage")?;
            let memory = q.add(r"\GPU Adapter Memory(*)\Dedicated Usage");
            q.collect();
            Some((q, engine, memory))
        });
        Self {
            adapters,
            counters,
            nvml,
        }
    }

    pub fn sample(&mut self, collect_pids: bool) -> (Vec<GpuStats>, HashMap<u32, f32>) {
        let (usage, pids, memory) = match &self.counters {
            Some((query, engine, memory)) => {
                query.collect();
                let engine_rows = engine.array();
                let usage = engine_usage(&engine_rows);
                let pids = if collect_pids {
                    pid_usage(&engine_rows)
                } else {
                    HashMap::new()
                };
                let memory = memory
                    .map(|m| adapter_memory(m.array()))
                    .unwrap_or_default();
                (usage, pids, memory)
            }
            None => Default::default(),
        };
        let gpus = self
            .adapters
            .iter()
            .map(|a| {
                let mut s = GpuStats {
                    name: a.name.clone(),
                    integrated: a.integrated,
                    usage: usage.get(&a.luid).copied().unwrap_or(0.0),
                    dedicated_used_bytes: memory.get(&a.luid).copied().unwrap_or(0),
                    dedicated_total_bytes: a.dedicated_total,
                    ..Default::default()
                };
                if let (Some(lib), Some(dev)) = (&self.nvml, a.nvml) {
                    let r = lib.read(dev);
                    s.temperature_c = r.temperature_c;
                    s.power_w = r.power_w;
                    s.fan_percent = r.fan_percent;
                    s.clock_mhz = r.clock_mhz;
                }
                s
            })
            .collect();
        (gpus, pids)
    }
}

fn list_adapters() -> Vec<Adapter> {
    let mut out = Vec::new();
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return out;
    };
    let mut i = 0;
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(i) } {
        i += 1;
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };
        if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
            continue;
        }
        let dedicated = desc.DedicatedVideoMemory as u64;
        // Display-only drivers (virtual displays) have no memory of their own.
        if dedicated == 0 {
            continue;
        }
        let luid = luid_key(desc.AdapterLuid.HighPart as u32, desc.AdapterLuid.LowPart);
        if out.iter().any(|a: &Adapter| a.luid == luid) {
            continue;
        }
        let len = desc
            .Description
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(desc.Description.len());
        let name = String::from_utf16_lossy(&desc.Description[..len])
            .trim()
            .to_string();
        // Virtual display drivers (Parsec, Moonlight...) can expose the same
        // card a second time under another LUID; the first one is the real one.
        if out
            .iter()
            .any(|a| a.name == name && a.dedicated_total == dedicated)
        {
            continue;
        }
        out.push(Adapter {
            luid,
            name,
            integrated: dedicated < INTEGRATED_LIMIT,
            dedicated_total: dedicated,
            nvml: None,
        });
    }
    out
}

fn luid_key(high: u32, low: u32) -> String {
    format!("luid_0x{high:08x}_0x{low:08x}")
}

/// Extracts "luid_0x..._0x..." (lowercased) from a counter instance name.
fn instance_luid(instance: &str) -> Option<String> {
    let lower = instance.to_ascii_lowercase();
    let start = lower.find("luid_0x")?;
    let key = lower.get(start..start + 26)?;
    Some(key.to_string())
}

/// Extracts the numeric PID from a counter instance like `pid_1234_luid_...`.
fn instance_pid(instance: &str) -> Option<u32> {
    let lower = instance.to_ascii_lowercase();
    field(&lower, "pid_")?.parse().ok()
}

/// Task Manager's method: sum each engine over all processes, then take the
/// busiest engine of each adapter.
fn engine_usage(rows: &[(String, f64)]) -> HashMap<String, f32> {
    let mut engines: HashMap<(String, String), f64> = HashMap::new();
    for (name, value) in rows {
        let Some(luid) = instance_luid(name) else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        let phys = field(&lower, "phys_").unwrap_or("0");
        let eng = field(&lower, "eng_").unwrap_or("0");
        *engines.entry((luid, format!("{phys}/{eng}"))).or_default() += *value;
    }
    let mut out: HashMap<String, f32> = HashMap::new();
    for ((luid, _), sum) in engines {
        let v = sum.clamp(0.0, 100.0) as f32;
        let slot = out.entry(luid).or_default();
        *slot = slot.max(v);
    }
    out
}

/// Sums active GPU engine utilisation per PID from the already-collected PDH
/// rows, clamping each process total to `0..=100`.
pub(crate) fn pid_usage(rows: &[(String, f64)]) -> HashMap<u32, f32> {
    let mut totals: HashMap<u32, f64> = HashMap::new();
    for (name, value) in rows {
        if !value.is_finite() || *value <= 0.0 {
            continue;
        }
        let Some(pid) = instance_pid(name) else {
            continue;
        };
        if pid == 0 {
            continue;
        }
        *totals.entry(pid).or_default() += *value;
    }
    totals
        .into_iter()
        .map(|(pid, sum)| (pid, sum.clamp(0.0, 100.0) as f32))
        .collect()
}

fn adapter_memory(rows: Vec<(String, f64)>) -> HashMap<String, u64> {
    let mut out: HashMap<String, u64> = HashMap::new();
    for (name, value) in rows {
        if let Some(luid) = instance_luid(&name) {
            *out.entry(luid).or_default() += value.max(0.0) as u64;
        }
    }
    out
}

/// The value following `prefix` up to the next '_' ("eng_3_engtype" -> "3").
fn field<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let mut search = 0;
    while let Some(pos) = s[search..].find(prefix) {
        let start = search + pos + prefix.len();
        // "engtype_" also contains "eng"; require the prefix to start a segment.
        if search + pos == 0 || s.as_bytes()[search + pos - 1] == b'_' {
            let rest = &s[start..];
            return Some(&rest[..rest.find('_').unwrap_or(rest.len())]);
        }
        search = start;
    }
    None
}

fn names_match(nvml_name: &str, dxgi_name: &str) -> bool {
    let a = nvml_name.to_ascii_lowercase();
    let b = dxgi_name.to_ascii_lowercase();
    a == b || b.contains(&a) || a.contains(&b)
}

mod nvml {
    //! Just the handful of NVML entry points Taskless needs, loaded at run time
    //! so machines without an NVIDIA driver simply skip them.

    use std::ffi::{CStr, c_char, c_uint, c_void};
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW, LoadLibraryW,
    };
    use windows::core::{PCSTR, w};

    pub type Device = *mut c_void;
    type Ret = i32;

    #[derive(Default)]
    pub struct Reading {
        pub temperature_c: Option<f32>,
        pub power_w: Option<f32>,
        pub fan_percent: Option<f32>,
        pub clock_mhz: Option<f32>,
    }

    pub struct Nvml {
        _module: HMODULE,
        shutdown: unsafe extern "C" fn() -> Ret,
        count: unsafe extern "C" fn(*mut c_uint) -> Ret,
        by_index: unsafe extern "C" fn(c_uint, *mut Device) -> Ret,
        name: unsafe extern "C" fn(Device, *mut c_char, c_uint) -> Ret,
        temperature: unsafe extern "C" fn(Device, c_uint, *mut c_uint) -> Ret,
        power: unsafe extern "C" fn(Device, *mut c_uint) -> Ret,
        fan: unsafe extern "C" fn(Device, *mut c_uint) -> Ret,
        clock: unsafe extern "C" fn(Device, c_uint, *mut c_uint) -> Ret,
    }

    unsafe fn sym<T>(module: HMODULE, name: &CStr) -> Option<T> {
        let f = unsafe { GetProcAddress(module, PCSTR(name.as_ptr().cast())) }?;
        Some(unsafe { std::mem::transmute_copy(&f) })
    }

    impl Nvml {
        pub fn load() -> Option<Self> {
            unsafe {
                let module = LoadLibraryExW(w!("nvml.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
                    .or_else(|_| {
                        LoadLibraryW(w!(r"C:\Program Files\NVIDIA Corporation\NVSMI\nvml.dll"))
                    })
                    .ok()?;
                let init: unsafe extern "C" fn() -> Ret = sym(module, c"nvmlInit_v2")?;
                if init() != 0 {
                    return None;
                }
                Some(Self {
                    _module: module,
                    shutdown: sym(module, c"nvmlShutdown")?,
                    count: sym(module, c"nvmlDeviceGetCount_v2")?,
                    by_index: sym(module, c"nvmlDeviceGetHandleByIndex_v2")?,
                    name: sym(module, c"nvmlDeviceGetName")?,
                    temperature: sym(module, c"nvmlDeviceGetTemperature")?,
                    power: sym(module, c"nvmlDeviceGetPowerUsage")?,
                    fan: sym(module, c"nvmlDeviceGetFanSpeed")?,
                    clock: sym(module, c"nvmlDeviceGetClockInfo")?,
                })
            }
        }

        pub fn devices(&self) -> Vec<(String, Device)> {
            let mut out = Vec::new();
            let mut n = 0;
            if unsafe { (self.count)(&mut n) } != 0 {
                return out;
            }
            for i in 0..n {
                let mut dev: Device = std::ptr::null_mut();
                if unsafe { (self.by_index)(i, &mut dev) } != 0 {
                    continue;
                }
                let mut buf = [0 as c_char; 96];
                if unsafe { (self.name)(dev, buf.as_mut_ptr(), buf.len() as c_uint) } != 0 {
                    continue;
                }
                let name = unsafe { CStr::from_ptr(buf.as_ptr()) }
                    .to_string_lossy()
                    .into_owned();
                out.push((name, dev));
            }
            out
        }

        pub fn read(&self, dev: Device) -> Reading {
            let get = |f: &dyn Fn(*mut c_uint) -> Ret| {
                let mut v: c_uint = 0;
                (f(&mut v) == 0).then_some(v)
            };
            unsafe {
                Reading {
                    temperature_c: get(&|p| (self.temperature)(dev, 0, p)).map(|v| v as f32),
                    power_w: get(&|p| (self.power)(dev, p)).map(|mw| mw as f32 / 1000.0),
                    fan_percent: get(&|p| (self.fan)(dev, p)).map(|v| v as f32),
                    clock_mhz: get(&|p| (self.clock)(dev, 0, p)).map(|v| v as f32),
                }
            }
        }
    }

    impl Drop for Nvml {
        fn drop(&mut self) {
            unsafe {
                (self.shutdown)();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums_engines_across_processes_and_keeps_the_busiest() {
        let rows = vec![
            (
                "pid_1_luid_0x00000000_0x0000D1B0_phys_0_eng_0_engtype_3D".into(),
                30.0,
            ),
            (
                "pid_2_luid_0x00000000_0x0000D1B0_phys_0_eng_0_engtype_3D".into(),
                25.0,
            ),
            (
                "pid_2_luid_0x00000000_0x0000D1B0_phys_0_eng_3_engtype_VideoDecode".into(),
                40.0,
            ),
            (
                "pid_9_luid_0x00000000_0x0000AAAA_phys_0_eng_0_engtype_3D".into(),
                7.0,
            ),
        ];
        let usage = engine_usage(&rows);
        assert_eq!(usage["luid_0x00000000_0x0000d1b0"], 55.0);
        assert_eq!(usage["luid_0x00000000_0x0000aaaa"], 7.0);
    }

    #[test]
    fn extracts_and_sums_gpu_usage_per_pid() {
        let rows = vec![
            (
                "pid_42_luid_0x00000000_0x0000D1B0_phys_0_eng_0_engtype_3D".into(),
                25.5,
            ),
            (
                "PID_42_luid_0x00000000_0x0000D1B0_phys_0_eng_3_engtype_VideoDecode".into(),
                14.5,
            ),
            (
                "pid_77_luid_0x00000000_0x0000D1B0_phys_0_eng_0_engtype_3D".into(),
                80.0,
            ),
            (
                "pid_77_luid_0x00000000_0x0000D1B0_phys_0_eng_1_engtype_Copy".into(),
                50.0,
            ),
            (
                "pid_99_luid_0x00000000_0x0000D1B0_phys_0_eng_0_engtype_3D".into(),
                0.0,
            ),
            (
                "pid_0_luid_0x00000000_0x0000D1B0_phys_0_eng_0_engtype_3D".into(),
                12.0,
            ),
            (
                "pid_bad_luid_0x00000000_0x0000D1B0_phys_0_eng_0_engtype_3D".into(),
                10.0,
            ),
            (
                "pid_55_luid_0x00000000_0x0000D1B0_phys_0_eng_0_engtype_3D".into(),
                f64::NAN,
            ),
        ];
        let pids = pid_usage(&rows);
        assert_eq!(pids.len(), 2);
        assert!((pids[&42] - 40.0).abs() < 0.001);
        assert_eq!(pids[&77], 100.0);
        assert!(!pids.contains_key(&99));
        assert!(!pids.contains_key(&0));
        assert!(!pids.contains_key(&55));
    }

    #[test]
    fn reads_adapter_memory_by_luid() {
        let rows = vec![("luid_0x00000000_0x0000D1B0_phys_0".into(), 6.5e9)];
        assert_eq!(
            adapter_memory(rows)["luid_0x00000000_0x0000d1b0"],
            6_500_000_000
        );
    }

    #[test]
    fn field_skips_engtype() {
        let s = "pid_2_luid_0x0_0x1_phys_0_eng_3_engtype_videodecode";
        assert_eq!(field(s, "eng_"), Some("3"));
        assert_eq!(field(s, "phys_"), Some("0"));
    }

    #[test]
    fn luid_key_matches_counter_spelling() {
        assert_eq!(luid_key(0, 0xD1B0), "luid_0x00000000_0x0000d1b0");
        assert_eq!(
            instance_luid("pid_1_luid_0x00000000_0x0000D1B0_phys_0").unwrap(),
            luid_key(0, 0xD1B0)
        );
    }
}
