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
- Linux (x86-64, ARM64, ARMv7), macOS und Windows
- Lizenz: [MIT](LICENSE) · Version: siehe [VERSION](VERSION)

## Installation

Ab Version 0.2 gibt es Binaries für Linux (x86-64, ARM64, ARMv7; statisch, für jede
Distribution), macOS (Apple Silicon, Intel) und Windows (x86-64). Ohne Root; der Download
wird mit seiner SHA-256-Summe geprüft und landet in `~/.local/bin`:

```bash
curl -fsSL https://github.com/mlechner911/mlc_syspulse/releases/latest/download/install.sh | sh
# Daemon zusätzlich als Benutzer-Dienst einrichten:
curl -fsSL https://github.com/mlechner911/mlc_syspulse/releases/latest/download/install.sh | sh -s -- --service
```

Windows (PowerShell):

```powershell
irm https://github.com/mlechner911/mlc_syspulse/releases/latest/download/install.ps1 | iex
# Daemon zusätzlich als geplante Aufgabe einrichten:
$env:SYSPULSE_SERVICE = 1; irm https://github.com/mlechner911/mlc_syspulse/releases/latest/download/install.ps1 | iex
```

`wget -qO- … | sh` geht ebenso. Die Archive liegen auch auf der
[Release-Seite](https://github.com/mlechner911/mlc_syspulse/releases).

NVIDIA-Werte sind in den Binaries nicht enthalten. Dafür selbst bauen:
`cargo build --release --features nvidia`.

## Schnellstart

```bash
syspulse detect                           # schreibt ~/.config/syspulse/config.toml
syspulse now --pretty                     # Live-Snapshot
syspulse daemon &                         # Zeitreihen sammeln (strg-C / SIGTERM flusht)
syspulse export --last 1h                 # Historie als JSON Lines
```

## Subkommandos

| Kommando | Zweck |
|---|---|
| `syspulse detect` | Hardware erkennen (Disks, NICs, GPU), `config.toml` schreiben (`--force`, `--json`, `--output`) |
| `syspulse now` | Zustandsloser Live-Snapshot (`--only cpu,mem,swap,gpu,net,disk,diskio,temp,uptime`, `--disk <mount>`, `--net <iface>`, `--sample-ms 250`, `--pretty`) |
| `syspulse daemon` | Hintergrund-Dienst: misst nach Config-Intervallen in die tsink-DB (`--config`, `--data-dir`) |
| `syspulse stop` | Laufenden Daemon beenden und warten, bis er seine Daten gespeichert hat |
| `syspulse export` | Historie abrufen (`--since <unix_ts>`, `--last <1h\|24h\|7d>`, `--metric <name>`, `--bucket <5m>`, `--csv`, `--include-now`) |

Standard-Ausgabe von `now` und `export` ist kompaktes JSON/JSONL — gedacht
für SSH-Scripting.

### Erfasste Metriken

| Metrik | Labels | Werte |
|---|---|---|
| `cpu_usage` | — | % |
| `mem_used_bytes`, `mem_total_bytes` | — | Bytes |
| `swap_used_bytes`, `swap_total_bytes` | — | Bytes; total 0 = kein Swap |
| `uptime_secs` | — | Sekunden seit dem Start; ein Rückgang ist ein Neustart (Windows mit Schnellstart: Herunterfahren setzt den Wert nicht zurück) |
| `gpu_usage` | `gpu="0"` | % |
| `net_rx_bytes`, `net_tx_bytes` | `iface="eth0"` | Bytes seit letztem Tick |
| `disk_used_bytes`, `disk_total_bytes` | `mount="/"` | Bytes |
| `disk_read_bytes`, `disk_written_bytes` | `mount="/"` | Bytes seit letztem Tick ([was gezählt wird](#platten-durchsatz)) |
| `temp_cpu_c` | — | CPU-Package, °C |
| `temp_gpu_c` | `gpu="0"` | GPU-Core, °C |

#### Platten-Durchsatz

Das System zählt je Gerät, deshalb steht der Wert eines Mounts für Verschiedenes:

- **Linux:** die Partition oder das logische Volume.
- **Windows:** das Volume.
- **macOS:** die ganze physische Platte; alle Volumes darauf zeigen dieselben Werte, also nicht addieren.

Mounts ohne solche Zähler (Netzlaufwerke, ZFS) haben keinen Wert statt 0.

## Konfiguration

`syspulse detect` erzeugt `config.toml` (Linux: `~/.config/syspulse/`, andere
Plattformen: siehe [Pfade](#pfade)):

```toml
retention_days = 365
memory_budget_mb = 512  # RAM-Budget der DB-Engine (0 = unbegrenzt), kein Plattenlimit

[intervals]             # 0 = Metrik nicht aufzeichnen
cpu_secs = 60
memory_secs = 60
swap_secs = 60
gpu_secs = 60
network_secs = 60
temp_secs = 60
uptime_secs = 60
disk_secs = 3600        # belegter/gesamter Platz, träge Metrik: stündlich statt minutlich
disk_io_secs = 60       # gelesene und geschriebene Bytes

[targets]
disks = ["/", "/mnt/data"]
network_interfaces = ["eth0"]
gpu = true
cpu_temp_sensor = "Package id 0"   # von `detect` erkannt (Intel/coretemp bzw. AMD: "Tctl")

[meta]                             # wird nur von `detect` geschrieben; der Daemon ignoriert es
skipped_network_interfaces = ["enp1s0"]   # physische NICs ohne Link/IP/Default-Route
```

Der Daemon zeichnet auf, was ein Intervall hat; `now` misst immer alles bzw. das, was `--only` nennt.

Detection filtert automatisch Pseudo-Dateisysteme (`tmpfs`, `overlay`, …),
Container-Mounts und virtuelle Interfaces (`lo`, `docker*`, `veth*`, `br-*`, …).
Von den physischen NICs landen nur solche in der Config, die einen aktiven
Link haben, eine IP besitzen oder die Default-Route stellen — nicht
eingesteckte Karten werden gemeldet und nur mit `--include-down`
aufgenommen.

## Speicher & Daemon

- **Engine:** tsink mit Gorilla-Kompression, Timestamps in Sekunden,
  Retention aus der Config (Standard 365 Tage) — grob 3–5 MB pro Jahr
  bei 1-Minuten-Takt. Die Größe auf der Platte begrenzt nur die Retention;
  `memory_budget_mb` (Standard 512 MB, früher `max_storage_mb`) begrenzt
  den Arbeitsspeicher der Engine beim Schreiben. Exporte streamen Punkt für Punkt (RAM
  bleibt unabhängig von der Range-Größe flach; Bucket-Aggregation
  hält nur Summen pro Bucket) und sind auf 1 Mio. Punkte je Metrik begrenzt;
  für größere Ranges `--since`/`--last`/`--bucket` nutzen.
- **Scheduler:** je Metrik eigenes, drift-freies Intervall; der Daemon
  puffert im Speicher und flusht alle 10 Minuten (Batch) sowie bei
  SIGINT/SIGTERM und `syspulse stop`.
- **IPC:** Läuft der Daemon, liest `export` über einen Unix-Socket
  (`$XDG_RUNTIME_DIR/syspulse.sock`; Windows: Named Pipe
  `\\.\pipe\syspulse`), weil tsink sein Verzeichnis exklusiv sperrt.
  Ohne Daemon greift `export` direkt auf die DB zu.
- **Grenze:** Punkte im 10-Minuten-Puffer sind per IPC erst nach dem
  nächsten Flush sichtbar.

### Pfade

| Was | Linux (XDG) | macOS | Windows |
|---|---|---|---|
| Config | `~/.config/syspulse/config.toml` | `~/Library/Application Support/syspulse/config.toml` | `%APPDATA%\syspulse\config\config.toml` |
| Datenbank | `~/.local/share/syspulse/data/` | `~/Library/Application Support/syspulse/data/` | `%APPDATA%\syspulse\data\data\` |
| IPC | `$XDG_RUNTIME_DIR/syspulse.sock` | `~/Library/Application Support/syspulse/syspulse.sock` | `\\.\pipe\syspulse` |

## Daten per SSH lesen

`now` und `export` geben standardmäßig kompaktes JSON aus und sind
damit für einfache SSH-One-Shots gemacht — auf dem Server muss nur
`syspulse` im `PATH` liegen (ein laufender Daemon bedient `export`
automatisch per IPC):

```bash
# One-Shot-Live-Snapshot auf dem Remote-Host
ssh user@server1 'syspulse now --only cpu,mem,temp --pretty'

# One-Shot-Historie (letzte Stunde / letzte 24 h)
ssh user@server1 'syspulse export --last 1h'
ssh user@server1 'syspulse export --last 24h --metric cpu_usage'

# Inkrementeller Sync nach Offline-Phasen: alles seit einem
# Unix-Zeitstempel holen, lokal anhängen, Cursor auf den neuesten Punkt setzen
LAST_TS=$(cat server1.cursor 2>/dev/null || echo 0)
ssh user@server1 "syspulse export --since $LAST_TS" >> server1_history.jsonl
NEW_TS=$(sed -n 's/.*"timestamp":\([0-9]*\).*/\1/p' server1_history.jsonl | sort -n | tail -1)
[ -n "$NEW_TS" ] && printf '%s' "$NEW_TS" > server1.cursor

# Lange Offline-Phasen: beim Abruf downsamplen, um die Datenmenge klein zu halten
ssh user@server1 'syspulse export --since 1718000000 --bucket 5m'
```

Hinweise:

- Punkte aus dem 10-Minuten-Puffer des Daemons erscheinen erst nach
  dem nächsten Flush (siehe oben) — `--since`-Syncs hinken also um < 10 Min hinterher.
  Mit `--include-now` wird ein frischer Live-Snapshot (wie `now`) mit
  aktuellem Zeitstempel angehängt, sodass das Ergebnis immer bei
  „jetzt“ endet — auch bei gestopptem Daemon. Netzwerte werden dann
  als gemessene Rate × `network_secs` geschätzt.
- `--since` ist inklusiv; das obige Muster kann die Randpunkte
  erneut holen. Das fertige Sync-Skript unten filtert Duplikate und
  aktualisiert den Cursor atomar.
- Für wiederkehrende Syncs das Client-Skript + Timer/Cron aus
  [`contrib/`](contrib/README.md) (`syspulse-sync.sh`, alle 5 Minuten)
  statt eigener Cursor-Logik verwenden.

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
Dateistruktur: `src/main.rs` (CLI), `crates/syspulse-core/` (gemeinsame
Bibliothek: `config.rs`, `detect.rs`, `metrics.rs`, `storage.rs` (tsink),
`daemon.rs`, `ipc/` (Socket bzw. Pipe zwischen Daemon und Export),
`export.rs`, `live.rs`).

Versionierung: Die Version steht in [`VERSION`](VERSION) und muss mit
`Cargo.toml` übereinstimmen (prüft `build.rs` beim Build).

Offene Punkte und bekannte Einschränkungen: [`todo.md`](todo.md).
