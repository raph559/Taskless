use crate::NetworkStats;
use std::cmp::Reverse;
use std::collections::HashMap;
use std::time::Instant;
use windows::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;

const HARDWARE_INTERFACE: u8 = 1 << 0;
const FILTER_INTERFACE: u8 = 1 << 1;
const IF_TYPE_IEEE80211: u32 = 71;

#[derive(Clone, Debug)]
struct InterfaceRow {
    luid: u64,
    name: String,
    is_wifi: bool,
    link_speed_bps: u64,
    in_octets: u64,
    out_octets: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct PrimaryKey {
    traffic: u64,
    link_speed: u64,
    total_octets: u64,
    order: Reverse<usize>,
}

/// Sums traffic over physical, connected interfaces. Filter drivers and
/// virtual adapters (Hyper-V, VPN taps) are skipped so bytes are not counted twice.
pub struct Net {
    last: HashMap<u64, (u64, u64)>,
    at: Instant,
}

impl Net {
    pub fn new() -> Self {
        let last = read()
            .into_iter()
            .map(|r| (r.luid, (r.in_octets, r.out_octets)))
            .collect();
        Self {
            last,
            at: Instant::now(),
        }
    }

    pub fn sample(&mut self) -> NetworkStats {
        let now = Instant::now();
        let current = read();
        let secs = now.duration_since(self.at).as_secs_f64();
        let stats = compute_stats(&self.last, &current, secs);
        self.last = current
            .into_iter()
            .map(|r| (r.luid, (r.in_octets, r.out_octets)))
            .collect();
        self.at = now;
        stats
    }
}

fn compute_stats(
    prev: &HashMap<u64, (u64, u64)>,
    current: &[InterfaceRow],
    secs: f64,
) -> NetworkStats {
    if current.is_empty() {
        return NetworkStats::default();
    }

    let mut rx_delta = 0u64;
    let mut tx_delta = 0u64;
    let mut total_rx_bytes = 0u64;
    let mut total_tx_bytes = 0u64;
    let mut best: Option<(PrimaryKey, &InterfaceRow)> = None;

    for (idx, row) in current.iter().enumerate() {
        total_rx_bytes = total_rx_bytes.saturating_add(row.in_octets);
        total_tx_bytes = total_tx_bytes.saturating_add(row.out_octets);

        let (d_rx, d_tx) = match prev.get(&row.luid) {
            Some((old_in, old_out)) => (
                row.in_octets.saturating_sub(*old_in),
                row.out_octets.saturating_sub(*old_out),
            ),
            None => (0, 0),
        };
        rx_delta = rx_delta.saturating_add(d_rx);
        tx_delta = tx_delta.saturating_add(d_tx);

        let key = PrimaryKey {
            traffic: d_rx.saturating_add(d_tx),
            link_speed: row.link_speed_bps,
            total_octets: row.in_octets.saturating_add(row.out_octets),
            order: Reverse(idx),
        };
        if best.is_none_or(|(best_key, _)| key > best_key) {
            best = Some((key, row));
        }
    }

    let primary = best.expect("current is non-empty").1;
    let (rx_bytes_per_sec, tx_bytes_per_sec) = if secs > 0.0 {
        (rx_delta as f64 / secs, tx_delta as f64 / secs)
    } else {
        (0.0, 0.0)
    };

    NetworkStats {
        rx_bytes_per_sec,
        tx_bytes_per_sec,
        connected: true,
        interface_name: primary.name.clone(),
        is_wifi: primary.is_wifi,
        link_speed_bps: primary.link_speed_bps,
        total_rx_bytes,
        total_tx_bytes,
    }
}

fn link_speed(rx: u64, tx: u64) -> u64 {
    let rx = if rx == u64::MAX { 0 } else { rx };
    let tx = if tx == u64::MAX { 0 } else { tx };
    rx.max(tx)
}

fn decode_wide(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len]).trim().to_string()
}

fn read() -> Vec<InterfaceRow> {
    let mut out = Vec::new();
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
            let alias = decode_wide(&row.Alias);
            let name = if alias.is_empty() {
                decode_wide(&row.Description)
            } else {
                alias
            };
            out.push(InterfaceRow {
                luid: row.InterfaceLuid.Value,
                name,
                is_wifi: row.Type == IF_TYPE_IEEE80211,
                link_speed_bps: link_speed(row.ReceiveLinkSpeed, row.TransmitLinkSpeed),
                in_octets: row.InOctets,
                out_octets: row.OutOctets,
            });
        }
        FreeMibTable(table.cast());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(
        luid: u64,
        name: &str,
        is_wifi: bool,
        link_speed_bps: u64,
        in_octets: u64,
        out_octets: u64,
    ) -> InterfaceRow {
        InterfaceRow {
            luid,
            name: name.to_string(),
            is_wifi,
            link_speed_bps,
            in_octets,
            out_octets,
        }
    }

    #[test]
    fn disconnected_when_no_up_physical_interfaces() {
        let stats = compute_stats(&HashMap::new(), &[], 1.0);
        assert!(!stats.connected);
        assert!(stats.interface_name.is_empty());
        assert!(!stats.is_wifi);
        assert_eq!(stats.link_speed_bps, 0);
        assert_eq!(stats.total_rx_bytes, 0);
        assert_eq!(stats.total_tx_bytes, 0);
        assert_eq!(stats.rx_bytes_per_sec, 0.0);
        assert_eq!(stats.tx_bytes_per_sec, 0.0);
    }

    #[test]
    fn picks_highest_current_traffic_and_sums_all_up_interfaces() {
        let prev = HashMap::from([(1, (1000, 500)), (2, (2000, 1000))]);
        let current = vec![
            row(1, "Ethernet", false, 1_000_000_000, 1100, 550), // +150 B
            row(2, "Wi-Fi", true, 866_000_000, 7000, 2000),      // +6000 B
        ];
        let stats = compute_stats(&prev, &current, 2.0);
        assert!(stats.connected);
        assert_eq!(stats.interface_name, "Wi-Fi");
        assert!(stats.is_wifi);
        assert_eq!(stats.link_speed_bps, 866_000_000);
        assert_eq!(stats.total_rx_bytes, 8100);
        assert_eq!(stats.total_tx_bytes, 2550);
        assert!((stats.rx_bytes_per_sec - 2550.0).abs() < 0.001);
        assert!((stats.tx_bytes_per_sec - 525.0).abs() < 0.001);
    }

    #[test]
    fn falls_back_to_highest_link_speed_when_idle() {
        let prev = HashMap::from([(1, (1000, 500)), (2, (9999, 9999))]);
        let current = vec![
            row(2, "Wi-Fi", true, 866_000_000, 9999, 9999),
            row(1, "Ethernet", false, 2_500_000_000, 1000, 500),
        ];
        let stats = compute_stats(&prev, &current, 1.0);
        assert!(stats.connected);
        assert_eq!(stats.interface_name, "Ethernet");
        assert!(!stats.is_wifi);
        assert_eq!(stats.link_speed_bps, 2_500_000_000);
        assert_eq!(stats.rx_bytes_per_sec, 0.0);
        assert_eq!(stats.tx_bytes_per_sec, 0.0);
    }

    #[test]
    fn keeps_interface_metadata_when_elapsed_is_zero() {
        let current = vec![row(1, "Ethernet", false, 1_000_000_000, 5000, 2000)];
        let stats = compute_stats(&HashMap::new(), &current, 0.0);
        assert!(stats.connected);
        assert_eq!(stats.interface_name, "Ethernet");
        assert_eq!(stats.link_speed_bps, 1_000_000_000);
        assert_eq!(stats.total_rx_bytes, 5000);
        assert_eq!(stats.total_tx_bytes, 2000);
        assert_eq!(stats.rx_bytes_per_sec, 0.0);
        assert_eq!(stats.tx_bytes_per_sec, 0.0);
    }

    #[test]
    fn ignores_unknown_ndis_link_speed_sentinel() {
        assert_eq!(link_speed(u64::MAX, u64::MAX), 0);
        assert_eq!(link_speed(u64::MAX, 1_000_000_000), 1_000_000_000);
        assert_eq!(link_speed(866_000_000, 433_000_000), 866_000_000);
    }
}
