use crate::metrics::Snapshot;
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;
use tsink::{Config, Database, DataPoint, Label, Row, TimestampPrecision};

pub struct Storage {
    db: Database,
}

impl Storage {
    pub fn open(path: &Path, retention_days: u32, max_storage_mb: u32) -> Result<Self, Box<dyn std::error::Error>> {
        std::fs::create_dir_all(path)?;
        let mut cfg = Config::new()
            .with_timestamp_precision(TimestampPrecision::Seconds);
        if retention_days > 0 {
            cfg = cfg.with_retention(Duration::from_secs(retention_days as u64 * 86_400));
        }
        if max_storage_mb > 0 {
            cfg = cfg.with_memory_budget((max_storage_mb as usize) * 1024 * 1024);
        }
        let db = cfg.open(path)?;
        Ok(Self { db })
    }

    /// Thread-sicheres Handle für den IPC-Server (Phase 4).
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

    /// Bereichsabfrage für Phase 4 (`export`); Labs/Points unverändert durchgereicht.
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

/// Snapshot → tsink-Rows gemäß Datenmodell.
/// `prev_net`: iface → (rx_total, tx_total) vom letzten Tick; gespeichert wird das Delta.
pub fn snapshot_to_rows(
    snap: &Snapshot,
    prev_net: &mut HashMap<String, (u64, u64)>,
) -> Vec<Row> {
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
        // Erster Tick je iface: kein Delta möglich → nur Counter merken.
        let Some((rx0, tx0)) = prev_net.insert(n.iface.clone(), (n.rx_bytes_total, n.tx_bytes_total)) else { continue };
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
        rows.push(Row::with_labels("disk_used_bytes", labels.clone(), DataPoint::new(ts, d.used_bytes)));
        rows.push(Row::with_labels("disk_total_bytes", labels, DataPoint::new(ts, d.total_bytes)));
    }
    rows
}
