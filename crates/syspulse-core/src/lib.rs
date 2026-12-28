//! Shared core of syspulse used by both the CLI (`now`/`export`/`detect`)
//! and the daemon: configuration, hardware detection, metric collection,
//! tsink storage, the daemon scheduler, the export and the IPC between them.

pub mod config;
pub mod daemon;
pub mod detect;
pub mod export;
pub mod ipc;
mod live;
pub mod metrics;
pub mod pretty;
pub mod storage;
mod swap;
mod throughput;
