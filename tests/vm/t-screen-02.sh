#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Guest commands are single-quoted on purpose: they expand in the VM.
# shellcheck disable=SC2016
# T-SCREEN-02: Photos and Terminal never take the screen down (field report
# 0.2.86: on a laptop, pressing Photos a second time, or Terminal, ended the
# graphical screen; after four restarts the text screen took over for good;
# docs/research/screen-webview-crash.md). CI only (installed group).
# 1. Install from the stick on a system disk with one data disk.
# 2. First start with a TPM: password, the encrypted pool; the photo service
#    comes up. The screen (alp-screen under cage, its real unit) is given a
#    test-only drop-in so it takes presses from a file (the image never has
#    it), then signs in with the password, as a person would.
# 3. Photos three times (Home in between), then Terminal three times. Each
#    time: one web window process (alp-screen --web ...) talking to the
#    gallery (8412) or the terminal (8413); the main screen keeps the same
#    process, never restarts, alpd answers, the unit's memory stays under
#    its ceiling (MemoryMax set, no out-of-memory kill). After Home: no web
#    window left.
# 4. The screen is made to give up (killed six times in a row): the text
#    screen takes tty1 and offers "type s and press Enter". The host types
#    s and Enter on the VM's keyboard; the graphical screen comes back.
# Runs only with ALP_ALLOW_IMMICH=1 (the photo service needs 4 GB).
#
# Usage: tests/vm/t-screen-02.sh <disk-image>
set -euo pipefail
here=$(dirname "$(realpath "$0")")
# shellcheck disable=SC1091,SC2153
. "$here/../lib/qa.sh"
image=${1:?usage: t-screen-02.sh <disk-image>}
[[ -f $image ]] || { echo "FAIL: image not found: $image" >&2; exit 2; }
if [[ ${ALP_ALLOW_IMMICH:-0} != 1 ]]; then
    echo "SKIP: T-SCREEN-02 runs only with ALP_ALLOW_IMMICH=1 (CI sets it; it needs a 4 GB VM)"
    exit 0
fi
qa_image_has "$image" 'podman' || qa_skip "T-SCREEN-02: no podman/Immich in the image manifest yet"
qa_image_has "$image" 'libwebkitgtk-6\.0-[0-9]+' || qa_skip "T-SCREEN-02: no WebKitGTK in the image (not the installed version)"
command -v socat >/dev/null || { echo "FAIL: socat is not installed (needed to type on the VM's keyboard)" >&2; exit 2; }

work=$(mktemp -d -p "$(dirname "$(realpath "$image")")" t-screen-02.XXXXXX)
trap 'rm -rf "$work"' EXIT
target="$work/target.raw" data="$work/data.raw"
truncate -s 40G "$target"
truncate -s 40G "$data"
pw=alpha-test-password-2
origin=http://127.0.0.1:8411
dat="-drive if=none,id=dat,format=raw,file=$data -device virtio-blk-pci,drive=dat,serial=ALPDATA02"

# 1. Install (as T-IMMICH-03).
args="-drive if=none,id=tgt,format=raw,file=$target -device virtio-blk-pci,drive=tgt,serial=ALPTARGET01 $dat"
probe="-/usr/bin/sh -c \"n() { basename \$(readlink -f /dev/disk/by-id/virtio-\$1); }; t=\$(n ALPTARGET01); a=\$(n ALPDATA02); tok=\$(/usr/bin/alp-installer plan --system \$t --data \$a | grep -o confirm_token.:.[0-9a-f]* | cut -c17-); /usr/bin/alp-installer install --system \$t --data \$a --confirm-erase \$t,\$a --confirm-token \$tok\""
st=0
out=$(ALP_OVERLAY='' ALP_OVERLAY_SIZE='' ALP_TPM='' ALP_RAM=2G ALP_PROBE="$probe" ALP_PROBE_DELAY=10 ALP_QEMU_ARGS="$args" "$here/run-vm.sh" "$image" 900) || st=$?
if (( st != 0 )) || ! grep -q '^RESULT ok' <<<"$out"; then echo "$out"; echo "FAIL: T-SCREEN-02 (install)" >&2; exit 1; fi
echo "ok:   installed on the system disk"

# 3. and 4. (guest side), run by the probe as root.
read -r -d '' agent <<'AGENT' || true
pw=$1
say() { echo "SCR2 $*"; }
cg=/sys/fs/cgroup/system.slice/alp-screen.service
press() { echo "$1" >/run/alp-kiosk/press; sleep "$2"; }
webs() { pgrep -fc "alp-screen --web $1" || true; }
conns() { ss -Htn state established "( dport = :$1 )" 2>/dev/null | wc -l; }
api() { curl -s -o /dev/null -w '%{http_code}' -m 10 http://127.0.0.1:8411/api/v1/live/state; }
facts() {
    echo "active=$(systemctl is-active alp-screen.service) pid=$(systemctl show -p MainPID --value alp-screen.service)" \
        "restarts=$(systemctl show -p NRestarts --value alp-screen.service) api=$(api)" \
        "mem=$(cat $cg/memory.current 2>/dev/null) max=$(cat $cg/memory.max 2>/dev/null)" \
        "oom=$(awk '$1 == "oom_kill" {print $2}' $cg/memory.events 2>/dev/null)"
}
# The photo service is ready (up to 20 minutes on a small VM).
ready=no
for _ in $(seq 240); do
    curl -s -m 10 -H "Cookie: $(cat /run/qa-cookie)" http://127.0.0.1:8411/api/v1/live/state | grep -q '"gallery_url":"http' && { ready=yes; break; }
    sleep 5
done
say "GALLERY-READY $ready"
# Test only: the screen takes presses from a file (main.rs test_press).
mkdir -p /run/systemd/system/alp-screen.service.d
printf '[Service]\nEnvironment=ALP_SCREEN_TEST_PRESS=/run/alp-kiosk/press\n' >/run/systemd/system/alp-screen.service.d/50-t-screen-02.conf
systemctl daemon-reload
systemctl restart alp-screen.service
sleep 20
say "START $(facts)"
press "signin $pw" 15
for i in 1 2 3; do
    press photos 30
    say "PHOTOS $i windows=$(webs gallery) gallery-conns=$(conns 8412) $(facts)"
    press home 8
    say "PHOTOS-HOME $i windows=$(webs '') $(facts)"
done
for i in 1 2 3; do
    press "terminal $pw" 25
    say "TERM $i windows=$(webs terminal) term-conns=$(conns 8413) $(facts)"
    press home 8
    say "TERM-HOME $i windows=$(webs '') $(facts)"
done
journalctl -b -u alp-screen.service -o cat --no-pager | grep -E 'alp-screen|web process|stopped' | tail -n 20 | sed 's/^/SCR2 LOG /'
say "STOPPED-BY-ITSELF $(journalctl -b -u alp-screen.service -o cat --no-pager | grep -c 'stopped by itself')"
# 4. The screen gives up: the text screen takes over and offers it back.
rm -f /run/systemd/system/alp-screen.service.d/50-t-screen-02.conf
systemctl daemon-reload
for _ in 1 2 3 4 5 6; do systemctl kill -s KILL alp-screen.service; sleep 5; done
sleep 10
say "GAVE-UP screen=$(systemctl is-active alp-screen.service) text=$(systemctl is-active alp-live-screen.service)"
grep -q 'type s and press Enter' /dev/vcs1 && say "HINT yes" || say "HINT no"
# The host types "s" and Enter next; say when the screen is back.
cat >/run/t-screen-02-back.sh <<'BACK'
for _ in $(seq 120); do
    if [ "$(systemctl is-active alp-screen.service)" = active ] && [ "$(systemctl is-active alp-live-screen.service)" != active ]; then
        sleep 10
        echo "SCR2 BACK screen=$(systemctl is-active alp-screen.service) text=$(systemctl is-active alp-live-screen.service)" >/dev/console
        exit 0
    fi
    sleep 1
done
echo "SCR2 BACK screen=$(systemctl is-active alp-screen.service) text=$(systemctl is-active alp-live-screen.service)" >/dev/console
BACK
systemd-run --unit=t-screen-02-back /bin/sh /run/t-screen-02-back.sh >/dev/null
AGENT
agent_b64=$(base64 -w0 <<<"$agent")

# Host side, after the probe: type "s" and Enter on tty1, wait for BACK.
# shellcheck disable=SC2153,SC2329
hook() {
    printf 'sendkey s\n' | socat - "UNIX-CONNECT:$ALP_MONITOR_SOCK" >/dev/null
    sleep 1
    printf 'sendkey ret\n' | socat - "UNIX-CONNECT:$ALP_MONITOR_SOCK" >/dev/null
    local i
    for ((i = 0; i < 180; i++)); do
        grep -a 'SCR2 BACK' "$ALP_SERIAL_LOG" 2>/dev/null | tail -n 1 | tr -d '\r' | grep . && return 0
        sleep 1
    done
    echo "SCR2 BACK none"
}
export -f hook

# 2. First start: password, pool, the photo service; then the agent.
export ALP_OVERLAY="$work/installed.qcow2" ALP_OVERLAY_SIZE=40G ALP_TPM=1 ALP_TPM_STATE="$work/tpm"
probe="$(QA_HTTP_TIMEOUT=90 qa_http_probe SETUP POST /api/v1/live/password/setup "$origin" "{\"password\":\"$pw\"}")
$(QA_HTTP_TIMEOUT=30 qa_http_probe POOL POST /api/v1/live/archive/create-pool "$origin" '')
-/bin/bash -c \"echo $agent_b64 | base64 -d > /run/t-screen-02.sh; bash /run/t-screen-02.sh $pw\""
status=0
out=$(ALP_RAM=${ALP_IMMICH_RAM:-4G} ALP_PROBE="$probe" ALP_PROBE_DELAY=20 ALP_QEMU_ARGS="$dat" \
    ALP_HOST_HOOK=hook "$here/run-vm.sh" "$target" 2700 2>&1) || status=$?
grep -E '^SCR2 |^(ok|FAIL):|TIMING:' <<<"$out" | tr -d '\r' || true

fail=0
expect() {
    if grep -qE -- "$2" <<<"$out"; then echo "ok:   $1"; else echo "FAIL: $1" >&2; fail=1; fi
}
expect "the photo service is ready" '^SCR2 GALLERY-READY yes'
start=$(grep -m1 '^SCR2 START ' <<<"$out" | tr -d '\r' || true)
pid=$(grep -o 'pid=[0-9]*' <<<"$start" | head -1 | cut -d= -f2)
expect "the screen runs with the test drop-in" '^SCR2 START active=active pid=[1-9]'
for i in 1 2 3; do
    expect "Photos $i: one gallery window, talking to the gallery" "^SCR2 PHOTOS $i windows=1 gallery-conns=[1-9]"
    expect "Photos $i: the main screen is the same process (pid $pid), never restarted, alpd answers" \
        "^SCR2 PHOTOS $i .*active=active pid=$pid restarts=0 api=200"
    expect "Photos $i, then Home: no web window left" "^SCR2 PHOTOS-HOME $i windows=0 active=active pid=$pid restarts=0"
    expect "Terminal $i: one terminal window, talking to the terminal" "^SCR2 TERM $i windows=1 term-conns=[1-9]"
    expect "Terminal $i: the main screen is the same process, never restarted" \
        "^SCR2 TERM $i .*active=active pid=$pid restarts=0 api=200"
    expect "Terminal $i, then Home: no web window left" "^SCR2 TERM-HOME $i windows=0 active=active pid=$pid restarts=0"
done
# Memory: the ceiling is set and was never hit.
if grep -E '^SCR2 (PHOTOS|TERM) ' <<<"$out" | grep -qvE 'max=[0-9]+ oom=0'; then
    echo "FAIL: the screen's memory ceiling is missing or a process was killed for memory" >&2; fail=1
else
    echo "ok:   the screen's memory ceiling is set and was never hit"
fi
expect "no web window stopped by itself" '^SCR2 STOPPED-BY-ITSELF 0'
expect "after giving up, the text screen took over" '^SCR2 GAVE-UP screen=(failed|inactive) text=active'
expect "the text screen offers the normal screen back (s and Enter)" '^SCR2 HINT yes'
expect "s and Enter brought the graphical screen back" 'SCR2 BACK screen=active text=(inactive|failed)'
(( status == 0 )) || fail=1
if (( fail )); then
    grep -E 'SCR2 LOG|SCREEN-|Last console' <<<"$out" | tr -d '\r' | tail -n 40 || true
    echo "FAIL: T-SCREEN-02" >&2
    exit 1
fi
echo "PASS: T-SCREEN-02"
