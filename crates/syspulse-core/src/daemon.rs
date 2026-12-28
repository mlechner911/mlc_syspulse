use crate::config::Config;
use crate::metrics::{collect, Kind};
use crate::storage::{snapshot_to_rows, LastTotals, Storage};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tsink::Row;

/// Batch-Flush alle 10 Minuten, plus Flush bei Shutdown.
pub const FLUSH_SECS: u64 = 600;
const MAX_BUFFER_ROWS: usize = 10_000;
const SAMPLE_MS: u64 = 250;

struct Schedule {
    kind: Kind,
    interval: Duration,
    next_at: Instant,
}

/// `syspulse stop`: ends the running daemon and waits until it has saved its data.
pub fn stop() -> Result<(), Box<dyn std::error::Error>> {
    match crate::ipc::connect() {
        Some(connection) => connection.stop(),
        None => {
            eprintln!("no daemon is running");
            Ok(())
        }
    }
}

fn load_config(path: Option<PathBuf>) -> Result<Config, Box<dyn std::error::Error>> {
    if let Some(path) = path {
        return Config::load(&path);
    }
    match crate::config::config_path() {
        Some(path) if path.exists() => Config::load(&path),
        _ => {
            eprintln!("syspulse daemon: no config found, using live detection");
            Ok(crate::detect::detect())
        }
    }
}

pub fn run(
    config_path: Option<PathBuf>,
    data_dir: Option<PathBuf>,
) -> Result<(), Box<dyn std::error::Error>> {
    let cfg = load_config(config_path)?;
    let data_path = data_dir
        .or_else(crate::config::data_dir)
        .ok_or("cannot determine data directory (XDG/HOME missing?)")?;
    let storage = Storage::open(&data_path, cfg.retention_days, cfg.memory_budget_mb)?;
    eprintln!(
        "syspulse daemon: db={} retention={}d flush={}s",
        data_path.display(),
        cfg.retention_days,
        FLUSH_SECS
    );

    let stop = Arc::new(AtomicBool::new(false));
    ctrlc::set_handler({
        let stop = stop.clone();
        move || stop.store(true, Ordering::SeqCst)
    })?;
    // IPC server for `export` (tsink locks its directory exclusively) and `stop`.
    let ipc_server = crate::ipc::serve(storage.database(), stop.clone());

    let now = Instant::now();
    let mut schedules: Vec<Schedule> = vec![
        (Kind::Cpu, cfg.intervals.cpu_secs),
        (Kind::Mem, cfg.intervals.memory_secs),
        (Kind::Swap, cfg.intervals.swap_secs),
        (Kind::Gpu, cfg.intervals.gpu_secs),
        (Kind::Net, cfg.intervals.network_secs),
        (Kind::Temp, cfg.intervals.temp_secs),
        (Kind::Uptime, cfg.intervals.uptime_secs),
        (Kind::Disk, cfg.intervals.disk_secs),
        (Kind::DiskIo, cfg.intervals.disk_io_secs),
    ]
    .into_iter()
    .filter(|(k, s)| *s > 0 && (*k != Kind::Gpu || cfg.targets.gpu))
    .map(|(kind, secs)| Schedule {
        kind,
        interval: Duration::from_secs(secs),
        next_at: now, // erster Tick sofort
    })
    .collect();
    if schedules.is_empty() {
        return Err("all intervals are 0 — nothing to do".into());
    }

    let mounts: Vec<String> = if cfg.targets.disks.is_empty() {
        crate::detect::detect_disks()
    } else {
        cfg.targets.disks.clone()
    };
    let ifaces: Vec<String> = if cfg.targets.network_interfaces.is_empty() {
        crate::detect::detect_network_interfaces()
    } else {
        cfg.targets.network_interfaces.clone()
    };

    let mut buffer: Vec<Row> = Vec::new();
    let mut last_totals = LastTotals::default();
    let mut last_flush = Instant::now();

    let flush =
        |buffer: &mut Vec<Row>, storage: &Storage| -> Result<(), Box<dyn std::error::Error>> {
            if buffer.is_empty() {
                return Ok(());
            }
            let n = buffer.len();
            storage.write_batch(buffer)?;
            storage.flush()?;
            buffer.clear();
            eprintln!("syspulse daemon: flushed {n} points");
            Ok(())
        };

    while !stop.load(Ordering::SeqCst) {
        let tick_start = Instant::now();
        let due: HashSet<Kind> = schedules
            .iter()
            .filter(|s| s.next_at <= tick_start)
            .map(|s| s.kind)
            .collect();

        if !due.is_empty() {
            let snap = collect(
                &due,
                Some(&mounts),
                Some(&ifaces),
                SAMPLE_MS,
                cfg.targets.cpu_temp_sensor.as_deref(),
            );
            buffer.extend(snapshot_to_rows(&snap, &mut last_totals));
            // Advance drift-free; skip missed ticks instead of catching up.
            let after = Instant::now();
            for s in schedules.iter_mut().filter(|s| due.contains(&s.kind)) {
                s.next_at += s.interval;
                while s.next_at <= after {
                    s.next_at += s.interval;
                }
            }
        }

        if last_flush.elapsed() >= Duration::from_secs(FLUSH_SECS)
            || buffer.len() >= MAX_BUFFER_ROWS
        {
            flush(&mut buffer, &storage)?;
            last_flush = Instant::now();
        }

        let next = schedules
            .iter()
            .map(|s| s.next_at)
            .min()
            .unwrap_or_else(Instant::now);
        let sleep = next.saturating_duration_since(Instant::now());
        // Sleep in small chunks so SIGTERM/SIGINT is noticed promptly.
        let chunk = Duration::from_millis(200);
        let mut remaining = sleep;
        while remaining > Duration::ZERO && !stop.load(Ordering::SeqCst) {
            let d = remaining.min(chunk);
            std::thread::sleep(d);
            remaining -= d;
        }
    }

    eprintln!("syspulse daemon: stopping, flushing …");
    let saved = flush(&mut buffer, &storage).and_then(|()| storage.close());
    ipc_server.finish(&saved);
    saved?;
    eprintln!("syspulse daemon: exited");
    Ok(())
}
