#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# T-EARLYSTART-01: a start that fails before the system is there starts again,
# three times at most, and the way that worked is kept (ADR 0090). The
# program with a stand-in for the firmware's variables, systemctl and
# plymouth; what the image build puts where; the units as systemd reads them;
# and the start program for the firmware is built. No computer starts here.
set -euo pipefail
cd "$(dirname "$(realpath "$0")")/../.."
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
prog=$PWD/image/early-start/alp-early-start
fail=0
ok() { echo "  ok: $1"; }
bad() { echo "FAIL: $1" >&2; fail=1; }
owner=$(sed -n 's/^pub const OWNER: &str = "\(.*\)";$/\1/p' crates/alp-start/src/lib.rs)
if [[ ${#owner} != 36 ]] || ! grep -qx "owner=$owner" "$prog"; then bad "the two programs name different variables"; fi

mkdir "$tmp/bin"
for c in systemctl plymouth chattr mount; do
    printf '#!/bin/bash\necho "%s $*" >>"%s/calls"\n' "$c" "$tmp" >"$tmp/bin/$c"
done
chmod +x "$tmp/bin/"*
new() { rm -rf "$tmp/vars" "$tmp/proc"; mkdir -p "$tmp/vars" "$tmp/proc"; echo present >"$tmp/vars/BootOrder-x"; echo "quiet splash panic=30" >"$tmp/proc/cmdline"; }
go() { # <mode>: one start of the computer
    rm -rf "$tmp/run" "$tmp/calls"; mkdir "$tmp/run"; : >"$tmp/calls"
    PATH="$tmp/bin:$PATH" ALP_VARS=$tmp/vars ALP_PROC=$tmp/proc ALP_RUN=$tmp/run ALP_SECONDS=0.1 ALP_LIMIT=0.1 ALP_LAST=0.1 \
        timeout 60 "$prog" "$1" >"$tmp/out" 2>&1 </dev/null
}
shown() { sed -n 's/^plymouth display-message --text=alp://p' "$tmp/calls" | paste -sd' '; }
restarts() { grep -c '^systemctl --force reboot$' "$tmp/calls" || true; }
hex() { od -An -tx1 "$1" | tr -d ' \n'; }

new
for n in 1 2 3; do
    go stuck
    [[ $(shown) == "try$n" && $(restarts) == 1 ]] || bad "try $n: $(shown), $(restarts) restarts"
    grep -q "Try $n of 3" "$tmp/out" || bad "try $n: the words are missing"
    [[ $(hex "$tmp/vars/AlpTry$n-$owner") == 0700000031 ]] || bad "try $n is not written down as a variable"
done
for _ in 1 2; do
    go stuck
    [[ $(shown) == end && $(restarts) == 0 ]] || bad "after three tries: $(shown), $(restarts) restarts"
done
(( fail )) || ok "three restarts, then the page that says what to do"

go started
[[ $(ls "$tmp/vars") == BootOrder-x ]] || bad "the tries are still there: $(ls "$tmp/vars")"
go stuck
[[ $(shown) == try1 ]] || bad "the count does not begin again"
(( fail )) || ok "a start that reached the system forgets the tries"

new; go watch
[[ $(shown) == try1 && $(restarts) == 1 ]] || bad "the watch did not restart"
# Both the watch and the emergency unit in one start: one count.
new; go stuck; : >"$tmp/calls"
PATH="$tmp/bin:$PATH" ALP_VARS=$tmp/vars ALP_PROC=$tmp/proc ALP_RUN=$tmp/run ALP_LIMIT=0.1 "$prog" watch >/dev/null
[[ ! -s $tmp/calls && ! -e $tmp/vars/AlpTry2-$owner ]] || bad "one start was counted twice"
new; echo "loglevel=3 panic=30 panic=0 plymouth.enable=0" >"$tmp/proc/cmdline"; go stuck
[[ $(restarts) == 0 && ! -e $tmp/vars/AlpTry1-$owner ]] || bad "'show start errors only' did not stop"
# Nowhere to count: never a restart, or it would go round for ever.
new; rm -r "$tmp/vars"; go stuck
[[ $(shown) == stop && $(restarts) == 0 ]] || bad "without variables: $(shown), $(restarts) restarts"
if [[ -w /dev/full ]]; then
    new; ln -s /dev/full "$tmp/vars/AlpTry1-$owner"; go stuck
    [[ $(shown) == stop && $(restarts) == 0 ]] || bad "a write that failed: $(shown), $(restarts) restarts"
fi
(( fail )) || ok "a hang counts once; no restart to look for faults or without a place to count"

# The way: <kept> <command line> <kept after a good start>.
way() {
    new; echo "$2" >"$tmp/proc/cmdline"
    local var=$tmp/vars/AlpStart-$owner
    [[ -z $1 ]] || printf '\7\0\0\0%s' "$1" >"$var"
    go started
    local got=''
    [[ ! -e $var ]] || got=$(tail -c +5 "$var")
    [[ $got == "$3" ]] || bad "way '$1' with '$2': '$got', not '$3'"
}
direct='quiet splash alp.esp=x initrd=\EFI\alp-os-mac\initrd'
way nt "quiet splash" ng
way dt "$direct" dg
[[ $(hex "$tmp/vars/AlpStart-$owner") == 070000006467 ]] || bad "the way is not written as a variable"
way dt "quiet splash" dt
way nt "$direct" nt
way dt "$direct nomodeset plymouth.enable=0" dt
way ng "$direct" ng
way '' "quiet splash" ''
(( fail )) || ok "the way that worked is kept, and only that one"

# What the image build makes.
root=$tmp/root units=usr/lib/systemd/system
mkdir -p "$root/usr/bin" "$root/$units" "$tmp/art" "$tmp/initrd"
build() { SOURCE_DATE_EPOCH=1700000000 BUILDROOT="$root" ARTIFACTDIR="$tmp/art" image/early-start/stage.py final; }
touch "$root/usr/bin/"{bash,mount,systemctl,chattr} "$root/$units/emergency.service"
if build >/dev/null 2>&1; then bad "an image without the unit that ends the count was accepted"; fi
cp image/units/alp-early-started.service "$root/$units/"
[[ -L image/units/multi-user.target.wants/alp-early-started.service ]] || bad "nothing starts alp-early-started"
build >/dev/null
(cd "$tmp/initrd" && cpio --quiet -idm <"$tmp/art/io.mkosi.initrd/70-alp-early-start.cpio")
for at in "$root" "$tmp/initrd"; do
    [[ -x $at/usr/lib/alp/alp-early-start && -f $at/$units/emergency.service.d/50-alp.conf ]] || bad "$at is not complete"
done
[[ -f $tmp/initrd/$units/alp-early-watch.service && ! -e $root/$units/alp-early-watch.service ]] || bad "the watch belongs into the start file only"
if command -v systemd-analyze >/dev/null && [[ -f /usr/lib/systemd/system/emergency.service ]]; then
    mkdir -p "$tmp/check"
    cp /usr/lib/systemd/system/emergency.service "$tmp/check/"
    cp -r "$tmp/initrd/$units/." image/units/alp-early-started.service "$tmp/check/"
    # The program is not at its place on this computer.
    sed -i "s#/usr/lib/alp/alp-early-start#$prog#" "$tmp/check/"*.service "$tmp/check/emergency.service.d/50-alp.conf"
    said=$(SYSTEMD_UNIT_PATH="$tmp/check:/usr/lib/systemd/system" systemd-analyze verify --man=no --recursive-errors=no \
        "$tmp/check/"{emergency,alp-early-watch,alp-early-started}.service 2>&1) || bad "systemd: $said"
    [[ $said != *"$tmp/check"* ]] || bad "systemd: $said"
fi
(( fail )) || ok "the image and the start file have it, and the build stops without its parts"

if tools/build-start.sh "$tmp/efi" >/dev/null 2>"$tmp/err"; then
    ok "the start program is built for the firmware"
else
    bad "the start program: $(tail -20 "$tmp/err")"
fi
(( fail )) || echo "PASS: T-EARLYSTART-01"
exit "$fail"
