# syspulse

Minimal system monitoring in Rust: a single binary that runs entirely
without root privileges and collects **CPU, RAM, GPU, network and disk** —
live via `now`, or as a time series through a lean daemon with
Gorilla-compressed storage ([tsink](https://crates.io/crates/tsink)).

> 🇩🇪 Deutsche Fassung: [readme.de.md](readme.de.md)

- Single binary, < 4 MB, < 10 MB RAM in daemon mode
- No system services required, no root privileges (including GPU metrics)
- Stateless live queries — works even without a running daemon
- History can be backfilled gaplessly over IPC/SSH (incremental sync)
- Linux (tested); macOS/Windows provided for via `sysinfo`
- License: [MIT](LICENSE) · Version: see [VERSION](VERSION)

## Quick start

```bash
cargo build --release                     # binary: target/release/syspulse
cargo build --release --features nvidia   # with NVIDIA GPU utilization via NVML

syspulse detect                           # writes ~/.config/syspulse/config.toml
syspulse now --pretty                     # live snapshot
syspulse daemon &                         # collect time series (Ctrl-C / SIGTERM flushes)
syspulse export --last 1h                 # history as JSON Lines
```

## Subcommands

| Command | Purpose |
|---|---|
| `syspulse detect` | Detect hardware (disks, NICs, GPU), write `config.toml` (`--force`, `--json`, `--output`, `--include-down`) |
| `syspulse now` | Stateless live snapshot (`--only cpu,mem,gpu,net,disk,temp`, `--disk <mount>`, `--net <iface>`, `--sample-ms 250`, `--pretty`) |
| `syspulse daemon` | Background service: samples at configured intervals into the tsink DB (`--config`, `--data-dir`) |
| `syspulse export` | Fetch history (`--since <unix_ts>`, `--last <1h\|24h\|7d>`, `--metric <name>`, `--bucket <5m>`, `--csv`) |

The default output of `now` and `export` is compact JSON/JSONL — meant
for SSH scripting.

### Collected metrics

| Metric | Labels | Values |
|---|---|---|
| `cpu_usage` | — | % |
| `mem_used_bytes`, `mem_total_bytes` | — | bytes |
| `gpu_usage` | `gpu="0"` | % |
| `net_rx_bytes`, `net_tx_bytes` | `iface="eth0"` | bytes since last tick |
| `disk_used_bytes`, `disk_total_bytes` | `mount="/"` | bytes |
| `temp_cpu_c` | — | CPU package, °C |
| `temp_gpu_c` | `gpu="0"` | GPU core, °C |

## Configuration

`syspulse detect` generates `~/.config/syspulse/config.toml`:

```toml
retention_days = 365

[intervals]
cpu_secs = 60
memory_secs = 60
gpu_secs = 60
network_secs = 60
temp_secs = 60
disk_secs = 3600        # sluggish metric: hourly instead of minutely

[targets]
disks = ["/", "/mnt/data"]
network_interfaces = ["eth0"]
gpu = true
cpu_temp_sensor = "Package id 0"   # detected by `detect` (Intel/coretemp or AMD: "Tctl")
```

Detection automatically filters out pseudo filesystems (`tmpfs`, `overlay`, …),
container mounts and virtual interfaces (`lo`, `docker*`, `veth*`, `br-*`, …).
Of the physical NICs, only those with an active link, an IP address, or
the default route end up in the config — unplugged cards are reported
and only included with `--include-down`.

## Storage & daemon

- **Engine:** tsink with Gorilla compression, timestamps in seconds,
  retention from the config (default 365 days) — roughly 3–5 MB per year
  at a one-minute cadence.
- **Scheduler:** each metric has its own drift-free interval; the daemon
  buffers in memory and flushes every 10 minutes (batch) as well as on
  SIGINT/SIGTERM.
- **IPC:** while the daemon is running, `export` reads through a Unix
  socket (`$XDG_RUNTIME_DIR/syspulse.sock`) because tsink locks its
  directory exclusively. Without a daemon, `export` accesses the DB
  directly.
- **Limitation:** points in the 10-minute buffer only become visible
  via IPC after the next flush.

### Paths (XDG)

| What | Path |
|---|---|
| Config | `~/.config/syspulse/config.toml` |
| Database | `~/.local/share/syspulse/data/` |
| IPC socket | `$XDG_RUNTIME_DIR/syspulse.sock` |

## Service integration

Templates for systemd (`--user`), launchd, a per-user Scheduled Task on
Windows, and the 5-minute client sync over SSH, including installation
instructions: [`contrib/README.md`](contrib/README.md). One-command
user-service setup (install/start/stop/status/uninstall) per platform:
`contrib/syspulse-service.sh` (Linux), `contrib/syspulse-service-macos.sh`,
`contrib/syspulse-service-windows.ps1`.

## Development

```bash
cargo build --release
cargo build --release --features nvidia   # GPU utilization via NVML
./target/release/syspulse --help
```

First-time setup (build, platform notes, troubleshooting): [`setup.md`](setup.md).
Project plan and phase status: [`plan.md`](plan.md).
File layout: `src/main.rs` (CLI), `config.rs`, `detect.rs`, `metrics.rs`,
`storage.rs` (tsink), `daemon.rs`, `ipc.rs` (socket + export).

Versioning: the version lives in [`VERSION`](VERSION) and must match
`Cargo.toml` (`build.rs` enforces this at build time).
