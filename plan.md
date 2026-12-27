# Projektplan: `syspulse` – Minimalistisches System-Monitoring in Rust

## 1. Projektziel & Leitprinzipien
**`syspulse`** ist ein plattformübergreifendes, extrem ressourcenschonendes CLI- und Daemon-Tool in Rust zur Erfassung der Systemauslastung (**CPU, RAM, GPU, Netzwerk, Disk**) über Zeit.

* **Zero Root / User-Space First:** Läuft komplett als unprivilegierter Benutzer (inkl. GPU-Metriken).
* **Minimaler Footprint:** Einzelnes statisches Binary (< 8 MB), < 10 MB RAM im Daemon-Betrieb, minimaler Speicherbedarf durch Gorilla-Kompression.
* **Zustandslos & Offline-fähig:** Live-Abfragen funktionieren autark ohne laufenden Daemon; der Daemon puffert Daten für Offline-Phasen und erlaubt lückenloses Nachladen per SSH.
* **Multi-Plattform:** Linux, macOS und Windows.

---

## 2. Architektur & Subkommandos (1 Binary, 4 Modi)

| Subkommando | Modus | Beschreibung |
| :--- | :--- | :--- |
| `syspulse detect` | Setup / Scan | Erkennt physische Disks, echte NICs und GPUs; erzeugt `~/.config/syspulse/config.toml`. |
| `syspulse now` | Live-Snapshot | Zustandslose Echtzeit-Messung (inkl. Filter `--only cpu,gpu,mem,net,disk`). |
| `syspulse daemon` | Hintergrund-Dienst | Schläft zwischen den Intervallen und schreibt gestaffelt in die lokale `tsink`-DB. |
| `syspulse export` | Historien-Abruf | Liest Zeitreihen ab einem Zeitstempel (`--since <unix_ts>` oder `--last 1h`) für SSH-Sync aus. |

---

## 3. Datenmodell & Speicherstrategie

### Erfasste Metriken (6 Kernbereiche)
1. **CPU:** `cpu_usage` (Gesamtauslastung in %)
2. **Memory:** `mem_used_bytes`, `mem_total_bytes`
3. **GPU:** `gpu_usage` (Auslastung in %, Label `gpu="0"`)
4. **Netzwerk:** `net_rx_bytes`, `net_tx_bytes` (Bytes seit letztem Tick, Label `iface="eth0"`)
5. **Disk:** `disk_used_bytes`, `disk_total_bytes` (Label `mount="/"`)
6. **Temperaturen:** `temp_cpu_c` (CPU-Package in °C), `temp_gpu_c` (GPU-Core in °C, Label `gpu="0"`)

### Gestaffelte Intervalle (`config.toml`)
```toml
retention_days = 365

[intervals]
cpu_secs = 60          # Standard: 1 Minute
memory_secs = 60       # Standard: 1 Minute
gpu_secs = 60          # Standard: 1 Minute
network_secs = 60      # Standard: 1 Minute
temp_secs = 60         # Standard: 1 Minute (CPU & GPU)
disk_secs = 3600       # Standard: 1 Stunde (träge Metrik)

[targets]
disks = ["/", "/mnt/data"]
network_interfaces = ["eth0"]
gpu = true
cpu_temp_sensor = "k10temp Tctl"   # bei `detect` automatisch erkannt (z. B. coretemp / k10temp)
```

### Speicher-Engine (`tsink`)
* **Kompression:** Gorilla (Delta-of-Delta für Zeitstempel, XOR für Floats) -> ca. **1,5 Byte pro Datenpunkt**.
* **Speicherbedarf:** Bei 1-Minuten-Takt (und 1h für Disks) ca. **3–5 MB pro Jahr**.
* **User-Space-Pfade (via `directories`):**
  * Config: `~/.config/syspulse/config.toml`
  * Datenbank: `~/.local/share/syspulse/data/`
  * IPC-Socket: `$XDG_RUNTIME_DIR/syspulse.sock` (für lockfreien Zugriff zwischen `daemon` und `export`)

---

## 4. Meilensteine & Umsetzungsplan

### Phase 1: Projekt-Setup & Hardware-Detection (`syspulse detect`)
- [x] Cargo-Workspace anlegen und Core-Crates einbinden (`clap`, `sysinfo`, `serde`, `toml`, `directories`).
- [x] **Disk-Filter:** Pseudo-Dateisysteme (`tmpfs`, `devtmpfs`, `overlay`, `squashfs`, `proc`, `sysfs`) und Container-Mounts ausfiltern.
- [x] **Netzwerk-Filter:** Loopback (`lo`) sowie virtuelle Interfaces (`docker*`, `veth*`, `br-*`, `tun*`, `wg*`) ignorieren; unter Linux `/sys/class/net/<iface>/device` prüfen. Zusätzlich nur NICs mit aktivem Link, IP-Adresse oder als Default-Route übernehmen (Linux: `operstate`/`carrier`, macOS: `IFF_RUNNING` per ioctl, Windows: `GetIfTable2`-OperStatus) — physische, aber nicht eingesteckte Karten werden übersprungen und gemeldet; `--include-down` nimmt sie wieder auf.
- [x] **GPU-Erkennung (ohne Root):**
  - NVIDIA via `nvml-wrapper` (User-Space Zugriff auf `/dev/nvidia*`).
  - Linux AMD/Intel Fallback via `/sys/class/drm/card*/device/gpu_busy_percent`.
- [x] **CPU-Temperatursensor erkennen:** `sysinfo::Components` nach primären Package-Sensoren filtern (`k10temp` -> `Tctl`/`Tdie` bei AMD, `coretemp` -> `Package id 0` bei Intel) und unplausible Dummy-Sensoren (`<= 0°C` oder `> 150°C`) ignorieren; Treffer landet als `cpu_temp_sensor` in der Config.
- [x] **GPU-Temperatur prüfen:** Bei erkannter NVIDIA- (`nvml-wrapper`) oder AMD/Intel-GPU (`/sys/class/drm/card*/device/hwmon/hwmon*/temp1_input`) Temperatur-Auslesung aktivieren.
- [x] Generierung der `config.toml` (mit `--force` zum Überschreiben oder `--json` für reine Ausgabe).

### Phase 2: Zustandslose Live-Abfrage (`syspulse now`)
- [x] Gezieltes Refreshing implementieren (nur angeforderte Subsysteme laden, kein `refresh_all()`).
- [x] CLI-Filter umsetzen:
  - `--only <cpu,mem,gpu,net,disk,temp>` (z. B. `syspulse now --only cpu,gpu,temp`)
  - `--disk <mountpoint>` & `--net <iface>`
  - `--sample-ms <250>` (kurzes Messfenster für exakte CPU-% und Netzwerk-Byte/s-Raten).
- [x] Ausgabeformate: Kompaktes JSON (`--json`, Standard für SSH-Scripting) und lesbare Tabellenzeile (`--pretty`).

### Phase 3: Embedded Storage & Daemon (`syspulse daemon`)
- [x] `tsink` Storage-Wrapper mit konfigurierbarer `retention_days` integrieren.
- [x] Drift-freie Sleep-Schleife auf Basis des kleinsten konfigurierten Intervalls (z. B. volle Minute) bauen.
- [x] Modulo-Scheduler für langsame Metriken (z. B. `disk_secs = 3600` nur alle 60 Ticks abfragen).
- [x] In-Memory Write-Buffer (Batch-Flush alle 5–10 Minuten), um SSD-Schreibzugriffe zu minimieren.
- [x] Sauberes Shutdown-Handling (`SIGINT` / `SIGTERM`) zum Flushen offener Buffer.

### Phase 4: IPC & Offline-Sync über SSH (`syspulse export`)
- [x] Leichtgewichtigen lokalen IPC-Server (Unix Domain Socket / Named Pipe) im Daemon einbauen.
- [x] `syspulse export` implementieren:
  - `--since <unix_timestamp>` für inkrementellen Sync nach Offline-Phasen.
  - `--last <duration>` (z. B. `1h`, `24h`, `7d` via `humantime`) für Ad-hoc-Abfragen.
  - `--metric <name>` zum Filtern einzelner Zeitreihen.
  - Optionales Downsampling (`--bucket 5m`) zur Reduzierung der Datenmenge bei langen Offline-Phasen.
- [x] Kompaktes Ausgabeformat (JSON Lines `.jsonl` oder CSV).

### Phase 5: Service-Integration & Client-Sync
- [x] User-Service-Templates dokumentieren/generieren (`contrib/`: `syspulse.service`, `com.user.syspulse.plist`, Installations-Doku in `contrib/README.md`):
  - Linux: `~/.config/systemd/user/syspulse.service` (`systemctl --user enable --now syspulse`)
  - macOS: `~/Library/LaunchAgents/com.user.syspulse.plist`
- [x] Client-seitiges Sync-Skript (Cron / Systemd-Timer alle 5 Min; `contrib/syspulse-sync.sh` + `syspulse-sync.timer`):
  ```bash
  LAST_TS=$(cat ~/.local/state/syspulse/server1.cursor 2>/dev/null || echo 0)
  ssh user@server "syspulse export --since $LAST_TS" >> server1_history.jsonl
  # Neuesten Timestamp aus den empfangenen Daten in server1.cursor sichern
  ```

---

## 5. Geplante Dateistruktur & Crates

```text
syspulse/
├── Cargo.toml
├── PROJECT_PLAN.md
└── src/
    ├── main.rs          # CLI-Definition (clap) & Command-Dispatch
    ├── config.rs        # TOML-Konfiguration & XDG-Verzeichnisse
    ├── detect.rs        # Hardware-Discovery (Disk, NIC, GPU)
    ├── metrics.rs       # Plattformübergreifende Messlogik (CPU, Mem, Disk, Net, GPU)
    ├── storage.rs       # tsink-Anbindung, Retention & Range-Queries
    ├── daemon.rs        # Scheduler-Loop, Batch-Flush & Signal-Handling
    └── ipc.rs           # Lokaler Socket zwischen daemon und export
```

### Abhängigkeiten (`Cargo.toml`)
* `clap` (`derive`) – CLI-Parser
* `sysinfo` – CPU, RAM, Disk, Netzwerk (Multi-Plattform)
* `nvml-wrapper` (optionales Feature `nvidia`) – NVIDIA GPU ohne Root
* `tsink` – Gorilla-komprimierte Zeitreihendatenbank
* `serde`, `serde_json`, `toml` – Serialisierung & Konfiguration
* `directories` – OS-konforme User-Space-Pfade
* `humantime` – Zeitspannen wie `1h` oder `15m` parsen
* `ctrlc` – Sauberes Beenden des Daemons (Flush vor Exit)

