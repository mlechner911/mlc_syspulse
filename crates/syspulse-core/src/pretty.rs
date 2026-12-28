//! Human-readable output of `syspulse now --pretty`.

use crate::metrics::Snapshot;

fn fmt_bytes(n: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", UNITS[i])
    }
}

/// `used / total (percent)`
fn fmt_usage(used: u64, total: u64) -> String {
    let pct = if total > 0 {
        used as f64 * 100.0 / total as f64
    } else {
        0.0
    };
    format!("{} / {} ({pct:.1}%)", fmt_bytes(used), fmt_bytes(total))
}

fn fmt_uptime(secs: u64) -> String {
    let (days, hours, minutes) = (secs / 86_400, secs / 3_600 % 24, secs / 60 % 60);
    format!("{days}d {hours:02}h {minutes:02}m")
}

/// Rates if they were measured, otherwise the totals since boot.
fn fmt_flow(names: (&str, &str), rates: Option<(f64, f64)>, totals: (u64, u64)) -> String {
    let ((a, b), unit) = match rates {
        Some((a, b)) => ((a as u64, b as u64), "/s"),
        None => (totals, ""),
    };
    let (a, b) = (fmt_bytes(a), fmt_bytes(b));
    format!("{} {a}{unit} {} {b}{unit}", names.0, names.1)
}

pub fn render_pretty(s: &Snapshot) -> String {
    let mut out = format!("ts={}", s.timestamp);
    if let Some(u) = s.uptime_secs {
        out.push_str(&format!("\nUP   {}", fmt_uptime(u)));
    }
    if let Some(c) = s.cpu_usage {
        out.push_str(&format!("\nCPU  {c:.1}%"));
    }
    if let (Some(u), Some(t)) = (s.mem_used_bytes, s.mem_total_bytes) {
        out.push_str(&format!("\nMEM  {}", fmt_usage(u, t)));
    }
    if let (Some(u), Some(t)) = (s.swap_used_bytes, s.swap_total_bytes) {
        out.push_str(&format!("\nSWAP {}", fmt_usage(u, t)));
    }
    if let Some(g) = s.gpu_usage {
        out.push_str(&format!("\nGPU0 {g:.1}%"));
    }
    if let Some(t) = s.cpu_temp_c {
        out.push_str(&format!("\nTEMP CPU {t:.1}°C"));
    }
    if let Some(t) = s.gpu_temp_c {
        out.push_str(&format!("\nTEMP GPU0 {t:.1}°C"));
    }
    for n in &s.networks {
        let totals = (n.rx_bytes_total, n.tx_bytes_total);
        let flow = fmt_flow(("rx", "tx"), n.rx_bps.zip(n.tx_bps), totals);
        out.push_str(&format!("\nNET  {} {flow}", n.iface));
    }
    for d in &s.disks {
        let usage = fmt_usage(d.used_bytes, d.total_bytes);
        out.push_str(&format!("\nDISK {} {usage}", d.mount));
    }
    for d in &s.disk_io {
        let totals = (d.read_bytes_total, d.written_bytes_total);
        let flow = fmt_flow(("read", "write"), d.read_bps.zip(d.written_bps), totals);
        out.push_str(&format!("\nIO   {} {flow}", d.mount));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::{DiskIoMetric, DiskMetric, NetMetric};

    #[test]
    fn fmt_bytes_units() {
        assert_eq!(fmt_bytes(0), "0 B");
        assert_eq!(fmt_bytes(1023), "1023 B");
        assert_eq!(fmt_bytes(1024), "1.0 KiB");
        assert_eq!(fmt_bytes(1536), "1.5 KiB");
        assert_eq!(fmt_bytes(1024 * 1024), "1.0 MiB");
        assert_eq!(fmt_bytes(3 * 1024 * 1024 * 1024), "3.0 GiB");
    }

    #[test]
    fn all_values_are_rendered() {
        let snap = Snapshot {
            timestamp: 42,
            cpu_usage: Some(12.5),
            mem_used_bytes: Some(1024),
            mem_total_bytes: Some(2048),
            swap_used_bytes: Some(0),
            swap_total_bytes: Some(0),
            uptime_secs: Some(3 * 86_400 + 4 * 3_600 + 5 * 60 + 6),
            gpu_usage: Some(33.0),
            cpu_temp_c: Some(61.5),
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
                read_bytes_total: 1024,
                written_bytes_total: 2048,
            }],
            networks: vec![NetMetric {
                iface: "eno1".into(),
                rx_bps: Some(2048.0),
                tx_bps: Some(1024.0),
                rx_bytes_total: 100,
                tx_bytes_total: 200,
            }],
        };
        let text = render_pretty(&snap);
        assert!(text.contains("UP   3d 04h 05m"));
        assert!(text.contains("MEM  1.0 KiB / 2.0 KiB (50.0%)"));
        assert!(text.contains("SWAP 0 B / 0 B (0.0%)"));
        assert!(text.contains("CPU  12.5%"));
        assert!(text.contains("TEMP CPU 61.5°C"));
        assert!(text.contains("TEMP GPU0 47.0°C"));
        assert!(text.contains("NET  eno1 rx 2.0 KiB/s tx 1.0 KiB/s"));
        assert!(text.contains("IO   / read 1.0 KiB write 2.0 KiB"));
        assert!(text.contains("DISK / 512 B / 1.0 KiB (50.0%)"));
    }
}
