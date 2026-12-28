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

/// Snapshot → tsink rows per the data model.
/// `prev_net`: iface → (rx_total, tx_total) vom letzten Tick; gespeichert wird das Delta.
pub fn snapshot_to_rows(snap: &Snapshot, prev_net: &mut HashMap<String, (u64, u64)>) -> Vec<Row> {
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
    for n in &snap.networks {
        // First tick per iface: no delta possible → just remember the counter.
        let Some((rx0, tx0)) =
            prev_net.insert(n.iface.clone(), (n.rx_bytes_total, n.tx_bytes_total))
        else {
            continue;
        };
        rows.push(Row::with_labels(
            "net_rx_bytes",
            vec![Label::new("iface", n.iface.clone())],
            DataPoint::new(ts, n.rx_bytes_total.saturating_sub(rx0)),
        ));
        rows.push(Row::with_labels(
            "net_tx_bytes",
            vec![Label::new("iface", n.iface.clone())],
            DataPoint::new(ts, n.tx_bytes_total.saturating_sub(tx0)),
        ));
    }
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
    use crate::metrics::{DiskMetric, NetMetric};
    use std::collections::HashMap;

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
        let mut prev = HashMap::new();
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
        // First tick: no net delta possible
        assert!(find("net_rx_bytes").is_none());
        assert!(find("net_tx_bytes").is_none());
    }

    #[test]
    fn net_delta_from_second_tick_on() {
        let mut prev = HashMap::new();
        let _ = snapshot_to_rows(&sample(1000, 2000), &mut prev);
        let rows = snapshot_to_rows(&sample(1500, 2600), &mut prev);
        let rx = rows.iter().find(|r| r.metric() == "net_rx_bytes").unwrap();
        let tx = rows.iter().find(|r| r.metric() == "net_tx_bytes").unwrap();
        assert_eq!(rx.labels(), &[Label::new("iface", "eno1")]);
        assert_eq!(rx.data_point().value_as_f64(), Some(500.0));
        assert_eq!(tx.data_point().value_as_f64(), Some(600.0));
    }
}
