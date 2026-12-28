#!/usr/bin/env bash
# syspulse as a local user service on macOS (launchd, no root).
#
# Usage:
#   ./contrib/syspulse-service-macos.sh install    Install binary + plist, load/start service
#   ./contrib/syspulse-service-macos.sh start      Start service (or load it if not loaded)
#   ./contrib/syspulse-service-macos.sh stop       Stop/unload service
#   ./contrib/syspulse-service-macos.sh restart    Restart service
#   ./contrib/syspulse-service-macos.sh status     Show status
#   ./contrib/syspulse-service-macos.sh uninstall  Remove plist (binary/config/DB stay)
#
# Env:
#   SYSPULSE_SERVICE_DRY_RUN=1   Only print launchctl/cargo calls, don't run them
#   SYSPULSE_PLATFORM=Darwin     Override platform check (for tests)
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(dirname "$SCRIPT_DIR")"
LABEL="com.user.syspulse"
BIN_DIR="$HOME/.local/bin"
# In a release archive the binary lies next to contrib/, in the repo under target/.
BIN_SRC="$REPO_ROOT/syspulse"
[ -f "$BIN_SRC" ] || BIN_SRC="$REPO_ROOT/target/release/syspulse"
BIN_SRC="${SYSPULSE_BINARY:-$BIN_SRC}"
PLIST_DIR="$HOME/Library/LaunchAgents"
PLIST_DST="$PLIST_DIR/$LABEL.plist"
LOG_DIR="$HOME/Library/Logs"
# Same location as the binary uses (directories crate; ignores XDG on macOS)
CONFIG_FILE="$HOME/Library/Application Support/syspulse/config.toml"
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
        echo "error: this script is for macOS (launchd). On Linux: contrib/syspulse-service.sh, on Windows: contrib/syspulse-service-windows.ps1" >&2
        exit 1
    fi
    if ! command -v launchctl >/dev/null 2>&1; then
        echo "error: launchctl not found" >&2
        exit 1
    fi
}

is_loaded() {
    [ "${SYSPULSE_SERVICE_DRY_RUN:-}" = "1" ] && return 1
    launchctl print "$DOMAIN/$LABEL" >/dev/null 2>&1
}

load_service() {
    # bootstrap fails if already loaded -> unload first
    if is_loaded; then
        run launchctl bootout "$DOMAIN/$LABEL"
    fi
    run launchctl bootstrap "$DOMAIN" "$PLIST_DST"
    run launchctl enable "$DOMAIN/$LABEL"
}

cmd_install() {
    need_macos
    if [ ! -x "$BIN_SRC" ]; then
        echo "binary missing ($BIN_SRC) — building release…"
        run cargo build --release --manifest-path "$REPO_ROOT/Cargo.toml"
        # dry-run built nothing; use test binary for the file copy if present
        [ -x "$BIN_SRC" ] || BIN_SRC="$(command -v syspulse || true)"
    fi
    mkdir -p "$BIN_DIR" "$PLIST_DIR" "$LOG_DIR"
    install -m 0755 "$BIN_SRC" "$BIN_DIR/syspulse"

    # Fill template with real paths
    sed -e "s|/PATH/TO/syspulse|$BIN_DIR/syspulse|g" \
        -e "s|/tmp/syspulse.out.log|$LOG_DIR/syspulse.out.log|g" \
        -e "s|/tmp/syspulse.err.log|$LOG_DIR/syspulse.err.log|g" \
        "$SCRIPT_DIR/com.user.syspulse.plist" > "$PLIST_DST"
    echo "installed: $BIN_DIR/syspulse, $PLIST_DST"

    if [ ! -f "$CONFIG_FILE" ]; then
        echo "no config found — running detect…"
        "$BIN_DIR/syspulse" detect >/dev/null
    fi

    load_service
    echo "done. Logs: $LOG_DIR/syspulse.err.log"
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
    # bootout stops and unloads; tolerate it not being loaded at all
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
    launchctl print "$DOMAIN/$LABEL" 2>&1 | head -40 || echo "not loaded"
}

cmd_uninstall() {
    need_macos
    run launchctl bootout "$DOMAIN/$LABEL"
    rm -f "$PLIST_DST"
    echo "plist removed. Binary ($BIN_DIR/syspulse), config and database are kept."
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
