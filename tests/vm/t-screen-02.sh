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
# 3. Photos three times (Home in between): each time one web window process
#    (alp-screen --web gallery) talking to the gallery (8412). Then the
#    Terminal three times (ADR 0047): a window over the screen, no web
#    process: the limited user's shell (alp-user-shell@N) runs as alp-user
#    on a pty whose other end the screen alone holds, with its home on the
#    archive (the pool's @apps/alp-user.img mounted at /var/home/alp-user,
#    its size limit: about 10 % of the pool); when
#    the system ends the session, the window closes by itself and the
#    screen does not crash (CI run 50203019872: SIGSEGV when VTE's "eof"
#    closed the window inside its own callback). Each time the main screen keeps the same
#    process, never restarts, alpd answers, the unit's memory stays under
#    its ceiling (MemoryMax set, no out-of-memory kill). After Home: no
#    Terminal left, and the gallery's one window kept out of sight until
#    the lock ends it. A pop-up opened before a lock is gone after it (audit
#    finding 12). The user fills its home: the write fails with "No space
#    left on device" while the pool still has room and the photos'
#    subvolume still takes a file (owner decision 2026-12-18). Then the
#    archive closes (alpctl, as at shutdown) with a
#    service of the user running, a stray process of the user in its home
#    and a Terminal start pressed at the same moment: the close succeeds,
#    the home is unbound, the user's manager, sessions and processes are
#    gone (reviews S4, S6); no other program listens on 20000-29999.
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
f=/run/alp-kiosk/press
# The screen's own process. pam_systemd moves cage and alp-screen out of
# the unit into the logind session scope, so memory is read from the
# cgroup the process is really in (CI run of 2026-12-01: the unit's own
# cgroup held 1.6 MB, only the PAM helper).
screen_pid() { pgrep -u alp-kiosk -x alp-screen | head -n 1; }
screen_cg() { local p; p=$(screen_pid); [ -n "$p" ] && echo "/sys/fs/cgroup$(cut -d: -f3 "/proc/$p/cgroup")"; }
# A press, then a status press: the screen writes what it shows (page,
# signed in, setup, gallery address known, windows) to $f.status.
press() {
    rm -f "$f.status"
    echo "$1" >"$f"
    sleep "$2"
    [ -e "$f" ] && say "PRESS-NOT-TAKEN ${1%% *}"
    echo status >"$f"
    sleep 3
    say "SCREEN-STATUS $(cat "$f.status" 2>/dev/null || echo none)"
}
webs() { pgrep -fc "alp-screen --web $1" || true; }
conns() { ss -Htn state established "( dport = :$1 )" 2>/dev/null | wc -l; }
api() { curl --unix-socket /run/alp/api/console.sock -s -o /dev/null -w '%{http_code}' -m 10 http://127.0.0.1:8411/api/v1/live/state; }
facts() {
    local cg; cg=$(screen_cg)
    echo "active=$(systemctl is-active alp-screen.service) pid=$(systemctl show -p MainPID --value alp-screen.service)" \
        "restarts=$(systemctl show -p NRestarts --value alp-screen.service) api=$(api)" \
        "mem=$(cat "$cg/memory.current" 2>/dev/null) max=$(cat "$cg/memory.max" 2>/dev/null)" \
        "oom=$(awk '$1 == "oom_kill" {print $2}' "$cg/memory.events" 2>/dev/null)"
}
say "BOOT $(facts)"
# The photo service is ready (up to 20 minutes on a small VM).
ready=no
for _ in $(seq 240); do
    curl --unix-socket /run/alp/api/console.sock -s -m 10 -H "Cookie: $(cat /run/qa-cookie)" http://127.0.0.1:8411/api/v1/live/state | grep -q '"gallery_url":"http' && { ready=yes; break; }
    sleep 5
done
say "GALLERY-READY $ready"
# Where the gallery stands (CI runs of 2026-12-12 and 2026-12-15: never
# ready, so every Photos press opened nothing): alpd's own words for it,
# and the photo service's and alpd's last lines about it.
say "GALLERY-STATE unit=$(systemctl is-active alp-immich.service) $(curl --unix-socket /run/alp/api/console.sock -s -m 10 -H "Cookie: $(cat /run/qa-cookie)" http://127.0.0.1:8411/api/v1/live/state | tr -d '\n' | grep -o '"immich":{.*' | sed 's/,"index":.*//' | head -c 700)"
if [ "$ready" != yes ]; then
    journalctl -b -u alp-immich.service -o cat --no-pager | tail -n 8 | sed 's/^/SCR2 GALLERY-UNIT /'
    journalctl -b -u alpd.service -o cat --no-pager | grep -iE 'immich|gallery|family' | tail -n 8 | sed 's/^/SCR2 GALLERY-ALPD /'
fi
# Setup was left in the middle (no recovery code yet): finish it as the
# screen's own "Finish" does, else Home and the Photos button never show
# (the gallery address is only taken outside setup; CI run of 2026-12-01).
fin=$(curl --unix-socket /run/alp/api/console.sock -s -o /dev/null -w '%{http_code}' -m 20 -H "Cookie: $(cat /run/qa-cookie)" -H 'Origin: http://127.0.0.1:8411' \
    -H 'Content-Type: application/json' -d '{}' http://127.0.0.1:8411/api/v1/live/setup/finish)
say "SETUP-FINISH $fin $(curl --unix-socket /run/alp/api/console.sock -s -m 10 -H "Cookie: $(cat /run/qa-cookie)" http://127.0.0.1:8411/api/v1/live/state | grep -o '"finished":[a-z]*' | head -n 1)"
sleep 10
say "PRE $(facts)"
# Test only: the screen takes presses from a file (main.rs test_press).
mkdir -p /run/systemd/system/alp-screen.service.d
printf '[Service]\nEnvironment=ALP_SCREEN_TEST_PRESS=/run/alp-kiosk/press\n' >/run/systemd/system/alp-screen.service.d/50-t-screen-02.conf
systemctl daemon-reload
systemctl restart alp-screen.service
sleep 20
say "START $(facts)"
say "SESSIONS $(loginctl list-sessions --no-legend 2>/dev/null | tr '\n' ';') procs=$(pgrep -u alp-kiosk -l 2>/dev/null | tr '\n' ' ')"
p=$(screen_pid)
say "SCREEN-PROC pid=${p:-none} hook-env=$( [ -n "$p" ] && tr '\0' '\n' <"/proc/$p/environ" | grep -c '^ALP_SCREEN_TEST_PRESS=') cgroup=$( [ -n "$p" ] && cut -d: -f3 "/proc/$p/cgroup")"
press "signin $pw" 15
for i in 1 2 3; do
    press photos 30
    say "PHOTOS $i windows=$(webs gallery) gallery-conns=$(conns 8412) $(facts)"
    press home 8
    say "PHOTOS-HOME $i windows=$(webs gallery) $(grep -o 'gallery-window=[a-z]*' "$f.status" 2>/dev/null || echo gallery-window=unknown) $(facts)"
done
# The lock closes pop-ups (audit finding 12): one is opened, the console is
# locked from alpd's side (as the idle lock does), then signed in again.
press dialog 3
say "DIALOG-OPEN $(cat "$f.status" 2>/dev/null)"
say "LOCK $(curl --unix-socket /run/alp/api/console.sock -s -o /dev/null -w '%{http_code}' -m 20 -H 'Origin: http://127.0.0.1:8411' -H 'Content-Type: application/json' -d '{}' http://127.0.0.1:8411/api/v1/live/console/lock)"
sleep 10
press status 3
say "DIALOG-LOCKED $(cat "$f.status" 2>/dev/null)"
say "LOCKED-WEB windows=$(webs '')"
press "signin $pw" 15
# The Terminal's shell: its unit, the user of its bash, whether the other
# end of its pty is held by the screen alone (the unit's own check,
# alp-pty-check; the owner of /dev/pts/N is the unit's user, systemd gives
# it the terminal), and whether the home is the pool's file system.
ushell() {
    local u n b
    u=$(systemctl list-units --no-legend --plain --state=active 'alp-user-shell@*.service' | awk '{print $1}' | head -n 1)
    n=${u#alp-user-shell@}; n=${n%.service}
    b=$(pgrep -o -t "pts/$n" bash 2>/dev/null)
    echo "shell=${u:-none} user=$( [ -n "$b" ] && ps -o user= -p "$b") pty-screen=$( [ -n "$n" ] && /usr/lib/alp/alp-pty-check "$n" >/dev/null 2>&1 && echo yes || echo no)" \
        "home=$(losetup -nO BACK-FILE "$(findmnt -no SOURCE /var/home/alp-user 2>/dev/null)" 2>/dev/null | grep -o '@apps/alp-user\.img' || echo none)"
}
# The session ends from the system's side, as alpd ends it (the lock, an
# hour): the console API's cookie is the screen's own since it signed in,
# so the test cannot ask alpd itself. The window must close by itself.
stop_ushell() {
    systemctl stop 'alp-user-shell@*.service'
}
for i in 1 2 3; do
    press "terminal $pw" 25
    say "TERM $i windows=$(webs terminal) $(ushell) $(facts)"
    stop_ushell
    sleep 5
    press home 8
    say "TERM-HOME $i windows=$(webs terminal) shells=$(systemctl list-units --no-legend --plain --state=active 'alp-user-shell@*.service' | wc -l) $(grep -o 'terminal-window=[a-z]*' "$f.status" 2>/dev/null || echo terminal-window=unknown) $(facts)"
done
journalctl -b -u 'alp-user-shell@*' -o cat --no-pager | tail -n 10 | sed 's/^/SCR2 USHELL /'
# The home's size limit (ADR 0047, owner decision 2026-12-18): 10 % of the
# pool, fixed when the home was made. The user fills it (fallocate for
# speed, then a real write): the write fails with "No space left on
# device", the pool keeps room, and the photos' subvolume still takes a
# file (as root, the archive's own writer is the photo service).
dfb() { df -B1 --output="$1" "$2" 2>/dev/null | tail -n 1 | tr -d ' '; }
asuser() { (cd /var/home/alp-user && setpriv --reuid=58415 --regid=58415 --clear-groups "$@"); }
pool=$(dfb size /run/alp/pool) lim=$(dfb size /var/home/alp-user) room=$(dfb avail /var/home/alp-user)
ratio=no
[ -n "$pool" ] && [ -n "$lim" ] && [ "$lim" -le $((pool / 10)) ] && [ "$lim" -ge $((pool * 8 / 100)) ] && ratio=ok
asuser fallocate -l $(( ${room:-0} - (8 << 20) )) /var/home/alp-user/t-fill-1 2>/dev/null
asuser dd if=/dev/zero of=/var/home/alp-user/t-fill-2 bs=1M count=64 conv=fsync >/run/t-screen-02-fill.out 2>&1
write=$(grep -q 'No space left on device' /run/t-screen-02-fill.out && echo enospc || echo "other:$(tail -n 1 /run/t-screen-02-fill.out | tr ' ' _)")
proom=no; [ "$(dfb avail /run/alp/pool)" -gt $((1 << 30)) ] 2>/dev/null && proom=yes
photos=no; dd if=/dev/zero of=/var/lib/alp-pool/files/t-screen-02-cap bs=1M count=16 conv=fsync 2>/dev/null && photos=ok
rm -f /var/home/alp-user/t-fill-1 /var/home/alp-user/t-fill-2 /var/lib/alp-pool/files/t-screen-02-cap
say "CAP pool=$pool limit=$lim ratio=$ratio write=$write pool-room=$proom photos=$photos file-on-pool=$(du -B1 /run/alp/pool/@apps/alp-user.img 2>/dev/null | cut -f1)"
# The archive closes with the user's things running (reviews S4, S6), on
# alpd's real path: userhome::show mounted the pool's @apps/alp-user.img when the
# pool was made, and hide runs inside the archive's close (alpctl, as at
# shutdown). A service in the user's manager, a stray process of the user
# keeping the home busy, and a Terminal pressed right before the close:
# the close still succeeds and leaves nothing of the user behind.
# Debian's podman user units run only for immich and alp-user (their
# drop-ins): none failed in the screen's or the limited user's manager.
pfail() { journalctl -b _UID="$1" -o cat --no-pager | grep -cE 'podman-(restart|auto-update|clean-transient)\.service: Failed' || true; }
say "PODMAN-UNITS kiosk=$(pfail "$(id -u alp-kiosk)") user=$(pfail 58415) immich=$(pfail 50000)"
others=$(ss -Hltune 'sport >= :20000 and sport <= :29999' 2>/dev/null | grep -vE 'uid:(58415|2[0-6][0-9]{4})([^0-9]|$)' | grep -c . || true)
say "PORTS20K others=$others"
(cd / && setpriv --reuid=58415 --regid=58415 --clear-groups env -i HOME=/var/home/alp-user PATH=/usr/bin:/bin \
    XDG_RUNTIME_DIR=/run/user/58415 DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/58415/bus \
    systemd-run --user --quiet --unit=t-screen-02-svc sleep 600)
(cd /var/home/alp-user && exec setpriv --reuid=58415 --regid=58415 --clear-groups sleep 600) </dev/null >/dev/null 2>&1 &
sleep 2
home() { mountpoint -q /var/home/alp-user && echo bound || echo none; }
say "BEFORE-CLOSE home=$(home) manager=$(systemctl is-active user@58415.service) procs=$(pgrep -u 58415 | wc -l)"
# The photo service and its image store first, as the archive's own unit
# takes them down (both are PartOf= it): on an installed system the store
# at /var/lib/alp-store is a bind of the pool's @immich/store, and only
# alp-immich-images.service's stop unbinds it (CI run 50203019872: the
# pool's mapping stayed "in use" with only alp-immich.service stopped).
systemctl stop alp-immich.service alp-immich-images.service
echo "terminal $pw" >"$f"
rc=0
alpctl live archive close >/run/t-screen-02-close.out 2>&1 || rc=$?
sleep 20
say "CLOSED rc=$rc home=$(home) manager=$(systemctl is-active user@58415.service) shells=$(systemctl list-units --no-legend --plain --state=active 'alp-user-shell@*.service' | wc -l) procs=$(pgrep -u 58415 | wc -l)"
tail -n 5 /run/t-screen-02-close.out | sed 's/^/SCR2 CLOSE-OUT /'
# What still uses the pool, if anything: its mounts here and in any other
# process's mount namespace.
if [ "$rc" != 0 ]; then
    findmnt -rn -o TARGET,SOURCE | grep -E 'alp-pool|/run/alp/pool' | head -n 5 | sed 's/^/SCR2 POOL-MOUNT /'
    grep -l 'alp-pool' /proc/[0-9]*/mountinfo 2>/dev/null | head -n 5 | while read -r m; do
        p=${m#/proc/}; p=${p%%/*}
        echo "SCR2 POOL-NS pid=$p $(ps -o user=,comm= -p "$p" 2>/dev/null)"
    done
fi
journalctl -b -o cat --no-pager | grep -E 'alp-live: (killed|the Terminal user)' | tail -n 5 | sed 's/^/SCR2 HIDE /'
# The screen's own lines land under its user (the session scope), not the unit.
uid=$(id -u alp-kiosk)
# GLib writes its messages straight to the journal (no "alp-screen:" in
# front): every warning or worse of the screen's user is shown, so a fatal
# WebKit line ("Failed to fully launch dbus-proxy", "Unable to spawn...")
# is never filtered out again (CI run of 2026-12-01 hid it).
{
    journalctl -b _UID="$uid" -o cat --no-pager | grep -E 'alp-screen|web process|bwrap|dbus-proxy'
    journalctl -b _UID="$uid" -p warning -o cat --no-pager
} | grep -v 'test press done' | tail -n 40 | sed 's/^/SCR2 LOG /'
journalctl -b -u alp-screen.service -u alp-screen-limits.service -o cat --no-pager | grep -E 'alp-screen-(limits|cleanup)' | tail -n 6 | sed 's/^/SCR2 LIMITS /'
# Why the screen stopped or started again, when it did (a restart before
# the presses failed CI run 46684613746 with no line saying why).
journalctl -b -u alp-screen.service -o short-monotonic --no-pager \
    | grep -E 'Main process exited|Failed at step|Failed to|Failed with|Scheduled restart|Started|Stopping|Stopped|code=|status=' \
    | tail -n 20 | sed 's/^/SCR2 UNIT /'
journalctl -b _UID="$uid" -o short-monotonic --no-pager | grep -E 'panicked|SIGSEGV|SIGABRT|core dumped|Gtk-CRITICAL|Gdk-CRITICAL|GLib-CRITICAL|cage' \
    | tail -n 15 | sed 's/^/SCR2 CRASH /'
say "SESSION-BUS-IN-SCREEN $( [ -n "$(screen_pid)" ] && tr '\0' '\n' <"/proc/$(screen_pid)/environ" | grep -c '^DBUS_SESSION_BUS_ADDRESS=')"
say "STOPPED-BY-ITSELF $(journalctl -b _UID="$uid" -o cat --no-pager | grep -c 'stopped by itself')"
# 4. The screen gives up: the text screen takes over and offers it back.
rm -f /run/systemd/system/alp-screen.service.d/50-t-screen-02.conf
systemctl daemon-reload
# Each kill must hit a running screen: a kill while systemd is still
# restarting it (RestartSec=3, the old session letting go of the seat)
# finds nothing and starts nothing, so blind kills every 5 s fell short of
# StartLimitBurst=4 starts in 300 s (CI runs of 2026-12-15: the screen
# never gave up). Kill each new start once, until systemd gives up and
# OnFailure starts the text screen.
kills=0 last=""
for _ in $(seq 120); do
    [ "$(systemctl is-active alp-live-screen.service)" = active ] && break
    [ "$(systemctl is-active alp-screen.service)" = failed ] && break
    p=$(systemctl show -p MainPID --value alp-screen.service)
    if [ "$(systemctl is-active alp-screen.service)" = active ] && [ "${p:-0}" != 0 ] && [ "$p" != "$last" ]; then
        systemctl kill -s KILL alp-screen.service
        kills=$((kills + 1)) last=$p
    fi
    sleep 1
done
sleep 10
say "GAVE-UP screen=$(systemctl is-active alp-screen.service) text=$(systemctl is-active alp-live-screen.service) kills=$kills"
journalctl -b -u alp-screen.service -o short-monotonic --no-pager \
    | grep -E 'Scheduled restart|Start request repeated|start-limit|Failed with result|Triggering OnFailure' \
    | tail -n 8 | sed 's/^/SCR2 GIVE-UP-UNIT /'
grep -q 'type s and press Enter' /dev/vcs1 && say "HINT yes" || say "HINT no"
# The host types "s" and Enter next; say when the screen is back.
cat >/run/t-screen-02-back.sh <<'BACK'
for _ in $(seq 120); do
    if [ "$(systemctl is-active alp-screen.service)" = active ] && [ "$(systemctl is-active alp-live-screen.service)" != active ]; then
        sleep 10
        back=yes
        break
    fi
    sleep 1
done
echo "SCR2 BACK screen=$(systemctl is-active alp-screen.service) text=$(systemctl is-active alp-live-screen.service)" >/dev/console
# Why the screen did not come back (seen 2026-12-22): its journal, the seat.
[ "${back:-}" = yes ] || { journalctl -b -o short-monotonic --no-pager -u alp-screen.service -u alp-live-screen.service | tail -n 40
  loginctl list-sessions --no-legend; systemctl show -p ActiveState,SubState,Result,NRestarts alp-screen.service
  journalctl -b -o short-monotonic --no-pager | grep -iE 'tty1|seat0|vhangup|session c[0-9]+ ' | tail -n 20
} 2>&1 | sed 's/^/SCR2 BACK-DIAG /' >/dev/console
# 5. Ctrl+Alt+F2 typed by the host on the screen: the maintenance login on
# tty2 (ADR 0047); then Ctrl+Alt+F1 back to the same screen process.
vt() { cat /sys/class/tty/tty0/active; }
for _ in $(seq 150); do [ "$(vt)" = tty2 ] && break; sleep 1; done
sleep 5
p=$(systemctl show -p MainPID --value alp-screen.service)
echo "SCR2 VT2 active=$(vt) login=$(grep -c 'login:' /dev/vcs2) pid=$p" >/dev/console
for _ in $(seq 90); do [ "$(vt)" = tty1 ] && break; sleep 1; done
sleep 5
echo "SCR2 VT1 active=$(vt) screen=$(systemctl is-active alp-screen.service) same=$( [ "$(systemctl show -p MainPID --value alp-screen.service)" = "$p" ] && echo yes || echo no)" >/dev/console
BACK
systemd-run --unit=t-screen-02-back /bin/sh /run/t-screen-02-back.sh >/dev/null
AGENT
agent_b64=$(base64 -w0 <<<"$agent")

# Host side, after the probe: type "s" and Enter on tty1, wait for BACK;
# then Ctrl+Alt+F2 on the screen (tried again while the screen that just
# came back starts), wait for VT2, and Ctrl+Alt+F1 back, wait for VT1.
# shellcheck disable=SC2153,SC2329
hook() {
    key() { printf 'sendkey %s\n' "$1" | socat - "UNIX-CONNECT:$ALP_MONITOR_SOCK" >/dev/null; }
    seen() { grep -a "SCR2 $1 " "$ALP_SERIAL_LOG" 2>/dev/null | tail -n 1 | tr -d '\r' | grep .; }
    key s
    sleep 1
    key ret
    local i
    for ((i = 0; i < 180; i++)); do seen BACK && break; sleep 1; done
    seen BACK >/dev/null || { echo "SCR2 BACK none"; return 0; }
    for ((i = 0; i < 12; i++)); do
        key ctrl-alt-f2
        sleep 10
        [ "$(seen VT2 | grep -c 'active=tty2')" = 1 ] && break
    done
    for ((i = 0; i < 20; i++)); do seen VT2 && break; sleep 1; done || true
    key ctrl-alt-f1
    for ((i = 0; i < 120; i++)); do seen VT1 && return 0; sleep 1; done
    echo "SCR2 VT1 none"
}
export -f hook

# 2. First start: password, pool, the photo service; then the agent.
export ALP_OVERLAY="$work/installed.qcow2" ALP_OVERLAY_SIZE=40G ALP_TPM=1 ALP_TPM_STATE="$work/tpm"
probe="$(QA_HTTP_TIMEOUT=90 qa_http_probe SETUP POST /api/v1/live/password/setup "$origin" "{\"password\":\"$pw\"}")
$(QA_HTTP_TIMEOUT=30 qa_http_probe POOL POST /api/v1/live/archive/create-pool "$origin" '{}')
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
if ! grep -q '^SCR2 GALLERY-READY yes' <<<"$out"; then
    echo "note: the gallery never became ready (see SCR2 GALLERY-STATE): sign-in shows no gallery address and Photos opens no window, so those checks fail with it" >&2
fi
expect "setup is finished (Home and Photos show)" '^SCR2 SETUP-FINISH 200 "finished":true'
expect "the screen has the test hook" '^SCR2 SCREEN-PROC pid=[1-9][0-9]* hook-env=1'
expect "the screen took every press" '^SCR2 SCREEN-STATUS press=status'
if grep -q '^SCR2 PRESS-NOT-TAKEN' <<<"$out"; then echo "FAIL: the screen did not take some presses" >&2; fail=1; fi
expect "signed in on the screen" '^SCR2 SCREEN-STATUS press=status page=home open=true setup=false gallery-url=true'
start=$(grep -m1 '^SCR2 START ' <<<"$out" | tr -d '\r' || true)
pid=$(grep -o 'pid=[0-9]*' <<<"$start" | head -1 | cut -d= -f2)
# Restarts counted from the test's own restart of the unit (with the
# drop-in): a start that needed systemd's retry while the previous session
# let go of the seat (CI 2026-12-05: two, before any press) is not a crash
# during Photos or Terminal. From START on, the count must not move.
base=$(grep -o 'restarts=[0-9]*' <<<"$start" | head -1 | cut -d= -f2)
base=${base:-0}
expect "the screen runs with the test drop-in" '^SCR2 START active=active pid=[1-9]'
for i in 1 2 3; do
    expect "Photos $i: one gallery window, talking to the gallery" "^SCR2 PHOTOS $i windows=1 gallery-conns=[1-9]"
    expect "Photos $i: the main screen is the same process (pid $pid), never restarted, alpd answers" \
        "^SCR2 PHOTOS $i .*active=active pid=$pid restarts=$base api=200"
    # Kept loaded out of sight until the lock (gallery.rs, photos.rs).
    expect "Photos $i, then Home: the one gallery window is kept, out of sight" "^SCR2 PHOTOS-HOME $i windows=1 gallery-window=false active=active pid=$pid restarts=$base"
    expect "Terminal $i: a window over the screen (no web process), the limited user's shell on the screen's pty, its home on the pool" \
        "^SCR2 TERM $i windows=0 shell=alp-user-shell@[0-9]+\\.service user=alp-user pty-screen=yes home=@apps/alp-user\\.img"
    expect "Terminal $i: the main screen is the same process, never restarted" \
        "^SCR2 TERM $i .*active=active pid=$pid restarts=$base api=200"
    expect "Terminal $i, ended by the system: no shell left, the window closed by itself, the screen the same" \
        "^SCR2 TERM-HOME $i windows=0 shells=0 terminal-window=false active=active pid=$pid restarts=$base"
done
expect "a pop-up is open on the signed-in screen" '^SCR2 DIALOG-OPEN .*open=true .*dialogs=1'
expect "locking closes it" '^SCR2 DIALOG-LOCKED .*open=false .*dialogs=0'
expect "locking ends the hidden gallery window" '^SCR2 LOCKED-WEB windows=0$'
expect "the Terminal home's limit is about 10 % of the pool; writing past it fails while the pool has room, and the photos still write" \
    '^SCR2 CAP pool=[0-9]+ limit=[0-9]+ ratio=ok write=enospc pool-room=yes photos=ok '
expect "podman's user units fail neither for the screen's user nor for the limited user" '^SCR2 PODMAN-UNITS kiosk=0 user=0 '
expect "no program but the user's listens on 20000-29999 (its firewall ports)" '^SCR2 PORTS20K others=0$'
expect "before the close: the home bound, the user's manager and processes running" '^SCR2 BEFORE-CLOSE home=bound manager=active procs=[1-9]'
expect "the archive closes with the user's things running and a Terminal start racing it" '^SCR2 CLOSED rc=0 '
expect "after the close: the home unbound, no manager, no Terminal, no process of the user" \
    '^SCR2 CLOSED rc=[0-9]+ home=none manager=(inactive|failed) shells=0 procs=0'
# Memory: the ceiling is on the session scope the screen really runs in
# (alp-screen-limits, 1536M) and nothing was killed for memory.
if grep -E '^SCR2 (PHOTOS|TERM) ' <<<"$out" | grep -qvE 'max=1610612736 oom=0'; then
    echo "FAIL: the screen's session has no 1536M memory ceiling, or a process was killed for memory" >&2; fail=1
else
    echo "ok:   the screen's session has its memory ceiling and nothing was killed for memory"
fi
expect "the screen has no session bus address (WebKit's sandbox died on it)" '^SCR2 SESSION-BUS-IN-SCREEN 0'
expect "no web window stopped by itself" '^SCR2 STOPPED-BY-ITSELF 0'
expect "after giving up, the text screen took over" '^SCR2 GAVE-UP screen=(failed|inactive) text=active'
expect "the text screen offers the normal screen back (s and Enter)" '^SCR2 HINT yes'
expect "s and Enter brought the graphical screen back" 'SCR2 BACK screen=active text=(inactive|failed)'
expect "Ctrl+Alt+F2 on the screen shows the maintenance login on tty2" 'SCR2 VT2 active=tty2 login=[1-9]'
expect "Ctrl+Alt+F1 from tty2 comes back to the same screen" 'SCR2 VT1 active=tty1 screen=active same=yes'
(( status == 0 )) || fail=1
if (( fail )); then
    grep -E 'SCR2 (BOOT|PRE|LOG|LIMITS|UNIT|CRASH)|SCREEN-|Last console' <<<"$out" | tr -d '\r' | tail -n 80 || true
    echo "FAIL: T-SCREEN-02" >&2
    exit 1
fi
echo "PASS: T-SCREEN-02"
