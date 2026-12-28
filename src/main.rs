use clap::{Parser, Subcommand};
use std::path::PathBuf;
use std::process::ExitCode;
use syspulse_core::{config, daemon, detect, export, metrics, pretty};

#[derive(Parser)]
#[command(name = "syspulse", version, about = "Minimalist system monitoring")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Detect hardware and generate config.toml
    Detect {
        /// Overwrite an existing config.toml
        #[arg(long)]
        force: bool,
        /// Print JSON only, write nothing
        #[arg(long)]
        json: bool,
        /// Output path (default: XDG-config/syspulse/config.toml)
        #[arg(long)]
        output: Option<PathBuf>,
        /// Also include physical NICs without link/IP (default: active only)
        #[arg(long)]
        include_down: bool,
    },
    /// Stateless live snapshot
    Now {
        /// Only these metrics: cpu,mem,swap,gpu,net,disk,diskio,temp,uptime (comma-separated, repeatable)
        #[arg(long, value_delimiter = ',')]
        only: Vec<String>,
        /// Only this mountpoint (repeatable)
        #[arg(long = "disk", value_delimiter = ',')]
        disks: Vec<String>,
        /// Only this interface (repeatable)
        #[arg(long = "net", value_delimiter = ',')]
        nets: Vec<String>,
        /// Human-readable output instead of compact JSON (default)
        #[arg(long)]
        pretty: bool,
        /// Compact JSON (default for SSH scripting)
        #[arg(long)]
        json: bool,
        /// Measurement window for CPU % and network rates, in ms
        #[arg(long, default_value_t = 250)]
        sample_ms: u64,
    },
    /// Background daemon: samples at configured intervals into the tsink DB
    Daemon {
        /// Config path (default: XDG-config/syspulse/config.toml)
        #[arg(long)]
        config: Option<PathBuf>,
        /// DB directory (default: XDG-data/syspulse/data)
        #[arg(long)]
        data_dir: Option<PathBuf>,
    },
    /// Stop the running daemon and wait until it has saved its data
    Stop,
    /// Export history (via IPC from the daemon, direct DB access otherwise)
    Export {
        /// Unix timestamp (inclusive) — incremental sync
        #[arg(long)]
        since: Option<i64>,
        /// Relative window, e.g. 1h, 24h, 7d (default without --since: 24h)
        #[arg(long)]
        last: Option<String>,
        /// Only this metric, e.g. cpu_usage
        #[arg(long)]
        metric: Option<String>,
        /// Downsampling, e.g. 5m (mean per bucket)
        #[arg(long)]
        bucket: Option<String>,
        /// CSV instead of JSON Lines
        #[arg(long)]
        csv: bool,
        /// Append the current live snapshot (`now`) to the history
        /// (compensates for the daemon's up-to-10-minute buffer)
        #[arg(long)]
        include_now: bool,
        /// DB directory for direct access without a daemon
        #[arg(long)]
        data_dir: Option<PathBuf>,
    },
}

fn run_detect(
    force: bool,
    json: bool,
    output: Option<PathBuf>,
    include_down: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut cfg = detect::detect();
    if include_down {
        cfg.targets.network_interfaces = detect::detect_physical_network_interfaces();
    } else if !json {
        let skipped = cfg
            .meta
            .as_ref()
            .map(|m| m.skipped_network_interfaces.clone())
            .unwrap_or_default();
        if !skipped.is_empty() {
            eprintln!(
                "note: skipped {} physical NIC(s) without link/IP: {} (use --include-down to include them)",
                skipped.len(),
                skipped.join(", ")
            );
        }
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&cfg)?);
        return Ok(());
    }
    let path = output
        .or_else(config::config_path)
        .ok_or("cannot determine config directory (XDG/HOME missing?)")?;
    if path.exists() && !force {
        return Err(format!(
            "{} already exists — overwrite with --force or use --json for pure output",
            path.display()
        )
        .into());
    }
    cfg.write_to(&path)?;
    eprintln!("config written: {}", path.display());
    println!("{}", toml::to_string(&cfg)?);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn run_now(
    only: Vec<String>,
    disks: Vec<String>,
    nets: Vec<String>,
    pretty: bool,
    _json: bool,
    sample_ms: u64,
) -> Result<(), Box<dyn std::error::Error>> {
    let kinds: std::collections::HashSet<metrics::Kind> = if only.is_empty() {
        metrics::Kind::all()
    } else {
        only.iter()
            .map(|s| metrics::Kind::parse(s))
            .collect::<Result<_, _>>()
            .map_err(|e| -> Box<dyn std::error::Error> { e.into() })?
    };

    // A present config restricts targets; explicit --disk/--net win.
    let cfg = config::config_path().and_then(|p| {
        if p.exists() {
            config::Config::load(&p).ok()
        } else {
            None
        }
    });
    let mount_filter: Option<Vec<String>> = if !disks.is_empty() {
        Some(disks)
    } else if let Some(list) = cfg
        .as_ref()
        .filter(|c| !c.targets.disks.is_empty())
        .map(|c| c.targets.disks.clone())
    {
        Some(list)
    } else {
        Some(detect::detect_disks()) // stateless: live detection like `detect`
    };
    let iface_filter: Option<Vec<String>> = if !nets.is_empty() {
        Some(nets)
    } else if let Some(list) = cfg
        .as_ref()
        .filter(|c| !c.targets.network_interfaces.is_empty())
        .map(|c| c.targets.network_interfaces.clone())
    {
        Some(list)
    } else {
        Some(detect::detect_network_interfaces())
    };

    let snap = metrics::collect(
        &kinds,
        mount_filter.as_deref(),
        iface_filter.as_deref(),
        sample_ms,
        cfg.as_ref()
            .and_then(|c| c.targets.cpu_temp_sensor.as_deref()),
    );
    if pretty {
        println!("{}", pretty::render_pretty(&snap));
    } else {
        println!("{}", serde_json::to_string(&snap)?);
    }
    Ok(())
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Command::Detect {
            force,
            json,
            output,
            include_down,
        } => run_detect(force, json, output, include_down),
        Command::Now {
            only,
            disks,
            nets,
            pretty,
            json,
            sample_ms,
        } => run_now(only, disks, nets, pretty, json, sample_ms),
        Command::Daemon { config, data_dir } => daemon::run(config, data_dir),
        Command::Stop => daemon::stop(),
        Command::Export {
            since,
            last,
            metric,
            bucket,
            csv,
            include_now,
            data_dir,
        } => export::run(export::Options {
            since,
            last,
            metric,
            bucket,
            csv,
            include_now,
            data_dir,
        }),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
