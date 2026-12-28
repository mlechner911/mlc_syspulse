use crate::config::{Config, Intervals, Targets};
use sysinfo::{Disks, Networks};

const PSEUDO_FS: &[&str] = &[
    "tmpfs",
    "devtmpfs",
    "overlay",
    "squashfs",
    "proc",
    "sysfs",
    "cgroup",
    "cgroup2",
    "debugfs",
    "tracefs",
    "securityfs",
    "pstore",
    "bpf",
    "configfs",
    "fusectl",
    "mqueue",
    "devpts",
    "ramfs",
    "autofs",
    "rpc_pipefs",
];

const VIRTUAL_PREFIXES: &[&str] = &["docker", "veth", "br-", "tun", "tap", "wg", "virbr"];

fn is_pseudo(fs: &str) -> bool {
    // sysinfo may return e.g. "overlay" exactly; also handle cgroup2 etc.
    PSEUDO_FS.contains(&fs) || fs.starts_with("cgroup")
}

fn is_virtual_iface(name: &str) -> bool {
    if name == "lo" || VIRTUAL_PREFIXES.iter().any(|p| name.starts_with(p)) {
        return true;
    }
    // Linux: physical NICs (PCI/USB) have a `device` symlink under /sys/class/net/<iface>/.
    #[cfg(target_os = "linux")]
    {
        let dev = std::path::PathBuf::from(format!("/sys/class/net/{name}/device"));
        let sys_net = std::path::PathBuf::from(format!("/sys/class/net/{name}"));
        if sys_net.exists() && !dev.exists() {
            return true;
        }
    }
    false
}

pub fn detect_disks() -> Vec<String> {
    let disks = Disks::new_with_refreshed_list();
    let mut mounts: Vec<String> = disks
        .iter()
        .filter(|d| d.total_space() > 0)
        .filter(|d| !is_pseudo(&d.file_system().to_string_lossy()))
        .map(|d| d.mount_point().to_string_lossy().into_owned())
        .collect();
    mounts.sort();
    mounts.dedup();
    // Fallback: "/" should always be present.
    if mounts.is_empty() {
        mounts.push("/".to_string());
    }
    mounts
}

/// Per-physical-NIC signals for link selection.
#[derive(Debug, Clone)]
struct NicSignals {
    name: String,
    link_up: Option<bool>,
    has_ip: bool,
    is_default_route: bool,
}

#[derive(Debug, Clone)]
pub struct NetworkSelection {
    /// Selected (link-up / has IP / default route; fallback: see `select_networks`)
    pub selected: Vec<String>,
    /// Physically present but skipped: no link/IP/default route
    pub skipped: Vec<String>,
}

/// All physical NICs without the link filter (for `--include-down`).
pub fn detect_physical_network_interfaces() -> Vec<String> {
    let networks = Networks::new_with_refreshed_list();
    let mut ifaces: Vec<String> = networks
        .keys()
        .filter(|n| !is_virtual_iface(n))
        .cloned()
        .collect();
    ifaces.sort();
    ifaces
}

fn collect_nic_signals() -> Vec<NicSignals> {
    let ip_map = interfaces_with_ip();
    let default_route = default_route_interface();
    detect_physical_network_interfaces()
        .into_iter()
        .map(|name| NicSignals {
            name: name.clone(),
            link_up: nic_link_up(&name),
            has_ip: ip_map.get(&name).copied().unwrap_or(false),
            is_default_route: default_route.as_deref() == Some(name.as_str()),
        })
        .collect()
}

/// Auswahlregel: link-up ODER IP ODER Default-Route.
/// Sind Link/IP/Route nirgends ermittelbar (unbekannte Plattform), wird alles behalten.
/// If the strict rule yields nothing, keep the default-route or first NIC.
fn select_networks(signals: &[NicSignals]) -> (Vec<String>, Vec<String>) {
    let names: Vec<String> = signals.iter().map(|s| s.name.clone()).collect();
    if signals.is_empty() {
        return (names, Vec::new());
    }
    let any_signal = signals
        .iter()
        .any(|s| s.link_up.is_some() || s.has_ip || s.is_default_route);
    if !any_signal {
        return (names, Vec::new());
    }
    let mut selected: Vec<String> = signals
        .iter()
        .filter(|s| s.link_up == Some(true) || s.has_ip || s.is_default_route)
        .map(|s| s.name.clone())
        .collect();
    if selected.is_empty() {
        selected = signals
            .iter()
            .find(|s| s.is_default_route)
            .map(|s| s.name.clone())
            .or_else(|| signals.first().map(|s| s.name.clone()))
            .into_iter()
            .collect();
    }
    let skipped = names
        .iter()
        .filter(|n| !selected.contains(n))
        .cloned()
        .collect::<Vec<_>>();
    (selected, skipped)
}

pub fn detect_network_selection() -> NetworkSelection {
    let (selected, skipped) = select_networks(&collect_nic_signals());
    NetworkSelection { selected, skipped }
}

pub fn detect_network_interfaces() -> Vec<String> {
    detect_network_selection().selected
}

// ---------- Link-Status pro OS ----------

fn nic_link_up(name: &str) -> Option<bool> {
    #[cfg(target_os = "linux")]
    {
        let base = format!("/sys/class/net/{name}");
        if let Ok(state) = std::fs::read_to_string(format!("{base}/operstate")) {
            match state.trim() {
                "up" => return Some(true),
                "down" | "notpresent" => return Some(false),
                _ => {} // unknown/dormant/testing → Carrier als Fallback
            }
        }
        if let Ok(carrier) = std::fs::read_to_string(format!("{base}/carrier")) {
            return carrier.trim().parse::<i32>().ok().map(|v| v == 1);
        }
        return None;
    }
    #[cfg(any(
        target_os = "macos",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly"
    ))]
    {
        return bsd_link_up(name);
    }
    #[cfg(windows)]
    {
        return windows_signals().get(name).and_then(|s| s.link_up);
    }
    #[allow(unreachable_code)]
    None
}

#[cfg(any(
    target_os = "macos",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd",
    target_os = "dragonfly"
))]
fn bsd_link_up(name: &str) -> Option<bool> {
    unsafe {
        let fd = libc::socket(libc::AF_INET, libc::SOCK_DGRAM, 0);
        if fd < 0 {
            return None;
        }
        let mut req: libc::ifreq = std::mem::zeroed();
        for (dst, src) in req.ifr_name.iter_mut().zip(name.bytes()) {
            *dst = src as libc::c_char;
        }
        let rc = libc::ioctl(fd, libc::SIOCGIFFLAGS as _, &mut req);
        libc::close(fd);
        if rc != 0 {
            return None;
        }
        // IFF_RUNNING: Interface aktiv (Kabel eingesteckt / WLAN assoziiert)
        Some(req.ifr_ifru.ifru_flags as i32 & libc::IFF_RUNNING as i32 != 0)
    }
}

// ---------- "Hat eine IP" pro OS ----------

#[cfg(unix)]
fn interfaces_with_ip() -> std::collections::HashMap<String, bool> {
    let mut map = std::collections::HashMap::new();
    unsafe {
        let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut head) != 0 || head.is_null() {
            return map;
        }
        let mut cur = head;
        while !cur.is_null() {
            let ifa = &*cur;
            if !ifa.ifa_addr.is_null() {
                let name = std::ffi::CStr::from_ptr(ifa.ifa_name)
                    .to_string_lossy()
                    .into_owned();
                let family = (*ifa.ifa_addr).sa_family as libc::c_int;
                let non_loopback = if family == libc::AF_INET {
                    let sin = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                    !std::net::Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr)).is_loopback()
                } else if family == libc::AF_INET6 {
                    let sin6 = &*(ifa.ifa_addr as *const libc::sockaddr_in6);
                    !std::net::Ipv6Addr::from(sin6.sin6_addr.s6_addr).is_loopback()
                } else {
                    false
                };
                if non_loopback {
                    map.insert(name, true);
                }
            }
            cur = ifa.ifa_next;
        }
        libc::freeifaddrs(head);
    }
    map
}

#[cfg(windows)]
fn interfaces_with_ip() -> std::collections::HashMap<String, bool> {
    windows_signals()
        .into_iter()
        .map(|(n, s)| (n, s.has_ip))
        .collect()
}

#[cfg(not(any(unix, windows)))]
fn interfaces_with_ip() -> std::collections::HashMap<String, bool> {
    Default::default()
}

// ---------- Default-Route pro OS ----------

#[cfg(target_os = "linux")]
fn default_route_interface() -> Option<String> {
    let table = std::fs::read_to_string("/proc/net/route").ok()?;
    let mut best: Option<(u32, String)> = None;
    for line in table.lines().skip(1) {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 8 {
            continue;
        }
        // Felder: Iface Destination Gateway Flags RefCnt Use Metric Mask ...
        if f[1] == "00000000" && f[7] == "00000000" {
            let metric: u32 = f[6].parse().unwrap_or(u32::MAX);
            if best.as_ref().is_none_or(|(m, _)| metric < *m) {
                best = Some((metric, f[0].to_string()));
            }
        }
    }
    best.map(|(_, iface)| iface)
}

#[cfg(target_os = "macos")]
fn default_route_interface() -> Option<String> {
    let out = std::process::Command::new("route")
        .args(["-n", "get", "default"])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        if let Some(iface) = line.trim().strip_prefix("interface:") {
            let iface = iface.trim();
            if !iface.is_empty() {
                return Some(iface.to_string());
            }
        }
    }
    None
}

#[cfg(windows)]
fn default_route_interface() -> Option<String> {
    windows_signals()
        .into_iter()
        .find(|(_, s)| s.is_default_route)
        .map(|(n, _)| n)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn default_route_interface() -> Option<String> {
    None
}

// ---------- Windows: GetIfTable2 + GetAdaptersAddresses + GetIpForwardTable2 ----------

#[cfg(windows)]
#[derive(Default, Clone)]
struct WinSignals {
    link_up: Option<bool>,
    has_ip: bool,
    is_default_route: bool,
}

/// Tabellen werden pro Prozess nur einmal gelesen (detect/now sind One-Shots).
#[cfg(windows)]
fn windows_signals() -> std::collections::HashMap<String, WinSignals> {
    static CACHE: std::sync::OnceLock<std::collections::HashMap<String, WinSignals>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(windows_signals_build).clone()
}

#[cfg(windows)]
fn windows_signals_build() -> std::collections::HashMap<String, WinSignals> {
    use std::collections::HashMap;
    use windows::Win32::NetworkManagement::IpHelper::{
        FreeMibTable, GetAdaptersAddresses, GetIfTable2, GetIpForwardTable2,
        GET_ADAPTERS_ADDRESSES_FLAGS, IP_ADAPTER_ADDRESSES_LH, MIB_IF_TABLE2, MIB_IPFORWARD_TABLE2,
    };
    use windows::Win32::Networking::WinSock::{AF_INET, AF_INET6};

    let mut by_alias: HashMap<String, WinSignals> = HashMap::new();
    let mut alias_by_luid: HashMap<u64, String> = HashMap::new();

    unsafe {
        // Link-Status + Alias<->LUID aus der IF-Tabelle (sysinfo nutzt dasselbe Alias-Feld)
        let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
        if GetIfTable2(&mut table).0 == 0 && !table.is_null() {
            let t = &*table;
            let rows = std::slice::from_raw_parts(t.Table.as_ptr(), t.NumEntries as usize);
            for row in rows {
                let pos = row
                    .Alias
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(row.Alias.len());
                let Ok(alias) = String::from_utf16(&row.Alias[..pos]) else {
                    continue;
                };
                let up = row.OperStatus.0 == 1; // IfOperStatusUp
                alias_by_luid.insert(row.InterfaceLuid.Value, alias.clone());
                by_alias.insert(
                    alias,
                    WinSignals {
                        link_up: Some(up),
                        ..Default::default()
                    },
                );
            }
            FreeMibTable(table as *const _);
        }

        // IPs je LUID aus den Adapter-Adressen (Familie 0 = AF_UNSPEC: v4+v6),
        // mit Retry bei gewachsener Buffer-Anforderung (ERROR_BUFFER_OVERFLOW = 111)
        let mut size: u32 = 0;
        let _ = GetAdaptersAddresses(0, GET_ADAPTERS_ADDRESSES_FLAGS(0), None, None, &mut size);
        let mut buf = vec![0u8; size as usize];
        let mut ptr = buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH;
        let mut rc = GetAdaptersAddresses(
            0,
            GET_ADAPTERS_ADDRESSES_FLAGS(0),
            None,
            Some(ptr),
            &mut size,
        );
        if rc == 111 {
            buf = vec![0u8; size as usize];
            ptr = buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH;
            rc = GetAdaptersAddresses(
                0,
                GET_ADAPTERS_ADDRESSES_FLAGS(0),
                None,
                Some(ptr),
                &mut size,
            );
        }
        if rc == 0 {
            let mut cur = ptr;
            while !cur.is_null() {
                let ad = &*cur;
                if let Some(alias) = alias_by_luid.get(&ad.Luid.Value) {
                    let mut ua = ad.FirstUnicastAddress;
                    while !ua.is_null() {
                        let entry = by_alias.entry(alias.clone()).or_default();
                        entry.has_ip = true;
                        ua = (*ua).Next;
                    }
                }
                cur = ad.Next;
            }
        }

        // Default routes (prefix length 0) per LUID — read v4 and v6 tables separately
        for family in [AF_INET, AF_INET6] {
            let mut fwd: *mut MIB_IPFORWARD_TABLE2 = std::ptr::null_mut();
            if GetIpForwardTable2(family, &mut fwd).0 != 0 || fwd.is_null() {
                continue;
            }
            let t = &*fwd;
            let rows = std::slice::from_raw_parts(t.Table.as_ptr(), t.NumEntries as usize);
            for row in rows {
                if row.DestinationPrefix.PrefixLength == 0 {
                    if let Some(alias) = alias_by_luid.get(&row.InterfaceLuid.Value) {
                        by_alias.entry(alias.clone()).or_default().is_default_route = true;
                    }
                }
            }
            FreeMibTable(fwd as *const _);
        }
    }
    by_alias
}

pub fn detect_gpu() -> bool {
    #[cfg(feature = "nvidia")]
    {
        if let Ok(nvml) = nvml_wrapper::Nvml::init() {
            if nvml.device_count().unwrap_or(0) > 0 {
                return true;
            }
        }
    }
    // User-space NVIDIA device nodes (no root needed).
    if std::path::Path::new("/dev/nvidiactl").exists() {
        return true;
    }
    // Linux AMD/Intel fallback.
    #[cfg(target_os = "linux")]
    {
        if let Ok(entries) = std::fs::read_dir("/sys/class/drm") {
            for e in entries.flatten() {
                let p = e.path().join("device/gpu_busy_percent");
                if p.exists() {
                    return true;
                }
            }
        }
    }
    false
}

pub fn detect() -> Config {
    let selection = detect_network_selection();
    Config {
        retention_days: 365,
        memory_budget_mb: 512,
        intervals: Intervals::default(),
        targets: Targets {
            disks: detect_disks(),
            network_interfaces: selection.selected,
            gpu: detect_gpu(),
            cpu_temp_sensor: crate::metrics::detect_cpu_temp_sensor(),
        },
        meta: if selection.skipped.is_empty() {
            None
        } else {
            Some(crate::config::Meta {
                skipped_network_interfaces: selection.skipped,
            })
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nic(name: &str, link_up: Option<bool>, has_ip: bool, is_default_route: bool) -> NicSignals {
        NicSignals {
            name: name.to_string(),
            link_up,
            has_ip,
            is_default_route,
        }
    }

    #[test]
    fn selects_link_up_only() {
        let signals = vec![
            nic("eno1", Some(true), true, true),
            nic("enp1s0", Some(false), false, false),
            nic("ens1f0", Some(false), false, false),
        ];
        let (selected, skipped) = select_networks(&signals);
        assert_eq!(selected, vec!["eno1".to_string()]);
        assert_eq!(skipped, vec!["enp1s0".to_string(), "ens1f0".to_string()]);
    }

    #[test]
    fn selects_by_ip_or_default_route_even_when_link_down() {
        let signals = vec![
            nic("a", Some(false), true, false),
            nic("b", Some(false), false, true),
            nic("c", Some(false), false, false),
        ];
        let (selected, skipped) = select_networks(&signals);
        assert_eq!(selected, vec!["a".to_string(), "b".to_string()]);
        assert_eq!(skipped, vec!["c".to_string()]);
    }

    #[test]
    fn no_signals_anywhere_keeps_everything() {
        let signals = vec![nic("a", None, false, false), nic("b", None, false, false)];
        let (selected, skipped) = select_networks(&signals);
        assert_eq!(selected, vec!["a".to_string(), "b".to_string()]);
        assert!(skipped.is_empty());
    }

    #[test]
    fn fallback_first_nic_when_nothing_qualifies() {
        let signals = vec![
            nic("a", Some(false), false, false),
            nic("b", Some(false), false, false),
        ];
        let (selected, skipped) = select_networks(&signals);
        assert_eq!(selected, vec!["a".to_string()]);
        assert_eq!(skipped, vec!["b".to_string()]);
    }

    #[test]
    fn empty_input_stays_empty() {
        let (selected, skipped) = select_networks(&[]);
        assert!(selected.is_empty() && skipped.is_empty());
    }

    #[test]
    fn virtual_iface_prefixes() {
        for v in ["lo", "docker0", "veth123", "br-abc", "tun0", "tap0", "wg0"] {
            assert!(is_virtual_iface(v), "{v} sollte virtuell sein");
        }
        assert!(!is_virtual_iface("eno1"));
        assert!(!is_virtual_iface("wlan0"));
    }

    #[test]
    fn pseudo_filesystems() {
        for fs in [
            "tmpfs", "overlay", "squashfs", "proc", "sysfs", "devtmpfs", "cgroup2",
        ] {
            assert!(is_pseudo(fs), "{fs} sollte pseudo sein");
        }
        assert!(!is_pseudo("ext4"));
        assert!(!is_pseudo("xfs"));
        assert!(!is_pseudo("nvme"));
    }
}
