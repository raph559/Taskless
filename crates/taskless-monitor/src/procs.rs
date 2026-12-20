//! On-demand per-process CPU, working-set memory and GPU usage.
//!
//! Uses a single `NtQuerySystemInformation(SystemProcessInformation)` call so
//! elevated and protected processes are visible without per-process handles.
//! Nothing runs unless `set_enabled(true)` has been called.

use crate::ProcessUsage;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::time::{Duration, Instant};
use windows::Win32::System::LibraryLoader::{
    GetModuleHandleW, GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::Win32::System::Threading::{ALL_PROCESSOR_GROUPS, GetActiveProcessorCount};
use windows::core::{PCSTR, w};

const SYSTEM_PROCESS_INFORMATION_CLASS: u32 = 5;
const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004u32 as i32;
const TOP_LIMIT: usize = 5;
const MIN_CPU_DELTA: Duration = Duration::from_millis(50);
const INITIAL_BUF_BYTES: usize = 256 * 1024;
const MAX_QUERY_RETRIES: usize = 6;
const MAX_NAME_CHARS: usize = 512;

type NtQuerySystemInformationFn = unsafe extern "system" fn(
    system_information_class: u32,
    system_information: *mut c_void,
    system_information_length: u32,
    return_length: *mut u32,
) -> i32;

#[repr(C)]
#[derive(Clone, Copy)]
struct UnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: *const u16,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SystemProcessInformation {
    next_entry_offset: u32,
    number_of_threads: u32,
    working_set_private_size: i64,
    hard_fault_count: u32,
    number_of_threads_high_watermark: u32,
    cycle_time: u64,
    create_time: i64,
    user_time: i64,
    kernel_time: i64,
    image_name: UnicodeString,
    base_priority: i32,
    unique_process_id: usize,
    inherited_from_unique_process_id: usize,
    handle_count: u32,
    session_id: u32,
    unique_process_key: usize,
    peak_virtual_size: usize,
    virtual_size: usize,
    page_fault_count: u32,
    peak_working_set_size: usize,
    working_set_size: usize,
    quota_peak_paged_pool_usage: usize,
    quota_paged_pool_usage: usize,
    quota_peak_non_paged_pool_usage: usize,
    quota_non_paged_pool_usage: usize,
    pagefile_usage: usize,
    peak_pagefile_usage: usize,
    private_page_count: usize,
    io_counters: [i64; 6],
}

#[derive(Clone, Debug)]
struct RawProcess {
    pid: u32,
    create_time: i64,
    name: String,
    cpu_time_100ns: u64,
    working_set_bytes: u64,
}

#[derive(Clone, Debug, Default)]
pub struct TopProcesses {
    pub top_cpu: Vec<ProcessUsage>,
    pub top_memory: Vec<ProcessUsage>,
    pub top_gpu: Vec<ProcessUsage>,
}

pub struct Procs {
    enabled: bool,
    query_fn: Option<Option<NtQuerySystemInformationFn>>,
    logical_cores: u32,
    buf: Vec<u64>,
    prev: HashMap<u32, (i64, u64)>,
    prev_at: Option<Instant>,
    cached_rows: Option<Vec<RawProcess>>,
}

impl Procs {
    pub fn new() -> Self {
        Self {
            enabled: false,
            query_fn: None,
            logical_cores: 0,
            buf: Vec::new(),
            prev: HashMap::new(),
            prev_at: None,
            cached_rows: None,
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        if enabled == self.enabled {
            return;
        }
        self.enabled = enabled;
        if !enabled {
            self.clear();
            return;
        }
        // Prime CPU time baseline so the next sample >= MIN_CPU_DELTA has CPU%,
        // and cache the rows so an immediate sample avoids a duplicate syscall.
        if let Some(rows) = self.query() {
            self.prev = snapshot_times(&rows);
            self.prev_at = Some(Instant::now());
            self.cached_rows = Some(rows);
        }
    }

    pub fn sample(&mut self, gpu_by_pid: &HashMap<u32, f32>) -> TopProcesses {
        if !self.enabled {
            return TopProcesses::default();
        }
        let now = Instant::now();
        let elapsed = self.prev_at.map(|at| now.duration_since(at));
        if let Some(dt) = elapsed
            && dt >= MIN_CPU_DELTA
        {
            self.cached_rows = None;
            let Some(rows) = self.query() else {
                return TopProcesses::default();
            };
            let cores = self.cores();
            let top = rank_processes(&rows, Some(&self.prev), dt, cores, gpu_by_pid);
            self.prev = snapshot_times(&rows);
            self.prev_at = Some(now);
            return top;
        }

        let rows = match self.cached_rows.take() {
            Some(rows) => rows,
            None => match self.query() {
                Some(rows) => rows,
                None => return TopProcesses::default(),
            },
        };
        if self.prev_at.is_none() {
            self.prev = snapshot_times(&rows);
            self.prev_at = Some(now);
        }
        let cores = self.cores();
        rank_processes(&rows, None, Duration::ZERO, cores, gpu_by_pid)
    }

    fn clear(&mut self) {
        self.prev.clear();
        self.prev.shrink_to_fit();
        self.prev_at = None;
        self.cached_rows = None;
        self.buf = Vec::new();
    }

    fn cores(&mut self) -> u32 {
        if self.logical_cores == 0 {
            let active = unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) };
            self.logical_cores = if active > 0 {
                active
            } else {
                std::thread::available_parallelism()
                    .map(|n| n.get() as u32)
                    .unwrap_or(1)
            }
            .max(1);
        }
        self.logical_cores
    }

    fn resolve_query_fn(&mut self) -> Option<NtQuerySystemInformationFn> {
        *self.query_fn.get_or_insert_with(load_nt_query)
    }

    fn query(&mut self) -> Option<Vec<RawProcess>> {
        let query_fn = self.resolve_query_fn()?;
        if self.buf.is_empty() {
            self.buf.resize(INITIAL_BUF_BYTES / size_of::<u64>(), 0);
        }
        for _ in 0..MAX_QUERY_RETRIES {
            let buf_bytes = self.buf.len() * size_of::<u64>();
            let Ok(buf_len) = u32::try_from(buf_bytes) else {
                return None;
            };
            let mut ret_len = 0u32;
            let status = unsafe {
                query_fn(
                    SYSTEM_PROCESS_INFORMATION_CLASS,
                    self.buf.as_mut_ptr().cast(),
                    buf_len,
                    &mut ret_len,
                )
            };
            if status >= 0 {
                let valid_bytes = if ret_len > 0 {
                    (ret_len as usize).min(buf_bytes)
                } else {
                    buf_bytes
                };
                return Some(parse_process_buffer(&self.buf, valid_bytes));
            }
            if status != STATUS_INFO_LENGTH_MISMATCH {
                return None;
            }
            let needed = (ret_len as usize)
                .saturating_add(64 * 1024)
                .max(buf_bytes.saturating_mul(2));
            let words = needed.div_ceil(size_of::<u64>());
            self.buf.resize(words, 0);
        }
        None
    }
}

fn load_nt_query() -> Option<NtQuerySystemInformationFn> {
    unsafe {
        let module = GetModuleHandleW(w!("ntdll.dll"))
            .or_else(|_| LoadLibraryExW(w!("ntdll.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32))
            .ok()?;
        let proc = GetProcAddress(module, PCSTR(c"NtQuerySystemInformation".as_ptr().cast()))?;
        Some(std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            NtQuerySystemInformationFn,
        >(proc))
    }
}

fn parse_process_buffer(buf: &[u64], byte_len: usize) -> Vec<RawProcess> {
    let base = buf.as_ptr().cast::<u8>();
    let base_addr = base as usize;
    let end_addr = base_addr.saturating_add(byte_len);
    let mut rows = Vec::new();
    let mut offset = 0usize;

    loop {
        if offset.saturating_add(size_of::<SystemProcessInformation>()) > byte_len {
            break;
        }
        let entry = unsafe {
            std::ptr::read_unaligned(base.add(offset).cast::<SystemProcessInformation>())
        };
        let pid = entry.unique_process_id as u32;
        let cpu_time_100ns = entry
            .kernel_time
            .max(0)
            .saturating_add(entry.user_time.max(0)) as u64;
        let name = read_unicode_name(pid, entry.image_name, base_addr, end_addr);
        rows.push(RawProcess {
            pid,
            create_time: entry.create_time,
            name,
            cpu_time_100ns,
            working_set_bytes: entry.working_set_size as u64,
        });
        if entry.next_entry_offset == 0 {
            break;
        }
        let step = entry.next_entry_offset as usize;
        if step < size_of::<SystemProcessInformation>() || offset.saturating_add(step) > byte_len {
            break;
        }
        offset += step;
    }
    rows
}

fn read_unicode_name(pid: u32, name: UnicodeString, base_addr: usize, end_addr: usize) -> String {
    let raw = if !name.buffer.is_null() && name.length >= 2 {
        let ptr_addr = name.buffer as usize;
        let byte_len = (name.length as usize) & !1;
        let max_bytes = MAX_NAME_CHARS * size_of::<u16>();
        let clamped_bytes = byte_len.min(max_bytes);
        if ptr_addr >= base_addr
            && ptr_addr.saturating_add(clamped_bytes) <= end_addr
            && ptr_addr.is_multiple_of(align_of::<u16>())
        {
            let slice =
                unsafe { std::slice::from_raw_parts(name.buffer, clamped_bytes / size_of::<u16>()) };
            let len = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
            String::from_utf16_lossy(&slice[..len])
        } else {
            String::new()
        }
    } else {
        String::new()
    };
    display_name(pid, &raw)
}

fn snapshot_times(rows: &[RawProcess]) -> HashMap<u32, (i64, u64)> {
    rows.iter()
        .map(|r| (r.pid, (r.create_time, r.cpu_time_100ns)))
        .collect()
}

pub(crate) fn display_name(pid: u32, raw: &str) -> String {
    let cleaned = clean_process_name(raw);
    if !cleaned.is_empty() {
        return cleaned;
    }
    match pid {
        0 => "System Idle Process".to_string(),
        4 => "System".to_string(),
        _ => format!("PID {pid}"),
    }
}

pub(crate) fn clean_process_name(raw: &str) -> String {
    let base = raw.rsplit(['\\', '/']).next().unwrap_or(raw).trim();
    let bytes = base.as_bytes();
    if bytes.len() > 4 && bytes[bytes.len() - 4..].eq_ignore_ascii_case(b".exe") {
        base[..base.len() - 4].to_string()
    } else {
        base.to_string()
    }
}

fn rank_processes(
    rows: &[RawProcess],
    prev: Option<&HashMap<u32, (i64, u64)>>,
    elapsed: Duration,
    logical_cores: u32,
    gpu_by_pid: &HashMap<u32, f32>,
) -> TopProcesses {
    let elapsed_100ns = elapsed.as_nanos() as f64 / 100.0;
    let denom = elapsed_100ns * logical_cores.max(1) as f64;
    let mut seen_pids = HashSet::with_capacity(rows.len());
    let mut entries = Vec::with_capacity(rows.len());

    for row in rows {
        // Skip PID 0 (System Idle Process).
        if row.pid == 0 {
            continue;
        }
        seen_pids.insert(row.pid);
        let cpu_percent = match prev {
            Some(prev_map) if denom > 0.0 => match prev_map.get(&row.pid) {
                Some(&(old_create, old_time)) if old_create == row.create_time => {
                    let delta = row.cpu_time_100ns.saturating_sub(old_time);
                    ((delta as f64 / denom) * 100.0).clamp(0.0, 100.0) as f32
                }
                _ => 0.0,
            },
            _ => 0.0,
        };
        let gpu_percent = gpu_by_pid
            .get(&row.pid)
            .copied()
            .unwrap_or(0.0)
            .clamp(0.0, 100.0);
        entries.push(ProcessUsage {
            pid: row.pid,
            name: row.name.clone(),
            cpu_percent,
            memory_bytes: row.working_set_bytes,
            gpu_percent,
        });
    }

    // Preserve active GPU PIDs even if the process exited between PDH and NT queries.
    for (&pid, &gpu) in gpu_by_pid {
        if pid == 0 || gpu <= 0.0 || !gpu.is_finite() || seen_pids.contains(&pid) {
            continue;
        }
        entries.push(ProcessUsage {
            pid,
            name: display_name(pid, ""),
            cpu_percent: 0.0,
            memory_bytes: 0,
            gpu_percent: gpu.clamp(0.0, 100.0),
        });
    }

    let mut top_cpu: Vec<ProcessUsage> = entries
        .iter()
        .filter(|p| p.cpu_percent > 0.0)
        .cloned()
        .collect();
    top_cpu.sort_by(|a, b| {
        b.cpu_percent
            .total_cmp(&a.cpu_percent)
            .then_with(|| a.pid.cmp(&b.pid))
    });
    top_cpu.truncate(TOP_LIMIT);

    let mut top_memory: Vec<ProcessUsage> = entries
        .iter()
        .filter(|p| p.memory_bytes > 0)
        .cloned()
        .collect();
    top_memory.sort_by(|a, b| {
        b.memory_bytes
            .cmp(&a.memory_bytes)
            .then_with(|| a.pid.cmp(&b.pid))
    });
    top_memory.truncate(TOP_LIMIT);

    let mut top_gpu: Vec<ProcessUsage> = entries
        .iter()
        .filter(|p| p.gpu_percent > 0.0)
        .cloned()
        .collect();
    top_gpu.sort_by(|a, b| {
        b.gpu_percent
            .total_cmp(&a.gpu_percent)
            .then_with(|| a.pid.cmp(&b.pid))
    });
    top_gpu.truncate(TOP_LIMIT);

    TopProcesses {
        top_cpu,
        top_memory,
        top_gpu,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(pid: u32, create_time: i64, name: &str, cpu_ms: u64, mem_mib: u64) -> RawProcess {
        RawProcess {
            pid,
            create_time,
            name: display_name(pid, name),
            cpu_time_100ns: cpu_ms * 10_000,
            working_set_bytes: mem_mib << 20,
        }
    }

    #[test]
    fn cleans_process_names_and_handles_unicode_and_fallbacks() {
        assert_eq!(clean_process_name("chrome.exe"), "chrome");
        assert_eq!(clean_process_name("Code.EXE"), "Code");
        assert_eq!(clean_process_name("  msedge.Exe  "), "msedge");
        assert_eq!(clean_process_name("C:\\Windows\\dwm.exe"), "dwm");
        assert_eq!(clean_process_name("MemCompression"), "MemCompression");
        assert_eq!(clean_process_name(".exe"), ".exe");
        assert_eq!(clean_process_name("café"), "café");
        assert_eq!(clean_process_name("café.exe"), "café");
        assert_eq!(display_name(4, ""), "System");
        assert_eq!(display_name(1234, ""), "PID 1234");
    }

    #[test]
    fn computes_cpu_deltas_skips_idle_and_ranks_top_five() {
        let prev_rows = vec![
            raw(0, 0, "", 10_000, 1),
            raw(10, 100, "alpha.exe", 1_000, 100),
            raw(20, 100, "beta.exe", 2_000, 200),
            raw(30, 100, "gamma.exe", 3_000, 300),
            raw(40, 100, "delta.exe", 4_000, 400),
            raw(50, 100, "epsilon.exe", 5_000, 500),
            raw(60, 100, "zeta.exe", 6_000, 600),
            raw(70, 100, "zero.exe", 7_000, 0),
        ];
        let prev = snapshot_times(&prev_rows);

        // Over 1 second across 4 logical cores (= 4000 ms total capacity):
        //   PID 0:  +3000 ms (must be skipped!)
        //   PID 10: +1000 ms => 25.0%
        //   PID 20: +2000 ms => 50.0%
        //   PID 30: +400 ms  => 10.0%
        //   PID 40: +200 ms  => 5.0%
        //   PID 50: +100 ms  => 2.5%
        //   PID 60: +600 ms  => 15.0%
        //   PID 70: +0 ms    => 0.0% (filtered out of top_cpu and top_memory)
        let curr = vec![
            raw(0, 0, "", 13_000, 9_999),
            raw(10, 100, "alpha.exe", 2_000, 100),
            raw(20, 100, "beta.exe", 4_000, 200),
            raw(30, 100, "gamma.exe", 3_400, 300),
            raw(40, 100, "delta.exe", 4_200, 400),
            raw(50, 100, "epsilon.exe", 5_100, 500),
            raw(60, 100, "zeta.exe", 6_600, 600),
            raw(70, 100, "zero.exe", 7_000, 0),
        ];
        let gpu = HashMap::from([
            (20, 42.5),
            (60, 12.0),
            (70, 0.0),
            (999, 8.0), // exited process still reported by PDH
        ]);

        let top = rank_processes(&curr, Some(&prev), Duration::from_secs(1), 4, &gpu);

        let cpu_pids: Vec<u32> = top.top_cpu.iter().map(|p| p.pid).collect();
        assert_eq!(cpu_pids, vec![20, 10, 60, 30, 40]);
        assert!((top.top_cpu[0].cpu_percent - 50.0).abs() < 0.001);
        assert!((top.top_cpu[1].cpu_percent - 25.0).abs() < 0.001);
        assert!((top.top_cpu[2].cpu_percent - 15.0).abs() < 0.001);
        assert_eq!(top.top_cpu[0].name, "beta");

        let mem_pids: Vec<u32> = top.top_memory.iter().map(|p| p.pid).collect();
        assert_eq!(mem_pids, vec![60, 50, 40, 30, 20]);
        assert_eq!(top.top_memory[0].memory_bytes, 600 << 20);

        let gpu_pids: Vec<u32> = top.top_gpu.iter().map(|p| p.pid).collect();
        assert_eq!(gpu_pids, vec![20, 60, 999]);
        assert!((top.top_gpu[0].gpu_percent - 42.5).abs() < 0.001);
        assert_eq!(top.top_gpu[2].name, "PID 999");
    }

    #[test]
    fn ignores_cpu_delta_when_pid_is_reused() {
        let prev = HashMap::from([(42, (1000, 50_000_000))]);
        let curr = vec![raw(42, 2000, "reused.exe", 6_000, 64)];
        let top = rank_processes(&curr, Some(&prev), Duration::from_secs(1), 4, &HashMap::new());
        assert!(top.top_cpu.is_empty());
        assert_eq!(top.top_memory.len(), 1);
    }

    #[test]
    fn disabled_procs_performs_no_work() {
        let mut procs = Procs::new();
        assert!(!procs.is_enabled());
        let top = procs.sample(&HashMap::from([(10, 50.0)]));
        assert!(top.top_cpu.is_empty());
        assert!(top.top_memory.is_empty());
        assert!(top.top_gpu.is_empty());
        assert!(procs.buf.is_empty());
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn system_process_information_layout_matches_windows_abi() {
        assert_eq!(size_of::<SystemProcessInformation>(), 256);
        assert_eq!(std::mem::offset_of!(SystemProcessInformation, create_time), 0x20);
        assert_eq!(std::mem::offset_of!(SystemProcessInformation, user_time), 0x28);
        assert_eq!(std::mem::offset_of!(SystemProcessInformation, kernel_time), 0x30);
        assert_eq!(std::mem::offset_of!(SystemProcessInformation, image_name), 0x38);
        assert_eq!(std::mem::offset_of!(SystemProcessInformation, unique_process_id), 0x50);
        assert_eq!(std::mem::offset_of!(SystemProcessInformation, working_set_size), 0x90);
    }

    #[test]
    fn live_nt_query_finds_current_process() {
        let mut procs = Procs::new();
        let rows = procs.query().expect("NtQuerySystemInformation should succeed");
        let me = std::process::id();
        let found = rows.iter().find(|r| r.pid == me).expect("current PID present");
        assert!(!found.name.is_empty());
        assert!(found.working_set_bytes > 0);
    }
}
