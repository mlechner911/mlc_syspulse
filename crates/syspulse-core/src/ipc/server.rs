//! Daemon side: answers one request per connection, one connection at a time.

use super::{endpoint, stream_points, Request};
use serde_json::json;
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use tsink::Database;

/// Starts the server thread; None if the endpoint is not available.
pub fn serve(db: Database, stop: Arc<AtomicBool>) -> Option<JoinHandle<()>> {
    serve_on(endpoint()?, db, stop)
}

/// Reads the request line and writes the points and the closing line. Write
/// errors only mean that the client has gone.
fn answer(db: &Database, request: impl Read, reply: impl Write) {
    let mut line = String::new();
    if BufReader::new(request).read_line(&mut line).is_err() {
        return;
    }
    let Ok(req) = serde_json::from_str::<Request>(&line) else {
        return;
    };
    let mut reply = BufWriter::new(reply);
    let result = stream_points(db, &req, &mut |p| {
        writeln!(reply, "{}", serde_json::to_string(&p)?)?;
        Ok(())
    });
    let last = match result {
        Ok(()) => json!({ "end": true }),
        Err(e) => json!({ "error": e.to_string() }),
    };
    let _ = writeln!(reply, "{last}");
    let _ = reply.flush();
}

#[cfg(unix)]
pub(super) fn serve_on(
    path: PathBuf,
    db: Database,
    stop: Arc<AtomicBool>,
) -> Option<JoinHandle<()>> {
    use std::io::ErrorKind;
    use std::os::unix::net::UnixListener;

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
                Ok((stream, _)) => {
                    // macOS passes the listener's non-blocking mode on: a reply larger
                    // than the socket buffer would be cut off.
                    if stream.set_nonblocking(false).is_ok() {
                        answer(&db, &stream, &stream);
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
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
pub(super) fn serve_on(
    name: PathBuf,
    db: Database,
    stop: Arc<AtomicBool>,
) -> Option<JoinHandle<()>> {
    use std::os::windows::ffi::OsStrExt as _;
    use std::os::windows::io::FromRawHandle as _;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };

    eprintln!("syspulse daemon: IPC {}", name.display());
    Some(std::thread::spawn(move || {
        let wide: Vec<u16> = name.as_os_str().encode_wide().chain([0]).collect();
        let create_instance = || unsafe {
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
            // Dropping the file closes the handle.
            let pipe = unsafe { std::fs::File::from_raw_handle(handle.0) };
            answer(&db, &pipe, &pipe);
        }
    }))
}
