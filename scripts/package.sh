#!/usr/bin/env bash
# Packs a release binary with licence, documentation and service scripts.
#
#   scripts/package.sh <binary> <platform>     e.g. target/release/syspulse linux-x64
#
# Writes dist/syspulse-<platform>.tar.gz (.zip for Windows). The names carry no
# version, so that releases/latest/download/<name> always works.
set -euo pipefail

binary="${1:?usage: package.sh <binary> <platform>}"
platform="${2:?usage: package.sh <binary> <platform>}"
cd "$(dirname "${BASH_SOURCE[0]}")/.."
[ -f "$binary" ] || { echo "error: $binary not found" >&2; exit 1; }

name="syspulse-$platform"
stage="$(mktemp -d)"
trap 'rm -rf "${stage:?}"' EXIT
mkdir -p dist "$stage/$name"
cp -R contrib LICENSE CHANGELOG.md readme.md setup.md "$stage/$name/"
cp "$binary" "$stage/$name/"

out="$PWD/dist"
case "$platform" in
windows-*)
    rm -f "${out:?}/${name:?}.zip"
    if command -v 7z >/dev/null 2>&1; then
        (cd "$stage" && 7z a -bso0 -tzip "$out/$name.zip" "$name")
    else
        (cd "$stage" && zip -qr "$out/$name.zip" "$name")
    fi
    ;;
*)
    chmod 755 "$stage/$name/syspulse"
    tar -czf "$out/$name.tar.gz" -C "$stage" "$name"
    ;;
esac
ls -l "$out/$name".*
