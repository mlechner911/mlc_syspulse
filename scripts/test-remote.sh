#!/usr/bin/env bash
# Runs the test suite natively on another machine over SSH.
#
#   scripts/test-remote.sh unix|windows <ssh-host> [<ssh-host> …]
#
# Copies the working tree (without ignored files) to ~/syspulse-test/src on the
# host, replacing the previous copy, and runs `cargo test` there. The build cache
# stays in ~/syspulse-test/target. Needs Rust, tar and a C toolchain on the host.
set -euo pipefail

kind="${1:?usage: test-remote.sh unix|windows <ssh-host>…}"
shift
[ $# -gt 0 ] || { echo "error: no host given" >&2; exit 2; }
cd "$(dirname "${BASH_SOURCE[0]}")/.."

case "$kind" in
unix)
    # shellcheck disable=SC2016 # expands on the remote host
    prepare='rm -rf "$HOME/syspulse-test/src" && mkdir -p "$HOME/syspulse-test/src" && tar -xf - -C "$HOME/syspulse-test/src"'
    # shellcheck disable=SC2016
    run='cd "$HOME/syspulse-test/src" && PATH="$HOME/.cargo/bin:$PATH" CARGO_TARGET_DIR="$HOME/syspulse-test/target" cargo test --workspace --locked'
    ;;
windows)
    # The default shell of the Windows OpenSSH server is cmd.exe.
    prepare='(if exist syspulse-test\src rmdir /s /q syspulse-test\src) & mkdir syspulse-test\src & tar -xf - -C syspulse-test\src'
    run='cd syspulse-test\src && set "CARGO_TARGET_DIR=%USERPROFILE%\syspulse-test\target" && cargo test --workspace --locked'
    ;;
*)
    echo "error: unknown kind '$kind' (unix or windows)" >&2
    exit 2
    ;;
esac

for host in "$@"; do
    echo "== $kind: $host"
    git ls-files -z --cached --others --exclude-standard |
        while IFS= read -r -d '' f; do [ -e "$f" ] && printf '%s\0' "$f"; done |
        tar -cf - --null -T - |
        ssh -o BatchMode=yes "$host" "$prepare"
    ssh -o BatchMode=yes "$host" "$run"
done
