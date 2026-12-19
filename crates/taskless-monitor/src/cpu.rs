use crate::CpuStats;
use crate::pdh::{Counter, Query};

pub struct Cpu {
    query: Query,
    total: Counter,
    cores: Option<Counter>,
    base_mhz: Option<Counter>,
    performance: Option<Counter>,
}

impl Cpu {
    pub fn new() -> Option<Self> {
        let query = Query::new()?;
        // "% Processor Utility" matches Task Manager on Windows 8 and later;
        // "% Processor Time" is the fallback for older counter sets.
        let (total, cores) = match query.add(r"\Processor Information(_Total)\% Processor Utility")
        {
            Some(total) => (
                total,
                query.add(r"\Processor Information(*)\% Processor Utility"),
            ),
            None => (
                query.add(r"\Processor(_Total)\% Processor Time")?,
                query.add(r"\Processor(*)\% Processor Time"),
            ),
        };
        let base_mhz = query.add(r"\Processor Information(_Total)\Processor Frequency");
        let performance = query.add(r"\Processor Information(_Total)\% Processor Performance");
        query.collect();
        Some(Self {
            query,
            total,
            cores,
            base_mhz,
            performance,
        })
    }

    pub fn sample(&mut self) -> CpuStats {
        self.query.collect();
        let usage = self.total.value().unwrap_or(0.0).clamp(0.0, 100.0) as f32;
        let per_core = self
            .cores
            .map(|c| order_cores(c.array()))
            .unwrap_or_default();
        let frequency_mhz = match (
            self.base_mhz.and_then(|c| c.value()),
            self.performance.and_then(|c| c.value()),
        ) {
            (Some(base), Some(perf)) if base > 0.0 => Some((base * perf / 100.0) as f32),
            (Some(base), None) if base > 0.0 => Some(base as f32),
            _ => None,
        };
        CpuStats {
            usage,
            per_core,
            frequency_mhz,
        }
    }
}

/// Drops the `_Total` rows and sorts instances like "0,3" or "3" numerically.
pub(crate) fn order_cores(rows: Vec<(String, f64)>) -> Vec<f32> {
    let mut cores: Vec<((u32, u32), f32)> = rows
        .into_iter()
        .filter(|(name, _)| !name.contains("_Total"))
        .filter_map(|(name, v)| {
            let key = match name.split_once(',') {
                Some((group, idx)) => (group.trim().parse().ok()?, idx.trim().parse().ok()?),
                None => (0, name.trim().parse().ok()?),
            };
            Some((key, v.clamp(0.0, 100.0) as f32))
        })
        .collect();
    cores.sort_by_key(|(k, _)| *k);
    cores.into_iter().map(|(_, v)| v).collect()
}

#[cfg(test)]
mod tests {
    use super::order_cores;

    #[test]
    fn orders_processor_information_instances() {
        let rows = vec![
            ("0,10".to_string(), 5.0),
            ("_Total".to_string(), 50.0),
            ("0,2".to_string(), 20.0),
            ("0,_Total".to_string(), 50.0),
            ("0,0".to_string(), 150.0),
        ];
        assert_eq!(order_cores(rows), vec![100.0, 20.0, 5.0]);
    }

    #[test]
    fn orders_plain_processor_instances() {
        let rows = vec![("1".to_string(), 1.0), ("0".to_string(), 0.5)];
        assert_eq!(order_cores(rows), vec![0.5, 1.0]);
    }
}
