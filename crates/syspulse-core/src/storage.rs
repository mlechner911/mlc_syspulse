use crate::metrics::Snapshot;
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;
use tsink::{Config, DataPoint, Database, Label, Row, TimestampPrecision};

pub struct Storage {
    db: Database,
}

impl Storage {
    pub fn open(
        path: &Path,
        retention_days: u32,
        memory_budget_mb: u32,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        std::fs::create_dir_all(path)?;
        let mut cfg = Config::new().with_timestamp_precision(TimestampPrecision::Seconds);
        if retention_days > 0 {
            cfg = cfg.with_retention(Duration::from_secs(retention_days as u64 * 86_400));
        }
        if memory_budget_mb > 0 {
            // Saturating: from 4096 MB on this does not fit into 32 bits (ARMv7).
            cfg = cfg.with_memory_budget((memory_budget_mb as usize).saturating_mul(1024 * 1024));
        }
        let db = cfg.open(path)?;
        Ok(Self { db })
    }

    /// Thread-safe handle for the IPC server.
    pub fn database(&self) -> Database {
        self.db.clone()
    }

    pub fn write_batch(&self, rows: &[Row]) -> Result<(), Box<dyn std::error::Error>> {
        if !rows.is_empty() {
            self.db.insert_batch(rows)?;
        }
        Ok(())
    }

    pub fn flush(&self) -> Result<(), Box<dyn std::error::Error>> {
        self.db.flush()?;
        Ok(())
    }

    pub fn close(self) -> Result<(), Box<dyn std::error::Error>> {
        self.db.close()?;
        Ok(())
    }

    /// Range query for `export`; labels/points passed through unchanged.
    #[allow(dead_code)]
    pub fn read_metric(
        &self,
        metric: &str,
        from_ts: i64,
        to_ts: i64,
    ) -> Result<Vec<tsink::SeriesPoints>, Box<dyn std::error::Error>> {
        Ok(self.db.read_metric(metric, from_ts..to_ts)?)
    }
}

type Totals = HashMap<String, (u64, u64)>;

/// Counters of the last tick, by interface and by mount.
#[derive(Default)]
pub struct LastTotals {
    net: Totals,
    disk_io: Totals,
}

/// Bytes since the last tick, as (first, second) counter of `name`. The first tick
/// yields nothing: there is no delta yet, the counters are just remembered.
fn delta(last: &mut Totals, name: &str, totals: (u64, u64)) -> Option<(u64, u64)> {
    let before = last.insert(name.to_string(), totals)?;
    Some((
        totals.0.saturating_sub(before.0),
        totals.1.saturating_sub(before.1),
    ))
}

fn throughput_rows(snap: &Snapshot, last: &mut LastTotals) -> Vec<Row> {
    let ts = snap.timestamp as i64;
    let mut rows = Vec::new();
    let mut push = |metrics: [&str; 2], label: Label, deltas: (u64, u64)| {
        for (metric, value) in metrics.into_iter().zip([deltas.0, deltas.1]) {
            let point = DataPoint::new(ts, value);
            rows.push(Row::with_labels(metric, vec![label.clone()], point));
        }
    };
    for n in &snap.networks {
        let totals = (n.rx_bytes_total, n.tx_bytes_total);
        if let Some(deltas) = delta(&mut last.net, &n.iface, totals) {
            let label = Label::new("iface", n.iface.clone());
            push(["net_rx_bytes", "net_tx_bytes"], label, deltas);
        }
    }
    for d in &snap.disk_io {
        let totals = (d.read_bytes_total, d.written_bytes_total);
        if let Some(deltas) = delta(&mut last.disk_io, &d.mount, totals) {
            let label = Label::new("mount", d.mount.clone());
            push(["disk_read_bytes", "disk_written_bytes"], label, deltas);
        }
    }
    rows
}

/// Snapshot → tsink rows per the data model.
/// Net and disk throughput are stored as the delta to `last`.
pub fn snapshot_to_rows(snap: &Snapshot, last: &mut LastTotals) -> Vec<Row> {
    let ts = snap.timestamp as i64;
    let mut rows = Vec::new();
    if let Some(v) = snap.cpu_usage {
        rows.push(Row::new("cpu_usage", DataPoint::new(ts, v as f64)));
    }
    if let Some(v) = snap.mem_used_bytes {
        rows.push(Row::new("mem_used_bytes", DataPoint::new(ts, v)));
    }
    if let Some(v) = snap.mem_total_bytes {
        rows.push(Row::new("mem_total_bytes", DataPoint::new(ts, v)));
    }
    if let Some(v) = snap.swap_used_bytes {
        rows.push(Row::new("swap_used_bytes", DataPoint::new(ts, v)));
    }
    if let Some(v) = snap.swap_total_bytes {
        rows.push(Row::new("swap_total_bytes", DataPoint::new(ts, v)));
    }
    if let Some(v) = snap.uptime_secs {
        rows.push(Row::new("uptime_secs", DataPoint::new(ts, v)));
    }
    if let Some(v) = snap.gpu_usage {
        rows.push(Row::with_labels(
            "gpu_usage",
            vec![Label::new("gpu", "0")],
            DataPoint::new(ts, v as f64),
        ));
    }
    if let Some(v) = snap.cpu_temp_c {
        rows.push(Row::new("temp_cpu_c", DataPoint::new(ts, v as f64)));
    }
    if let Some(v) = snap.gpu_temp_c {
        rows.push(Row::with_labels(
            "temp_gpu_c",
            vec![Label::new("gpu", "0")],
            DataPoint::new(ts, v as f64),
        ));
    }
    rows.extend(throughput_rows(snap, last));
    for d in &snap.disks {
        let labels = vec![Label::new("mount", d.mount.clone())];
        rows.push(Row::with_labels(
            "disk_used_bytes",
            labels.clone(),
            DataPoint::new(ts, d.used_bytes),
        ));
        rows.push(Row::with_labels(
            "disk_total_bytes",
            labels,
            DataPoint::new(ts, d.total_bytes),
        ));
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::{DiskIoMetric, DiskMetric, NetMetric};

    fn sample(rx: u64, tx: u64) -> Snapshot {
        Snapshot {
            timestamp: 1000,
            cpu_usage: Some(12.5),
            mem_used_bytes: Some(2048),
            mem_total_bytes: Some(4096),
            swap_used_bytes: Some(256),
            swap_total_bytes: Some(512),
            uptime_secs: Some(3600),
            gpu_usage: Some(33.0),
            cpu_temp_c: Some(61.0),
            gpu_temp_c: Some(47.0),
            disks: vec![DiskMetric {
                mount: "/".into(),
                used_bytes: 512,
                total_bytes: 1024,
            }],
            disk_io: vec![DiskIoMetric {
                mount: "/".into(),
                read_bps: None,
                written_bps: None,
                read_bytes_total: rx * 2,
                written_bytes_total: tx * 2,
            }],
            networks: vec![NetMetric {
                iface: "eno1".into(),
                rx_bps: None,
                tx_bps: None,
                rx_bytes_total: rx,
                tx_bytes_total: tx,
            }],
        }
    }

    #[test]
    fn snapshot_maps_to_rows_with_labels() {
        let mut prev = LastTotals::default();
        let rows = snapshot_to_rows(&sample(1000, 2000), &mut prev);
        let find = |m: &str| rows.iter().find(|r| r.metric() == m);
        assert!(find("cpu_usage").is_some());
        assert!(find("mem_used_bytes").is_some());
        assert!(find("mem_total_bytes").is_some());
        assert!(find("swap_used_bytes").is_some());
        assert!(find("swap_total_bytes").is_some());
        assert!(find("uptime_secs").is_some());
        assert!(find("temp_cpu_c").is_some());
        let gpu = find("gpu_usage").unwrap();
        assert_eq!(gpu.labels(), &[Label::new("gpu", "0")]);
        let temp_gpu = find("temp_gpu_c").unwrap();
        assert_eq!(temp_gpu.labels(), &[Label::new("gpu", "0")]);
        assert_eq!(
            find("disk_used_bytes").unwrap().labels(),
            &[Label::new("mount", "/")]
        );
        // First tick: no delta possible
        assert!(find("net_rx_bytes").is_none());
        assert!(find("net_tx_bytes").is_none());
        assert!(find("disk_read_bytes").is_none());
    }

    #[test]
    fn deltas_from_second_tick_on() {
        let mut prev = LastTotals::default();
        let _ = snapshot_to_rows(&sample(1000, 2000), &mut prev);
        let rows = snapshot_to_rows(&sample(1500, 2600), &mut prev);
        let rx = rows.iter().find(|r| r.metric() == "net_rx_bytes").unwrap();
        let tx = rows.iter().find(|r| r.metric() == "net_tx_bytes").unwrap();
        assert_eq!(rx.labels(), &[Label::new("iface", "eno1")]);
        assert_eq!(rx.data_point().value_as_f64(), Some(500.0));
        assert_eq!(tx.data_point().value_as_f64(), Some(600.0));
        let written = rows.iter().find(|r| r.metric() == "disk_written_bytes");
        let written = written.unwrap();
        assert_eq!(written.labels(), &[Label::new("mount", "/")]);
        assert_eq!(written.data_point().value_as_f64(), Some(1200.0));
    }
}
