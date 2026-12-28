# Changelog

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
versions follow [Semantic Versioning](https://semver.org/).
Numbers such as B-20261228-01 refer to our internal tracker and can be skipped.

## [Unreleased]

## [0.2.0] - 2026-12-28

First release. "Changed" and "Fixed" are for those who built 0.1.0 from source.

### Added

- Binaries for Linux (x86-64, ARM64, ARMv7), macOS and Windows, and an installer: `install.sh` and `install.ps1`.
- Linux: the service script turns on lingering, so the daemon also runs while nobody is logged in.
- New metrics `uptime_secs`, `swap_used_bytes` and `swap_total_bytes` in `now`, the daemon and `export`; `uptime_secs = 0` or `swap_secs = 0` under `[intervals]` turns recording off.
- New metrics `disk_read_bytes` and `disk_written_bytes` per mount, `diskio` in `now --only`; `disk_io_secs = 0` turns recording off.
- `syspulse stop` stops the running daemon and waits until its data is saved.

### Changed

- `max_storage_mb` is now `memory_budget_mb`: it limits RAM, never disk space. The old name still works. (B-20261228-01)
- `export` is about ten times faster on Linux and macOS while the daemon is running. (T-20261228-01)
- The limit of 1 million points now applies per metric with `--bucket` too.
- After an update, restart the daemon: `export` and daemon must be the same version.

### Fixed

- `now` showed network rates slightly too high when it also measured the GPU or disks.
- `export --include-now` no longer adds network values of 0 when `network_secs = 0`.
- Installing the service again now also replaces the running daemon on Linux and Windows.
- Windows: stopping or restarting the service lost up to 10 minutes of measurements. (B-20261228-03)
- Windows: `export` returned no data, without an error, while the daemon was running.
- macOS: large exports were cut off, without an error, while the daemon was running.
- `export` reports an error if the daemon disappears while data is being read.
- macOS: reinstalling the service failed when a config already existed. (B-20261228-02)
- Windows: the service script looked for the config in the wrong folder. (B-20261228-02)
