//! Daemon side: answers one request per connection, one connection at a time.

use super::{endpoint, stream_points, Message, Request, Result};
use serde_json::json;
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use tsink::Database;

/// The running IPC server of a daemon.
pub struct Server {
    /// None if the endpoint is not available.
    thread: Option<JoinHandle<()>>,
    /// Somebody waits for the outcome of `syspulse stop`.
    stop_requested: Arc<AtomicBool>,
    outcome: Sender<std::result::Result<(), String>>,
}

/// Starts the server thread. A stop request sets `stop`; the daemon then has to
/// save its data and report with [`Server::finish`].
pub fn serve(db: Database, stop: Arc<AtomicBool>) -> Server {
    serve_on(endpoint(), db, stop)
}

pub(super) fn serve_on(endpoint: Option<PathBuf>, db: Database, stop: Arc<AtomicBool>) -> Server {
    let stop_requested = Arc::new(AtomicBool::new(false));
    let (outcome, receiver) = channel();
    let requested = stop_requested.clone();
    let thread = endpoint.and_then(|endpoint| {
        listen(
            endpoint,
            stop.clone(),
            move |stream| {
                let stopping = answer(&db, stream, stream);
                if stopping {
                    requested.store(true, Ordering::SeqCst);
                    stop.store(true, Ordering::SeqCst);
                }
                stopping
            },
            move |stream| report(&receiver, stream),
        )
    });
    Server {
        thread,
        stop_requested,
        outcome,
    }
}

impl Server {
    /// Tells a waiting `syspulse stop` whether everything was saved.
    pub fn finish(self, saved: &Result<()>) {
        let _ = self
            .outcome
            .send(saved.as_ref().map(|_| ()).map_err(|e| e.to_string()));
        // Otherwise the thread may still wait for a client: let the process end it.
        if self.stop_requested.load(Ordering::SeqCst) {
            let _ = self.thread.map(JoinHandle::join);
        }
    }
}

/// Handles one connection; true = the client asked the daemon to stop and waits
/// for the outcome. Write errors only mean that the client has gone.
fn answer(db: &Database, request: impl Read, reply: impl Write) -> bool {
    let mut line = String::new();
    if BufReader::new(request).read_line(&mut line).is_err() {
        return false;
    }
    match serde_json::from_str(&line) {
        Ok(Message::Export(req)) => send_points(db, &req, reply),
        Ok(Message::Stop { stop }) => return stop,
        Err(_) => {}
    }
    false
}

fn send_points(db: &Database, req: &Request, reply: impl Write) {
    let mut reply = BufWriter::new(reply);
    let result = stream_points(db, req, &mut |p| {
        writeln!(reply, "{}", serde_json::to_string(&p)?)?;
        Ok(())
    });
    send_last_line(reply, result.map_err(|e| e.to_string()));
}

/// Waits until the daemon has saved its data and passes the outcome on.
fn report(outcome: &Receiver<std::result::Result<(), String>>, reply: impl Write) {
    let outcome = outcome
        .recv()
        .unwrap_or_else(|_| Err("the daemon ended without saving its data".into()));
    send_last_line(reply, outcome);
}

fn send_last_line(mut reply: impl Write, result: std::result::Result<(), String>) {
    let last = match result {
        Ok(()) => json!({ "end": true }),
        Err(e) => json!({ "error": e }),
    };
    let _ = writeln!(reply, "{last}");
    let _ = reply.flush();
}

/// Passes every connection to `handle` until `stop` is set or `handle` returns
/// true. That last connection goes to `last` once the endpoint is closed, so the
/// client can start a new daemon as soon as it has its answer.
#[cfg(unix)]
fn listen(
    path: PathBuf,
    stop: Arc<AtomicBool>,
    mut handle: impl FnMut(&std::os::unix::net::UnixStream) -> bool + Send + 'static,
    last: impl FnOnce(&std::os::unix::net::UnixStream) + Send + 'static,
) -> Option<JoinHandle<()>> {
    let listener = bind(&path)?;
    eprintln!("syspulse daemon: IPC {}", path.display());
    Some(std::thread::spawn(move || {
        let stopping = accept_loop(&listener, &stop, &mut handle);
        drop(handle);
        drop(listener);
        let _ = std::fs::remove_file(&path);
        if let Some(stream) = stopping {
            last(&stream);
        }
    }))
}

#[cfg(unix)]
fn bind(path: &Path) -> Option<std::os::unix::net::UnixListener> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::remove_file(path); // stale socket of a crashed daemon
    let listener = std::os::unix::net::UnixListener::bind(path).ok()?;
    listener.set_nonblocking(true).ok()?;
    Some(listener)
}

#[cfg(unix)]
fn accept_loop(
    listener: &std::os::unix::net::UnixListener,
    stop: &AtomicBool,
    handle: &mut impl FnMut(&std::os::unix::net::UnixStream) -> bool,
) -> Option<std::os::unix::net::UnixStream> {
    while !stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _)) => {
                // macOS passes the listener's non-blocking mode on: a reply larger
                // than the socket buffer would be cut off.
                if stream.set_nonblocking(false).is_ok() && handle(&stream) {
                    return Some(stream);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Err(_) => break,
        }
    }
    None
}

/// Passes every connection to `handle` until `stop` is set or `handle` returns
/// true. That last connection goes to `last` once the endpoint is closed, so the
/// client can start a new daemon as soon as it has its answer.
#[cfg(windows)]
fn listen(
    name: PathBuf,
    stop: Arc<AtomicBool>,
    mut handle: impl FnMut(&std::fs::File) -> bool + Send + 'static,
    last: impl FnOnce(&std::fs::File) + Send + 'static,
) -> Option<JoinHandle<()>> {
    eprintln!("syspulse daemon: IPC {}", name.display());
    Some(std::thread::spawn(move || {
        let stopping = pipe_loop(&name, &stop, &mut handle);
        drop(handle);
        if let Some(pipe) = stopping {
            last(&pipe);
        }
    }))
}

#[cfg(windows)]
fn pipe_loop(
    name: &Path,
    stop: &AtomicBool,
    handle: &mut impl FnMut(&std::fs::File) -> bool,
) -> Option<std::fs::File> {
    let mut next = create_pipe(name);
    while !stop.load(Ordering::SeqCst) {
        let pipe = next?;
        wait_for_client(&pipe);
        // Offer the next instance before serving this one. Without it the pipe
        // does not exist in between and `export` would conclude there is no daemon.
        next = create_pipe(name);
        if handle(&pipe) {
            return Some(pipe);
        }
    }
    None
}

/// New instance of the pipe; dropping the file closes it.
#[cfg(windows)]
fn create_pipe(name: &Path) -> Option<std::fs::File> {
    use std::os::windows::ffi::OsStrExt as _;
    use std::os::windows::io::FromRawHandle as _;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
    use windows::Win32::System::Pipes::{
        CreateNamedPipeW, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };

    let wide: Vec<u16> = name.as_os_str().encode_wide().chain([0]).collect();
    let handle = unsafe {
        CreateNamedPipeW(
            PCWSTR(wide.as_ptr()),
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
        return None;
    }
    Some(unsafe { std::fs::File::from_raw_handle(handle.0) })
}

#[cfg(windows)]
fn wait_for_client(pipe: &std::fs::File) {
    use std::os::windows::io::AsRawHandle as _;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Pipes::ConnectNamedPipe;
    // ERROR_PIPE_CONNECTED (535) means the client was already there: success too.
    let _ = unsafe { ConnectNamedPipe(HANDLE(pipe.as_raw_handle()), None) };
}
