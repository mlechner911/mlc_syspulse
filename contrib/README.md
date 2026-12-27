# Service-Integration (Phase 5)

Templates für den User-Daemon und den Client-Sync. Binary wird als
`~/.local/bin/syspulse` angenommen — ggf. Pfade in den Templates anpassen.

## Einfachster Weg (Linux, nur User-Service)

```bash
./contrib/syspulse-service.sh install     # Binary + Unit kopieren, detect (falls nötig), Dienst starten
./contrib/syspulse-service.sh start       # starten
./contrib/syspulse-service.sh stop        # stoppen
./contrib/syspulse-service.sh restart     # neu starten
./contrib/syspulse-service.sh status      # Status
./contrib/syspulse-service.sh uninstall   # Unit entfernen (Binary/Config/DB bleiben)
```

Das Skript baut das Release-Binary bei Bedarf selbst (`cargo build --release`),
installiert nach `~/.local/bin/syspulse` und `~/.config/systemd/user/syspulse.service`
und aktiviert den Dienst per `systemctl --user enable --now`. Logs:
`journalctl --user -u syspulse -f`. Mit `SYSPULSE_SERVICE_DRY_RUN=1` werden
die systemctl-Aufrufe nur angezeigt.

## Linux: Daemon (systemd --user, manuell)

```bash
mkdir -p ~/.config/systemd/user ~/.local/bin
cp contrib/syspulse.service ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now syspulse
journalctl --user -u syspulse -f   # Logs
```

Vorab einmal `syspulse detect` ausführen, damit `config.toml` existiert
(ohne Config nutzt der Daemon die Live-Erkennung).

## macOS: Daemon (launchd)

Einfacher Weg (analog zum Linux-Skript):

```bash
./contrib/syspulse-service-macos.sh install    # Binary + befüllte plist installieren, Dienst laden
./contrib/syspulse-service-macos.sh start      # starten (lädt bei Bedarf)
./contrib/syspulse-service-macos.sh stop       # stoppen/entladen
./contrib/syspulse-service-macos.sh restart    # neu starten
./contrib/syspulse-service-macos.sh status     # Status
./contrib/syspulse-service-macos.sh uninstall  # plist entfernen (Binary/Config/DB bleiben)
```

Logs landen in `~/Library/Logs/syspulse.{out,err}.log`. Mit
`SYSPULSE_SERVICE_DRY_RUN=1` werden die `launchctl`-Aufrufe nur angezeigt.

Manuell geht es auch:

```bash
mkdir -p ~/Library/LaunchAgents ~/.local/bin
cp contrib/com.user.syspulse.plist ~/Library/LaunchAgents/
# in der plist /PFAD/ZU/syspulse durch den echten Binary-Pfad ersetzen
launchctl load ~/Library/LaunchAgents/com.user.syspulse.plist
```

## Windows: Daemon (Scheduled Task, ohne Admin)

Per-User-Task (Start bei Anmeldung, kein Admin-Account/Service nötig):

```powershell
.\contrib\syspulse-service-windows.ps1 install    # Binary kopieren, detect falls nötig, Task registrieren + starten
.\contrib\syspulse-service-windows.ps1 start
.\contrib\syspulse-service-windows.ps1 stop
.\contrib\syspulse-service-windows.ps1 restart
.\contrib\syspulse-service-windows.ps1 status
.\contrib\syspulse-service-windows.ps1 uninstall  # Task entfernen (Binary/Config/DB bleiben)
```

Der Task `syspulse` läuft als aktueller User (LogonType Interactive,
kein hinterlegtes Passwort), startet bei Fehlern bis zu 3× neu.
Mit `-DryRun` werden die Task-Kommandos nur angezeigt.

## Client-Sync alle 5 Minuten

Skript + Timer (Linux):
```bash
cp contrib/syspulse-sync.sh ~/.local/bin/
chmod +x ~/.local/bin/syspulse-sync.sh
cp contrib/syspulse-sync.service contrib/syspulse-sync.timer ~/.config/systemd/user/
# SYSPULSE_SERVER in syspulse-sync.service auf den Zielserver setzen
systemctl --user daemon-reload
systemctl --user enable --now syspulse-sync.timer
```

Alternativ Cron (alle 5 Min):
```cron
*/5 * * * * SYSPULSE_SERVER=user@server1 ~/.local/bin/syspulse-sync.sh
```

Das Skript holt `syspulse export --since <cursor>` per SSH, hängt neue
Punkte an `~/.local/state/syspulse/history.jsonl` (JSON Lines) und
aktualisiert `~/.local/state/syspulse/server.cursor` atomar.
