mod config;
mod daemon;
mod detect;
mod ipc;
mod metrics;
mod storage;

use clap::{Parser, Subcommand};
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser)]
#[command(name = "syspulse", version, about = "Minimalistisches System-Monitoring")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Hardware erkennen und config.toml erzeugen
    Detect {
        /// Bestehende config.toml überschreiben
        #[arg(long)]
        force: bool,
        /// Nur JSON ausgeben, nichts schreiben
        #[arg(long)]
        json: bool,
        /// Zielpfad (Standard: XDG-config/syspulse/config.toml)
        #[arg(long)]
        output: Option<PathBuf>,
        /// Auch physische NICs ohne Link/IP aufnehmen (Standard: nur aktive)
        #[arg(long)]
        include_down: bool,
    },
    /// Zustandslose Live-Messung
    Now {
        /// Nur diese Metriken: cpu,mem,gpu,net,disk,temp (kommagetrennt, mehrfach möglich)
        #[arg(long, value_delimiter = ',')]
        only: Vec<String>,
        /// Nur dieser Mountpoint (mehrfach möglich)
        #[arg(long = "disk", value_delimiter = ',')]
        disks: Vec<String>,
        /// Nur dieses Interface (mehrfach möglich)
        #[arg(long = "net", value_delimiter = ',')]
        nets: Vec<String>,
        /// Lesbare Ausgabe statt kompaktem JSON (Standard)
        #[arg(long)]
        pretty: bool,
        /// Kompaktes JSON (Standard für SSH-Scripting)
        #[arg(long)]
        json: bool,
        /// Messfenster für CPU-% und Netzraten in ms
        #[arg(long, default_value_t = 250)]
        sample_ms: u64,
    },
    /// Hintergrund-Dienst: misst nach Config-Intervallen in die tsink-DB
    Daemon {
        /// Config-Pfad (Standard: XDG-config/syspulse/config.toml)
        #[arg(long)]
        config: Option<PathBuf>,
        /// DB-Verzeichnis (Standard: XDG-data/syspulse/data)
        #[arg(long)]
        data_dir: Option<PathBuf>,
    },
    /// Historie exportieren (über IPC an den Daemon, sonst Direktzugriff)
    Export {
        /// Unix-Zeitstempel (inklusiv) — inkrementeller Sync
        #[arg(long)]
        since: Option<i64>,
        /// Relatives Fenster, z. B. 1h, 24h, 7d (Standard ohne --since: 24h)
        #[arg(long)]
        last: Option<String>,
        /// Nur diese Metrik, z. B. cpu_usage
        #[arg(long)]
        metric: Option<String>,
        /// Downsampling, z. B. 5m (Mittelwert je Bucket)
        #[arg(long)]
        bucket: Option<String>,
        /// CSV statt JSON Lines
        #[arg(long)]
        csv: bool,
        /// Aktuellen Live-Snapshot (`now`) an die Historie anhängen
        /// (gleicht den bis-zu-10-Minuten-Puffer des Daemons aus)
        #[arg(long)]
        include_now: bool,
        /// DB-Verzeichnis für Direktzugriff ohne Daemon
        #[arg(long)]
        data_dir: Option<PathBuf>,
    },
}

fn run_detect(force: bool, json: bool, output: Option<PathBuf>, include_down: bool) -> Result<(), Box<dyn std::error::Error>> {
    let mut cfg = detect::detect();
    if include_down {
        cfg.targets.network_interfaces = detect::detect_physical_network_interfaces();
    } else if !json {
        let skipped = detect::detect_network_selection().skipped;
        if !skipped.is_empty() {
            eprintln!(
                "hinweis: {} physische NIC(s) ohne Link/IP übersprungen: {} (mit --include-down aufnehmen)",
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
        .ok_or("kein Config-Verzeichnis ermittelbar (XDG/HOME fehlt?)")?;
    if path.exists() && !force {
        return Err(format!(
            "{} existiert bereits — mit --force überschreiben oder --json für reine Ausgabe",
            path.display()
        )
        .into());
    }
    cfg.write_to(&path)?;
    eprintln!("config geschrieben: {}", path.display());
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
        only.iter().map(|s| metrics::Kind::parse(s)).collect::<Result<_, _>>()
            .map_err(|e| -> Box<dyn std::error::Error> { e.into() })?
    };

    // Config (falls vorhanden) schränkt Targets ein, explizite --disk/--net gewinnen.
    let cfg = config::config_path().and_then(|p| {
        if p.exists() { config::Config::load(&p).ok() } else { None }
    });
    let mount_filter: Option<Vec<String>> = if !disks.is_empty() {
        Some(disks)
    } else if let Some(list) = cfg.as_ref().filter(|c| !c.targets.disks.is_empty()).map(|c| c.targets.disks.clone()) {
        Some(list)
    } else {
        Some(detect::detect_disks()) // zustandslos: Live-Erkennung wie `detect`
    };
    let iface_filter: Option<Vec<String>> = if !nets.is_empty() {
        Some(nets)
    } else if let Some(list) = cfg.as_ref().filter(|c| !c.targets.network_interfaces.is_empty())
        .map(|c| c.targets.network_interfaces.clone()) {
        Some(list)
    } else {
        Some(detect::detect_network_interfaces())
    };

    let snap = metrics::collect(
        &kinds,
        mount_filter.as_deref(),
        iface_filter.as_deref(),
        sample_ms,
        cfg.as_ref().and_then(|c| c.targets.cpu_temp_sensor.as_deref()),
    );
    if pretty {
        println!("{}", metrics::render_pretty(&snap));
    } else {
        println!("{}", serde_json::to_string(&snap)?);
    }
    Ok(())
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Command::Detect { force, json, output, include_down } => run_detect(force, json, output, include_down),
        Command::Now { only, disks, nets, pretty, json, sample_ms } =>
            run_now(only, disks, nets, pretty, json, sample_ms),
        Command::Daemon { config, data_dir } => daemon::run(config, data_dir),
        Command::Export { since, last, metric, bucket, csv, include_now, data_dir } =>
            ipc::run_export(since, last, metric, bucket, csv, include_now, data_dir),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("fehler: {e}");
            ExitCode::FAILURE
        }
    }
}
