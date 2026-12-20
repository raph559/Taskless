use crate::MemoryStats;
use windows::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

#[derive(Clone, Copy, Debug)]
struct PerfPages {
    commit_total: u64,
    commit_limit: u64,
    system_cache: u64,
    page_size: u64,
}

pub fn sample() -> MemoryStats {
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    if unsafe { GlobalMemoryStatusEx(&mut status) }.is_err() {
        return MemoryStats::default();
    }
    let perf = read_performance_info();
    build_stats(status.ullTotalPhys, status.ullAvailPhys, perf)
}

fn read_performance_info() -> Option<PerfPages> {
    let mut info = PERFORMANCE_INFORMATION {
        cb: size_of::<PERFORMANCE_INFORMATION>() as u32,
        ..Default::default()
    };
    unsafe { GetPerformanceInfo(&mut info, info.cb) }.ok()?;
    Some(PerfPages {
        commit_total: info.CommitTotal as u64,
        commit_limit: info.CommitLimit as u64,
        system_cache: info.SystemCache as u64,
        page_size: info.PageSize as u64,
    })
}

fn build_stats(total_phys: u64, avail_phys: u64, perf: Option<PerfPages>) -> MemoryStats {
    let available_bytes = avail_phys.min(total_phys);
    let used_bytes = total_phys.saturating_sub(available_bytes);
    let (commit_used_bytes, commit_total_bytes, cached_bytes) = match perf {
        Some(p) => (
            p.commit_total.saturating_mul(p.page_size),
            p.commit_limit.saturating_mul(p.page_size),
            p.system_cache.saturating_mul(p.page_size),
        ),
        None => (0, 0, 0),
    };
    MemoryStats {
        used_bytes,
        total_bytes: total_phys,
        available_bytes,
        commit_used_bytes,
        commit_total_bytes,
        cached_bytes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_memory_and_performance_fields() {
        let gib = 1u64 << 30;
        let perf = PerfPages {
            commit_total: 4_194_304, // 16 GiB at 4 KiB/page
            commit_limit: 9_437_184, // 36 GiB at 4 KiB/page
            system_cache: 1_048_576, // 4 GiB at 4 KiB/page
            page_size: 4096,
        };
        let stats = build_stats(32 * gib, 20 * gib, Some(perf));
        assert_eq!(stats.total_bytes, 32 * gib);
        assert_eq!(stats.available_bytes, 20 * gib);
        assert_eq!(stats.used_bytes, 12 * gib);
        assert_eq!(stats.commit_used_bytes, 16 * gib);
        assert_eq!(stats.commit_total_bytes, 36 * gib);
        assert_eq!(stats.cached_bytes, 4 * gib);
        assert!((stats.usage() - 37.5).abs() < 0.001);
    }

    #[test]
    fn falls_back_to_zero_without_performance_info() {
        let gib = 1u64 << 30;
        let stats = build_stats(16 * gib, 6 * gib, None);
        assert_eq!(stats.used_bytes, 10 * gib);
        assert_eq!(stats.available_bytes, 6 * gib);
        assert_eq!(stats.commit_used_bytes, 0);
        assert_eq!(stats.commit_total_bytes, 0);
        assert_eq!(stats.cached_bytes, 0);
    }

    #[test]
    fn clamps_available_and_handles_zero_and_overflow() {
        let clamped = build_stats(100, 150, None);
        assert_eq!(clamped.available_bytes, 100);
        assert_eq!(clamped.used_bytes, 0);

        let empty = build_stats(0, 0, None);
        assert_eq!(empty.usage(), 0.0);

        let huge = build_stats(
            100,
            50,
            Some(PerfPages {
                commit_total: u64::MAX,
                commit_limit: u64::MAX,
                system_cache: u64::MAX,
                page_size: 4096,
            }),
        );
        assert_eq!(huge.commit_used_bytes, u64::MAX);
        assert_eq!(huge.commit_total_bytes, u64::MAX);
        assert_eq!(huge.cached_bytes, u64::MAX);
    }
}
