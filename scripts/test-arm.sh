#!/usr/bin/env bash
# Runs the test suite as static Linux ARM binaries in an Alpine container.
#
#   scripts/test-arm.sh arm64 [<ssh-host>]   on an ARM64 host with Docker
#   scripts/test-arm.sh armv7 [<ssh-host>]   anywhere with Docker, through QEMU
#
# Cross-compiles here (cargo-zigbuild and zig) and streams the test programs into
# the container; without a host, Docker on this machine is used. Needs nothing on
# the host but Docker and leaves nothing there but the image.
set -euo pipefail

arch="${1:?usage: test-arm.sh arm64|armv7 [ssh-host]}"
host="${2:-}"
cd "$(dirname "${BASH_SOURCE[0]}")/.."
image=alpine:3.22

case "$arch" in
arm64) target=aarch64-unknown-linux-musl run="" prepare="" ;;
armv7) target=armv7-unknown-linux-musleabihf run="qemu-arm " prepare="apk add -q qemu-arm" ;;
*)
    echo "error: unknown architecture '$arch' (arm64 or armv7)" >&2
    exit 2
    ;;
esac

# One target folder per architecture, so that both can be built at the same time.
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}/arm-test-$arch"
cargo zigbuild --tests --workspace --locked --target "$target"
stage="$(mktemp -d)"
trap 'rm -rf "${stage:?}"' EXIT

# The tests start the program under the path it was built at.
bin="$CARGO_TARGET_DIR/$target/debug/syspulse"
mkdir -p "$stage$(dirname "$bin")" "$stage/tests"
cp "$bin" "$stage$bin.real"
printf '#!/bin/sh\nexec %s%s.real "$@"\n' "$run" "$bin" >"$stage$bin"
chmod +x "$stage$bin"
# By profile, not by path: where Cargo puts the test programs depends on its version.
cargo zigbuild --tests --workspace --locked --target "$target" --message-format json 2>/dev/null |
    sed -n '/"profile":{[^}]*"test":true}/s/.*"executable":"\([^"]*\)".*/\1/p' | sort -u |
    while IFS= read -r test; do cp "$test" "$stage/tests/"; done
[ -n "$(ls "$stage/tests")" ] || { echo "error: no test programs built" >&2; exit 1; }

# Host network: the virtual interface of a container is none that syspulse reports.
container="docker run --rm -i --network host $image sh -c 'tar -xf - -C / && sh /run-tests'"
cat >"$stage/run-tests" <<EOF
set -e
$prepare
uname -m
rc=0
for test in /tests/*; do $run\$test || rc=1; done
exit \$rc
EOF
if [ -n "$host" ]; then
    # Non-interactive shells on a Mac do not know Homebrew.
    tar -cf - -C "$stage" . |
        ssh -o BatchMode=yes "$host" "PATH=\"\$PATH:/opt/homebrew/bin:/usr/local/bin\" $container"
else
    tar -cf - -C "$stage" . | sh -c "$container"
fi
