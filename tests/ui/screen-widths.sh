#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# T-WIDTH-01: Home, Settings, Files and the lock screen stay on the screen at every
# size, with the real screen program and alpd's stand-in (ui/live/mock.js),
# after the page was filled in (QA U05, U06, Q01).
# Needs Xvfb, dbus-run-session, node and a built alp-screen (feature gui).
set -euo pipefail
cd "$(dirname "$(realpath "$0")")/../.."
bin=${ALP_SCREEN:-target/debug/alp-screen}
[[ -x $bin ]] || { echo "FAIL: $bin is not built" >&2; exit 1; }
[[ -r /usr/share/alp/ui/live/i18n/en.json ]] || { echo "FAIL: put ui/ in /usr/share/alp first" >&2; exit 1; }
w=$(mktemp -d)
pids=()
trap 'kill "${pids[@]}" 2>/dev/null || true; rm -rf "$w"' EXIT
fail=0
n=0
one() { # <width>x<height> <text size> <case> <page>
    local lines
    pids=()
    n=$((n + 1))
    Xvfb ":$((200 + n))" -screen 0 "$1x24" >/dev/null 2>&1 &
    pids+=($!)
    CASE=$3 SCALE=$2 PAGE=$4 node tests/ui/mock-server.mjs >"$w/mock" 2>&1 &
    pids+=($!)
    for _ in $(seq 50); do curl -s -o /dev/null http://127.0.0.1:8411/ && break; sleep 0.1; done
    DISPLAY=":$((200 + n))" ALP_SCREEN_MEASURE_LIVE="$4" ALP_CONSOLE_TCP=127.0.0.1:8411 GDK_BACKEND=x11 GSK_RENDERER=cairo \
        timeout 30 dbus-run-session "$bin" >"$w/out" 2>&1 || true
    kill "${pids[@]}" 2>/dev/null || true
    wait "${pids[@]}" 2>/dev/null || true
    lines=$(grep -a '^MIN-WIDTH live' "$w/out" || true)
    if [[ $lines =~ live\ ([a-z0-9-]+)\ ([0-9]+)\ of\ ([0-9]+) ]] && [[ ${BASH_REMATCH[1]} == "$4" ]] && ((BASH_REMATCH[2] <= BASH_REMATCH[3])); then
        echo "ok:   $1 at $2, $3: $4 needs ${BASH_REMATCH[2]}"
    else
        echo "FAIL: $1 at $2, $3, $4: ${lines:-not measured}" >&2
        grep -a -A40 '^MIN-WIDTH live' "$w/out" >&2 || tail -5 "$w/out" >&2
        fail=1
    fi
    if grep -a '^MIN-WIDTH page' "$w/out" | awk -v most="${1%x*}" '$4 > most { print "FAIL: page " $3 " needs " $4 " of " most; bad = 1 } END { exit !bad }' >&2; then fail=1; fi
}
for at in "1024x768 1.5" "1280x800 2" "1366x768 2"; do
    read -r size scale <<<"$at"
    one "$size" "$scale" phone home
    one "$size" "$scale" disk home
    one "$size" "$scale" disk lock
    one "$size" "$scale" search home
    one "$size" "$scale" search settings
    for page in settings files3 notes install; do
        one "$size" "$scale" phone "$page"
    done
done
one 1366x768 1 disk home
# A gallery that did not start has two buttons in its tile (owner, 2026-12-26:
# at 75% on 1280 x 800 the right edge of the screen was cut off).
for at in "1280x800 0.75" "1280x800 1" "1366x768 0.75" "1366x768 1" "1366x768 2" "1920x1080 1.25" "1024x768 1.5"; do
    read -r size scale <<<"$at"
    one "$size" "$scale" failed home
    one "$size" "$scale" slow home
done
((fail == 0)) || { echo "FAIL: T-WIDTH-01" >&2; exit 1; }
echo "PASS: T-WIDTH-01"
