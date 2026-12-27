#!/usr/bin/env bash
# syspulse als lokaler User-Service unter macOS (launchd, kein Root).
#
# Usage:
#   ./contrib/syspulse-service-macos.sh install    Binary + plist installieren, Dienst laden/starten
#   ./contrib/syspulse-service-macos.sh start      Dienst starten (oder laden, falls nicht geladen)
#   ./contrib/syspulse-service-macos.sh stop       Dienst stoppen/entladen
#   ./contrib/syspulse-service-macos.sh restart    Dienst neu starten
#   ./contrib/syspulse-service-macos.sh status     Status anzeigen
#   ./contrib/syspulse-service-macos.sh uninstall  plist entfernen (Binary/Config/DB bleiben)
#
# Env:
#   SYSPULSE_SERVICE_DRY_RUN=1   launchctl/cargo nur anzeigen, nicht ausführen
#   SYSPULSE_PLATFORM=Darwin     Plattform-Check überschreiben (für Tests)
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(dirname "$SCRIPT_DIR")"
LABEL="com.user.syspulse"
BIN_DIR="$HOME/.local/bin"
BIN_SRC="${SYSPULSE_BINARY:-$REPO_ROOT/target/release/syspulse}"
PLIST_DIR="$HOME/Library/LaunchAgents"
PLIST_DST="$PLIST_DIR/$LABEL.plist"
LOG_DIR="$HOME/Library/Logs"
CONFIG_FILE="${XDG_CONFIG_HOME:-$HOME/.config}/syspulse/config.toml"
DOMAIN="gui/$(id -u)"

run() {
    if [ "${SYSPULSE_SERVICE_DRY_RUN:-}" = "1" ]; then
        echo "+ $*"
    else
        "$@"
    fi
}

need_macos() {
    if [ "${SYSPULSE_PLATFORM:-$(uname -s)}" != "Darwin" ]; then
        echo "fehler: dieses Skript ist für macOS (launchd). Auf Linux: contrib/syspulse-service.sh, auf Windows: contrib/syspulse-service-windows.ps1" >&2
        exit 1
    fi
    if ! command -v launchctl >/dev/null 2>&1; then
        echo "fehler: launchctl nicht gefunden" >&2
        exit 1
    fi
}

is_loaded() {
    [ "${SYSPULSE_SERVICE_DRY_RUN:-}" = "1" ] && return 1
    launchctl print "$DOMAIN/$LABEL" >/dev/null 2>&1
}

load_service() {
    # bootstrap schlägt fehl, wenn schon geladen -> vorher entladen
    if is_loaded; then
        run launchctl bootout "$DOMAIN/$LABEL"
    fi
    run launchctl bootstrap "$DOMAIN" "$PLIST_DST"
    run launchctl enable "$DOMAIN/$LABEL"
}

cmd_install() {
    need_macos
    if [ ! -x "$BIN_SRC" ]; then
        echo "Binary fehlt ($BIN_SRC) — baue Release…"
        run cargo build --release --manifest-path "$REPO_ROOT/Cargo.toml"
        # im Dry-Run wurde nichts gebaut; für die Dateikopie Test-Binary nutzen, falls vorhanden
        [ -x "$BIN_SRC" ] || BIN_SRC="$(command -v syspulse || true)"
    fi
    mkdir -p "$BIN_DIR" "$PLIST_DIR" "$LOG_DIR"
    install -m 0755 "$BIN_SRC" "$BIN_DIR/syspulse"

    # Template mit echten Pfaden befüllen
    sed -e "s|/PFAD/ZU/syspulse|$BIN_DIR/syspulse|g" \
        -e "s|/tmp/syspulse.out.log|$LOG_DIR/syspulse.out.log|g" \
        -e "s|/tmp/syspulse.err.log|$LOG_DIR/syspulse.err.log|g" \
        "$SCRIPT_DIR/com.user.syspulse.plist" > "$PLIST_DST"
    echo "installiert: $BIN_DIR/syspulse, $PLIST_DST"

    if [ ! -f "$CONFIG_FILE" ]; then
        echo "keine Config gefunden — führe detect aus…"
        "$BIN_DIR/syspulse" detect >/dev/null
    fi

    load_service
    echo "fertig. Logs: $LOG_DIR/syspulse.err.log"
    cmd_status || true
}

cmd_start() {
    need_macos
    if is_loaded; then
        run launchctl kickstart -k "$DOMAIN/$LABEL"
    else
        load_service
    fi
}

cmd_stop() {
    need_macos
    # bootout stoppt und entlädt; Toleranz, wenn gar nicht geladen
    run launchctl bootout "$DOMAIN/$LABEL"
}

cmd_restart() {
    need_macos
    if is_loaded; then
        run launchctl kickstart -k "$DOMAIN/$LABEL"
    else
        load_service
    fi
}

cmd_status() {
    need_macos
    if [ "${SYSPULSE_SERVICE_DRY_RUN:-}" = "1" ]; then
        echo "+ launchctl print $DOMAIN/$LABEL"
        return 0
    fi
    launchctl print "$DOMAIN/$LABEL" 2>&1 | head -40 || echo "nicht geladen"
}

cmd_uninstall() {
    need_macos
    run launchctl bootout "$DOMAIN/$LABEL"
    rm -f "$PLIST_DST"
    echo "plist entfernt. Binary ($BIN_DIR/syspulse), Config und Datenbank bleiben erhalten."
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
