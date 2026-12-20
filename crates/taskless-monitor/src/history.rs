//! Fixed 60-sample ring buffer of recent hardware snapshots for sparkline charts.

use crate::Snapshot;
use std::collections::VecDeque;

#[derive(Clone, Debug, Default)]
struct Point {
    cpu: f32,
    memory: f32,
    gpus: Vec<f32>,
    net_rx: f64,
    net_tx: f64,
}

impl Point {
    fn from_snapshot(s: &Snapshot) -> Self {
        Self {
            cpu: s.cpu.usage,
            memory: s.memory.usage(),
            gpus: s.gpus.iter().map(|g| g.usage).collect(),
            net_rx: s.network.rx_bytes_per_sec,
            net_tx: s.network.tx_bytes_per_sec,
        }
    }
}

/// Fixed-capacity ring buffer retaining up to 60 recent samples (oldest first).
#[derive(Clone, Debug)]
pub struct History {
    points: VecDeque<Point>,
}

impl History {
    pub const CAPACITY: usize = 60;

    pub fn new() -> Self {
        Self {
            points: VecDeque::with_capacity(Self::CAPACITY),
        }
    }

    pub fn push(&mut self, s: &Snapshot) {
        if self.points.len() == Self::CAPACITY {
            self.points.pop_front();
        }
        self.points.push_back(Point::from_snapshot(s));
    }

    pub fn len(&self) -> usize {
        self.points.len()
    }

    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }

    pub fn cpu(&self) -> Vec<f32> {
        self.points.iter().map(|p| p.cpu).collect()
    }

    pub fn memory(&self) -> Vec<f32> {
        self.points.iter().map(|p| p.memory).collect()
    }

    pub fn gpu(&self, index: usize) -> Vec<f32> {
        self.points
            .iter()
            .map(|p| p.gpus.get(index).copied().unwrap_or(0.0))
            .collect()
    }

    pub fn net_rx(&self) -> Vec<f64> {
        self.points.iter().map(|p| p.net_rx).collect()
    }

    pub fn net_tx(&self) -> Vec<f64> {
        self.points.iter().map(|p| p.net_tx).collect()
    }
}

impl Default for History {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CpuStats, GpuStats, MemoryStats, NetworkStats};

    fn make_snapshot(i: usize) -> Snapshot {
        Snapshot {
            cpu: CpuStats {
                usage: i as f32,
                ..Default::default()
            },
            memory: MemoryStats {
                used_bytes: i as u64,
                total_bytes: 100,
                ..Default::default()
            },
            gpus: vec![
                GpuStats {
                    usage: (i * 2) as f32,
                    ..Default::default()
                },
                GpuStats {
                    usage: (i * 3) as f32,
                    ..Default::default()
                },
            ],
            network: NetworkStats {
                rx_bytes_per_sec: (i * 100) as f64,
                tx_bytes_per_sec: (i * 10) as f64,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn empty_history_returns_empty_series() {
        let h = History::new();
        assert!(h.is_empty());
        assert_eq!(h.len(), 0);
        assert!(h.cpu().is_empty());
        assert!(h.memory().is_empty());
        assert!(h.gpu(0).is_empty());
        assert!(h.net_rx().is_empty());
        assert!(h.net_tx().is_empty());
    }

    #[test]
    fn wraps_after_sixty_samples_in_oldest_to_newest_order() {
        let mut h = History::new();
        for i in 0..85 {
            h.push(&make_snapshot(i));
        }
        assert!(!h.is_empty());
        assert_eq!(h.len(), History::CAPACITY);

        let expected_cpu: Vec<f32> = (25..85).map(|i| i as f32).collect();
        let expected_mem: Vec<f32> = (25..85).map(|i| i as f32).collect();
        let expected_gpu0: Vec<f32> = (25..85).map(|i| (i * 2) as f32).collect();
        let expected_gpu1: Vec<f32> = (25..85).map(|i| (i * 3) as f32).collect();
        let expected_gpu2: Vec<f32> = vec![0.0; 60];
        let expected_rx: Vec<f64> = (25..85).map(|i| (i * 100) as f64).collect();
        let expected_tx: Vec<f64> = (25..85).map(|i| (i * 10) as f64).collect();

        assert_eq!(h.cpu(), expected_cpu);
        assert_eq!(h.memory(), expected_mem);
        assert_eq!(h.gpu(0), expected_gpu0);
        assert_eq!(h.gpu(1), expected_gpu1);
        assert_eq!(h.gpu(2), expected_gpu2);
        assert_eq!(h.net_rx(), expected_rx);
        assert_eq!(h.net_tx(), expected_tx);
    }

    #[test]
    fn handles_varying_gpu_counts_across_samples() {
        let mut h = History::new();
        h.push(&Snapshot::default());
        h.push(&make_snapshot(10));
        assert_eq!(h.len(), 2);
        assert_eq!(h.gpu(0), vec![0.0, 20.0]);
        assert_eq!(h.gpu(1), vec![0.0, 30.0]);
        assert_eq!(h.gpu(5), vec![0.0, 0.0]);
    }
}
