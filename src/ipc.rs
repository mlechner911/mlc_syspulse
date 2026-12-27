//! IPC zwischen `daemon` und `export`.
//!
//! `tsink` hält sein Verzeichnis exklusiv — ein zweiter Prozess kann die DB
//! nicht parallel öffnen. Deshalb liest `export` im laufenden Betrieb über
//! diesen Socket (Unix-Domain-Socket bzw. Windows Named Pipe `\\.\pipe\syspulse`,
//! eine JSON-Anfrage pro Verbindung, JSONL-Antwort bis EOF).
//! Steht kein Daemon, fällt `export` auf den direkten DB-Zugriff zurück.

use crate::config;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use tsink::Database;

pub const ALL_METRICS: &[&str] = &[
    "cpu_usage", "mem_used_bytes", "mem_total_bytes", "gpu_usage",
    "net_rx_bytes", "net_tx_bytes", "disk_used_bytes", "disk_total_bytes",
    "temp_cpu_c", "temp_gpu_c",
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

pub fn query_db(db: &Database, req: &Request) -> Result<Vec<Point>, Box<dyn std::error::Error>> {
    let mut out = Vec::new();
    for metric in &req.metrics {
        for series in db.read_metric(metric, req.from..req.to)? {
            let labels: BTreeMap<String, String> = series
                .series
                .labels
                .iter()
                .map(|l| (l.name.clone(), l.value.clone()))
                .collect();
            for p in series.points {
                if let Some(v) = p.value_as_f64() {
                    out.push(Point {
                        metric: metric.clone(),
                        labels: labels.clone(),
                        timestamp: p.timestamp,
                        value: v,
                    });
                }
            }
        }
    }
    out.sort_by(|a, b| {
        a.metric.cmp(&b.metric)
            .then(a.labels.cmp(&b.labels))
            .then(a.timestamp.cmp(&b.timestamp))
    });
    Ok(out)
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
    let _ = std::fs::remove_file(&path); // stale Socket eines abgestürzten Daemons
    let listener = UnixListener::bind(&path).ok()?;
    listener.set_nonblocking(true).ok()?;
    eprintln!("syspulse daemon: IPC {}", path.display());

    Some(std::thread::spawn(move || {
        while !stop.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let mut line = String::new();
                    let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
                    if reader.read_line(&mut line).is_ok() {
                        if let Ok(req) = serde_json::from_str::<Request>(&line) {
                            if let Ok(points) = query_db(&db, &req) {
                                for p in &points {
                                    let _ = writeln!(stream, "{}", serde_json::to_string(p).unwrap());
                                }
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
    use windows::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };
    use windows::core::PCWSTR;

    eprintln!("syspulse daemon: IPC {PIPE_NAME}");
    Some(std::thread::spawn(move || {
        let name: Vec<u16> = PIPE_NAME.encode_utf16().chain(std::iter::once(0)).collect();
        while !stop.load(Ordering::SeqCst) {
            let handle = unsafe {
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
            if handle.is_invalid() {
                break;
            }
            // ERROR_PIPE_CONNECTED (535) bedeutet: Client war schon verbunden — ebenfalls Erfolg.
            let _ = unsafe { ConnectNamedPipe(handle, None) };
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
                if let Ok(points) = query_db(&db, &req) {
                    let mut writer = &file;
                    for p in &points {
                        let _ = writeln!(writer, "{}", serde_json::to_string(p).unwrap());
                    }
                    let _ = writer.flush();
                }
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

fn query_via_ipc(req: &Request) -> Result<Option<Vec<Point>>, Box<dyn std::error::Error>> {
    #[cfg(unix)]
    {
        use std::os::unix::net::UnixStream;
        let Some(path) = config::socket_path() else { return Ok(None) };
        let mut stream = match UnixStream::connect(&path) {
            Ok(s) => s,
            Err(_) => return Ok(None), // kein Daemon → Direktzugriff
        };
        writeln!(stream, "{}", serde_json::to_string(req)?)?;
        let reader = BufReader::new(stream);
        let mut points = Vec::new();
        for line in reader.lines() {
            let line = line?;
            if !line.trim().is_empty() {
                points.push(serde_json::from_str::<Point>(&line)?);
            }
        }
        return Ok(Some(points));
    }
    #[cfg(windows)]
    {
        let stream = match std::fs::OpenOptions::new().read(true).write(true).open(PIPE_NAME) {
            Ok(s) => s,
            Err(_) => return Ok(None), // kein Daemon → Direktzugriff
        };
        (&stream).write_all(format!("{}\n", serde_json::to_string(req)?).as_bytes())?;
        let reader = BufReader::new(stream);
        let mut points = Vec::new();
        for line in reader.lines() {
            let line = line?;
            if !line.trim().is_empty() {
                points.push(serde_json::from_str::<Point>(&line)?);
            }
        }
        return Ok(Some(points));
    }
    #[allow(unreachable_code)]
    Ok(None)
}

fn query_direct(
    req: &Request,
    data_dir: Option<PathBuf>,
) -> Result<Vec<Point>, Box<dyn std::error::Error>> {
    let retention_days = config::config_path()
        .and_then(|p| if p.exists() { config::Config::load(&p).ok() } else { None })
        .map(|c| c.retention_days)
        .unwrap_or(365);
    let path = data_dir
        .or_else(config::data_dir)
        .ok_or("kein Datenverzeichnis ermittelbar (XDG/HOME fehlt?)")?;
    let storage = crate::storage::Storage::open(&path, retention_days)?;
    let points = query_db(&storage.database(), req)?;
    storage.close()?;
    Ok(points)
}

#[allow(clippy::too_many_arguments)]
pub fn run_export(
    since: Option<i64>,
    last: Option<String>,
    metric: Option<String>,
    bucket: Option<String>,
    csv: bool,
    data_dir: Option<PathBuf>,
) -> Result<(), Box<dyn std::error::Error>> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let from = match (since, &last) {
        (Some(s), _) => s,
        (None, Some(d)) => {
            let dur = humantime::parse_duration(d)
                .map_err(|e| -> Box<dyn std::error::Error> { format!("--last '{d}': {e}").into() })?;
            now - dur.as_secs() as i64
        }
        (None, None) => now - 86_400,
    };
    let bucket_secs: Option<i64> = match &bucket {
        Some(b) => {
            let d = humantime::parse_duration(b)
                .map_err(|e| -> Box<dyn std::error::Error> { format!("--bucket '{b}': {e}").into() })?;
            if d.as_secs() == 0 {
                return Err("--bucket muss > 0 sein".into());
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

    let mut points = match query_via_ipc(&req)? {
        Some(p) => p,
        None => query_direct(&req, data_dir)?,
    };

    if let Some(b) = bucket_secs {
        points = downsample(points, b);
    }

    let mut out = std::io::stdout().lock();
    if csv {
        writeln!(out, "metric,labels,timestamp,value")?;
        for p in &points {
            let labels: Vec<String> = p.labels.iter().map(|(k, v)| format!("{k}={v}")).collect();
            writeln!(out, "{},{},{},{}", p.metric, labels.join(";"), p.timestamp, fmt_value(p.value))?;
        }
    } else {
        for p in &points {
            writeln!(out, "{}", serde_json::to_string(p)?)?;
        }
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

/// Mittelwert je (Metrik, Labels, Bucket-Start) — reduziert lange Offline-Zeiträume.
fn downsample(points: Vec<Point>, bucket_secs: i64) -> Vec<Point> {
    let mut buckets: BTreeMap<(String, BTreeMap<String, String>, i64), (f64, u64)> = BTreeMap::new();
    for p in points {
        let start = p.timestamp - p.timestamp.rem_euclid(bucket_secs);
        let e = buckets.entry((p.metric, p.labels, start)).or_insert((0.0, 0));
        e.0 += p.value;
        e.1 += 1;
    }
    buckets
        .into_iter()
        .map(|((metric, labels, timestamp), (sum, n))| Point {
            metric,
            labels,
            timestamp,
            value: sum / n as f64,
        })
        .collect()
}
