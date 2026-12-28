#!/usr/bin/env bash
# Tests installer and service on Linux in a container with systemd and SSH:
# install as a normal user, log out, reboot; the daemon must keep running and
# must not lose a measurement.
#
#   scripts/test-service.sh [<image>]      default: debian:13; also e.g. ubuntu:24.04
#
# Needs Docker and dist/syspulse-linux-x64.tar.gz (task package:linux). The container
# runs without Docker's AppArmor profile and with SYS_ADMIN, because systemd mounts
# file systems; it and its image are removed at the end.
set -euo pipefail

base="${1:-debian:13}"
cd "$(dirname "${BASH_SOURCE[0]}")/.."
[ -f dist/syspulse-linux-x64.tar.gz ] || { echo "error: run 'task package:linux' first" >&2; exit 1; }

work="$(mktemp -d)"
name="syspulse-service-test-$$"
cleanup() {
    docker rm -f "$name" >/dev/null 2>&1 || true
    docker rmi "$name" >/dev/null 2>&1 || true
    rm -rf "${work:?}"
}
trap cleanup EXIT

mkdir "$work/assets"
cp dist/syspulse-linux-x64.tar.gz install.sh "$work/assets/"
(cd "$work/assets" && sha256sum syspulse-* >SHA256SUMS)
ssh-keygen -q -t ed25519 -N '' -f "$work/key"
cat >"$work/Dockerfile" <<DOCKER
FROM $base
RUN apt-get update -q && apt-get install -qy --no-install-recommends systemd systemd-sysv \
    dbus-user-session libpam-systemd polkitd openssh-server curl procps && useradd -m -s /bin/bash tester
COPY --chown=tester key.pub /home/tester/.ssh/authorized_keys
COPY assets /assets
CMD ["/sbin/init"]
DOCKER
docker build -q -t "$name" "$work" >/dev/null
# /tmp is mounted noexec by --tmpfs, as on hardened servers.
docker run -d --name "$name" --cgroupns private --security-opt writable-cgroups=true \
    --security-opt apparmor=unconfined --cap-add SYS_ADMIN -e container=docker \
    --tmpfs /run --tmpfs /run/lock --tmpfs /tmp -p 127.0.0.1::22 "$name" >/dev/null

as_user() {
    local port
    port="$(docker port "$name" 22 | cut -d: -f2)"
    ssh -i "$work/key" -p "$port" -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null \
        -o LogLevel=ERROR -o BatchMode=yes tester@127.0.0.1 "$@"
}
wait_for_ssh() {
    for _ in $(seq 30); do
        if as_user true 2>/dev/null; then return; fi
        sleep 1
    done
    echo "error: the container does not answer" >&2
    exit 1
}
must_run() {
    docker exec "$name" pgrep -u tester -x syspulse >/dev/null || { echo "FAILED: no daemon $1" >&2; exit 1; }
    echo "ok: daemon runs $1"
}
# shellcheck disable=SC2088 # expands in the container
points() { as_user '~/.local/bin/syspulse export --metric cpu_usage' | wc -l; }

wait_for_ssh
as_user 'SYSPULSE_BASE_URL=file:///assets sh /assets/install.sh --service' >"$work/log" 2>&1 || { cat "$work/log"; exit 1; }
as_user 'sed -i "s/^cpu_secs = .*/cpu_secs = 1/" ~/.config/syspulse/config.toml && systemctl --user restart syspulse'
sleep 2 # export fails while the daemon is still opening the database
before="$(points)"
sleep 15 # logind ends the user's services 10 s after the last logout
must_run "after logout"

docker kill -s RTMIN+3 "$name" >/dev/null # what systemd takes as a shutdown
timeout 60 docker wait "$name" >/dev/null
docker start "$name" >/dev/null
sleep 5
must_run "after a reboot, before any login"
wait_for_ssh
after="$(points)"
[ "$after" -ge $((before + 10)) ] || { echo "FAILED: points lost at shutdown ($before → $after)" >&2; exit 1; }
echo "ok: measurements survive the shutdown ($before → $after points)"
