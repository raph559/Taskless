//! Prints a few readings, to check the counters on a real machine.
use std::time::Duration;
use taskless_monitor::{History, Snapshot};

fn print_snapshot(label: &str, s: &Snapshot) {
    let gib = (1u64 << 30) as f64;
    let mib = (1u64 << 20) as f64;
    println!("[{label}]");
    println!(
        "  CPU: {} | {:.1}% ({} threads, {:?} MHz)",
        if s.cpu.name.is_empty() {
            "(unknown)"
        } else {
            &s.cpu.name
        },
        s.cpu.usage,
        s.cpu.per_core.len(),
        s.cpu.frequency_mhz.map(|f| f.round()),
    );
    println!(
        "  RAM: {:.1}% | used {:.2}/{:.2} GiB | avail {:.2} GiB | commit {:.2}/{:.2} GiB | cached {:.2} GiB",
        s.memory.usage(),
        s.memory.used_bytes as f64 / gib,
        s.memory.total_bytes as f64 / gib,
        s.memory.available_bytes as f64 / gib,
        s.memory.commit_used_bytes as f64 / gib,
        s.memory.commit_total_bytes as f64 / gib,
        s.memory.cached_bytes as f64 / gib,
    );
    let kind = if s.network.is_wifi {
        "Wi-Fi"
    } else {
        "Ethernet"
    };
    println!(
        "  NET: connected={} iface={} ({}) link={:.0} Mbps | down {:.1} KB/s up {:.1} KB/s | total down {:.2} GiB up {:.2} GiB",
        s.network.connected,
        if s.network.interface_name.is_empty() {
            "(none)"
        } else {
            &s.network.interface_name
        },
        kind,
        s.network.link_speed_bps as f64 / 1e6,
        s.network.rx_bytes_per_sec / 1e3,
        s.network.tx_bytes_per_sec / 1e3,
        s.network.total_rx_bytes as f64 / gib,
        s.network.total_tx_bytes as f64 / gib,
    );
    for g in &s.gpus {
        println!(
            "  GPU: {} (integrated: {}) {:.1}% | VRAM {:.2}/{:.2} GiB | {:?} C {:?} W fan {:?}% {:?} MHz",
            g.name,
            g.integrated,
            g.usage,
            g.dedicated_used_bytes as f64 / gib,
            g.dedicated_total_bytes as f64 / gib,
            g.temperature_c,
            g.power_w,
            g.fan_percent,
            g.clock_mhz,
        );
    }
    if !s.top_cpu.is_empty() || !s.top_memory.is_empty() || !s.top_gpu.is_empty() {
        println!("  Top CPU:");
        for p in &s.top_cpu {
            println!(
                "    pid {:>6} {:<24} {:5.1}% CPU | {:7.1} MiB | {:5.1}% GPU",
                p.pid,
                p.name,
                p.cpu_percent,
                p.memory_bytes as f64 / mib,
                p.gpu_percent,
            );
        }
        println!("  Top Memory:");
        for p in &s.top_memory {
            println!(
                "    pid {:>6} {:<24} {:7.1} MiB | {:5.1}% CPU | {:5.1}% GPU",
                p.pid,
                p.name,
                p.memory_bytes as f64 / mib,
                p.cpu_percent,
                p.gpu_percent,
            );
        }
        println!("  Top GPU:");
        if s.top_gpu.is_empty() {
            println!("    (none active)");
        } else {
            for p in &s.top_gpu {
                println!(
                    "    pid {:>6} {:<24} {:5.1}% GPU | {:5.1}% CPU | {:7.1} MiB",
                    p.pid,
                    p.name,
                    p.gpu_percent,
                    p.cpu_percent,
                    p.memory_bytes as f64 / mib,
                );
            }
        }
    }
}

fn main() {
    let mut sampler = taskless_monitor::Sampler::new();
    let mut history = History::new();

    for i in 1..=2 {
        std::thread::sleep(Duration::from_secs(1));
        let s = sampler.sample();
        history.push(&s);
        print_snapshot(&format!("sample {i} (details off)"), &s);
    }

    sampler.set_details(true);
    std::thread::sleep(Duration::from_secs(1));
    let s = sampler.sample();
    history.push(&s);
    print_snapshot("sample 3 (details on)", &s);
    println!(
        "History len={} | cpu={:?} | mem={:?}",
        history.len(),
        history.cpu(),
        history.memory()
    );
}
