use crate::NetworkStats;
use std::collections::HashMap;
use std::time::Instant;
use windows::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;

/// Sums traffic over physical, connected interfaces. Filter drivers and
/// virtual adapters (Hyper-V, VPN taps) are skipped so bytes are not counted twice.
pub struct Net {
    last: HashMap<u64, (u64, u64)>,
    at: Instant,
}

impl Net {
    pub fn new() -> Self {
        Self {
            last: read(),
            at: Instant::now(),
        }
    }

    pub fn sample(&mut self) -> NetworkStats {
        let now = Instant::now();
        let current = read();
        let secs = now.duration_since(self.at).as_secs_f64();
        let (mut rx, mut tx) = (0u64, 0u64);
        for (luid, (cur_in, cur_out)) in &current {
            if let Some((old_in, old_out)) = self.last.get(luid) {
                rx += cur_in.saturating_sub(*old_in);
                tx += cur_out.saturating_sub(*old_out);
            }
        }
        self.last = current;
        self.at = now;
        if secs <= 0.0 {
            return NetworkStats::default();
        }
        NetworkStats {
            rx_bytes_per_sec: rx as f64 / secs,
            tx_bytes_per_sec: tx as f64 / secs,
        }
    }
}

const HARDWARE_INTERFACE: u8 = 1 << 0;
const FILTER_INTERFACE: u8 = 1 << 1;

fn read() -> HashMap<u64, (u64, u64)> {
    let mut out = HashMap::new();
    let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    if unsafe { GetIfTable2(&mut table) }.is_err() || table.is_null() {
        return out;
    }
    unsafe {
        let count = (*table).NumEntries as usize;
        let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), count);
        for row in rows {
            let flags = row.InterfaceAndOperStatusFlags._bitfield;
            if flags & HARDWARE_INTERFACE == 0 || flags & FILTER_INTERFACE != 0 {
                continue;
            }
            if row.OperStatus != IfOperStatusUp {
                continue;
            }
            out.insert(row.InterfaceLuid.Value, (row.InOctets, row.OutOctets));
        }
        FreeMibTable(table.cast());
    }
    out
}
