# Changelog

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
versions follow [Semantic Versioning](https://semver.org/).
Numbers such as B-20261228-01 refer to our internal tracker and can be skipped.

## [Unreleased]

No version has been released yet; `VERSION` is 0.1.0.

### Changed

- `max_storage_mb` is now `memory_budget_mb`: it limits RAM, never disk space. The old name still works. (B-20261228-01)

### Fixed

- Windows: `export` returned no data, without an error, while the daemon was running.
- `export` reports an error if the daemon disappears while data is being read.
- macOS: reinstalling the service failed when a config already existed. (B-20261228-02)
- Windows: the service script looked for the config in the wrong folder. (B-20261228-02)
