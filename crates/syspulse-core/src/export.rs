//! `syspulse export`: history as JSON Lines or CSV.
//!
//! Reads from the running daemon, or directly from the database if there is none.
//! Points are passed on one by one, never held in RAM as a whole.

use crate::config::{self, Config};
use crate::ipc::{self, Point, Request};
use crate::live;
use crate::storage::Storage;
use std::collections::BTreeMap;
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// In output order (alphabetical).
pub const ALL_METRICS: &[&str] = &[
    "cpu_usage",
    "disk_read_bytes",
    "disk_total_bytes",
    "disk_used_bytes",
    "disk_written_bytes",
    "gpu_usage",
    "mem_total_bytes",
    "mem_used_bytes",
    "net_rx_bytes",
    "net_tx_bytes",
    "swap_total_bytes",
    "swap_used_bytes",
    "temp_cpu_c",
    "temp_gpu_c",
    "uptime_secs",
];

const DEFAULT_RANGE_SECS: i64 = 86_400;

/// Arguments of `syspulse export`.
#[derive(Debug, Default)]
pub struct Options {
    /// Unix timestamp (inclusive); wins over `last`.
    pub since: Option<i64>,
    /// Relative window, e.g. `24h`.
    pub last: Option<String>,
    /// Only this metric.
    pub metric: Option<String>,
    /// Mean per bucket of this length, e.g. `5m`.
    pub bucket: Option<String>,
    pub csv: bool,
    /// Append a live snapshot.
    pub include_now: bool,
    pub data_dir: Option<PathBuf>,
}

pub fn run(opts: Options) -> Result<()> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let from = start_time(opts.since, opts.last.as_deref(), now)?;
    let bucket_secs = opts.bucket.as_deref().map(parse_bucket).transpose()?;
    let req = Request {
        metrics: match opts.metric {
            Some(metric) => vec![metric],
            None => ALL_METRICS.iter().map(|m| m.to_string()).collect(),
        },
        from,
        to: now + 1, // the range is half-open
    };
    let live = if opts.include_now {
        live::points(&req.metrics)
    } else {
        Vec::new()
    };

    let source = Source::open(opts.data_dir)?;
    let mut out = PointWriter::new(BufWriter::new(std::io::stdout().lock()), opts.csv)?;
    match bucket_secs {
        Some(secs) => write_buckets(source, &req, live, secs, &mut out)?,
        None => write_points(source, &req, live, &mut out)?,
    }
    out.out.flush()?;
    Ok(())
}

fn start_time(since: Option<i64>, last: Option<&str>, now: i64) -> Result<i64> {
    match (since, last) {
        (Some(since), _) => Ok(since),
        (None, Some(last)) => Ok(now - parse_secs("--last", last)?),
        (None, None) => Ok(now - DEFAULT_RANGE_SECS),
    }
}

fn parse_bucket(bucket: &str) -> Result<i64> {
    match parse_secs("--bucket", bucket)? {
        0 => Err("--bucket must be > 0".into()),
        secs => Ok(secs),
    }
}

fn parse_secs(option: &str, value: &str) -> Result<i64> {
    let duration =
        humantime::parse_duration(value).map_err(|e| format!("{option} '{value}': {e}"))?;
    Ok(duration.as_secs() as i64)
}

/// Where the history comes from. `tsink` allows one process per database, so
/// direct access is only possible without a daemon.
enum Source {
    Daemon(ipc::Connection),
    Direct(Storage),
}

impl Source {
    fn open(data_dir: Option<PathBuf>) -> Result<Self> {
        if let Some(connection) = ipc::connect() {
            return Ok(Self::Daemon(connection));
        }
        let cfg = Config::load_default().unwrap_or_default();
        let path = data_dir
            .or_else(config::data_dir)
            .ok_or("cannot determine data directory (XDG/HOME missing?)")?;
        let storage = Storage::open(&path, cfg.retention_days, cfg.memory_budget_mb)?;
        Ok(Self::Direct(storage))
    }

    fn read<F>(self, req: &Request, on_point: &mut F) -> Result<()>
    where
        F: FnMut(Point) -> Result<()>,
    {
        match self {
            Self::Daemon(connection) => connection.stream(req, on_point),
            Self::Direct(storage) => {
                ipc::stream_points(&storage.database(), req, on_point)?;
                storage.close()
            }
        }
    }
}

/// A stored point of the same series and second gives way to the live one.
fn is_replaced(point: &Point, live: &[Point]) -> bool {
    live.iter().any(|l| {
        l.timestamp == point.timestamp && l.metric == point.metric && l.labels == point.labels
    })
}

/// Writes the history metric by metric, each followed by its live points.
/// Expects the metrics of the request in alphabetical order.
fn write_points<W: Write>(
    source: Source,
    req: &Request,
    mut live: Vec<Point>,
    out: &mut PointWriter<W>,
) -> Result<()> {
    live.sort_by(|a, b| a.metric.cmp(&b.metric));
    let mut pending = live.iter().peekable();
    source.read(req, &mut |point| {
        while let Some(finished) = pending.next_if(|l| l.metric < point.metric) {
            out.write(finished)?;
        }
        if is_replaced(&point, &live) {
            return Ok(());
        }
        out.write(&point)
    })?;
    pending.try_for_each(|point| out.write(point))
}

/// Writes the mean per series and bucket. RAM grows with buckets × series, not
/// with the number of points.
fn write_buckets<W: Write>(
    source: Source,
    req: &Request,
    live: Vec<Point>,
    bucket_secs: i64,
    out: &mut PointWriter<W>,
) -> Result<()> {
    let mut buckets = Buckets::new(bucket_secs);
    source.read(req, &mut |point| {
        if !is_replaced(&point, &live) {
            buckets.add(point);
        }
        Ok(())
    })?;
    live.into_iter().for_each(|point| buckets.add(point));
    buckets.means().try_for_each(|point| out.write(&point))
}

/// Metric, labels and start of the bucket.
type BucketKey = (String, BTreeMap<String, String>, i64);

struct Buckets {
    secs: i64,
    /// Sum and number of the points.
    sums: BTreeMap<BucketKey, (f64, u64)>,
}

impl Buckets {
    fn new(secs: i64) -> Self {
        Self {
            secs,
            sums: BTreeMap::new(),
        }
    }

    fn add(&mut self, point: Point) {
        let start = point.timestamp - point.timestamp.rem_euclid(self.secs);
        let key = (point.metric, point.labels, start);
        let (sum, count) = self.sums.entry(key).or_default();
        *sum += point.value;
        *count += 1;
    }

    fn means(self) -> impl Iterator<Item = Point> {
        self.sums
            .into_iter()
            .map(|((metric, labels, timestamp), (sum, count))| Point {
                metric,
                labels,
                timestamp,
                value: sum / count as f64,
            })
    }
}

struct PointWriter<W: Write> {
    out: W,
    csv: bool,
}

impl<W: Write> PointWriter<W> {
    fn new(mut out: W, csv: bool) -> Result<Self> {
        if csv {
            writeln!(out, "metric,labels,timestamp,value")?;
        }
        Ok(Self { out, csv })
    }

    fn write(&mut self, point: &Point) -> Result<()> {
        if !self.csv {
            writeln!(self.out, "{}", serde_json::to_string(point)?)?;
            return Ok(());
        }
        let labels: Vec<String> = point
            .labels
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        writeln!(
            self.out,
            "{},{},{},{}",
            point.metric,
            labels.join(";"),
            point.timestamp,
            fmt_value(point.value)
        )?;
        Ok(())
    }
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

    fn point(metric: &str, timestamp: i64, value: f64) -> Point {
        Point {
            metric: metric.into(),
            labels: BTreeMap::new(),
            timestamp,
            value,
        }
    }

    /// Exports a small database as CSV, without the header.
    fn export(name: &str, live: Vec<Point>, bucket_secs: Option<i64>) -> Vec<String> {
        let dir = std::env::temp_dir().join(format!("sp-export-{name}-{}", std::process::id()));
        let storage = Storage::open(&dir, 0, 0).unwrap();
        let db = storage.database();
        for (metric, ts, value) in [("a", 100, 1.0), ("a", 110, 3.0), ("c", 100, 5.0)] {
            db.insert(metric, ts, value).unwrap();
        }
        let req = Request {
            metrics: ["a", "b", "c", "d"].map(String::from).to_vec(),
            from: 0,
            to: 1000,
        };
        let source = Source::Direct(storage);
        let mut out = PointWriter::new(Vec::new(), true).unwrap();
        match bucket_secs {
            Some(secs) => write_buckets(source, &req, live, secs, &mut out).unwrap(),
            None => write_points(source, &req, live, &mut out).unwrap(),
        }
        std::fs::remove_dir_all(&dir).unwrap();
        let text = String::from_utf8(out.out).unwrap();
        text.lines().skip(1).map(String::from).collect()
    }

    #[test]
    fn live_points_follow_their_metric_and_replace_the_same_second() {
        let live = vec![
            point("d", 120, 9.0),
            point("b", 120, 8.0),
            point("a", 110, 7.0),
        ];
        assert_eq!(
            export("live", live, None),
            ["a,,100,1", "a,,110,7", "b,,120,8", "c,,100,5", "d,,120,9"]
        );
    }

    #[test]
    fn buckets_hold_the_mean_including_live_points() {
        let live = vec![point("a", 119, 8.0), point("a", 120, 6.0)];
        assert_eq!(
            export("bucket", live, Some(60)),
            ["a,,60,4", "a,,120,6", "c,,60,5"]
        );
    }

    #[test]
    fn metrics_are_in_output_order() {
        assert!(ALL_METRICS.windows(2).all(|m| m[0] < m[1]));
    }

    #[test]
    fn start_time_prefers_since() {
        assert_eq!(start_time(Some(5), Some("1h"), 10_000).unwrap(), 5);
        assert_eq!(start_time(None, Some("1h"), 10_000).unwrap(), 6_400);
        assert_eq!(start_time(None, None, 100_000).unwrap(), 13_600);
    }

    #[test]
    fn invalid_durations_name_the_option() {
        let err = start_time(None, Some("soon"), 0).unwrap_err().to_string();
        assert!(err.starts_with("--last 'soon': "), "{err}");
        assert!(parse_bucket("0s").is_err());
        assert_eq!(parse_bucket("5m").unwrap(), 300);
    }

    #[test]
    fn fmt_value_formats() {
        assert_eq!(fmt_value(42.0), "42");
        assert_eq!(fmt_value(-7.0), "-7");
        assert_eq!(fmt_value(1.5), "1.5");
        assert_eq!(fmt_value(0.7407407164573669), "0.7407407164573669");
    }
}
