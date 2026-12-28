# syspulse — TODO

Open items and known gaps. Nothing here is blocking; the tool is usable as-is.

## Testing

- [ ] Long-term run as a service on macOS (launchd) and Windows (scheduled task),
      including logout and shutdown.
- [ ] Runtime-test the `nvidia` feature on a host with a healthy NVIDIA driver
      (GPU utilization + temperature via NVML). On the development machine the
      driver does not answer, so this path is unverified.
- [x] End-to-end test (start daemon → collect → export): `tests/cli.rs`, also run
      on macOS and Windows with `task test:mac` / `task test:win`.

## Infrastructure

- [x] CI and release builds with GitHub Actions: `.github/workflows/build.yml`.

## Release

- [ ] First release 0.2.0: raise `VERSION` and `Cargo.toml`, move the changelog section,
      push the tag `v0.2.0`; GitHub Actions creates the draft.

## Known limitations (by design, not bugs)

- Storage engine `tsink` locks its data directory exclusively — the IPC socket
  therefore lives outside the DB directory (`$XDG_RUNTIME_DIR/syspulse.sock`).
- `zstd-sys` needs a C compiler for the target: `cargo zigbuild` for Linux targets;
  macOS and Windows (MSVC) are built natively.
- The static Linux binaries cannot load the NVIDIA library, so they have no NVIDIA metrics.
- GPU metrics require the NVIDIA driver to be present and responsive; without
  it, `gpu_usage`/`temp_gpu_c` are simply omitted (no error).