# syspulse

> 🇬🇧 English version: [readme.md](readme.md)

Minimalistisches System-Monitoring in Rust: ein einziges Binary, komplett
ohne Root-Rechte, mit **CPU, RAM, GPU, Netzwerk und Disk** — live per
`now` oder als Zeitreihe über einen schlanken Daemon mit Gorilla-komprimierter
Speicherung ([tsink](https://crates.io/crates/tsink)).

- Einzelnes Binary, < 4 MB, < 10 MB RAM im Daemon-Betrieb
- Keine Systemdienste nötig, keine Root-Rechte (inkl. GPU-Metriken)
- Live-Abfrage zustandslos — auch ohne laufenden Daemon
- Historie per IPC/SSH lückenlos nachladen (inkrementeller Sync)
- Linux (getestet), macOS/Windows über `sysinfo` vorgesehen
- Lizenz: [MIT](LICENSE) · Version: siehe [VERSION](VERSION)

## Schnellstart

```bash
cargo build --release                     # Binary: target/release/syspulse
cargo build --release --features nvidia   # mit NVIDIA-GPU-Auslastung via NVML

syspulse detect                           # schreibt ~/.config/syspulse/config.toml
syspulse now --pretty                     # Live-Snapshot
syspulse daemon &                         # Zeitreihen sammeln (strg-C / SIGTERM flusht)
syspulse export --last 1h                 # Historie als JSON Lines
```

## Subkommandos

| Kommando | Zweck |
|---|---|
| `syspulse detect` | Hardware erkennen (Disks, NICs, GPU), `config.toml` schreiben (`--force`, `--json`, `--output`) |
| `syspulse now` | Zustandsloser Live-Snapshot (`--only cpu,mem,gpu,net,disk,temp`, `--disk <mount>`, `--net <iface>`, `--sample-ms 250`, `--pretty`) |
| `syspulse daemon` | Hintergrund-Dienst: misst nach Config-Intervallen in die tsink-DB (`--config`, `--data-dir`) |
| `syspulse export` | Historie abrufen (`--since <unix_ts>`, `--last <1h\|24h\|7d>`, `--metric <name>`, `--bucket <5m>`, `--csv`) |

Standard-Ausgabe von `now` und `export` ist kompaktes JSON/JSONL — gedacht
für SSH-Scripting.

### Erfasste Metriken

| Metrik | Labels | Werte |
|---|---|---|
| `cpu_usage` | — | % |
| `mem_used_bytes`, `mem_total_bytes` | — | Bytes |
| `gpu_usage` | `gpu="0"` | % |
| `net_rx_bytes`, `net_tx_bytes` | `iface="eth0"` | Bytes seit letztem Tick |
| `disk_used_bytes`, `disk_total_bytes` | `mount="/"` | Bytes |
| `temp_cpu_c` | — | CPU-Package, °C |
| `temp_gpu_c` | `gpu="0"` | GPU-Core, °C |

## Konfiguration

`syspulse detect` erzeugt `~/.config/syspulse/config.toml`:

```toml
retention_days = 365

[intervals]
cpu_secs = 60
memory_secs = 60
gpu_secs = 60
network_secs = 60
temp_secs = 60
disk_secs = 3600        # träge Metrik: stündlich statt minutlich

[targets]
disks = ["/", "/mnt/data"]
network_interfaces = ["eth0"]
gpu = true
cpu_temp_sensor = "Package id 0"   # von `detect` erkannt (Intel/coretemp bzw. AMD: "Tctl")
```

Detection filtert automatisch Pseudo-Dateisysteme (`tmpfs`, `overlay`, …),
Container-Mounts und virtuelle Interfaces (`lo`, `docker*`, `veth*`, `br-*`, …).
Von den physischen NICs landen nur solche in der Config, die einen aktiven
Link haben, eine IP besitzen oder die Default-Route stellen — nicht
eingesteckte Karten werden gemeldet und nur mit `--include-down`
aufgenommen.

## Speicher & Daemon

- **Engine:** tsink mit Gorilla-Kompression, Timestamps in Sekunden,
  Retention aus der Config (Standard 365 Tage) — grob 3–5 MB pro Jahr
  bei 1-Minuten-Takt.
- **Scheduler:** je Metrik eigenes, drift-freies Intervall; der Daemon
  puffert im Speicher und flusht alle 10 Minuten (Batch) sowie bei
  SIGINT/SIGTERM.
- **IPC:** Läuft der Daemon, liest `export` über einen Unix-Socket
  (`$XDG_RUNTIME_DIR/syspulse.sock`), weil tsink sein Verzeichnis
  exklusiv sperrt. Ohne Daemon greift `export` direkt auf die DB zu.
- **Grenze:** Punkte im 10-Minuten-Puffer sind per IPC erst nach dem
  nächsten Flush sichtbar.

### Pfade (XDG)

| Was | Pfad |
|---|---|
| Config | `~/.config/syspulse/config.toml` |
| Datenbank | `~/.local/share/syspulse/data/` |
| IPC-Socket | `$XDG_RUNTIME_DIR/syspulse.sock` |

## Service-Integration

Vorlagen für systemd (`--user`), launchd, einen per-User Scheduled Task
unter Windows und den 5-Minuten-Client-Sync per SSH inklusive
Installationsanleitung: [`contrib/README.md`](contrib/README.md).
User-Service-Setup per Ein-Kommando (install/start/stop/status/uninstall)
je Plattform: `contrib/syspulse-service.sh` (Linux),
`contrib/syspulse-service-macos.sh`, `contrib/syspulse-service-windows.ps1`.

## Entwicklung

```bash
cargo build --release
cargo build --release --features nvidia   # GPU-Auslastung via NVML
./target/release/syspulse --help
```

Ersteinrichtung (Build, Plattform-Hinweise, Troubleshooting): [`setup.md`](setup.md).
Projektplan und Phasenstand: [`plan.md`](plan.md).
Dateistruktur: `src/main.rs` (CLI), `config.rs`, `detect.rs`, `metrics.rs`,
`storage.rs` (tsink), `daemon.rs`, `ipc.rs` (Socket + Export).

Versionierung: Die Version steht in [`VERSION`](VERSION) und muss mit
`Cargo.toml` übereinstimmen (prüft `build.rs` beim Build).
