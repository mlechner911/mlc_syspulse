#!/usr/bin/env bash
# Incremental client sync: fetches new points from the server via SSH and
# appends them locally. Cursor = newest timestamp already received.
#
# Env:
#   SYSPULSE_SERVER    Target, e.g. user@server1 (required, or $1)
#   SYSPULSE_HISTORY   Target file (default: $STATE_DIR/history.jsonl)
#   XDG_STATE_HOME     Default: ~/.local/state
set -euo pipefail

SERVER="${1:-${SYSPULSE_SERVER:?SYSPULSE_SERVER=user@server missing}}"
STATE_DIR="${XDG_STATE_HOME:-$HOME/.local/state}/syspulse"
HISTORY="${SYSPULSE_HISTORY:-$STATE_DIR/history.jsonl}"
CURSOR="$STATE_DIR/server.cursor"
mkdir -p "$STATE_DIR"

LAST_TS=$(cat "$CURSOR" 2>/dev/null || echo 0)
TMP=$(mktemp)
trap 'rm -f "$TMP"' EXIT

# shellcheck disable=SC2029 # the cursor is meant to expand here
ssh "$SERVER" "syspulse export --since $LAST_TS" > "$TMP"

# Append only points with ts > LAST_TS (export is inclusive → avoid duplicates at the edge)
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
