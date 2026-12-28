//! Throughput of network interfaces and disks, from the counters of the system.

use crate::metrics::{wanted, DiskIoMetric, NetMetric};
use std::collections::BTreeMap;
use std::time::Instant;
use sysinfo::{DiskRefreshKind, Disks, Networks};

/// Counters read at one moment: name → bytes (received, sent) or (read, written).
pub struct Reading {
    at: Instant,
    totals: BTreeMap<String, (u64, u64)>,
}

impl Reading {
    fn new(totals: BTreeMap<String, (u64, u64)>) -> Self {
        Self {
            at: Instant::now(),
            totals,
        }
    }

    pub fn network() -> Self {
        Self::new(
            Networks::new_with_refreshed_list()
                .iter()
                .map(|(name, d)| (name.clone(), (d.total_received(), d.total_transmitted())))
                .collect(),
        )
    }

    /// Mounts whose counters cannot be read (network drives, ZFS) are left out.
    pub fn disk_io() -> Self {
        let refresh = DiskRefreshKind::nothing().with_io_usage();
        Self::new(
            Disks::new_with_refreshed_list_specifics(refresh)
                .iter()
                .map(|d| {
                    let mount = d.mount_point().to_string_lossy().into_owned();
                    let usage = d.usage();
                    (mount, (usage.total_read_bytes, usage.total_written_bytes))
                })
                // sysinfo reports unreadable counters as 0
                .filter(|(_, totals)| *totals != (0, 0))
                .collect(),
        )
    }

    /// Bytes per second since `before`, if that reading knows `name` too.
    fn rates_since(&self, before: Option<&Self>, name: &str) -> Option<(f64, f64)> {
        let before = before?;
        let secs = self.at.duration_since(before.at).as_secs_f64();
        let ((a, b), (a0, b0)) = (self.totals.get(name)?, before.totals.get(name)?);
        (secs > 0.0).then(|| {
            (
                a.saturating_sub(*a0) as f64 / secs,
                b.saturating_sub(*b0) as f64 / secs,
            )
        })
    }

    /// Without `before` there are totals but no rates.
    pub fn net_metrics(&self, before: Option<&Self>, ifaces: Option<&[String]>) -> Vec<NetMetric> {
        self.totals
            .iter()
            .filter(|(name, _)| wanted(ifaces, name))
            .map(|(name, (rx, tx))| {
                let (rx_bps, tx_bps) = self.rates_since(before, name).unzip();
                NetMetric {
                    iface: name.clone(),
                    rx_bps,
                    tx_bps,
                    rx_bytes_total: *rx,
                    tx_bytes_total: *tx,
                }
            })
            .collect()
    }

    /// Without `before` there are totals but no rates.
    pub fn disk_io_metrics(
        &self,
        before: Option<&Self>,
        mounts: Option<&[String]>,
    ) -> Vec<DiskIoMetric> {
        self.totals
            .iter()
            .filter(|(name, _)| wanted(mounts, name))
            .map(|(name, (read, written))| {
                let (read_bps, written_bps) = self.rates_since(before, name).unzip();
                DiskIoMetric {
                    mount: name.clone(),
                    read_bps,
                    written_bps,
                    read_bytes_total: *read,
                    written_bytes_total: *written,
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn reading(at: Instant, entries: &[(&str, u64, u64)]) -> Reading {
        let totals = entries.iter().map(|(n, a, b)| (n.to_string(), (*a, *b)));
        Reading {
            at,
            totals: totals.collect(),
        }
    }

    #[test]
    fn rates_cover_the_time_between_two_readings() {
        let start = Instant::now();
        let before = reading(start, &[("/", 1000, 5000)]);
        let after = reading(
            start + Duration::from_secs(2),
            &[("/", 5000, 4000), ("/new", 7, 8)],
        );
        let disks = after.disk_io_metrics(Some(&before), None);
        assert_eq!(disks[0].read_bps, Some(2000.0));
        // A counter that went backwards (disk replaced) is not a negative rate.
        assert_eq!(disks[0].written_bps, Some(0.0));
        assert_eq!(disks[0].written_bytes_total, 4000);
        // Not there at the start: its total must not be taken for a rate.
        assert_eq!(disks[1].mount, "/new");
        assert_eq!(disks[1].read_bps, None);
    }

    #[test]
    fn filter_and_missing_start() {
        let now = reading(Instant::now(), &[("eno1", 1, 2), ("lo", 3, 4)]);
        let nets = now.net_metrics(None, Some(&["eno1".to_string()]));
        assert_eq!(nets.len(), 1);
        assert_eq!((nets[0].rx_bytes_total, nets[0].tx_bytes_total), (1, 2));
        assert_eq!((nets[0].rx_bps, nets[0].tx_bps), (None, None));
    }
}
