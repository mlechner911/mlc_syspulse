#!/usr/bin/env bash
# Simple setup of the syspulse daemon as a local user service
# (systemd --user, no root required).
#
# Usage:
#   ./contrib/syspulse-service.sh install    Install binary + unit, start service
#   ./contrib/syspulse-service.sh start      Start service
#   ./contrib/syspulse-service.sh stop       Stop service
#   ./contrib/syspulse-service.sh restart    Restart service
#   ./contrib/syspulse-service.sh status     Show status
#   ./contrib/syspulse-service.sh uninstall  Remove unit (binary/config/DB stay)
#
# Env:
#   SYSPULSE_SERVICE_DRY_RUN=1   Only print systemctl calls, don't run them
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(dirname "$SCRIPT_DIR")"
BIN_DIR="${XDG_BIN_HOME:-$HOME/.local/bin}"
# In a release archive the binary lies next to contrib/, in the repo under target/.
BIN_SRC="$REPO_ROOT/syspulse"
[ -f "$BIN_SRC" ] || BIN_SRC="$REPO_ROOT/target/release/syspulse"
BIN_SRC="${SYSPULSE_BINARY:-$BIN_SRC}"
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

# Without lingering the service ends with the last session of the user and starts
# only at the next login — on a server that is only reached by SSH, it hardly runs.
enable_linger() {
    local user
    user="$(id -un)"
    [ "$(loginctl show-user "$user" --property=Linger --value 2>/dev/null || true)" != "yes" ] || return 0
    if run loginctl enable-linger "$user" 2>/dev/null; then
        echo "lingering enabled: the service also runs while you are not logged in"
    else
        echo "note: the service stops when you log out. To keep it running:" >&2
        echo "  sudo loginctl enable-linger $user" >&2
    fi
}

need_systemd() {
    if ! command -v systemctl >/dev/null 2>&1; then
        echo "error: systemctl not found (no systemd?) — on macOS load contrib/com.user.syspulse.plist via launchctl instead, see contrib/README.md" >&2
        exit 1
    fi
}

cmd_install() {
    need_systemd
    if [ ! -x "$BIN_SRC" ]; then
        echo "binary missing ($BIN_SRC) — building release…"
        (cd "$REPO_ROOT" && cargo build --release)
    fi
    mkdir -p "$BIN_DIR" "$UNIT_DIR"
    install -m 0755 "$BIN_SRC" "$BIN_DIR/syspulse"
    install -m 0644 "$UNIT_SRC" "$UNIT_DST"
    echo "installed: $BIN_DIR/syspulse, $UNIT_DST"

    if [ ! -f "$CONFIG_FILE" ]; then
        echo "no config found — running detect…"
        "$BIN_DIR/syspulse" detect >/dev/null
    fi

    run systemctl --user daemon-reload
    run systemctl --user enable syspulse
    run systemctl --user restart syspulse # also picks up a new binary
    enable_linger
    echo "done. Logs: journalctl --user -u syspulse -f"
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
    echo "Unit removed. Binary ($BIN_DIR/syspulse), config and database are kept."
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
