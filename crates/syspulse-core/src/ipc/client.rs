//! Client side: one request to a running daemon.

use super::{endpoint, Message, Point, Request, Result};
use serde::Deserialize;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;

#[cfg(unix)]
type Stream = std::os::unix::net::UnixStream;
#[cfg(windows)]
type Stream = std::fs::File;

/// Open connection to the daemon, good for one request.
pub struct Connection(Stream);

/// Connects to the running daemon; None = no daemon.
pub fn connect() -> Option<Connection> {
    connect_to(&endpoint()?)
}

pub(super) fn connect_to(endpoint: &Path) -> Option<Connection> {
    open(endpoint).map(Connection)
}

impl Connection {
    /// Sends the request and passes every point to `on_point`. An incomplete
    /// reply is an error.
    pub fn stream<F>(self, req: &Request, on_point: &mut F) -> Result<()>
    where
        F: FnMut(Point) -> Result<()>,
    {
        self.send(&Message::Export(req.clone()), on_point)
    }

    /// Asks the daemon to stop and waits until it has saved its data.
    pub fn stop(self) -> Result<()> {
        self.send(&Message::Stop { stop: true }, &mut |_| Ok(()))
    }

    fn send<F>(self, message: &Message, on_point: &mut F) -> Result<()>
    where
        F: FnMut(Point) -> Result<()>,
    {
        (&self.0).write_all(format!("{}\n", serde_json::to_string(message)?).as_bytes())?;
        read_reply(BufReader::new(self.0), on_point)
    }
}

#[cfg(unix)]
fn open(path: &Path) -> Option<Stream> {
    Stream::connect(path).ok()
}

/// Waits while every pipe instance is taken (ERROR_PIPE_BUSY), i.e. until the
/// server offers the next one.
#[cfg(windows)]
fn open(name: &Path) -> Option<Stream> {
    use std::time::{Duration, Instant};
    const ERROR_PIPE_BUSY: i32 = 231;
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match Stream::options().read(true).write(true).open(name) {
            Ok(pipe) => return Some(pipe),
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => return None,
        }
    }
}

/// One line of the reply.
#[derive(Deserialize)]
#[serde(untagged)]
enum Line {
    Point(Point),
    Error { error: String },
    End { end: bool },
}

fn read_reply<F>(reader: impl BufRead, on_point: &mut F) -> Result<()>
where
    F: FnMut(Point) -> Result<()>,
{
    for line in reader.lines() {
        match serde_json::from_str(&line?)? {
            Line::Point(point) => on_point(point)?,
            Line::Error { error } => return Err(error.into()),
            Line::End { end: true } => return Ok(()),
            Line::End { end: false } => break,
        }
    }
    // The output would be incomplete, so this must not pass as success.
    Err("the daemon closed the connection before its answer was complete (if syspulse was just updated, restart the daemon)".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    const POINT: &str = r#"{"metric":"cpu_usage","labels":{},"timestamp":100,"value":12.5}"#;

    fn read(reply: &str) -> (Vec<Point>, Result<()>) {
        let mut points = Vec::new();
        let result = read_reply(reply.as_bytes(), &mut |p| {
            points.push(p);
            Ok(())
        });
        (points, result)
    }

    #[test]
    fn complete_reply_is_read() {
        let (points, result) = read(&format!("{POINT}\n{{\"end\":true}}\n"));
        result.unwrap();
        assert_eq!(points.len(), 1);
        assert_eq!(points[0].metric, "cpu_usage");
        assert_eq!(points[0].timestamp, 100);
        assert_eq!(points[0].value, 12.5);
    }

    #[test]
    fn error_from_the_daemon_is_passed_on() {
        let (_, result) = read("{\"error\":\"too many points\"}\n");
        assert_eq!(result.unwrap_err().to_string(), "too many points");
    }

    #[test]
    fn reply_without_end_is_an_error() {
        for reply in ["", &format!("{POINT}\n"), &format!("{POINT}\n{{\"met")] {
            assert!(read(reply).1.is_err(), "{reply:?}");
        }
    }
}
