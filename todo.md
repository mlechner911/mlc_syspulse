# syspulse — TODO

Open items and known gaps. Nothing here is blocking; the tool is usable as-is.

## Testing

- [ ] Runtime-test on macOS (launchd service script + metrics via `sysinfo`) —
      code is type-checked only, never run on a Mac.
- [ ] Runtime-test on Windows (Scheduled Task script, named-pipe IPC, NIC
      filtering) — same: type-checked only.
- [ ] Runtime-test the `nvidia` feature on a host with a healthy NVIDIA driver
      (GPU utilization + temperature via NVML). On the development machine the
      driver does not answer, so this path is unverified.
- [ ] Optional: end-to-end test (start daemon → collect → export) as an
      integration test; currently covered by unit tests (21) and manual
      smoke tests only.

## Infrastructure

- [ ] Optional: CI workflow (GitHub Actions) running `cargo fmt --check`,
      `cargo clippy`, `cargo test --workspace` and a release build on push/PR.

## Release

- [ ] Define a release process: bump `VERSION` + both `Cargo.toml` files
      (enforced by `build.rs`), tag, attach release binary.
- [ ] Current version: 0.1.0 (first functional release candidate).

## Known limitations (by design, not bugs)

- Storage engine `tsink` locks its data directory exclusively — the IPC socket
  therefore lives outside the DB directory (`$XDG_RUNTIME_DIR/syspulse.sock`).
- `zstd-sys` needs a C toolchain for cross-compilation, so macOS/Windows
  targets cannot be built from the Linux dev machine.
- GPU metrics require the NVIDIA driver to be present and responsive; without
  it, `gpu_usage`/`temp_gpu_c` are simply omitted (no error).