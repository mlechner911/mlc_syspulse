//! IPC between `daemon` and the commands `export` and `stop`.
//!
//! `tsink` holds its directory exclusively — a second process cannot open the DB
//! in parallel. So `export` reads through this endpoint (Unix domain socket or
//! Windows named pipe): one JSON request per connection, answered with JSON
//! Lines. The last line is `{"end":true}` or `{"error":"…"}`; without it the
//! reply is incomplete. A stop request is answered once the daemon has saved its
//! data and closed the database.

mod client;
mod server;

pub use client::{connect, Connection};
pub use server::{serve, Server};

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use tsink::{Database, MetricSeries};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    pub metrics: Vec<String>,
    /// Unix seconds, inclusive.
    pub from: i64,
    /// Unix seconds, exclusive.
    pub to: i64,
}

/// What a client can send.
#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged)]
enum Message {
    Export(Request),
    Stop { stop: bool },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub metric: String,
    pub labels: BTreeMap<String, String>,
    pub timestamp: i64,
    pub value: f64,
}

/// Hard cap per metric and export — protects against absurd output sizes
/// (RAM stays small via streaming either way; use
/// `--since`/`--last`/`--bucket` for large ranges).
pub const MAX_EXPORT_POINTS: usize = 1_000_000;

/// Where the daemon listens: socket path or pipe name.
fn endpoint() -> Option<PathBuf> {
    #[cfg(unix)]
    return crate::config::socket_path();
    #[cfg(windows)]
    return Some(PathBuf::from(r"\\.\pipe\syspulse"));
}

/// Streams points lazily from tsink (query iterator per series) to `on_point`
/// without collecting the range in RAM; metrics in the order of the request.
pub fn stream_points<F>(db: &Database, req: &Request, on_point: &mut F) -> Result<()>
where
    F: FnMut(Point) -> Result<()>,
{
    if req.from >= req.to {
        return Ok(()); // e.g. a cursor in the future (clock skew): empty, not an error
    }
    for metric in &req.metrics {
        let selection = tsink::SeriesSelection::new().with_metric(metric.as_str());
        let mut series_list = db.series(&selection)?;
        series_list.sort();
        let mut count = 0usize;
        for series in &series_list {
            stream_series(db, series, req, &mut |point| {
                count += 1;
                if count > MAX_EXPORT_POINTS {
                    return Err(format!(
                        "export would exceed {MAX_EXPORT_POINTS} points for {metric} — narrow the time range (--since/--last) or use --bucket"
                    )
                    .into());
                }
                on_point(point)
            })?;
        }
    }
    Ok(())
}

fn stream_series<F>(
    db: &Database,
    series: &MetricSeries,
    req: &Request,
    on_point: &mut F,
) -> Result<()>
where
    F: FnMut(Point) -> Result<()>,
{
    let labels: BTreeMap<String, String> = series
        .labels
        .iter()
        .map(|l| (l.name.clone(), l.value.clone()))
        .collect();
    let points = db
        .query(&series.name)
        .labels(&series.labels)
        .range(req.from..req.to)
        .iter()?;
    for p in points {
        let p = p?;
        if let Some(value) = p.value_as_f64() {
            on_point(Point {
                metric: series.name.clone(),
                labels: labels.clone(),
                timestamp: p.timestamp,
                value,
            })?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    use std::time::Duration;
    use tsink::{DataPoint, Label, Row};

    fn collect(db: &Database, req: &Request) -> Vec<Point> {
        let mut out = Vec::new();
        stream_points(db, req, &mut |p| {
            out.push(p);
            Ok(())
        })
        .unwrap();
        out
    }

    #[test]
    fn stream_points_from_in_memory_db() {
        let db = Database::in_memory().unwrap();
        let eth = [Label::new("iface", "eno1")];
        for (ts, v) in [(100, 1000_u64), (200, 1500), (300, 9999)] {
            db.insert_labeled("net_rx_bytes", &eth, ts, v).unwrap(); // 300: outside the range
        }
        db.insert("cpu_usage", 150, 42.5_f64).unwrap();

        let req = Request {
            metrics: vec!["cpu_usage".into(), "net_rx_bytes".into()],
            from: 0,
            to: 250,
        };
        let out = collect(&db, &req);

        assert_eq!(out.len(), 3);
        // Metrics in request order, points of a series in time order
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
        assert!(collect(&db, &req).is_empty());
        db.close().unwrap();
    }

    /// The reply is far larger than any socket or pipe buffer and the client
    /// starts reading late, so the server has to wait for it.
    #[test]
    fn large_reply_arrives_completely_at_a_slow_client() {
        const POINTS: i64 = 50_000;
        let db = Database::in_memory().unwrap();
        let rows: Vec<Row> = (0..POINTS)
            .map(|ts| Row::new("cpu_usage", DataPoint::new(ts, ts as f64)))
            .collect();
        db.insert_batch(&rows).unwrap();

        let name = format!("sp-ipc-{}", std::process::id());
        #[cfg(unix)]
        let endpoint = std::env::temp_dir().join(name);
        #[cfg(windows)]
        let endpoint = PathBuf::from(format!(r"\\.\pipe\{name}"));
        let stop = Arc::new(AtomicBool::new(false));
        let _server = server::serve_on(Some(endpoint.clone()), db, stop.clone());
        let connection = (0..100)
            .find_map(|_| {
                std::thread::sleep(Duration::from_millis(20));
                client::connect_to(&endpoint)
            })
            .expect("server not reachable");

        let req = Request {
            metrics: vec!["cpu_usage".into()],
            from: 0,
            to: POINTS,
        };
        let mut next = 0;
        connection
            .stream(&req, &mut |p| {
                if next == 0 {
                    std::thread::sleep(Duration::from_millis(500));
                }
                assert_eq!(p.timestamp, next);
                next += 1;
                Ok(())
            })
            .unwrap();
        assert_eq!(next, POINTS);
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}
