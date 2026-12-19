//! Prints a few readings, to check the counters on a real machine.
use std::time::Duration;

fn main() {
    let mut sampler = taskless_monitor::Sampler::new();
    for _ in 0..3 {
        std::thread::sleep(Duration::from_secs(1));
        let s = sampler.sample();
        println!(
            "CPU {:.1}% ({} threads, {:?} MHz) | RAM {:.1}% of {:.1} GiB | net down {:.1} KB/s up {:.1} KB/s",
            s.cpu.usage,
            s.cpu.per_core.len(),
            s.cpu.frequency_mhz.map(|f| f.round()),
            s.memory.usage(),
            s.memory.total_bytes as f64 / (1u64 << 30) as f64,
            s.network.rx_bytes_per_sec / 1e3,
            s.network.tx_bytes_per_sec / 1e3,
        );
        for g in &s.gpus {
            println!(
                "  GPU {} (integrated: {}) {:.1}% | VRAM {:.2}/{:.2} GiB | {:?} C {:?} W fan {:?}% {:?} MHz",
                g.name,
                g.integrated,
                g.usage,
                g.dedicated_used_bytes as f64 / (1u64 << 30) as f64,
                g.dedicated_total_bytes as f64 / (1u64 << 30) as f64,
                g.temperature_c,
                g.power_w,
                g.fan_percent,
                g.clock_mhz,
            );
        }
    }
}
