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
- Linux (x86-64, ARM64, ARMv7), macOS and Windows
- License: [MIT](LICENSE) · Version: see [VERSION](VERSION)

## Install

From version 0.2 on there are binaries for Linux (x86-64, ARM64, ARMv7; static, any
distribution), macOS (Apple silicon, Intel) and Windows (x86-64). No root needed; the
download is checked against its SHA-256 sum and goes to `~/.local/bin`:

```bash
curl -fsSL https://github.com/mlechner911/mlc_syspulse/releases/latest/download/install.sh | sh
# also set up the daemon as a user service:
curl -fsSL https://github.com/mlechner911/mlc_syspulse/releases/latest/download/install.sh | sh -s -- --service
```

Windows (PowerShell):

```powershell
irm https://github.com/mlechner911/mlc_syspulse/releases/latest/download/install.ps1 | iex
# also set up the daemon as a scheduled task:
$env:SYSPULSE_SERVICE = 1; irm https://github.com/mlechner911/mlc_syspulse/releases/latest/download/install.ps1 | iex
```

`wget -qO- … | sh` works as well. The archives are also on the
[releases page](https://github.com/mlechner911/mlc_syspulse/releases).

NVIDIA GPU metrics are not part of the binaries. For them, build from source:
`cargo build --release --features nvidia`.

## Quick start

```bash
syspulse detect                           # writes ~/.config/syspulse/config.toml
syspulse now --pretty                     # live snapshot
syspulse daemon &                         # collect time series (Ctrl-C / SIGTERM flushes)
syspulse export --last 1h                 # history as JSON Lines
```

## Subcommands

| Command | Purpose |
|---|---|
| `syspulse detect` | Detect hardware (disks, NICs, GPU), write `config.toml` (`--force`, `--json`, `--output`, `--include-down`) |
| `syspulse now` | Stateless live snapshot (`--only cpu,mem,swap,gpu,net,disk,diskio,temp,uptime`, `--disk <mount>`, `--net <iface>`, `--sample-ms 250`, `--pretty`) |
| `syspulse daemon` | Background service: samples at configured intervals into the tsink DB (`--config`, `--data-dir`) |
| `syspulse stop` | Stop the running daemon and wait until it has saved its data |
| `syspulse export` | Fetch history (`--since <unix_ts>`, `--last <1h\|24h\|7d>`, `--metric <name>`, `--bucket <5m>`, `--csv`, `--include-now`) |

The default output of `now` and `export` is compact JSON/JSONL — meant
for SSH scripting.

### Collected metrics

| Metric | Labels | Values |
|---|---|---|
| `cpu_usage` | — | % |
| `mem_used_bytes`, `mem_total_bytes` | — | bytes |
| `swap_used_bytes`, `swap_total_bytes` | — | bytes; total 0 = no swap |
| `uptime_secs` | — | seconds since boot; a drop is a reboot (Windows with fast startup: a shutdown does not reset it) |
| `gpu_usage` | `gpu="0"` | % |
| `net_rx_bytes`, `net_tx_bytes` | `iface="eth0"` | bytes since last tick |
| `disk_used_bytes`, `disk_total_bytes` | `mount="/"` | bytes |
| `disk_read_bytes`, `disk_written_bytes` | `mount="/"` | bytes since last tick ([what is counted](#disk-throughput)) |
| `temp_cpu_c` | — | CPU package, °C |
| `temp_gpu_c` | `gpu="0"` | GPU core, °C |

#### Disk throughput

The system counts per device, so the value of a mount covers different things:

- **Linux:** the partition or logical volume.
- **Windows:** the volume.
- **macOS:** the whole physical disk; all volumes on it show the same values, so do not add them up.

Mounts without such counters (network drives, ZFS) have no value rather than 0.

## Configuration

`syspulse detect` generates `config.toml` (Linux: `~/.config/syspulse/`, other
platforms: see [Paths](#paths)):

```toml
retention_days = 365
memory_budget_mb = 512  # RAM budget of the DB engine (0 = unlimited), not a disk limit

[intervals]             # 0 = do not record this metric
cpu_secs = 60
memory_secs = 60
swap_secs = 60
gpu_secs = 60
network_secs = 60
temp_secs = 60
uptime_secs = 60
disk_secs = 3600        # used/total space, a sluggish metric: hourly instead of minutely
disk_io_secs = 60       # bytes read and written

[targets]
disks = ["/", "/mnt/data"]
network_interfaces = ["eth0"]
gpu = true
cpu_temp_sensor = "Package id 0"   # detected by `detect` (Intel/coretemp or AMD: "Tctl")

[meta]                             # written by `detect` only; ignored by the daemon
skipped_network_interfaces = ["enp1s0"]   # physical NICs without link/IP/default route
```

The daemon records what has an interval; `now` always measures everything, or what `--only` names.

Detection automatically filters out pseudo filesystems (`tmpfs`, `overlay`, …),
container mounts and virtual interfaces (`lo`, `docker*`, `veth*`, `br-*`, …).
Of the physical NICs, only those with an active link, an IP address, or
the default route end up in the config — unplugged cards are reported
and only included with `--include-down`.

## Storage & daemon

- **Engine:** tsink with Gorilla compression, timestamps in seconds,
  retention from the config (default 365 days) — roughly 3–5 MB per year
  at a one-minute cadence. Only retention limits the size on disk;
  `memory_budget_mb` (default 512 MB, formerly `max_storage_mb`) limits
  the engine's RAM use when writing. Exports stream point-by-point (RAM stays
  flat regardless of range size; bucket aggregation only holds
  per-bucket sums) and are capped at 1M points per metric; use
  `--since`/`--last`/`--bucket` for larger ranges.
- **Scheduler:** each metric has its own drift-free interval; the daemon
  buffers in memory and flushes every 10 minutes (batch) as well as on
  SIGINT/SIGTERM and `syspulse stop`.
- **IPC:** while the daemon is running, `export` reads through a Unix
  socket (`$XDG_RUNTIME_DIR/syspulse.sock`; Windows: named pipe
  `\\.\pipe\syspulse`) because tsink locks its directory exclusively.
  Without a daemon, `export` accesses the DB directly.
- **Limitation:** points in the 10-minute buffer only become visible
  via IPC after the next flush.

### Paths

| What | Linux (XDG) | macOS | Windows |
|---|---|---|---|
| Config | `~/.config/syspulse/config.toml` | `~/Library/Application Support/syspulse/config.toml` | `%APPDATA%\syspulse\config\config.toml` |
| Database | `~/.local/share/syspulse/data/` | `~/Library/Application Support/syspulse/data/` | `%APPDATA%\syspulse\data\data\` |
| IPC | `$XDG_RUNTIME_DIR/syspulse.sock` | `~/Library/Application Support/syspulse/syspulse.sock` | `\\.\pipe\syspulse` |

## Reading data over SSH

`now` and `export` print compact JSON by default, so they are made for
plain SSH one-shots — no daemon-side setup beyond `syspulse` on `PATH`
(the daemon, if running, serves `export` via IPC automatically):

```bash
# One-shot live snapshot on the remote host
ssh user@server1 'syspulse now --only cpu,mem,temp --pretty'

# One-shot history (last hour / last 24 h)
ssh user@server1 'syspulse export --last 1h'
ssh user@server1 'syspulse export --last 24h --metric cpu_usage'

# Incremental sync after an offline phase: fetch everything since a
# unix timestamp, append locally, advance the cursor to the newest point
LAST_TS=$(cat server1.cursor 2>/dev/null || echo 0)
ssh user@server1 "syspulse export --since $LAST_TS" >> server1_history.jsonl
NEW_TS=$(sed -n 's/.*"timestamp":\([0-9]*\).*/\1/p' server1_history.jsonl | sort -n | tail -1)
[ -n "$NEW_TS" ] && printf '%s' "$NEW_TS" > server1.cursor

# Long offline phases: downsample on the way out to keep the transfer small
ssh user@server1 'syspulse export --since 1718000000 --bucket 5m'
```

Notes:

- Points from the daemon's 10-minute write buffer only appear after
  the next flush (see above) — `--since` syncs therefore lag by < 10 min.
  Add `--include-now` to append a fresh live snapshot (like `now`) at
  the current timestamp, so the result always ends at "now" — also
  when the daemon is stopped. Network values are then estimated as
  measured rate × `network_secs`.
- `--since` is inclusive; the incremental pattern above may re-fetch
  the boundary point(s). The ready-made sync script below filters
  duplicates and updates the cursor atomically.
- For recurring syncs use the client script + timer/cron from
  [`contrib/`](contrib/README.md) (`syspulse-sync.sh`, every 5 minutes)
  instead of hand-rolling the cursor logic.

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
File layout: `src/main.rs` (CLI), `crates/syspulse-core/` (shared library:
`config.rs`, `detect.rs`, `metrics.rs`, `storage.rs` (tsink), `daemon.rs`,
`ipc/` (socket or pipe between daemon and export), `export.rs`, `live.rs`).

Versioning: the version lives in [`VERSION`](VERSION) and must match
`Cargo.toml` (`build.rs` enforces this at build time).

Open items and known gaps: [`todo.md`](todo.md).
