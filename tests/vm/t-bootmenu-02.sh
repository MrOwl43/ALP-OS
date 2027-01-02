#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# T-BOOTMENU-02: the whole start as a computer does it, on a small and on a
# large screen: the firmware starts alp-menu, that starts the white menu in
# the size for the screen, the menu counts to the end by itself and starts
# the program of the ALP-OS icon (ADR 0090, 0108). A picture of the menu is
# saved for each screen as t-bootmenu-02-<width>.png beside the image, or in
# ALP_QA_OUT.
#
# Usage: tests/vm/t-bootmenu-02.sh <disk-image> [timeout-seconds]
set -euo pipefail
here=$(dirname "$(realpath "$0")")
image=${1:?usage: t-bootmenu-02.sh <disk-image> [timeout-seconds]}
command -v socat >/dev/null || { echo "FAIL: socat is not installed (needed for the QEMU screendump)" >&2; exit 2; }
outdir=${ALP_QA_OUT:-$(dirname "$(realpath "$image")")}
mkdir -p "$outdir"
work=$(mktemp -d)
watcher=
trap '[[ -z $watcher ]] || kill "$watcher" 2>/dev/null || true; rm -rf "$work"' EXIT
way=/sys/firmware/efi/efivars/AlpStartWay-1c78a88b-9a22-4e69-b3b3-6e2203fed994

# A picture every half second until one shows the menu (menu-seen.py).
watch_menu() { # socket, width, height, png
    while sleep 0.5; do
        printf 'screendump %s\n' "$work/now.ppm" | socat - "UNIX-CONNECT:$1" >/dev/null 2>&1 || continue
        python3 -I "$here/../lib/menu-seen.py" "$work/now.ppm" "$2" "$3" || continue
        python3 -I "$here/../lib/ppm2png.py" "$work/now.ppm" "$4" && return
    done
}

status=0
for screen in "1280 800" "2560 1440"; do
    read -r width height <<<"$screen"
    png=$outdir/t-bootmenu-02-$width.png
    rm -f "$png" "$work/sock"
    watch_menu "$work/sock" "$width" "$height" "$png" &
    watcher=$!
    out=$(ALP_PROBE="-/usr/bin/tail -c +5 $way" \
        ALP_QEMU_ARGS="-monitor unix:$work/sock,server,nowait -vga none -device VGA,edid=on,vgamem_mb=64,xres=$width,yres=$height" \
        "$here/run-vm.sh" "$image" "${2:-240}") || { echo "$out"; status=1; }
    kill "$watcher" 2>/dev/null || true
    wait "$watcher" 2>/dev/null || true
    watcher=
    # "without-menu-usual": ALP-OS started because the menu did not.
    if grep -Eq '(^|[^-])\busual\b' <<<"$out"; then
        echo "  ok: $width x $height: started by the menu's ALP-OS icon"
    else
        echo "  FAIL: $width x $height: the start did not go through the menu's ALP-OS icon" >&2
        status=1
    fi
    if [[ -s $png ]]; then
        echo "  ok: $width x $height: the white menu was seen ($png)"
    else
        echo "  FAIL: $width x $height: no picture with the white menu" >&2
        status=1
    fi
done
(( status == 0 )) && echo "PASS: T-BOOTMENU-02"
exit "$status"
