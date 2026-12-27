use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

fn default_max_storage_mb() -> u32 { 512 }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub retention_days: u32,
    /// Hartes Speicherbudget der DB in MB (tsink memory budget); 0 = unbegrenzt.
    #[serde(default = "default_max_storage_mb")]
    pub max_storage_mb: u32,
    #[serde(default)]
    pub intervals: Intervals,
    #[serde(default)]
    pub targets: Targets,
}

fn d60() -> u64 { 60 }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Intervals {
    #[serde(default = "d60")]
    pub cpu_secs: u64,
    #[serde(default = "d60")]
    pub memory_secs: u64,
    #[serde(default = "d60")]
    pub gpu_secs: u64,
    #[serde(default = "d60")]
    pub network_secs: u64,
    #[serde(default = "d60")]
    pub temp_secs: u64,
    #[serde(default = "disk_default")]
    pub disk_secs: u64,
}
fn disk_default() -> u64 { 3600 }
impl Default for Intervals {
    fn default() -> Self {
        Self { cpu_secs: 60, memory_secs: 60, gpu_secs: 60, network_secs: 60, temp_secs: 60, disk_secs: 3600 }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Targets {
    #[serde(default)]
    pub disks: Vec<String>,
    #[serde(default)]
    pub network_interfaces: Vec<String>,
    #[serde(default)]
    pub gpu: bool,
    ///sysinfo-Component-Label des primären CPU-Package-Sensors,
    ///z. B. `"Package id 0"` (Intel/coretemp) oder `"Tctl"` (AMD/k10temp).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_temp_sensor: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self { retention_days: 365, max_storage_mb: 512, intervals: Intervals::default(), targets: Targets::default() }
    }
}

pub fn project_dirs() -> Option<ProjectDirs> {
    ProjectDirs::from("", "", "syspulse")
}
pub fn config_path() -> Option<PathBuf> {
    project_dirs().map(|d| d.config_dir().join("config.toml"))
}
pub fn data_dir() -> Option<PathBuf> {
    project_dirs().map(|d| d.data_dir().join("data"))
}

/// IPC-Socket zwischen `daemon` und `export`:
/// `$XDG_RUNTIME_DIR/syspulse.sock`, Fallback neben dem Datenverzeichnis.
pub fn socket_path() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("XDG_RUNTIME_DIR") {
        if !dir.is_empty() {
            return Some(PathBuf::from(dir).join("syspulse.sock"));
        }
    }
    project_dirs().map(|d| d.data_dir().join("syspulse.sock"))
}

impl Config {
    pub fn write_to(&self, path: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, toml::to_string(self)?)?;
        Ok(())
    }
    pub fn load(path: &std::path::Path) -> Result<Self, Box<dyn std::error::Error>> {
        let s = std::fs::read_to_string(path)?;
        Ok(toml::from_str(&s)?)
    }
}
