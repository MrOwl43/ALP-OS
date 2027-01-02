#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# T-SCREEN-01 (part 1): the native screen (alp-screen, GTK 4 under cage) on
# the installed-profile stick, first start, nothing set up.
#   - alp-screen.service is active and did not restart (no crash loop);
#   - alpd says the first setup step is the place (setup.place "choose":
#     install on a disk or keep running from the stick, owner 2026-11-25);
#   - the lock screen facts are in the state (system.temperature_c key);
#   - first start with no network set up and no password (owner rule
#     2026-11-26, laptop report 0.2.81): the install disk list answers
#     (not "type your password first"), the photos' disk list answers
#     too (laptop report 0.2.88), keeping the stick without an
#     archive disk is refused with a reason (not "locked"), the time zone
#     can be chosen, and the hardware check is in the state;
#   - once a password is set on the stick, the place is settled
#     (setup.place "done", ADR 0029: keeping the stick asks no disk; the
#     archive's place comes next, on the Where page);
#   - the setup pages walk in the setup v3 order (ADR 0034) with the
#     screen's own buttons (a test-only press file, as T-SCREEN-02):
#     Welcome, Network, Time zone, the place step; Back three times to
#     Welcome; forward again to the place step;
#   - no page is wider than a 1280 px screen (alp-screen in measure mode,
#     no window shown; UX review 2026-11-29: one wide page pushed the whole
#     window off a small laptop screen);
#   - the screen is not blank (QEMU screendump, saved as t-screen-01.png
#     next to the image or in ALP_QA_OUT).
# Driving the pages through the accessibility tree (AT-SPI) is part 2.
# The VM has 4 GB: under 4 GB Welcome's Continue is off (too small).
#
# Usage: tests/vm/t-screen-01.sh <disk-image>
set -euo pipefail
here=$(dirname "$(realpath "$0")")
# shellcheck disable=SC1091
. "$here/../lib/qa.sh"
image=${1:?usage: t-screen-01.sh <disk-image>}
[[ -f $image ]] || { echo "FAIL: image not found: $image" >&2; exit 2; }
command -v socat >/dev/null || { echo "FAIL: socat is not installed (needed for the QEMU screendump)" >&2; exit 2; }
outdir=${ALP_QA_OUT:-$(dirname "$(realpath "$image")")}
mkdir -p "$outdir"
export png="$outdir/t-screen-01.png" here

# shellcheck disable=SC2329  # runs as ALP_HOST_HOOK (exported)
shoot() {
    local deadline=$((SECONDS + ${ALP_UI_WAIT:-240})) stats ppm
    ppm=$(mktemp --suffix=.ppm)
    while (( SECONDS < deadline )); do
        printf 'screendump %s\n' "$ppm" | socat - "UNIX-CONNECT:$ALP_MONITOR_SOCK" >/dev/null 2>&1 || true
        if [[ -s $ppm ]] && stats=$(python3 -I "$here/../lib/ppm2png.py" "$ppm" "$png"); then
            echo "ok:   native screen is not blank ($stats), saved $png"; rm -f "$ppm"; return 0
        fi
        sleep 3
    done
    echo "FAIL: native screen stayed blank for ${ALP_UI_WAIT:-240}s ${stats:-}, last picture in $png" >&2
    [[ -s $ppm ]] && python3 -I "$here/../lib/ppm2png.py" "$ppm" "$png" >/dev/null 2>&1 || true
    rm -f "$ppm"
    return 1
}
export -f shoot

# First start, no password, no network (the VM has no network card).
first=$(base64 -w0 <<'EOF'
A=http://127.0.0.1:8411/api/v1/live
curl() { command curl --unix-socket /run/alp/api/console.sock "$@"; }
H='Origin: http://127.0.0.1:8411'
J='Content-Type: application/json'
echo "INSTALL-DISKS=$(curl -s -o /dev/null -w '%{http_code}' -m 60 "$A/install/disks")"
# The photos' disk step comes after the password is typed but before it is
# sent (0.2.87 order): its list must answer (laptop report 0.2.88).
c=$(curl -s -m 60 -w '\n%{http_code}' "$A/archive/candidates")
echo "WHERE-DISKS=$(printf '%s\n' "$c" | tail -n 1) $(printf '%s' "$c" | head -c 150 | tr -d '\n')"
echo "KEEP-PLAN=$(curl -s -m 60 -H "$H" -H "$J" -d '{"system":null,"keep_running":true}' "$A/install/plan" | head -c 300)"
echo "PREFS=$(curl -s -o /dev/null -w '%{http_code}' -m 20 -H "$H" -H "$J" -d '{"time_zone":"Europe/Paris"}' "$A/prefs")"
curl -s -m 20 "$A/state" | grep -q '"checks":\[{' && echo HW-CHECKS=yes
# Once a password exists, the install routes need a signed-in screen again
# (review S6, 2026-11-28): no cookie here, so they must refuse.
echo "PW-SETUP=$(curl -s -o /dev/null -w '%{http_code}' -m 180 -H "$H" -H "$J" -d '{"password":"t-screen-01-pass","protection":"console"}' "$A/password/setup")"
echo "INSTALL-AFTER=$(curl -s -m 60 "$A/install/disks" | head -c 200)"
echo "PLACE-AFTER=$(curl -s -m 20 "$A/state" | grep -o 'place.:.[a-z]*' | grep -v null | head -1)"
EOF
)
# The setup pages, pressed as a person would (main.rs test_press: Continue
# or Back on the page showing, only when it can be pressed). Runs before
# the password is set (the probe's next step sets one). The screen takes
# the press file away when it has read it; each status press writes the
# status file anew.
walk=$(base64 -w0 <<'EOF'
f=/run/alp-kiosk/press
mkdir -p /run/systemd/system/alp-screen.service.d
printf '[Service]\nEnvironment=ALP_SCREEN_TEST_PRESS=/run/alp-kiosk/press\n' >/run/systemd/system/alp-screen.service.d/50-t-screen-01.conf
systemctl daemon-reload
systemctl restart alp-screen.service
sleep 20
press() {
    echo "$1" >"$f"
    sleep "$2"
    [ -e "$f" ] && echo "WALK-NOT-TAKEN $1"
    echo status >"$f"
    sleep 3
    echo "WALK $1 $(grep -o 'page=[^ ]*' "$f.status" 2>/dev/null || echo page=none)"
}
press status 1
for p in next back next back; do press "$p" 8; done
journalctl -b -o cat --no-pager | grep 'test press not possible' | tail -n 5 | sed 's/^/WALK-LOG /'
EOF
)
# Smallest width of the window and of every page, as the screen's own user
# on cage's display (prints MIN-WIDTH lines and quits, shows nothing).
# When the screen restarted by itself: how its first run ended (seen a few
# times since 2026-12-12, on main too: the first cage exits with status 0
# within a second of its start; cause not known yet). Only read.
firstrun=$(base64 -w0 <<'EOF'
[ "$(systemctl show -p NRestarts --value alp-screen.service)" = 0 ] && [ "$(systemctl is-active alp-screen.service)" = active ] && exit 0
date +%s | sed 's/^/SCREEN-FIRST-AT=/'; cut -d' ' -f1 /proc/uptime | sed 's/^/SCREEN-FIRST-UPTIME=/'
journalctl -b -o short-monotonic --no-pager -u alp-screen.service | head -n 60 | sed 's/^/SCREEN-FIRST=/'
journalctl -b -o short-monotonic --no-pager _UID=988 | head -n 30 | sed 's/^/SCREEN-FIRST-USER=/'
journalctl -b -o short-monotonic --no-pager | grep -iE 'tty1|seat0|session c[0-9]|vhangup|segfault|traps:|coredump|alp-live-screen|alp-kiosk' |
    head -n 40 | sed 's/^/SCREEN-AROUND=/'
EOF
)
measure=$(base64 -w0 <<'EOF'
d=$(ls /run/alp-kiosk 2>/dev/null | grep -m1 -E '^wayland-[0-9]+$')
runuser -u alp-kiosk -- env HOME=/run/alp-kiosk XDG_RUNTIME_DIR=/run/alp-kiosk \
    WAYLAND_DISPLAY="$d" GTK_A11Y=none ALP_SCREEN_MEASURE=1 \
    timeout 60 /usr/lib/alp/alp-screen 2>/dev/null | grep '^MIN-WIDTH ' | sed s/^/SCREEN-/
EOF
)
# Every icon the screen names must exist in the image's icon themes (owner
# report 0.2.86: some icons showed GTK's "missing image" picture).
icons=$(grep -rhoE '"[a-z0-9-]+-symbolic"' "$here/../../crates/alp-screen/src" | tr -d '"' | sort -u | tr '\n' ' ')
iconcheck=$(base64 -w0 <<EOF
for i in $icons; do
    find /usr/share/icons -name "\$i.svg" -o -name "\$i.png" 2>/dev/null | grep -q . || echo "ICON-MISSING=\$i"
done
echo ICON-CHECK=done
EOF
)
# The probe waits so the screen had time to start (and to crash, if it does).
probe="/bin/sleep 30
-/usr/bin/sh -c 'systemctl is-active alp-screen.service | sed s/^/SCREEN-ACTIVE=/'
-/usr/bin/sh -c 'systemctl show -p NRestarts --value alp-screen.service | sed s/^/SCREEN-RESTARTS=/'
-/usr/bin/sh -c 'echo $firstrun | base64 -d | /bin/sh'
-/usr/bin/sh -c 'curl --unix-socket /run/alp/api/console.sock -s -m 20 http://127.0.0.1:8411/api/v1/live/state | grep -o place.:.[a-z]* | grep -v null | sed s/^/PLACE=/'
-/usr/bin/sh -c 'curl --unix-socket /run/alp/api/console.sock -s -m 20 http://127.0.0.1:8411/api/v1/live/state | grep -q temperature_c && echo TEMP-KEY=yes || echo TEMP-KEY=no'
-/usr/bin/sh -c 'echo $measure | base64 -d | /bin/sh'
-/usr/bin/sh -c 'echo $iconcheck | base64 -d | /bin/sh'
-/usr/bin/sh -c 'echo $walk | base64 -d | /bin/sh'
-/usr/bin/sh -c 'echo $first | base64 -d | /bin/sh'
-/usr/bin/sh -c 'journalctl -b -u alp-screen.service -o cat --no-pager | tail -15 | sed s/^/SCREEN-LOG=/'
-/usr/bin/sh -c 'journalctl -b _UID=988 -o cat --no-pager | tail -25 | sed s/^/SCREEN-USER-LOG=/'
-/usr/bin/sh -c 'journalctl -b -u alp-screen.service -o cat --no-pager | grep -i -e exited -e Failed -e dumped -e signal | head -5 | sed s/^/SCREEN-EXIT=/'
-/usr/bin/sh -c 'journalctl -b _UID=988 -o cat --no-pager | grep -i -e panick -e abort -e critical -e segfault -e error | head -15 | sed s/^/SCREEN-ERR=/'
-/usr/bin/sh -c 'echo $firstrun | base64 -d | /bin/sh'
-/usr/bin/sh -c 'ps -eo pid,user,args | grep -E \"cage|alp-screen\" | grep -v grep | sed s/^/SCREEN-PS=/'
-/usr/bin/sh -c '{ ls -l /dev/dri; dmesg | grep -iE \"drm|bochs|fb0\" | tail -8; } | sed s/^/SCREEN-DRM=/'"

status=0
out=$(ALP_RAM=${ALP_RAM:-4G} ALP_PROBE="$probe" ALP_PROBE_DELAY=5 ALP_HOST_HOOK=shoot \
    "$here/run-vm.sh" "$image" 720 2>&1) || status=$?

fail=0
expect() {
    if grep -qE -- "$2" <<<"$out"; then echo "ok:   $1"; else echo "FAIL: $1" >&2; fail=1; fi
}
grep -E '^(ok|FAIL):' <<<"$out" || true
expect "the native screen runs" '^SCREEN-ACTIVE=active'
expect "the native screen did not restart" '^SCREEN-RESTARTS=0'
expect "the first setup step is the place" '^PLACE=place.:.choose'
expect "the lock screen facts are in the state" '^TEMP-KEY=yes'
expect "first start: the install disk list answers before a password" '^INSTALL-DISKS=200'
expect "first start: the photos' disk list answers before a password" '^WHERE-DISKS=200 .*candidates'
if grep -qE '^WHERE-DISKS=.*"locked"' <<<"$out"; then echo "FAIL: first start: the photos' disk list asked for a password" >&2; fail=1; fi
expect "first start: keeping the stick without an archive disk says why" '^KEEP-PLAN=.*(data disk|archive disk)'
if grep -qE '^KEEP-PLAN=.*"locked"' <<<"$out"; then echo "FAIL: first start: install/plan asked for a password" >&2; fail=1; fi
expect "first start: the time zone can be chosen before a password" '^PREFS=200'
# The walk, in order (demo 0.70): Welcome, then the disks. Which of their
# pages comes first depends on what the VM has plugged in.
pages=$(grep -E '^WALK [a-z]+ page=' <<<"$out" | tr -d '\r' | sed 's/.*page=//' | tr '\n' ' ' || true)
if [[ $pages =~ ^plan-welcome\ (plan-(disks|yours))\ plan-welcome\ ([a-z-]+)\ plan-welcome\ $ && ${BASH_REMATCH[1]} == "${BASH_REMATCH[3]}" ]]; then
    echo "ok:   the setup pages walk from Welcome to the disks (${BASH_REMATCH[1]}) and back, twice"
else
    echo "FAIL: the setup pages walked: ${pages:-nothing} (expected: plan-welcome, plan-disks or plan-yours, and back, twice)" >&2
    fail=1
fi
expect "first start: the hardware check is in the state" '^HW-CHECKS=yes'
expect "a console password can be set" '^PW-SETUP=200'
expect "after the password: the install disk list needs a signed-in screen" '^INSTALL-AFTER=.*console\.locked'
expect "after the password: the stick is kept (place done)" '^PLACE-AFTER=place.:.done'
if grep -q '^ICON-CHECK=done' <<<"$out" && ! grep -q '^ICON-MISSING=' <<<"$out"; then
    echo "ok:   every icon the screen uses is in the image"
else
    echo "FAIL: icons missing from the image (or not checked):" >&2
    grep '^ICON-MISSING=' <<<"$out" | tr -d '\r' >&2 || true
    fail=1
fi
widths=$(grep -E '^SCREEN-MIN-WIDTH ' <<<"$out" | tr -d '\r' || true)
window=$(awk '$2 == "window" {print $3}' <<<"$widths")
if [[ $window =~ ^[0-9]+$ ]] && (( window <= 1280 )); then
    echo "ok:   the window fits a 1280 px screen (smallest width ${window} px)"
else
    echo "FAIL: the window is wider than a 1280 px screen or was not measured (${window:-none})" >&2
    awk '$3 > 1280 {print "  too wide: " $2 " " $3 " px"}' <<<"$widths" >&2
    fail=1
fi
(( status == 0 )) || fail=1
if (( fail )); then
    grep -E '^(SCREEN-|WALK|PLACE=|TEMP-KEY=|INSTALL-DISKS=|WHERE-DISKS=|KEEP-PLAN=|PREFS=|HW-CHECKS=|PW-SETUP=|INSTALL-AFTER=|PLACE-AFTER=|TIMING:)' <<<"$out" | tr -d '\r' || true
    echo "FAIL: T-SCREEN-01" >&2
    exit 1
fi
echo "PASS: T-SCREEN-01"
