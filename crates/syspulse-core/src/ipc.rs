//! IPC zwischen `daemon` und `export`.
//!
//! `tsink` holds its directory exclusively — a second process cannot open the DB
//! in parallel. So `export` reads through
//! diesen Socket (Unix-Domain-Socket bzw. Windows Named Pipe `\\.\pipe\syspulse`,
//! eine JSON-Anfrage pro Verbindung, JSONL-Antwort bis EOF).
//! Without a running daemon, `export` falls back to direct DB access.

use crate::config;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use tsink::Database;

pub const ALL_METRICS: &[&str] = &[
    "cpu_usage",
    "mem_used_bytes",
    "mem_total_bytes",
    "gpu_usage",
    "net_rx_bytes",
    "net_tx_bytes",
    "disk_used_bytes",
    "disk_total_bytes",
    "temp_cpu_c",
    "temp_gpu_c",
];

#[derive(Debug, Serialize, Deserialize)]
pub struct Request {
    pub metrics: Vec<String>,
    pub from: i64,
    pub to: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Point {
    pub metric: String,
    pub labels: BTreeMap<String, String>,
    pub timestamp: i64,
    pub value: f64,
}

/// Hard cap per export — protects against absurd output sizes
/// (RAM stays small via streaming either way; use
/// `--since`/`--last`/`--bucket` for large ranges).
pub const MAX_EXPORT_POINTS: usize = 1_000_000;

/// Streams points lazily from tsink (Query iterator per series) to `on_point`
/// without collecting the range in RAM.
pub fn stream_points<F>(
    db: &Database,
    req: &Request,
    on_point: &mut F,
) -> Result<(), Box<dyn std::error::Error>>
where
    F: FnMut(Point) -> Result<(), Box<dyn std::error::Error>>,
{
    if req.from >= req.to {
        return Ok(()); // z. B. Cursor in der Zukunft (Clock-Skew) — leer statt Fehler
    }
    let mut count = 0usize;
    for metric in &req.metrics {
        let selection = tsink::SeriesSelection::new().with_metric(metric.as_str());
        let mut series_list = db.series(&selection)?;
        series_list.sort();
        for series in &series_list {
            let labels: BTreeMap<String, String> = series
                .labels
                .iter()
                .map(|l| (l.name.clone(), l.value.clone()))
                .collect();
            let iter = db
                .query(metric)
                .labels(&series.labels)
                .range(req.from..req.to)
                .iter()?;
            for p in iter {
                let p = p?;
                if let Some(v) = p.value_as_f64() {
                    count += 1;
                    if count > MAX_EXPORT_POINTS {
                        return Err(format!(
                            "export would exceed {MAX_EXPORT_POINTS} points — narrow the time range (--since/--last) or use --bucket"
                        )
                        .into());
                    }
                    on_point(Point {
                        metric: metric.clone(),
                        labels: labels.clone(),
                        timestamp: p.timestamp,
                        value: v,
                    })?;
                }
            }
        }
    }
    Ok(())
}

// ---------- Server (Daemon, nur Unix) ----------

#[cfg(unix)]
pub fn serve(
    db: Database,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> Option<std::thread::JoinHandle<()>> {
    use std::io::BufRead as _;
    use std::os::unix::net::UnixListener;
    use std::sync::atomic::Ordering;

    let path = config::socket_path()?;
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::remove_file(&path); // stale socket of a crashed daemon
    let listener = UnixListener::bind(&path).ok()?;
    listener.set_nonblocking(true).ok()?;
    eprintln!("syspulse daemon: IPC {}", path.display());

    Some(std::thread::spawn(move || {
        while !stop.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let mut line = String::new();
                    let Ok(read_half) = stream.try_clone() else {
                        continue;
                    };
                    let mut reader = std::io::BufReader::new(read_half);
                    if reader.read_line(&mut line).is_ok() {
                        if let Ok(req) = serde_json::from_str::<Request>(&line) {
                            let res = stream_points(&db, &req, &mut |p| {
                                writeln!(stream, "{}", serde_json::to_string(&p)?)?;
                                Ok(())
                            });
                            if let Err(e) = res {
                                let _ = writeln!(
                                    stream,
                                    "{}",
                                    serde_json::json!({ "error": e.to_string() })
                                );
                            }
                        }
                    }
                    let _ = stream.shutdown(std::net::Shutdown::Both);
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                Err(_) => break,
            }
        }
        drop(listener);
        let _ = std::fs::remove_file(&path);
    }))
}

#[cfg(windows)]
const PIPE_NAME: &str = r"\\.\pipe\syspulse";

#[cfg(windows)]
pub fn serve(
    db: Database,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> Option<std::thread::JoinHandle<()>> {
    use std::io::{Read as _, Write as _};
    use std::os::windows::io::FromRawHandle as _;
    use std::sync::atomic::Ordering;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };

    eprintln!("syspulse daemon: IPC {PIPE_NAME}");
    Some(std::thread::spawn(move || {
        let name: Vec<u16> = PIPE_NAME.encode_utf16().chain(std::iter::once(0)).collect();
        let create_instance = || unsafe {
            CreateNamedPipeW(
                PCWSTR(name.as_ptr()),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_WAIT,
                PIPE_UNLIMITED_INSTANCES,
                65_536,
                65_536,
                0,
                None,
            )
        };
        let mut next = create_instance();
        while !stop.load(Ordering::SeqCst) {
            let handle = next;
            if handle.is_invalid() {
                break;
            }
            // ERROR_PIPE_CONNECTED (535) means the client was already there: success too.
            let _ = unsafe { ConnectNamedPipe(handle, None) };
            // Offer the next instance before serving this one. Without it the pipe
            // does not exist in between and `export` would conclude there is no daemon.
            next = create_instance();
            let file = unsafe { std::fs::File::from_raw_handle(handle.0) };
            // Anfrage = eine JSON-Zeile lesen
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let mut reader = &file;
            loop {
                match reader.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => {
                        buf.extend_from_slice(&chunk[..n]);
                        if buf.contains(&b'\n') {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
            if let Ok(req) = serde_json::from_slice::<Request>(&buf) {
                let mut writer = &file;
                let res = stream_points(&db, &req, &mut |p| {
                    writeln!(writer, "{}", serde_json::to_string(&p)?)?;
                    Ok(())
                });
                if let Err(e) = res {
                    let _ = writeln!(writer, "{}", serde_json::json!({ "error": e.to_string() }));
                }
                let _ = writer.flush();
            }
            // file wird hier gedroppt = Handle geschlossen, Client sieht EOF
        }
    }))
}

#[cfg(not(any(unix, windows)))]
pub fn serve(
    _db: Database,
    _stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> Option<std::thread::JoinHandle<()>> {
    None
}

// ---------- Client (`export`) ----------

fn parse_point_line(line: &str) -> Result<Point, Box<dyn std::error::Error>> {
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(line) {
        if let Some(msg) = v.get("error").and_then(|e| e.as_str()) {
            return Err(msg.to_string().into());
        }
    }
    Ok(serde_json::from_str::<Point>(line)?)
}

/// Connects to the daemon's pipe; None = no daemon. Waits while every instance is
/// taken (ERROR_PIPE_BUSY), i.e. until the server offers the next one.
#[cfg(windows)]
fn open_pipe() -> Option<std::fs::File> {
    const ERROR_PIPE_BUSY: i32 = 231;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        let opened = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(PIPE_NAME);
        match opened {
            Ok(pipe) => return Some(pipe),
            Err(e)
                if e.raw_os_error() == Some(ERROR_PIPE_BUSY)
                    && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(_) => return None,
        }
    }
}

fn ipc_available() -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::net::UnixStream;
        let Some(path) = config::socket_path() else {
            return false;
        };
        return UnixStream::connect(&path).is_ok();
    }
    #[cfg(windows)]
    {
        return open_pipe().is_some();
    }
    #[allow(unreachable_code)]
    false
}

/// Streamt Punkte vom Daemon (IPC) an `on_point`; None = kein Daemon erreichbar.
fn stream_via_ipc<F>(
    req: &Request,
    on_point: &mut F,
) -> Result<Option<()>, Box<dyn std::error::Error>>
where
    F: FnMut(Point) -> Result<(), Box<dyn std::error::Error>>,
{
    #[cfg(unix)]
    {
        use std::os::unix::net::UnixStream;
        let Some(path) = config::socket_path() else {
            return Ok(None);
        };
        let mut stream = match UnixStream::connect(&path) {
            Ok(s) => s,
            Err(_) => return Ok(None),
        };
        writeln!(stream, "{}", serde_json::to_string(req)?)?;
        let reader = BufReader::new(stream);
        for line in reader.lines() {
            let line = line?;
            if !line.trim().is_empty() {
                on_point(parse_point_line(&line)?)?;
            }
        }
        return Ok(Some(()));
    }
    #[cfg(windows)]
    {
        let Some(stream) = open_pipe() else {
            return Ok(None);
        };
        (&stream).write_all(format!("{}\n", serde_json::to_string(req)?).as_bytes())?;
        let reader = BufReader::new(stream);
        for line in reader.lines() {
            let line = line?;
            if !line.trim().is_empty() {
                on_point(parse_point_line(&line)?)?;
            }
        }
        return Ok(Some(()));
    }
    #[allow(unreachable_code)]
    Ok(None)
}

fn open_storage(
    data_dir: Option<PathBuf>,
) -> Result<crate::storage::Storage, Box<dyn std::error::Error>> {
    let cfg = config::config_path().and_then(|p| {
        if p.exists() {
            config::Config::load(&p).ok()
        } else {
            None
        }
    });
    let retention_days = cfg.as_ref().map(|c| c.retention_days).unwrap_or(365);
    let memory_budget_mb = cfg.as_ref().map(|c| c.memory_budget_mb).unwrap_or(512);
    let path = data_dir
        .or_else(config::data_dir)
        .ok_or("cannot determine data directory (XDG/HOME missing?)")?;
    crate::storage::Storage::open(&path, retention_days, memory_budget_mb)
}

/// Fresh live snapshot (like `syspulse now`) as points — for `--include-now`.
/// Net deltas are estimated as measured rate × `network_secs`,
/// da ein einzelner Snapshot kein “seit letztem Tick” kennt.
fn live_points(metrics: &[String]) -> Vec<Point> {
    use crate::metrics::Kind;
    use std::collections::HashSet;

    let want = |m: &str| metrics.iter().any(|x| x == m);
    let mut kinds: HashSet<Kind> = HashSet::new();
    if want("cpu_usage") {
        kinds.insert(Kind::Cpu);
    }
    if want("mem_used_bytes") || want("mem_total_bytes") {
        kinds.insert(Kind::Mem);
    }
    if want("gpu_usage") {
        kinds.insert(Kind::Gpu);
    }
    if want("net_rx_bytes") || want("net_tx_bytes") {
        kinds.insert(Kind::Net);
    }
    if want("disk_used_bytes") || want("disk_total_bytes") {
        kinds.insert(Kind::Disk);
    }
    if want("temp_cpu_c") || want("temp_gpu_c") {
        kinds.insert(Kind::Temp);
    }
    if kinds.is_empty() {
        return Vec::new();
    }

    let cfg = config::config_path().and_then(|p| {
        if p.exists() {
            config::Config::load(&p).ok()
        } else {
            None
        }
    });
    let mounts = cfg
        .as_ref()
        .filter(|c| !c.targets.disks.is_empty())
        .map(|c| c.targets.disks.clone())
        .unwrap_or_else(crate::detect::detect_disks);
    let ifaces = cfg
        .as_ref()
        .filter(|c| !c.targets.network_interfaces.is_empty())
        .map(|c| c.targets.network_interfaces.clone())
        .unwrap_or_else(crate::detect::detect_network_interfaces);
    let net_interval = cfg.as_ref().map(|c| c.intervals.network_secs).unwrap_or(60) as f64;

    let snap = crate::metrics::collect(
        &kinds,
        Some(&mounts),
        Some(&ifaces),
        250,
        cfg.as_ref()
            .and_then(|c| c.targets.cpu_temp_sensor.as_deref()),
    );
    let ts = snap.timestamp as i64;
    let mut out = Vec::new();
    let mut push = |metric: &str, labels: BTreeMap<String, String>, value: f64| {
        if want(metric) {
            out.push(Point {
                metric: metric.to_string(),
                labels,
                timestamp: ts,
                value,
            });
        }
    };
    if let Some(v) = snap.cpu_usage {
        push("cpu_usage", BTreeMap::new(), v as f64);
    }
    if let Some(v) = snap.mem_used_bytes {
        push("mem_used_bytes", BTreeMap::new(), v as f64);
    }
    if let Some(v) = snap.mem_total_bytes {
        push("mem_total_bytes", BTreeMap::new(), v as f64);
    }
    if let Some(v) = snap.gpu_usage {
        push(
            "gpu_usage",
            BTreeMap::from([("gpu".into(), "0".into())]),
            v as f64,
        );
    }
    if let Some(v) = snap.cpu_temp_c {
        push("temp_cpu_c", BTreeMap::new(), v as f64);
    }
    if let Some(v) = snap.gpu_temp_c {
        push(
            "temp_gpu_c",
            BTreeMap::from([("gpu".into(), "0".into())]),
            v as f64,
        );
    }
    for n in &snap.networks {
        if let Some(rx) = n.rx_bps {
            push(
                "net_rx_bytes",
                BTreeMap::from([("iface".into(), n.iface.clone())]),
                rx * net_interval,
            );
        }
        if let Some(tx) = n.tx_bps {
            push(
                "net_tx_bytes",
                BTreeMap::from([("iface".into(), n.iface.clone())]),
                tx * net_interval,
            );
        }
    }
    for d in &snap.disks {
        push(
            "disk_used_bytes",
            BTreeMap::from([("mount".into(), d.mount.clone())]),
            d.used_bytes as f64,
        );
        push(
            "disk_total_bytes",
            BTreeMap::from([("mount".into(), d.mount.clone())]),
            d.total_bytes as f64,
        );
    }
    out
}

/// The daemon answered the first connection but not a later one: the output
/// would be incomplete, so this must not pass as success.
const DAEMON_GONE: &str = "lost the connection to the daemon during the export";

#[allow(clippy::too_many_arguments)]
pub fn run_export(
    since: Option<i64>,
    last: Option<String>,
    metric: Option<String>,
    bucket: Option<String>,
    csv: bool,
    include_now: bool,
    data_dir: Option<PathBuf>,
) -> Result<(), Box<dyn std::error::Error>> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let from = match (since, &last) {
        (Some(s), _) => s,
        (None, Some(d)) => {
            let dur = humantime::parse_duration(d).map_err(|e| -> Box<dyn std::error::Error> {
                format!("--last '{d}': {e}").into()
            })?;
            now - dur.as_secs() as i64
        }
        (None, None) => now - 86_400,
    };
    let bucket_secs: Option<i64> = match &bucket {
        Some(b) => {
            let d = humantime::parse_duration(b).map_err(|e| -> Box<dyn std::error::Error> {
                format!("--bucket '{b}': {e}").into()
            })?;
            if d.as_secs() == 0 {
                return Err("--bucket must be > 0".into());
            }
            Some(d.as_secs() as i64)
        }
        None => None,
    };

    let req = Request {
        metrics: match &metric {
            Some(m) => vec![m.clone()],
            None => ALL_METRICS.iter().map(|s| s.to_string()).collect(),
        },
        from,
        to: now + 1, // tsink-Range ist halb-offen
    };

    // Streaming: Punkte werden einzeln durchgereicht, nie als Gesamtliste im RAM gehalten.
    // Live points (small list) double as the dedup key for the same second.
    let live: Vec<Point> = if include_now {
        live_points(&req.metrics)
    } else {
        Vec::new()
    };
    let live_keys: std::collections::HashSet<(String, BTreeMap<String, String>, i64)> = live
        .iter()
        .map(|p| (p.metric.clone(), p.labels.clone(), p.timestamp))
        .collect();
    let is_live_dup =
        |pt: &Point| live_keys.contains(&(pt.metric.clone(), pt.labels.clone(), pt.timestamp));

    let stdout = std::io::stdout();
    let mut out = std::io::BufWriter::new(stdout.lock());
    let write_point = |out: &mut dyn Write, pt: &Point| -> Result<(), Box<dyn std::error::Error>> {
        if csv {
            let labels: Vec<String> = pt.labels.iter().map(|(k, v)| format!("{k}={v}")).collect();
            writeln!(
                out,
                "{},{},{},{}",
                pt.metric,
                labels.join(";"),
                pt.timestamp,
                fmt_value(pt.value)
            )?;
        } else {
            writeln!(out, "{}", serde_json::to_string(pt)?)?;
        }
        Ok(())
    };
    if csv {
        writeln!(out, "metric,labels,timestamp,value")?;
    }

    let via_ipc = ipc_available();
    // Only open direct access when no daemon answers
    let direct_storage = if via_ipc {
        None
    } else {
        Some(open_storage(data_dir)?)
    };

    if let Some(bucket_secs) = bucket_secs {
        // Aggregation in-stream: RAM ~ buckets × series, independent of point count
        type BucketKey = (String, BTreeMap<String, String>, i64);
        let mut buckets: BTreeMap<BucketKey, (f64, u64)> = BTreeMap::new();
        {
            let add = |pt: Point, buckets: &mut BTreeMap<BucketKey, (f64, u64)>| {
                let start = pt.timestamp - pt.timestamp.rem_euclid(bucket_secs);
                let e = buckets
                    .entry((pt.metric, pt.labels, start))
                    .or_insert((0.0, 0));
                e.0 += pt.value;
                e.1 += 1;
            };
            if via_ipc {
                stream_via_ipc(&req, &mut |pt| {
                    if !is_live_dup(&pt) {
                        add(pt, &mut buckets);
                    }
                    Ok(())
                })?
                .ok_or(DAEMON_GONE)?;
            } else if let Some(storage) = &direct_storage {
                stream_points(&storage.database(), &req, &mut |pt| {
                    if !is_live_dup(&pt) {
                        add(pt, &mut buckets);
                    }
                    Ok(())
                })?;
            }
            for pt in live {
                add(pt, &mut buckets);
            }
        }
        for ((metric, labels, timestamp), (sum, n)) in &buckets {
            let pt = Point {
                metric: metric.clone(),
                labels: labels.clone(),
                timestamp: *timestamp,
                value: sum / *n as f64,
            };
            write_point(&mut out, &pt)?;
        }
    } else {
        // Stream per metric (sorted alphabetically), live points appended to each metric
        let mut metrics = req.metrics.clone();
        metrics.sort();
        metrics.dedup();
        for m in &metrics {
            let sub = Request {
                metrics: vec![m.clone()],
                from: req.from,
                to: req.to,
            };
            if via_ipc {
                stream_via_ipc(&sub, &mut |pt| {
                    if !is_live_dup(&pt) {
                        write_point(&mut out, &pt)?;
                    }
                    Ok(())
                })?
                .ok_or(DAEMON_GONE)?;
            } else if let Some(storage) = &direct_storage {
                stream_points(&storage.database(), &sub, &mut |pt| {
                    if !is_live_dup(&pt) {
                        write_point(&mut out, &pt)?;
                    }
                    Ok(())
                })?;
            }
            for pt in live.iter().filter(|pt| &pt.metric == m) {
                write_point(&mut out, pt)?;
            }
        }
    }

    out.flush()?;
    if let Some(storage) = direct_storage {
        storage.close()?;
    }
    Ok(())
}

fn fmt_value(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 9e15 {
        format!("{}", v as i64)
    } else {
        format!("{v}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tsink::Label;

    #[test]
    fn fmt_value_formats() {
        assert_eq!(fmt_value(42.0), "42");
        assert_eq!(fmt_value(-7.0), "-7");
        assert_eq!(fmt_value(1.5), "1.5");
        assert_eq!(fmt_value(0.7407407164573669), "0.7407407164573669");
    }

    #[test]
    fn parse_point_line_ok_and_error() {
        let p =
            parse_point_line(r#"{"metric":"cpu_usage","labels":{},"timestamp":100,"value":12.5}"#)
                .unwrap();
        assert_eq!(p.metric, "cpu_usage");
        assert_eq!(p.timestamp, 100);
        assert_eq!(p.value, 12.5);

        let err = parse_point_line(r#"{"error":"too many points"}"#).unwrap_err();
        assert!(err.to_string().contains("too many points"));
    }

    #[test]
    fn stream_points_from_in_memory_db() {
        let db = Database::in_memory().unwrap();
        let eth = [Label::new("iface", "eno1")];
        db.insert_labeled("net_rx_bytes", &eth, 100, 1000_u64)
            .unwrap();
        db.insert_labeled("net_rx_bytes", &eth, 200, 1500_u64)
            .unwrap();
        db.insert_labeled("net_rx_bytes", &eth, 300, 9999_u64)
            .unwrap(); // outside the range
        db.insert("cpu_usage", 150, 42.5_f64).unwrap();

        let req = Request {
            metrics: vec!["cpu_usage".into(), "net_rx_bytes".into()],
            from: 0,
            to: 250,
        };
        let mut out: Vec<Point> = Vec::new();
        stream_points(&db, &req, &mut |p| {
            out.push(p);
            Ok(())
        })
        .unwrap();

        assert_eq!(out.len(), 3);
        // Reihenfolge der Request-Metriken, Punkte je Serie zeitaufsteigend
        assert_eq!(out[0].metric, "cpu_usage");
        assert_eq!(out[1].metric, "net_rx_bytes");
        assert_eq!(out[1].value, 1000.0);
        assert_eq!(out[2].value, 1500.0);
        assert_eq!(out[1].labels.get("iface").map(|s| s.as_str()), Some("eno1"));
        db.close().unwrap();
    }

    #[test]
    fn stream_points_empty_range_is_ok() {
        let db = Database::in_memory().unwrap();
        db.insert("cpu_usage", 10, 1.0_f64).unwrap();
        let req = Request {
            metrics: vec!["cpu_usage".into()],
            from: 500,
            to: 100,
        };
        let mut count = 0;
        stream_points(&db, &req, &mut |_| {
            count += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(count, 0);
        db.close().unwrap();
    }
}
