use serde::Serialize;
use std::collections::HashSet;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use sysinfo::{Components, Disks, Networks, System};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Cpu,
    Mem,
    Gpu,
    Net,
    Disk,
    Temp,
}

impl Kind {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "cpu" => Ok(Self::Cpu),
            "mem" | "memory" => Ok(Self::Mem),
            "gpu" => Ok(Self::Gpu),
            "net" | "network" => Ok(Self::Net),
            "disk" => Ok(Self::Disk),
            "temp" | "temperature" | "temps" => Ok(Self::Temp),
            other => Err(format!(
                "unknown metric '{other}' (allowed: cpu,mem,gpu,net,disk,temp)"
            )),
        }
    }
    pub fn all() -> HashSet<Self> {
        [
            Self::Cpu,
            Self::Mem,
            Self::Gpu,
            Self::Net,
            Self::Disk,
            Self::Temp,
        ]
        .into_iter()
        .collect()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct DiskMetric {
    pub mount: String,
    pub used_bytes: u64,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct NetMetric {
    pub iface: String,
    /// Bytes/s over the measurement window (--sample-ms)
    pub rx_bps: Option<f64>,
    pub tx_bps: Option<f64>,
    pub rx_bytes_total: u64,
    pub tx_bytes_total: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Snapshot {
    pub timestamp: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_usage: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mem_used_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mem_total_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu_usage: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_temp_c: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu_temp_c: Option<f32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub disks: Vec<DiskMetric>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub networks: Vec<NetMetric>,
}

#[cfg(feature = "nvidia")]
fn nvidia_device_present() -> bool {
    // Don't load libnvidia-ml at all without a device/driver (saves RSS + init
    // cost on AMD/Intel machines running the nvidia feature).
    #[cfg(windows)]
    {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
        std::path::Path::new(&root)
            .join(r"System32\nvml.dll")
            .exists()
    }
    #[cfg(not(windows))]
    {
        std::path::Path::new("/dev/nvidiactl").exists()
    }
}

#[cfg(feature = "nvidia")]
fn with_nvml<R>(f: impl FnOnce(&nvml_wrapper::Nvml) -> Option<R>) -> Option<R> {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Mutex;
    // Reuse one handle per process; retry failed inits at most every 300 s.
    static NVML: Mutex<Option<nvml_wrapper::Nvml>> = Mutex::new(None);
    static LAST_FAIL: AtomicU64 = AtomicU64::new(0);
    const RETRY_SECS: u64 = 300;

    let mut guard = NVML.lock().ok()?;
    if guard.is_none() {
        let now_s = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let last = LAST_FAIL.load(Ordering::SeqCst);
        if last != 0 && now_s.saturating_sub(last) < RETRY_SECS {
            return None;
        }
        match nvml_wrapper::Nvml::init() {
            Ok(nvml) => *guard = Some(nvml),
            Err(_) => {
                LAST_FAIL.store(now_s.max(1), Ordering::SeqCst);
                return None;
            }
        }
    }
    f(guard.as_ref().unwrap())
}

/// GPU-Auslastung + -Temperatur in einer NVML-Session (Init ist der teure Teil).
fn gpu_usage_and_temp() -> (Option<f32>, Option<f32>) {
    #[cfg(feature = "nvidia")]
    {
        if nvidia_device_present() {
            let both = with_nvml(|nvml| {
                let dev = nvml.device_by_index(0).ok()?;
                let usage = dev.utilization_rates().ok().map(|u| u.gpu as f32);
                let temp = dev
                    .temperature(nvml_wrapper::enum_wrappers::device::TemperatureSensor::Gpu)
                    .ok()
                    .map(|t| t as f32)
                    .filter(|t| plausible_temp(*t));
                Some((usage, temp))
            });
            if let Some(both) = both {
                return both;
            }
        }
    }
    (linux_gpu_usage(), linux_gpu_temperature())
}

fn linux_gpu_usage() -> Option<f32> {
    #[cfg(target_os = "linux")]
    {
        if let Ok(entries) = std::fs::read_dir("/sys/class/drm") {
            for e in entries.flatten() {
                if let Ok(s) = std::fs::read_to_string(e.path().join("device/gpu_busy_percent")) {
                    if let Ok(v) = s.trim().parse::<f32>() {
                        return Some(v);
                    }
                }
            }
        }
    }
    None
}

fn plausible_temp(t: f32) -> bool {
    t > 0.0 && t <= 150.0
}

/// Plausible CPU-Temperatursensoren (Label, °C) aus `sysinfo::Components`.
/// Unplausible Dummy-Werte (<= 0 °C oder > 150 °C) sind bereits gefiltert.
pub fn cpu_temp_candidates() -> Vec<(String, f32)> {
    Components::new_with_refreshed_list()
        .iter()
        .filter_map(|c| {
            let t = c.temperature()?;
            plausible_temp(t).then(|| (c.label().to_string(), t))
        })
        .collect()
}

fn sensor_score(label: &str) -> usize {
    let l = label.to_ascii_lowercase();
    if l.contains("package") {
        0 // Intel/coretemp: "Package id 0"
    } else if l.contains("tctl") {
        1 // AMD/k10temp
    } else if l.contains("tdie") {
        2
    } else if l.contains("core 0") {
        3
    } else {
        4
    }
}

/// Pick the primary package sensor: an explicit config label wins,
/// otherwise the best candidate by score (order as tiebreak).
pub fn pick_cpu_temp_sensor<'a>(
    candidates: &'a [(String, f32)],
    wanted: Option<&str>,
) -> Option<&'a (String, f32)> {
    if let Some(w) = wanted {
        if let Some(c) = candidates.iter().find(|(l, _)| l == w) {
            return Some(c);
        }
    }
    candidates
        .iter()
        .enumerate()
        .min_by_key(|(i, (l, _))| (sensor_score(l), *i))
        .map(|(_, c)| c)
}

/// Label of the auto-detected primary CPU temperature sensor (for `detect`).
pub fn detect_cpu_temp_sensor() -> Option<String> {
    let candidates = cpu_temp_candidates();
    pick_cpu_temp_sensor(&candidates, None).map(|(l, _)| l.clone())
}

fn cpu_temperature(wanted: Option<&str>) -> Option<f32> {
    let candidates = cpu_temp_candidates();
    pick_cpu_temp_sensor(&candidates, wanted).map(|(_, t)| *t)
}

fn linux_gpu_temperature() -> Option<f32> {
    // Linux AMD/Intel: /sys/class/drm/card*/device/hwmon/hwmon*/temp1_input (Milligrad)
    #[cfg(target_os = "linux")]
    {
        if let Ok(cards) = std::fs::read_dir("/sys/class/drm") {
            for card in cards.flatten() {
                let hwmon = card.path().join("device/hwmon");
                if let Ok(entries) = std::fs::read_dir(&hwmon) {
                    for e in entries.flatten() {
                        if let Ok(s) = std::fs::read_to_string(e.path().join("temp1_input")) {
                            if let Ok(milli) = s.trim().parse::<f32>() {
                                let t = milli / 1000.0;
                                if plausible_temp(t) {
                                    return Some(t);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    None
}

/// Gezielte Messung: nur angeforderte Subsysteme werden refresht.
/// `mounts`/`ifaces`: None = alle (bzw. Config-Targets), sonst nur diese.
pub fn collect(
    kinds: &HashSet<Kind>,
    mounts: Option<&[String]>,
    ifaces: Option<&[String]>,
    sample_ms: u64,
    cpu_temp_sensor: Option<&str>,
) -> Snapshot {
    let need_sample = sample_ms > 0 && (kinds.contains(&Kind::Cpu) || kinds.contains(&Kind::Net));

    let mut sys = System::new();
    if kinds.contains(&Kind::Cpu) {
        sys.refresh_cpu_usage();
    }
    if kinds.contains(&Kind::Mem) {
        sys.refresh_memory();
    }

    let mut networks_before: Vec<(String, u64, u64)> = Vec::new();
    if kinds.contains(&Kind::Net) {
        let nets = Networks::new_with_refreshed_list();
        networks_before = nets
            .iter()
            .map(|(n, d)| (n.clone(), d.total_received(), d.total_transmitted()))
            .collect();
    }

    let t0 = Instant::now();
    if need_sample {
        std::thread::sleep(Duration::from_millis(sample_ms));
        if kinds.contains(&Kind::Cpu) {
            sys.refresh_cpu_usage();
        }
    }
    let elapsed = t0.elapsed().as_secs_f64();

    let mut snap = Snapshot {
        timestamp: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
        cpu_usage: None,
        mem_used_bytes: None,
        mem_total_bytes: None,
        gpu_usage: None,
        cpu_temp_c: None,
        gpu_temp_c: None,
        disks: Vec::new(),
        networks: Vec::new(),
    };

    if kinds.contains(&Kind::Cpu) {
        snap.cpu_usage = Some(sys.global_cpu_usage());
    }
    if kinds.contains(&Kind::Mem) {
        snap.mem_used_bytes = Some(sys.used_memory());
        snap.mem_total_bytes = Some(sys.total_memory());
    }
    if kinds.contains(&Kind::Gpu) || kinds.contains(&Kind::Temp) {
        let (usage, gpu_temp) = gpu_usage_and_temp();
        if kinds.contains(&Kind::Gpu) {
            snap.gpu_usage = usage;
        }
        if kinds.contains(&Kind::Temp) {
            snap.cpu_temp_c = cpu_temperature(cpu_temp_sensor);
            snap.gpu_temp_c = gpu_temp;
        }
    }
    if kinds.contains(&Kind::Disk) {
        let disks = Disks::new_with_refreshed_list();
        for d in disks.iter() {
            let mount = d.mount_point().to_string_lossy().into_owned();
            if let Some(want) = mounts {
                if !want.iter().any(|w| w == &mount) {
                    continue;
                }
            }
            let total = d.total_space();
            snap.disks.push(DiskMetric {
                mount,
                used_bytes: total.saturating_sub(d.available_space()),
                total_bytes: total,
            });
        }
        snap.disks.sort_by(|a, b| a.mount.cmp(&b.mount));
    }
    if kinds.contains(&Kind::Net) {
        let nets = Networks::new_with_refreshed_list();
        for (name, d) in nets.iter() {
            if let Some(want) = ifaces {
                if !want.iter().any(|w| w == name) {
                    continue;
                }
            }
            let (rx_total, tx_total) = (d.total_received(), d.total_transmitted());
            let rates = if need_sample && elapsed > 0.0 {
                networks_before
                    .iter()
                    .find(|(n, _, _)| n == name)
                    .map(|(_, rx0, tx0)| {
                        (
                            rx_total.saturating_sub(*rx0) as f64 / elapsed,
                            tx_total.saturating_sub(*tx0) as f64 / elapsed,
                        )
                    })
            } else {
                None
            };
            snap.networks.push(NetMetric {
                iface: name.clone(),
                rx_bps: rates.map(|r| r.0),
                tx_bps: rates.map(|r| r.1),
                rx_bytes_total: rx_total,
                tx_bytes_total: tx_total,
            });
        }
        snap.networks.sort_by(|a, b| a.iface.cmp(&b.iface));
    }
    snap
}

pub fn fmt_bytes(n: u64) -> String {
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

pub fn render_pretty(s: &Snapshot) -> String {
    let mut out = format!("ts={}", s.timestamp);
    if let Some(c) = s.cpu_usage {
        out.push_str(&format!("\nCPU  {c:.1}%"));
    }
    if let (Some(u), Some(t)) = (s.mem_used_bytes, s.mem_total_bytes) {
        let pct = if t > 0 {
            u as f64 * 100.0 / t as f64
        } else {
            0.0
        };
        out.push_str(&format!(
            "\nMEM  {} / {} ({pct:.1}%)",
            fmt_bytes(u),
            fmt_bytes(t)
        ));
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
        match (n.rx_bps, n.tx_bps) {
            (Some(rx), Some(tx)) => out.push_str(&format!(
                "\nNET  {} rx {}/s tx {}/s",
                n.iface,
                fmt_bytes(rx as u64),
                fmt_bytes(tx as u64)
            )),
            _ => out.push_str(&format!(
                "\nNET  {} rx {} tx {}",
                n.iface,
                fmt_bytes(n.rx_bytes_total),
                fmt_bytes(n.tx_bytes_total)
            )),
        }
    }
    for d in &s.disks {
        let pct = if d.total_bytes > 0 {
            d.used_bytes as f64 * 100.0 / d.total_bytes as f64
        } else {
            0.0
        };
        out.push_str(&format!(
            "\nDISK {} {} / {} ({pct:.1}%)",
            d.mount,
            fmt_bytes(d.used_bytes),
            fmt_bytes(d.total_bytes)
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_parsing() {
        assert_eq!(Kind::parse("cpu").unwrap(), Kind::Cpu);
        assert_eq!(Kind::parse("MEM").unwrap(), Kind::Mem);
        assert_eq!(Kind::parse("gpu").unwrap(), Kind::Gpu);
        assert_eq!(Kind::parse("net").unwrap(), Kind::Net);
        assert_eq!(Kind::parse("disk").unwrap(), Kind::Disk);
        assert_eq!(Kind::parse("temp").unwrap(), Kind::Temp);
        assert_eq!(Kind::parse("temperature").unwrap(), Kind::Temp);
        assert!(Kind::parse("bogus").is_err());
        assert!(Kind::all().contains(&Kind::Temp));
    }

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
    fn temperature_plausibility() {
        assert!(!plausible_temp(0.0));
        assert!(!plausible_temp(-5.0));
        assert!(plausible_temp(42.0));
        assert!(plausible_temp(150.0));
        assert!(!plausible_temp(151.0));
    }

    #[test]
    fn cpu_temp_sensor_scoring() {
        let cands: Vec<(String, f32)> = vec![
            ("Core 0".into(), 40.0),
            ("Tctl".into(), 50.0),
            ("Package id 0".into(), 55.0),
        ];
        // Package (Intel) beats Tctl (AMD) beats Core
        assert_eq!(
            pick_cpu_temp_sensor(&cands, None).unwrap().0,
            "Package id 0"
        );
        // Explizites Label aus der Config gewinnt gegen den Score
        assert_eq!(
            pick_cpu_temp_sensor(&cands, Some("Core 0")).unwrap().0,
            "Core 0"
        );
        // Unknown label falls back to the best candidate
        assert_eq!(
            pick_cpu_temp_sensor(&cands, Some("gibt-es-nicht"))
                .unwrap()
                .0,
            "Package id 0"
        );
        assert!(pick_cpu_temp_sensor(&[], None).is_none());

        let amd: Vec<(String, f32)> = vec![("Tdie".into(), 45.0), ("Tctl".into(), 48.0)];
        assert_eq!(pick_cpu_temp_sensor(&amd, None).unwrap().0, "Tctl");
    }

    #[test]
    fn pretty_render_includes_temps() {
        let snap = Snapshot {
            timestamp: 42,
            cpu_usage: Some(12.5),
            mem_used_bytes: Some(1024),
            mem_total_bytes: Some(2048),
            gpu_usage: Some(33.0),
            cpu_temp_c: Some(61.5),
            gpu_temp_c: Some(47.0),
            disks: vec![DiskMetric {
                mount: "/".into(),
                used_bytes: 512,
                total_bytes: 1024,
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
        assert!(text.contains("CPU  12.5%"));
        assert!(text.contains("TEMP CPU 61.5°C"));
        assert!(text.contains("TEMP GPU0 47.0°C"));
        assert!(text.contains("NET  eno1 rx 2.0 KiB/s tx 1.0 KiB/s"));
        assert!(text.contains("DISK / 512 B / 1.0 KiB (50.0%)"));
    }
}
