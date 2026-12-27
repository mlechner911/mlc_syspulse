use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

fn default_max_storage_mb() -> u32 {
    512
}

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
    /// Detection metadata (only written by `detect`, ignored by the daemon).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<Meta>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Meta {
    /// Physical NICs skipped because they have no link / IP / default route.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped_network_interfaces: Vec<String>,
}

fn d60() -> u64 {
    60
}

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
fn disk_default() -> u64 {
    3600
}
impl Default for Intervals {
    fn default() -> Self {
        Self {
            cpu_secs: 60,
            memory_secs: 60,
            gpu_secs: 60,
            network_secs: 60,
            temp_secs: 60,
            disk_secs: 3600,
        }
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
    /// sysinfo component label of the primary CPU package sensor,
    /// e.g. `"Package id 0"` (Intel/coretemp) or `"Tctl"` (AMD/k10temp).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_temp_sensor: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            retention_days: 365,
            max_storage_mb: 512,
            intervals: Intervals::default(),
            targets: Targets::default(),
            meta: None,
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_when_fields_missing() {
        let cfg: Config = toml::from_str("retention_days = 30\n").unwrap();
        assert_eq!(cfg.retention_days, 30);
        assert_eq!(cfg.max_storage_mb, 512);
        assert_eq!(cfg.intervals.cpu_secs, 60);
        assert_eq!(cfg.intervals.memory_secs, 60);
        assert_eq!(cfg.intervals.gpu_secs, 60);
        assert_eq!(cfg.intervals.network_secs, 60);
        assert_eq!(cfg.intervals.temp_secs, 60);
        assert_eq!(cfg.intervals.disk_secs, 3600);
        assert!(cfg.targets.disks.is_empty());
        assert!(!cfg.targets.gpu);
        assert!(cfg.targets.cpu_temp_sensor.is_none());
    }

    #[test]
    fn explicit_values_win_over_defaults() {
        let cfg: Config = toml::from_str(
            "retention_days = 7\nmax_storage_mb = 0\n[intervals]\ncpu_secs = 5\ndisk_secs = 9\n\
             [targets]\ndisks = [\"/\"]\nnetwork_interfaces = [\"eno1\"]\ngpu = true\ncpu_temp_sensor = \"Tctl\"\n",
        )
        .unwrap();
        assert_eq!(cfg.max_storage_mb, 0);
        assert_eq!(cfg.intervals.cpu_secs, 5);
        assert_eq!(cfg.intervals.disk_secs, 9);
        assert_eq!(cfg.intervals.memory_secs, 60); // untouched field keeps default
        assert_eq!(cfg.targets.disks, vec!["/".to_string()]);
        assert!(cfg.targets.gpu);
        assert_eq!(cfg.targets.cpu_temp_sensor.as_deref(), Some("Tctl"));
    }

    #[test]
    fn roundtrip_and_sensor_omitted_when_none() {
        let cfg = Config::default();
        let text = toml::to_string(&cfg).unwrap();
        assert!(text.contains("max_storage_mb = 512"));
        assert!(!text.contains("cpu_temp_sensor")); // skip_serializing_if
        let back: Config = toml::from_str(&text).unwrap();
        assert_eq!(back.retention_days, 365);
        assert_eq!(back.intervals.temp_secs, 60);
    }
}
