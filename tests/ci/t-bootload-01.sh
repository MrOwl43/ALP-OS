#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# T-BOOTLOAD-01: the loading screen's theme (image/bootload, ADR 0075) in
# the real Plymouth, in a window on a virtual display: the picture shows, the
# steps get their lines, D opens and closes the details, and it ends when it
# is told to. No computer is started here; that needs a real one.
# Needs plymouth, plymouth-x11, xvfb, xdotool and ImageMagick. Without them it
# checks the theme's files and the small initrd only.
#
# T_BOOTLOAD_KEEP=<folder> keeps the pictures.
set -euo pipefail
cd "$(dirname "$(realpath "$0")")/../.."
tmp=$(mktemp -d)
pids=()
theme=/usr/share/plymouth/themes/alp
clean() {
    for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done
    rm -rf "$tmp"
    if [[ -n ${ours:-} ]]; then rm -rf "$theme" /etc/plymouth/plymouthd.conf; fi
}
trap clean EXIT
bad() { echo "FAIL: $1" >&2; exit 1; }

# The files, and the initrd as the kernel reads it.
mkdir -p "$tmp/files" "$tmp/root/usr/sbin" "$tmp/root/usr/lib/systemd/system" "$tmp/art" "$tmp/initrd"
image/bootload/stage.py "$tmp/files"
touch "$tmp/root/usr/sbin/plymouthd"
chmod +x "$tmp/root/usr/sbin/plymouthd"
build() { SOURCE_DATE_EPOCH=1700000000 BUILDROOT="$tmp/root" ARTIFACTDIR="$tmp/art" image/bootload/stage.py final; }
if build >/dev/null 2>&1; then bad "a step without its unit was accepted"; fi
for u in systemd-timesyncd systemd-networkd alp-live-report alpd alp-screen; do
    touch "$tmp/root/usr/lib/systemd/system/$u.service"
done
build >/dev/null
(cd "$tmp/initrd" && cpio --quiet -idm <"$tmp/art/io.mkosi.initrd/50-alp-loading-screen.cpio")
diff -r "$tmp/files" "$tmp/initrd" || bad "the start file's copy differs"
for u in alp-live-report alpd; do [[ -f image/units/$u.service ]] || bad "$u.service is gone"; done
echo "  ok: the theme, its pictures and its small initrd"

for c in plymouthd plymouth Xvfb xdotool import compare; do
    command -v "$c" >/dev/null || { echo "PASS: T-BOOTLOAD-01 (files only: no $c here)"; exit 0; }
done
[[ $(id -u) == 0 ]] || { echo "PASS: T-BOOTLOAD-01 (files only: Plymouth needs root)"; exit 0; }
[[ -z $(pgrep -x plymouthd) ]] || bad "a plymouthd is running already"
if [[ ! -e $theme ]]; then ours=1; fi
mkdir -p "$theme" /etc/plymouth
cp -r "$tmp/files$theme/." "$theme/"
cp "$tmp/files/etc/plymouth/plymouthd.conf" /etc/plymouth/

run() { # <width>x<height>
    # Xvfb picks a free display and says which.
    mkfifo "$tmp/n"; exec {n}<>"$tmp/n"; rm "$tmp/n"
    Xvfb -displayfd "$n" -screen 0 "$1x24" >/dev/null 2>&1 & pids+=($!)
    read -r -t 20 -u "$n" d || bad "no virtual display"
    export DISPLAY=:$d
    python3 -I - "$tmp/tty" <<'PY' & pids+=($!)
import os, sys, time
m, s = os.openpty()
open(sys.argv[1] + ".new", "w").write(os.ttyname(s))
os.rename(sys.argv[1] + ".new", sys.argv[1])
time.sleep(120)
PY
    for _ in $(seq 50); do [[ -s $tmp/tty ]] && break; sleep 0.1; done
    plymouthd --no-daemon --mode=boot --tty="$(cat "$tmp/tty")" \
        --kernel-command-line="quiet splash plymouth.ignore-serial-consoles plymouth.nolog plymouth.force-scale=1" \
        >"$tmp/log" 2>&1 & daemon=$!; pids+=("$daemon")
    for _ in $(seq 50); do timeout 2 plymouth --ping 2>/dev/null && break; sleep 0.1; done
    timeout 5 plymouth show-splash
    sleep 1.5
}
shot() { import -window root "$tmp/$1.png"; if [[ -n ${T_BOOTLOAD_KEEP:-} ]]; then cp "$tmp/$1.png" "$T_BOOTLOAD_KEEP/"; fi; }
pixel() { convert "$tmp/$1.png" -format "%[hex:p{$2,$3}]" info: | cut -c1-6; }
blue() { convert "$tmp/$1.png" -crop "$2" +repage -fill black +opaque '#0071e3' -fill white -opaque '#0071e3' -format '%[fx:int(mean*w*h+0.5)]' info:; }
ready() { timeout 3 plymouth update --status="$1"; sleep "${2:-0.3}"; }
end() {
    timeout 5 plymouth quit
    for _ in $(seq 50); do kill -0 "$daemon" 2>/dev/null || return 0; sleep 0.1; done
    bad "Plymouth did not end"
}

run 1366x768
shot start
[[ $(pixel start 5 5) == FFFFFF ]] || bad "the page is not white"
[[ $(pixel start 640 285) == 3584E4 ]] || bad "no logo"
first=$(blue start 420x8+473+446)
ready systemd-veritysetup@root.service; ready sysroot.mount; ready some-other.service; ready alpd.service 1.5
shot steps
later=$(blue steps 420x8+473+446)
(( later > first + 500 && later < 420 * 8 )) || bad "the bar did not follow the steps ($first, $later)"
xdotool key d; sleep 0.7
shot open
[[ $(pixel open 370 440) == FAFBFC ]] || bad "D did not open the details"
green=$(convert "$tmp/open.png" -crop 640x190+363+365 +repage -fill black +opaque '#1e8e3e' -format '%[fx:mean>0]' info:)
[[ $green == 1 ]] || bad "no OK in the details"
xdotool key d; sleep 0.7
shot closed
[[ $(pixel closed 370 440) == FFFFFF ]] || bad "D did not close the details"
[[ $(grep -ciE 'parse|error|backtrace' "$tmp/log") == 0 ]] || { cat "$tmp/log" >&2; bad "Plymouth reported a fault"; }
end
echo "  ok: 1366x768: picture, steps, details with D, end"
for size in 1280x800:103 1920x1080:154 3840x2160:310; do
    rm -f "$tmp/tty"
    run "${size%:*}"
    shot "${size%:*}"
    end
    box=$(convert "$tmp/${size%:*}.png" -fill black +opaque '#3584E4' -trim -format '%w %[fx:page.x+w/2]' info:)
    wide=${size%x*}
    # shellcheck disable=SC2086  # two numbers
    python3 -I - ${box} "${size#*:}" "$wide" <<'PY' || bad "$size: the logo is not in its place ($box)"
import sys
w, middle, want, screen = (float(a) for a in sys.argv[1:])
sys.exit(not (abs(w - want) <= 4 and abs(middle - screen / 2) <= 3))
PY
    echo "  ok: ${size%:*}"
done
# A start that failed (ADR 0090): the page of each message, nothing left of
# the bar and the details, and other programs' messages change nothing.
ink() { convert "$tmp/$1.png" -crop "$2" +repage -format '%[fx:int((1-mean)*w*h+0.5)]' info:; }
rm -f "$tmp/tty"
run 1366x768
xdotool key d; sleep 0.5
timeout 3 plymouth display-message --text="something else"; sleep 0.5
shot other
[[ $(pixel other 370 440) == FAFBFC ]] || bad "a strange message changed the page"
last=''
for page in try1 try2 try3 stop end; do
    case $page in try?) say="Trying again (${page#try} of 3)" ;; stop) say="ALP-OS did not start" ;; end) say="ALP-OS could not start" ;; esac
    timeout 3 plymouth display-message --text="$say"; sleep 0.7
    xdotool key d; sleep 0.3
    shot "failed-$page"
    [[ $(pixel "failed-$page" 640 245) == 3584E4 ]] || bad "$page: no logo"
    (( $(ink "failed-$page" 900x40+233+349) > 500 && $(ink "failed-$page" 900x87+233+404) > 500 )) || bad "$page: no words"
    (( $(ink "failed-$page" 1366x268+0+500) == 0 )) || bad "$page: something of the details is left"
    now=$(convert "$tmp/failed-$page.png" -format '%#' info:)
    [[ $now != "$last" ]] || bad "$page: the same page as before"
    last=$now
done
timeout 3 plymouth display-message --text="Starting ALP-OS"; sleep 0.7
shot again
[[ $(pixel again 370 440) == FAFBFC && $(blue again 420x8+473+276) -gt 0 ]] || bad "the loading screen did not come back"
[[ $(grep -ciE 'parse|error|backtrace' "$tmp/log") == 0 ]] || { cat "$tmp/log" >&2; bad "Plymouth reported a fault"; }
end
echo "  ok: the pages of a start that failed"
echo "PASS: T-BOOTLOAD-01"
