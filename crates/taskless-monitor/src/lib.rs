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
mod mem;
mod net;
mod pdh;

use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CpuStats {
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
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub cpu: CpuStats,
    pub memory: MemoryStats,
    /// Discrete GPUs first, then integrated ones.
    pub gpus: Vec<GpuStats>,
    pub network: NetworkStats,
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
}

impl Sampler {
    /// Opens all sources. Rate counters need two readings, so the first
    /// [`sample`](Self::sample) should come at least ~100 ms after this.
    pub fn new() -> Self {
        Self {
            cpu: cpu::Cpu::new(),
            gpu: gpu::Gpu::new(),
            net: net::Net::new(),
        }
    }

    pub fn sample(&mut self) -> Snapshot {
        Snapshot {
            cpu: self.cpu.as_mut().map(|c| c.sample()).unwrap_or_default(),
            memory: mem::sample(),
            gpus: self.gpu.sample(),
            network: self.net.sample(),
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
            loop {
                let wait = next.saturating_duration_since(Instant::now());
                match rx.recv_timeout(wait) {
                    Ok(Command::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                    Ok(Command::SetInterval(i)) => {
                        interval = i.max(Duration::from_millis(100));
                        next = Instant::now() + interval;
                        continue;
                    }
                    Ok(Command::SampleNow) => {}
                    Err(RecvTimeoutError::Timeout) => {}
                }
                on_sample(sampler.sample());
                next = Instant::now() + interval;
            }
        })
        .expect("spawn monitor thread");
    Monitor {
        tx,
        thread: Some(thread),
    }
}
