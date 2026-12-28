#!/bin/sh
# Installs syspulse for the current user on Linux or macOS, without root.
#
#   curl -fsSL https://github.com/mlechner911/mlc_syspulse/releases/latest/download/install.sh | sh
#   wget -qO- https://github.com/mlechner911/mlc_syspulse/releases/latest/download/install.sh | sh
#
# To also set up the daemon as a user service:  … | sh -s -- --service
#
# Env:
#   SYSPULSE_VERSION       e.g. 0.2.0 (default: latest release)
#   SYSPULSE_INSTALL_DIR   default: ~/.local/bin (always used with --service)
#   SYSPULSE_BASE_URL      download from somewhere else
set -eu

REPO_URL="https://github.com/mlechner911/mlc_syspulse"

fail() {
    echo "error: $*" >&2
    exit 1
}

have() {
    command -v "$1" >/dev/null 2>&1
}

platform() {
    os="$(uname -s)"
    arch="$(uname -m)"
    # A shell running under Rosetta reports x86_64 on Apple silicon.
    if [ "$os" = Darwin ] && [ "$(sysctl -n hw.optional.arm64 2>/dev/null || true)" = 1 ]; then
        arch=arm64
    fi
    case "$os-$arch" in
    Linux-x86_64 | Linux-amd64) echo linux-x64 ;;
    Linux-aarch64 | Linux-arm64) echo linux-arm64 ;;
    Linux-armv7* | Linux-armv8l) echo linux-armv7 ;;
    Darwin-arm64) echo macos-arm64 ;;
    Darwin-x86_64) echo macos-x64 ;;
    *) fail "no binary for $os $arch — build from source, see $REPO_URL" ;;
    esac
}

download() {
    if have curl; then
        curl -fsSL -o "$2" "$1" || fail "download failed: $1"
    elif have wget; then
        wget -q -O "$2" "$1" || fail "download failed: $1"
    else
        fail "curl or wget is needed"
    fi
}

checksum() {
    if have sha256sum; then
        sha256sum "$1" | cut -d ' ' -f 1
    elif have shasum; then
        shasum -a 256 "$1" | cut -d ' ' -f 1
    else
        fail "sha256sum or shasum is needed to verify the download"
    fi
}

# Everything runs from here, so a download that breaks off does nothing.
main() {
    service=0
    for arg in "$@"; do
        case "$arg" in
        --service) service=1 ;;
        *) fail "unknown option '$arg' (only --service)" ;;
        esac
    done

    platform="$(platform)"
    name="syspulse-$platform"
    if [ -n "${SYSPULSE_BASE_URL:-}" ]; then
        base="$SYSPULSE_BASE_URL"
    elif [ -n "${SYSPULSE_VERSION:-}" ]; then
        base="$REPO_URL/releases/download/v${SYSPULSE_VERSION#v}"
    else
        base="$REPO_URL/releases/latest/download"
    fi

    # Unpack where the binary will live: programs in /tmp may be forbidden (noexec).
    dir="${SYSPULSE_INSTALL_DIR:-$HOME/.local/bin}"
    mkdir -p "$dir"
    tmp="$(mktemp -d "$dir/.syspulse-install.XXXXXX")"
    trap 'rm -rf "${tmp:?}"' EXIT
    echo "downloading $name …"
    download "$base/$name.tar.gz" "$tmp/$name.tar.gz"
    download "$base/SHA256SUMS" "$tmp/SHA256SUMS"
    expected="$(awk -v f="$name.tar.gz" '$2 == f || $2 == "*" f { print $1 }' "$tmp/SHA256SUMS")"
    [ -n "$expected" ] || fail "no checksum for $name.tar.gz"
    actual="$(checksum "$tmp/$name.tar.gz")"
    [ "$actual" = "$expected" ] || fail "checksum of $name.tar.gz does not match"
    tar -xzf "$tmp/$name.tar.gz" -C "$tmp"
    "$tmp/$name/syspulse" --version >/dev/null || fail "the binary does not run on this machine"

    if [ "$service" = 1 ]; then
        have bash || fail "the service script needs bash"
        script=syspulse-service.sh
        [ "$(uname -s)" != Darwin ] || script=syspulse-service-macos.sh
        bash "$tmp/$name/contrib/$script" install
        return
    fi

    updated=0
    [ ! -e "$dir/syspulse" ] || updated=1
    # Rename instead of overwriting: a running daemon keeps its old file.
    cp "$tmp/$name/syspulse" "$dir/.syspulse.new"
    chmod 755 "$dir/.syspulse.new"
    mv -f "$dir/.syspulse.new" "$dir/syspulse"
    echo "installed: $dir/syspulse ($("$dir/syspulse" --version))"
    [ "$updated" = 0 ] || echo "If the daemon is running, restart it now."
    case ":$PATH:" in
    *":$dir:"*) ;;
    *) echo "note: $dir is not in your PATH" ;;
    esac
    echo "Try: $dir/syspulse now --pretty"
}

main "$@"
