#!/usr/bin/env bash
# Inkrementeller Client-Sync: holt neue Punkte per SSH vom Server und
# schreibt sie lokal fort. Cursor = juengster bereits empfangener Timestamp.
#
# Env:
#   SYSPULSE_SERVER    Ziel, z. B. user@server1 (Pflicht, oder $1)
#   SYSPULSE_HISTORY   Zieldatei (Default: $STATE_DIR/history.jsonl)
#   XDG_STATE_HOME     Default: ~/.local/state
set -euo pipefail

SERVER="${1:-${SYSPULSE_SERVER:?SYSPULSE_SERVER=user@server fehlt}}"
STATE_DIR="${XDG_STATE_HOME:-$HOME/.local/state}/syspulse"
HISTORY="${SYSPULSE_HISTORY:-$STATE_DIR/history.jsonl}"
CURSOR="$STATE_DIR/server.cursor"
mkdir -p "$STATE_DIR"

LAST_TS=$(cat "$CURSOR" 2>/dev/null || echo 0)
TMP=$(mktemp)
trap 'rm -f "$TMP"' EXIT

ssh "$SERVER" "syspulse export --since $LAST_TS" > "$TMP"

# Nur Punkte mit ts > LAST_TS anhängen (Export ist inklusiv → Duplikate am Rand vermeiden)
awk -v last="$LAST_TS" '
  match($0, /"timestamp":[0-9]+/) {
    ts = substr($0, RSTART + 14, RLENGTH - 14) + 0
    if (ts > last) print
  }' "$TMP" >> "$HISTORY"

NEW_TS=$(sed -n 's/.*"timestamp":\([0-9]*\).*/\1/p' "$TMP" | sort -n | tail -1)
if [ -n "$NEW_TS" ] && [ "$NEW_TS" -gt "$LAST_TS" ]; then
  printf '%s' "$NEW_TS" > "$CURSOR.tmp"
  mv "$CURSOR.tmp" "$CURSOR"
fi
