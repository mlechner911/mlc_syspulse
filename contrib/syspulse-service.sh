#!/usr/bin/env bash
# Einfache Einrichtung des syspulse-Daemons als lokaler User-Service
# (systemd --user, keine Root-Rechte).
#
# Usage:
#   ./contrib/syspulse-service.sh install    Binary + Unit installieren, Dienst starten
#   ./contrib/syspulse-service.sh start      Dienst starten
#   ./contrib/syspulse-service.sh stop       Dienst stoppen
#   ./contrib/syspulse-service.sh restart    Dienst neu starten
#   ./contrib/syspulse-service.sh status     Status anzeigen
#   ./contrib/syspulse-service.sh uninstall  Unit entfernen (Binary/Config/DB bleiben)
#
# Env:
#   SYSPULSE_SERVICE_DRY_RUN=1   systemctl-Aufrufe nur anzeigen, nicht ausführen
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(dirname "$SCRIPT_DIR")"
BIN_DIR="${XDG_BIN_HOME:-$HOME/.local/bin}"
BIN_SRC="${SYSPULSE_BINARY:-$REPO_ROOT/target/release/syspulse}"
UNIT_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
UNIT_SRC="$SCRIPT_DIR/syspulse.service"
UNIT_DST="$UNIT_DIR/syspulse.service"
CONFIG_FILE="${XDG_CONFIG_HOME:-$HOME/.config}/syspulse/config.toml"

run() {
    if [ "${SYSPULSE_SERVICE_DRY_RUN:-}" = "1" ]; then
        echo "+ $*"
    else
        "$@"
    fi
}

need_systemd() {
    if ! command -v systemctl >/dev/null 2>&1; then
        echo "fehler: systemctl nicht gefunden (kein systemd?) — auf macOS stattdessen contrib/com.user.syspulse.plist per launchctl laden, siehe contrib/README.md" >&2
        exit 1
    fi
}

cmd_install() {
    need_systemd
    if [ ! -x "$BIN_SRC" ]; then
        echo "Binary fehlt ($BIN_SRC) — baue Release…"
        (cd "$REPO_ROOT" && cargo build --release)
    fi
    mkdir -p "$BIN_DIR" "$UNIT_DIR"
    install -m 0755 "$BIN_SRC" "$BIN_DIR/syspulse"
    install -m 0644 "$UNIT_SRC" "$UNIT_DST"
    echo "installiert: $BIN_DIR/syspulse, $UNIT_DST"

    if [ ! -f "$CONFIG_FILE" ]; then
        echo "keine Config gefunden — führe detect aus…"
        "$BIN_DIR/syspulse" detect >/dev/null
    fi

    run systemctl --user daemon-reload
    run systemctl --user enable --now syspulse
    echo "fertig. Logs: journalctl --user -u syspulse -f"
    cmd_status || true
}

cmd_start()   { need_systemd; run systemctl --user start syspulse; }
cmd_stop()    { need_systemd; run systemctl --user stop syspulse; }
cmd_restart() { need_systemd; run systemctl --user restart syspulse; }
cmd_status() {
    need_systemd
    if [ "${SYSPULSE_SERVICE_DRY_RUN:-}" = "1" ]; then
        echo "+ systemctl --user status syspulse --no-pager"
        return 0
    fi
    systemctl --user status syspulse --no-pager || true
}
cmd_uninstall() {
    need_systemd
    run systemctl --user disable --now syspulse
    rm -f "$UNIT_DST"
    run systemctl --user daemon-reload
    echo "Unit entfernt. Binary ($BIN_DIR/syspulse), Config und Datenbank bleiben erhalten."
}

case "${1:-install}" in
    install)   cmd_install ;;
    start)     cmd_start ;;
    stop)      cmd_stop ;;
    restart)   cmd_restart ;;
    status)    cmd_status ;;
    uninstall) cmd_uninstall ;;
    *)
        echo "usage: $0 {install|start|stop|restart|status|uninstall}" >&2
        exit 2
        ;;
esac
