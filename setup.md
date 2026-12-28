# Setup

Build and run `syspulse` from source. Tested on Linux; macOS and Windows
are supported via `sysinfo` (see platform notes below).

## Requirements

- **Rust** (stable, current) — install via [rustup](https://rustup.rs/)
- A C toolchain for building bundled dependencies (`cc` on Linux/macOS,
  MSVC Build Tools on Windows)
- Optional, for NVIDIA GPU metrics: a working NVIDIA driver (`libnvidia-ml`)
  in user space — no root required

## Clone and build

```bash
git clone git@github.com:mlechner911/mlc_syspulse.git
cd mlc_syspulse

cargo build --release
# Binary: target/release/syspulse (< 4 MB)

# Optional: with NVIDIA GPU utilization/temperature via NVML
cargo build --release --features nvidia
```

Verify the build:

```bash
./target/release/syspulse --version     # syspulse 0.2.0 (see VERSION)
./target/release/syspulse --help
```

> The `VERSION` file and the `version` in `Cargo.toml` must match —
> `build.rs` fails the build if they drift apart.

## First run

```bash
# 1. Detect hardware (disks, connected NICs, GPU, CPU temp sensor)
#    and write config.toml (path: see "Configuration and data paths")
syspulse detect

# 2. Live snapshot (no daemon needed, no root needed)
syspulse now --pretty
syspulse now --only cpu,gpu,temp

# 3. Collect time series in the background
syspulse daemon &          # Ctrl-C, SIGTERM and `syspulse stop` flush the buffer

# 4. Read history back (JSON Lines, or --csv)
syspulse export --last 1h
syspulse export --since 1718000000 --metric cpu_usage --bucket 5m
```

If `syspulse` is not on your `PATH` yet, copy the binary (the service
templates in [`contrib/`](contrib/README.md) assume this location):

```bash
mkdir -p ~/.local/bin
cp target/release/syspulse ~/.local/bin/
```

## Configuration and data paths

| What | Linux | macOS | Windows |
|---|---|---|---|
| Config (written by `syspulse detect`) | `~/.config/syspulse/config.toml` | `~/Library/Application Support/syspulse/config.toml` | `%APPDATA%\syspulse\config\config.toml` |
| Database (tsink) | `~/.local/share/syspulse/data/` | `~/Library/Application Support/syspulse/data/` | `%APPDATA%\syspulse\data\data\` |
| IPC | `$XDG_RUNTIME_DIR/syspulse.sock` (fallback: next to the data dir) | `~/Library/Application Support/syspulse/syspulse.sock` | `\\.\pipe\syspulse` |

These are the per-user defaults of the `directories` crate; override them
with `syspulse daemon --config … --data-dir …` and `syspulse export --data-dir …`.

Key `config.toml` knobs: `retention_days` (default 365) and per-metric
intervals under `[intervals]` (`cpu_secs`, `memory_secs`, `swap_secs`,
`gpu_secs`, `network_secs`, `temp_secs`, `uptime_secs`, `disk_secs`,
`disk_io_secs`; 0 = do not record). Edit freely — the daemon and
`now` pick targets up from `[targets]`; explicitly passed `--disk`/`--net`
filters always win.

### Network interface detection

`detect` only writes NICs that are actually usable: link up, has an IP
address, or is the default route (Linux: `operstate`/`carrier`; macOS:
`IFF_RUNNING` via ioctl; Windows: `GetIfTable2` oper status). Physical
but unplugged cards are reported and skipped — use
`syspulse detect --include-down` to include them anyway.

## Run as a service (optional)

Templates for systemd (`--user`), launchd, and the 5-minute SSH client
sync, including install instructions: [`contrib/README.md`](contrib/README.md).

```bash
# Linux example
cp contrib/syspulse.service ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now syspulse
```

## Platform notes

- **Linux:** GPU temperature/utilization fallbacks read
  `/sys/class/drm/card*/device/...` (AMD/Intel) without root.
  CPU temperature comes from `sysinfo::Components` (coretemp/k10temp).
- **macOS:** run `syspulse detect` once so the config matches the
  hardware; the daemon can be loaded via launchd (see `contrib/`).
- **Windows:** build with the MSVC toolchain; NVIDIA metrics need the
  `--features nvidia` build plus a working driver.
- **Cross-compiling** (e.g. Linux → macOS/Windows) additionally needs a
  C cross toolchain, because `tsink`'s `zstd-sys` dependency compiles C
  sources — a plain `cargo check --target ...` is not sufficient.

## Testing on macOS and Windows

`tests/cli.rs` drives the built binary end to end (detect, live snapshot, daemon,
export with and without a daemon). `task test:mac` and `task test:win` run the
whole suite natively on other machines over SSH. Name them in `.hosts.env`,
which Git ignores (several hosts: separate with spaces):

```bash
MAC_HOSTS=user@mac.example
WIN_HOSTS=user@windows.example
ARM_HOST=user@arm64.example
```

The hosts need Rust, `tar`, key-based SSH access and a C toolchain (Xcode command
line tools or MSVC Build Tools). Stop a running syspulse daemon there first.

The ARM tests (`task test:arm64`, `task test:armv7`) are cross-compiled here with
[cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild) and zig and run in an
Alpine container; `ARM_HOST` only needs Docker. ARMv7 runs locally through QEMU.

## Troubleshooting

| Symptom | Likely cause / fix |
|---|---|
| `gpu_usage` missing in output | No GPU detected, or NVIDIA driver not responding. Build with `--features nvidia`; check `nvidia-smi`. |
| `temp_gpu_c` missing | AMD/Intel: no `hwmon` temp sensor; NVIDIA: needs `--features nvidia` and a working driver. |
| `temp_cpu_c` missing | No plausible sensor found at detect time (> 0 °C and ≤ 150 °C filter). Check `/sys/class/hwmon/*/temp*_input` labels. |
| A NIC you need is missing after `detect` | It has no link/IP and is not the default route. Re-run with `detect --include-down` or add it to `targets.network_interfaces` manually. |
| `export` while the daemon runs shows data up to ~10 min ago | Expected: the daemon buffers in memory and flushes every 10 minutes (and on shutdown). |
| `export` fails with a locked database | The daemon is running and owns the tsink directory — `export` automatically talks to it via the IPC socket instead; make sure both use the same `$XDG_RUNTIME_DIR`. |
