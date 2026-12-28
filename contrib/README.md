# Service integration

Templates for the user daemon and the client sync. The binary is assumed to
live at `~/.local/bin/syspulse` — adjust paths in the templates if needed.

## Easiest way (Linux, user service only)

```bash
./contrib/syspulse-service.sh install     # copy binary + unit, run detect (if needed), start service
./contrib/syspulse-service.sh start       # start
./contrib/syspulse-service.sh stop        # stop
./contrib/syspulse-service.sh restart     # restart
./contrib/syspulse-service.sh status      # status
./contrib/syspulse-service.sh uninstall   # remove unit (binary/config/DB stay)
```

The script builds the release binary itself if missing (`cargo build --release`),
installs to `~/.local/bin/syspulse` and `~/.config/systemd/user/syspulse.service`
and enables the service via `systemctl --user`. Logs:
`journalctl --user -u syspulse -f`. With `SYSPULSE_SERVICE_DRY_RUN=1` the
systemctl calls are only printed.

A user service normally ends when you log out and starts at the next login. On a
server that is not enough, so the script turns on lingering (`loginctl
enable-linger`) and the daemon runs from boot on. If that is not allowed, it prints
the command to run with `sudo`. To undo it: `loginctl disable-linger`.

## Linux: daemon (systemd --user, manual)

```bash
mkdir -p ~/.config/systemd/user ~/.local/bin
cp contrib/syspulse.service ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now syspulse
loginctl enable-linger             # keep it running after logout (may need sudo)
journalctl --user -u syspulse -f   # logs
```

Run `syspulse detect` once beforehand so `config.toml` exists
(without a config the daemon uses live detection).

## macOS: daemon (launchd)

Easy way (analogous to the Linux script):

```bash
./contrib/syspulse-service-macos.sh install    # install binary + filled plist, load service
./contrib/syspulse-service-macos.sh start      # start (loads it if needed)
./contrib/syspulse-service-macos.sh stop       # stop/unload
./contrib/syspulse-service-macos.sh restart    # restart
./contrib/syspulse-service-macos.sh status     # status
./contrib/syspulse-service-macos.sh uninstall  # remove plist (binary/config/DB stay)
```

Logs land in `~/Library/Logs/syspulse.{out,err}.log`. With
`SYSPULSE_SERVICE_DRY_RUN=1` the `launchctl` calls are only printed.

Manual works too:

```bash
mkdir -p ~/Library/LaunchAgents ~/.local/bin
cp contrib/com.user.syspulse.plist ~/Library/LaunchAgents/
# in the plist replace /PATH/TO/syspulse with the real binary path
launchctl load ~/Library/LaunchAgents/com.user.syspulse.plist
```

## Windows: daemon (Scheduled Task, no admin)

Per-user task (starts at logon, no admin account/service needed):

```powershell
.\contrib\syspulse-service-windows.ps1 install    # copy binary, run detect if needed, register + start task
.\contrib\syspulse-service-windows.ps1 start
.\contrib\syspulse-service-windows.ps1 stop       # save buffered data, then stop
.\contrib\syspulse-service-windows.ps1 restart
.\contrib\syspulse-service-windows.ps1 status
.\contrib\syspulse-service-windows.ps1 uninstall  # remove task (binary/config/DB stay)
```

The `syspulse` task runs as the current user (LogonType Interactive,
no stored password) and restarts up to 3× on errors.
With `-DryRun` the task commands are only printed.

## Client sync every 5 minutes

Script + timer (Linux):
```bash
cp contrib/syspulse-sync.sh ~/.local/bin/
chmod +x ~/.local/bin/syspulse-sync.sh
cp contrib/syspulse-sync.service contrib/syspulse-sync.timer ~/.config/systemd/user/
# set SYSPULSE_SERVER in syspulse-sync.service to the target server
systemctl --user daemon-reload
systemctl --user enable --now syspulse-sync.timer
```

Alternatively cron (every 5 min):
```cron
*/5 * * * * SYSPULSE_SERVER=user@server1 ~/.local/bin/syspulse-sync.sh
```

The script fetches `syspulse export --since <cursor>` via SSH, appends new
points to `~/.local/state/syspulse/history.jsonl` (JSON Lines) and
updates `~/.local/state/syspulse/server.cursor` atomically.