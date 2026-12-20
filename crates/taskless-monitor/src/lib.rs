//! Hardware sampling for Taskless.
//!
//! A [`Sampler`] reads CPU, memory, GPU and network counters on demand.
//! [`spawn`] runs one on a background thread at a fixed interval and hands
//! each [`Snapshot`] to a callback, which is expected to forward it to the UI
//! thread (for example with `PostMessageW`).
//!
//! Every source is optional: a missing counter or driver yields `None` or an
//! empty list rather than an error, so the bar keeps working on any machine.

mod cpu;
mod gpu;
mod history;
mod mem;
mod net;
mod pdh;
mod procs;

pub use history::History;

use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CpuStats {
    /// Processor brand string from the registry, empty if unavailable.
    pub name: String,
    /// Overall utilisation, 0–100, as Task Manager reports it.
    pub usage: f32,
    /// Utilisation per logical processor, 0–100, in processor order.
    pub per_core: Vec<f32>,
    /// Current effective frequency, when the counters expose it.
    pub frequency_mhz: Option<f32>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MemoryStats {
    pub used_bytes: u64,
    pub total_bytes: u64,
    pub available_bytes: u64,
    pub commit_used_bytes: u64,
    pub commit_total_bytes: u64,
    pub cached_bytes: u64,
}

impl MemoryStats {
    pub fn usage(&self) -> f32 {
        if self.total_bytes == 0 {
            0.0
        } else {
            (self.used_bytes as f64 / self.total_bytes as f64 * 100.0) as f32
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GpuStats {
    pub name: String,
    /// True for an integrated GPU (small dedicated memory carve-out).
    pub integrated: bool,
    /// Busiest engine's utilisation, 0–100, as Task Manager reports it.
    pub usage: f32,
    pub dedicated_used_bytes: u64,
    pub dedicated_total_bytes: u64,
    pub temperature_c: Option<f32>,
    pub power_w: Option<f32>,
    pub fan_percent: Option<f32>,
    pub clock_mhz: Option<f32>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NetworkStats {
    pub rx_bytes_per_sec: f64,
    pub tx_bytes_per_sec: f64,
    pub connected: bool,
    pub interface_name: String,
    pub is_wifi: bool,
    pub link_speed_bps: u64,
    pub total_rx_bytes: u64,
    pub total_tx_bytes: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProcessUsage {
    pub pid: u32,
    pub name: String,
    pub cpu_percent: f32,
    pub memory_bytes: u64,
    pub gpu_percent: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub cpu: CpuStats,
    pub memory: MemoryStats,
    /// Discrete GPUs first, then integrated ones.
    pub gpus: Vec<GpuStats>,
    pub network: NetworkStats,
    /// Top processes by CPU utilisation (empty unless details are enabled).
    pub top_cpu: Vec<ProcessUsage>,
    /// Top processes by working-set memory (empty unless details are enabled).
    pub top_memory: Vec<ProcessUsage>,
    /// Top processes by GPU utilisation (empty unless details are enabled).
    pub top_gpu: Vec<ProcessUsage>,
}

impl Snapshot {
    /// The GPU worth showing in a compact bar: the first discrete one.
    pub fn primary_gpu(&self) -> Option<&GpuStats> {
        self.gpus.first()
    }
}

/// Owns every counter source. Not `Send`: create it on the thread that uses it.
pub struct Sampler {
    cpu: Option<cpu::Cpu>,
    gpu: gpu::Gpu,
    net: net::Net,
    procs: procs::Procs,
}

impl Sampler {
    /// Opens all sources. Rate counters need two readings, so the first
    /// [`sample`](Self::sample) should come at least ~100 ms after this.
    pub fn new() -> Self {
        Self {
            cpu: cpu::Cpu::new(),
            gpu: gpu::Gpu::new(),
            net: net::Net::new(),
            procs: procs::Procs::new(),
        }
    }

    /// Enables or disables per-process sampling (`top_cpu`, `top_memory`,
    /// `top_gpu`). Disabled by default so idle ticks perform zero process
    /// enumeration.
    pub fn set_details(&mut self, enabled: bool) {
        self.procs.set_enabled(enabled);
    }

    pub fn sample(&mut self) -> Snapshot {
        let details = self.procs.is_enabled();
        let (gpus, gpu_pids) = self.gpu.sample(details);
        let top = if details {
            self.procs.sample(&gpu_pids)
        } else {
            procs::TopProcesses::default()
        };
        Snapshot {
            cpu: self.cpu.as_mut().map(|c| c.sample()).unwrap_or_default(),
            memory: mem::sample(),
            gpus,
            network: self.net.sample(),
            top_cpu: top.top_cpu,
            top_memory: top.top_memory,
            top_gpu: top.top_gpu,
        }
    }
}

impl Default for Sampler {
    fn default() -> Self {
        Self::new()
    }
}

enum Command {
    Stop,
    SetInterval(Duration),
    SampleNow,
    SetDetails(bool),
}

/// Handle to the background sampling thread. Dropping it stops the thread.
pub struct Monitor {
    tx: Sender<Command>,
    thread: Option<JoinHandle<()>>,
}

impl Monitor {
    pub fn set_interval(&self, interval: Duration) {
        let _ = self.tx.send(Command::SetInterval(interval));
    }

    /// Takes a reading right away instead of waiting for the next tick.
    pub fn sample_now(&self) {
        let _ = self.tx.send(Command::SampleNow);
    }

    /// Enables or disables per-process sampling. Toggling from `false` to
    /// `true` wakes the monitor thread immediately for a prompt reading.
    pub fn set_details(&self, enabled: bool) {
        let _ = self.tx.send(Command::SetDetails(enabled));
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        let _ = self.tx.send(Command::Stop);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Samples every `interval` on a dedicated thread and calls `on_sample` with
/// each reading. The thread sleeps between readings; it never spins.
pub fn spawn<F>(interval: Duration, on_sample: F) -> Monitor
where
    F: Fn(Snapshot) + Send + 'static,
{
    let (tx, rx) = mpsc::channel();
    let thread = std::thread::Builder::new()
        .name("taskless-monitor".into())
        .spawn(move || {
            let mut sampler = Sampler::new();
            let mut interval = interval.max(Duration::from_millis(100));
            // Let rate counters accumulate a first interval before reading.
            let mut next = Instant::now() + Duration::from_millis(250);
            let mut details_enabled = false;
            loop {
                let wait = next.saturating_duration_since(Instant::now());
                let mut short_followup = false;
                match rx.recv_timeout(wait) {
                    Ok(Command::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                    Ok(Command::SetInterval(i)) => {
                        interval = i.max(Duration::from_millis(100));
                        next = Instant::now() + interval;
                        continue;
                    }
                    Ok(Command::SetDetails(enabled)) => {
                        let was = details_enabled;
                        details_enabled = enabled;
                        sampler.set_details(enabled);
                        if !enabled || was {
                            continue;
                        }
                        short_followup = true;
                    }
                    Ok(Command::SampleNow) => {}
                    Err(RecvTimeoutError::Timeout) => {}
                }
                let snapshot = sampler.sample();
                let needs_followup = short_followup && snapshot.top_cpu.is_empty();
                on_sample(snapshot);
                let step = if needs_followup {
                    interval.min(Duration::from_millis(250))
                } else {
                    interval
                };
                next = Instant::now() + step;
            }
        })
        .expect("spawn monitor thread");
    Monitor {
        tx,
        thread: Some(thread),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitor_set_details_wakes_promptly_and_clears_when_disabled() {
        let (tx, rx) = mpsc::channel();
        let monitor = spawn(Duration::from_secs(60), move |s| {
            let _ = tx.send(s);
        });

        // Initial warm-up sample (~250 ms) has details disabled by default.
        let idle = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("initial sample");
        assert!(idle.top_cpu.is_empty());
        assert!(idle.top_memory.is_empty());
        assert!(idle.top_gpu.is_empty());

        // Enabling details wakes the 60 s sleep immediately.
        let started = Instant::now();
        monitor.set_details(true);
        let prompt = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("prompt detailed sample");
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(!prompt.top_memory.is_empty());

        // Disabling details clears per-process lists on subsequent samples.
        monitor.set_details(false);
        monitor.sample_now();
        // Drain a possible follow-up tick that may have been in flight.
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut cleared = false;
        while Instant::now() < deadline {
            let remain = deadline.saturating_duration_since(Instant::now());
            let Ok(s) = rx.recv_timeout(remain) else {
                break;
            };
            if s.top_cpu.is_empty() && s.top_memory.is_empty() && s.top_gpu.is_empty() {
                cleared = true;
                break;
            }
        }
        assert!(cleared, "expected empty process lists after disabling details");
    }
}
