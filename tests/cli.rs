//! End-to-end tests of the built binary, run on Linux, macOS and Windows.
//!
//! The IPC endpoint is one per user on Windows (named pipe), so everything that
//! talks to a daemon lives in a single test. Stop a running daemon beforehand.

use serde_json::Value;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, Command, Output, Stdio};
use std::time::{Duration, Instant};

/// Temporary home of one test; removed on drop.
struct Sandbox(PathBuf);

impl Sandbox {
    fn new(name: &str) -> Self {
        // Short path: macOS limits socket paths to 104 bytes.
        let dir = std::env::temp_dir().join(format!("sp-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }

    /// `syspulse` with home, config, data and socket inside the sandbox
    /// (Windows ignores these variables, hence the explicit path arguments).
    fn syspulse(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_syspulse"));
        cmd.args(args)
            .env("HOME", &self.0)
            .env("XDG_CONFIG_HOME", self.path("cfg"))
            .env("XDG_DATA_HOME", self.path("data"))
            .env("XDG_RUNTIME_DIR", &self.0);
        cmd
    }

    fn run(&self, args: &[&str]) -> Output {
        self.syspulse(args).output().unwrap()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn stdout_ok(out: &Output) -> String {
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{}: {stderr}", out.status);
    String::from_utf8(out.stdout.clone()).unwrap()
}

fn text(path: &Path) -> &str {
    path.to_str().unwrap()
}

/// Running daemon; killed if a test fails before `stop`.
struct Daemon {
    child: Child,
    stderr: BufReader<ChildStderr>,
}

impl Daemon {
    /// Starts the daemon and waits until it has opened the database and IPC.
    fn start(sandbox: &Sandbox, config: &Path, data: &Path) -> Self {
        let mut cmd =
            sandbox.syspulse(&["daemon", "--config", text(config), "--data-dir", text(data)]);
        cmd.stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x200); // CREATE_NEW_PROCESS_GROUP: target of Ctrl-Break
        }
        let mut child = cmd.spawn().unwrap();
        let mut stderr = BufReader::new(child.stderr.take().unwrap());
        let mut log = String::new();
        while !log.contains("IPC") {
            let read = stderr.read_line(&mut log).unwrap();
            assert!(read > 0, "daemon ended early: {log}");
        }
        Self { child, stderr }
    }

    /// Asks the daemon to shut down like a service manager and returns its log.
    fn stop(self) -> String {
        #[cfg(unix)]
        assert!(Command::new("kill")
            .arg(self.child.id().to_string())
            .status()
            .unwrap()
            .success());
        #[cfg(windows)]
        unsafe {
            use windows::Win32::System::Console::{GenerateConsoleCtrlEvent, CTRL_BREAK_EVENT};
            GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, self.child.id()).unwrap();
        }
        self.wait()
    }

    /// Waits until the daemon has ended by itself and returns its log.
    fn wait(mut self) -> String {
        let deadline = Instant::now() + Duration::from_secs(10);
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            assert!(Instant::now() < deadline, "daemon did not stop");
            std::thread::sleep(Duration::from_millis(50));
        };
        let mut log = String::new();
        self.stderr.read_to_string(&mut log).unwrap();
        assert!(status.success(), "{status}: {log}");
        log
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn version_matches_version_file() {
    let out = Sandbox::new("version").run(&["--version"]);
    let expected = format!("syspulse {}", include_str!("../VERSION").trim());
    assert_eq!(stdout_ok(&out).trim(), expected);
}

#[test]
fn now_reports_this_machine() {
    let out = Sandbox::new("now").run(&["now", "--only", "cpu,mem,swap,disk,diskio,net,uptime"]);
    let snap: Value = serde_json::from_str(&stdout_ok(&out)).unwrap();
    assert!((0.0..=100.0).contains(&snap["cpu_usage"].as_f64().unwrap()));
    let used = snap["mem_used_bytes"].as_u64().unwrap();
    assert!(used > 0 && used <= snap["mem_total_bytes"].as_u64().unwrap());
    assert!(
        snap["swap_used_bytes"].as_u64().unwrap() <= snap["swap_total_bytes"].as_u64().unwrap()
    );
    assert!(snap["uptime_secs"].as_u64().unwrap() > 0);
    let disks = snap["disks"].as_array().expect("no disk found");
    assert!(disks.iter().any(|d| d["total_bytes"].as_u64() > Some(0)));
    // A container may have no mount with counters.
    for d in snap["disk_io"].as_array().into_iter().flatten() {
        assert!(d["read_bps"].as_f64() >= Some(0.0), "{d}");
        assert!(d["written_bytes_total"].is_u64(), "{d}");
    }
    let nets = snap["networks"].as_array().expect("no interface found");
    assert!(nets.iter().all(|n| n["iface"].is_string()));
}

#[test]
fn unknown_metric_is_an_error() {
    let out = Sandbox::new("unknown").run(&["now", "--only", "nope"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("unknown metric"));
}

#[test]
fn detect_keeps_an_existing_config_unless_forced() {
    let sandbox = Sandbox::new("detect");
    let config = sandbox.path("new/config.toml");
    let args = ["detect", "--output", text(&config)];
    stdout_ok(&sandbox.run(&args));
    let written = std::fs::read_to_string(&config).unwrap();
    assert!(written.contains("[targets]"), "{written}");

    let again = sandbox.run(&args);
    assert!(!again.status.success());
    assert!(String::from_utf8_lossy(&again.stderr).contains("already exists"));
    stdout_ok(&sandbox.run(&["detect", "--force", "--output", text(&config)]));
}

#[test]
fn daemon_records_and_export_reads_with_and_without_daemon() {
    let sandbox = Sandbox::new("daemon");
    let (config, data) = (sandbox.path("config.toml"), sandbox.path("db"));
    std::fs::write(
        &config,
        "retention_days = 1\n[intervals]\ncpu_secs = 1\nmemory_secs = 1\nswap_secs = 0\nuptime_secs = 1\ngpu_secs = 0\n\
         network_secs = 0\ntemp_secs = 0\ndisk_secs = 0\ndisk_io_secs = 1\n",
    )
    .unwrap();
    let export = |extra: &[&str]| {
        let mut args = vec!["export", "--last", "1h", "--data-dir", text(&data)];
        args.extend(extra);
        stdout_ok(&sandbox.run(&args))
    };
    let count = |out: &str, metric: &str| {
        out.lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .filter(|p| p["metric"] == metric)
            .count()
    };

    let args = ["now", "--only", "diskio", "--sample-ms", "0"];
    let has_disk_io = stdout_ok(&sandbox.run(&args)).contains("read_bytes_total");

    // Without a daemon: direct database access. The first measurement can take a
    // while (a sleeping hard disk has to spin up), so record until there is data.
    let deadline = Instant::now() + Duration::from_secs(60);
    let (cpu, mem) = loop {
        let daemon = Daemon::start(&sandbox, &config, &data);
        std::thread::sleep(Duration::from_millis(3500));
        let log = daemon.stop();
        let direct = export(&[]);
        let (cpu, mem) = (
            count(&direct, "cpu_usage"),
            count(&direct, "mem_used_bytes"),
        );
        assert_eq!(log.contains("flushed"), cpu > 0, "{log}\n{direct}");
        // Switched off with an interval of 0.
        assert_eq!(count(&direct, "swap_total_bytes"), 0);
        if cpu >= 2 && mem >= 2 {
            assert!(count(&direct, "uptime_secs") >= 2, "{direct}");
            assert_eq!(
                count(&direct, "disk_read_bytes") > 0,
                has_disk_io,
                "{direct}"
            );
            break (cpu, mem);
        }
        assert!(Instant::now() < deadline, "too few points: {direct}");
    };
    let csv = export(&["--csv", "--metric", "cpu_usage"]);
    assert_eq!(csv.lines().next(), Some("metric,labels,timestamp,value"));
    assert_eq!(csv.lines().count(), cpu + 1);

    // With a daemon the database is locked, so the same points come over IPC.
    // Repeated: the daemon has to be ready for the next connection right away.
    let daemon = Daemon::start(&sandbox, &config, &data);
    std::thread::sleep(Duration::from_millis(500));
    for round in 0..5 {
        let ipc = export(&[]);
        assert_eq!(count(&ipc, "cpu_usage"), cpu, "round {round}: {ipc}");
        assert_eq!(count(&ipc, "mem_used_bytes"), mem, "round {round}: {ipc}");
    }
    assert_eq!(export(&["--bucket", "1h", "--metric", "nope"]), "");

    // `stop` returns when everything is saved: the points measured since the start
    // are there right away, and a new daemon can open the database.
    std::thread::sleep(Duration::from_millis(3500));
    stdout_ok(&sandbox.run(&["stop"]));
    let saved = count(&export(&[]), "cpu_usage");
    assert!(saved > cpu, "{saved} <= {cpu}");
    let log = daemon.wait();
    assert!(log.contains("flushed") && log.contains("exited"), "{log}");

    let daemon = Daemon::start(&sandbox, &config, &data);
    assert!(count(&export(&[]), "cpu_usage") >= saved);
    stdout_ok(&sandbox.run(&["stop"]));
    daemon.wait();
    let idle = sandbox.run(&["stop"]);
    stdout_ok(&idle);
    assert!(String::from_utf8_lossy(&idle.stderr).contains("no daemon"));
}
