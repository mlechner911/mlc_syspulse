//! Shared core of syspulse used by both the CLI (`now`/`export`/`detect`)
//! and the daemon: configuration, hardware detection, metric collection,
//! tsink storage, the daemon scheduler and the IPC server/client.

pub mod config;
pub mod daemon;
pub mod detect;
pub mod ipc;
pub mod metrics;
pub mod storage;
