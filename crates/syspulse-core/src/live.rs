//! Fresh live snapshot (like `syspulse now`) as points, for `export --include-now`.

use crate::config::{Config, Intervals};
use crate::ipc::Point;
use crate::metrics::{collect, Kind, Snapshot};
use std::collections::HashSet;

const SAMPLE_MS: u64 = 250;

/// Measures the requested metrics now. Unknown metrics yield no points.
pub fn points(metrics: &[String]) -> Vec<Point> {
    let kinds: HashSet<Kind> = metrics.iter().filter_map(|m| kind_of(m)).collect();
    if kinds.is_empty() {
        return Vec::new();
    }
    let cfg = Config::load_default().unwrap_or_default();
    let targets = cfg.targets;
    let mounts = or_detect(targets.disks, crate::detect::detect_disks);
    let ifaces = or_detect(
        targets.network_interfaces,
        crate::detect::detect_network_interfaces,
    );
    let snap = collect(
        &kinds,
        Some(&mounts),
        Some(&ifaces),
        SAMPLE_MS,
        targets.cpu_temp_sensor.as_deref(),
    );
    let mut points = snapshot_to_points(&snap, &cfg.intervals);
    points.retain(|p| metrics.contains(&p.metric));
    points
}

fn kind_of(metric: &str) -> Option<Kind> {
    match metric {
        "cpu_usage" => Some(Kind::Cpu),
        "mem_used_bytes" | "mem_total_bytes" => Some(Kind::Mem),
        "swap_used_bytes" | "swap_total_bytes" => Some(Kind::Swap),
        "gpu_usage" => Some(Kind::Gpu),
        "net_rx_bytes" | "net_tx_bytes" => Some(Kind::Net),
        "disk_used_bytes" | "disk_total_bytes" => Some(Kind::Disk),
        "disk_read_bytes" | "disk_written_bytes" => Some(Kind::DiskIo),
        "temp_cpu_c" | "temp_gpu_c" => Some(Kind::Temp),
        "uptime_secs" => Some(Kind::Uptime),
        _ => None,
    }
}

fn or_detect(configured: Vec<String>, detect: fn() -> Vec<String>) -> Vec<String> {
    if configured.is_empty() {
        detect()
    } else {
        configured
    }
}

/// Net and disk deltas are estimated as measured rate × recording interval, because
/// a single snapshot does not know what came in since the last tick.
fn snapshot_to_points(snap: &Snapshot, intervals: &Intervals) -> Vec<Point> {
    let timestamp = snap.timestamp as i64;
    let point = |metric, label, value| labeled_point(timestamp, metric, label, value);
    let int = |value: Option<u64>| value.map(|v| v as f64);
    let gpu = Some(("gpu", "0"));
    let single = [
        point("cpu_usage", None, snap.cpu_usage.map(f64::from)),
        point("mem_used_bytes", None, int(snap.mem_used_bytes)),
        point("mem_total_bytes", None, int(snap.mem_total_bytes)),
        point("swap_used_bytes", None, int(snap.swap_used_bytes)),
        point("swap_total_bytes", None, int(snap.swap_total_bytes)),
        point("uptime_secs", None, int(snap.uptime_secs)),
        point("gpu_usage", gpu, snap.gpu_usage.map(f64::from)),
        point("temp_cpu_c", None, snap.cpu_temp_c.map(f64::from)),
        point("temp_gpu_c", gpu, snap.gpu_temp_c.map(f64::from)),
    ];
    let networks = snap.networks.iter().flat_map(|n| {
        let iface = Some(("iface", n.iface.as_str()));
        [
            point(
                "net_rx_bytes",
                iface,
                per_tick(n.rx_bps, intervals.network_secs),
            ),
            point(
                "net_tx_bytes",
                iface,
                per_tick(n.tx_bps, intervals.network_secs),
            ),
        ]
    });
    let disks = snap.disks.iter().flat_map(|d| {
        let mount = Some(("mount", d.mount.as_str()));
        [
            point("disk_used_bytes", mount, Some(d.used_bytes as f64)),
            point("disk_total_bytes", mount, Some(d.total_bytes as f64)),
        ]
    });
    let disk_io = snap.disk_io.iter().flat_map(|d| {
        let mount = Some(("mount", d.mount.as_str()));
        let (read, written) = (d.read_bps, d.written_bps);
        let secs = intervals.disk_io_secs;
        [
            point("disk_read_bytes", mount, per_tick(read, secs)),
            point("disk_written_bytes", mount, per_tick(written, secs)),
        ]
    });
    single
        .into_iter()
        .chain(networks)
        .chain(disks)
        .chain(disk_io)
        .flatten()
        .collect()
}

/// Not recorded (interval 0) = no value; a 0 would look like an idle device.
fn per_tick(rate: Option<f64>, interval_secs: u64) -> Option<f64> {
    rate.filter(|_| interval_secs > 0)
        .map(|v| v * interval_secs as f64)
}

fn labeled_point(
    timestamp: i64,
    metric: &str,
    label: Option<(&str, &str)>,
    value: Option<f64>,
) -> Option<Point> {
    let labels = label.map(|(name, value)| (name.to_string(), value.to_string()));
    Some(Point {
        metric: metric.to_string(),
        labels: labels.into_iter().collect(),
        timestamp,
        value: value?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::ALL_METRICS;
    use crate::metrics::{DiskIoMetric, DiskMetric, NetMetric};
    use std::collections::BTreeMap;

    #[test]
    fn every_exported_metric_has_a_live_value() {
        let snap = Snapshot {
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
                read_bps: Some(3.0),
                written_bps: Some(4.0),
                read_bytes_total: 5,
                written_bytes_total: 6,
            }],
            networks: vec![NetMetric {
                iface: "eno1".into(),
                rx_bps: Some(10.0),
                tx_bps: Some(20.0),
                rx_bytes_total: 1,
                tx_bytes_total: 2,
            }],
        };
        let mut intervals = Intervals {
            disk_io_secs: 10,
            ..Intervals::default()
        };
        let points = snapshot_to_points(&snap, &intervals);
        assert_eq!(points.len(), ALL_METRICS.len());
        for metric in ALL_METRICS {
            assert!(kind_of(metric).is_some(), "{metric}");
            assert!(points.iter().any(|p| p.metric == *metric), "{metric}");
        }
        let rx = points.iter().find(|p| p.metric == "net_rx_bytes").unwrap();
        assert_eq!(rx.value, 600.0);
        let written = points.iter().find(|p| p.metric == "disk_written_bytes");
        assert_eq!(written.unwrap().value, 40.0);
        assert_eq!(rx.labels, BTreeMap::from([("iface".into(), "eno1".into())]));

        intervals.disk_io_secs = 0;
        let points = snapshot_to_points(&snap, &intervals);
        assert!(!points.iter().any(|p| p.metric == "disk_read_bytes"));
    }

    #[test]
    fn unknown_metric_measures_nothing() {
        assert!(points(&["nope".to_string()]).is_empty());
    }
}
