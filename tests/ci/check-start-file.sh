#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# check-start-file.sh <image.raw>: what the finished image starts from holds
# the parts that the start needs before the system is there (ADR 0075, 0088,
# 0090). Run by every image build (justfile, _build): a missing part would
# show only on a computer that is in trouble.
set -euo pipefail
image=$1
tests=$(dirname "$(realpath "$0")")/..
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
start=$(sfdisk -J "$image" | python3 -I -c '
import json, sys
t = json.load(sys.stdin)["partitiontable"]
print(*[p["start"] * t.get("sectorsize", 512) for p in t["partitions"] if p["type"].upper().startswith("C12A7328")])')
[[ $start =~ ^[0-9]+$ ]] || { echo "check-start-file: no single start partition in $image" >&2; exit 1; }
esp=$image@@$start
uki=$(mdir -b -i "$esp" ::/EFI/Linux | grep -i '\.efi$')
mcopy -n -i "$esp" "$uki" "$tmp/uki.efi"
need=(efivarfs usr/lib/alp/alp-own-root usr/lib/udev/rules.d/61-alp-own-root.rules
    usr/lib/alp/alp-early-start usr/lib/systemd/system/alp-early-watch.service
    usr/lib/systemd/system/emergency.service.d/50-alp.conf)
if mdir -b -i "$esp" ::/EFI/BOOT/refind.conf >/dev/null 2>&1; then
    # What BOOTX64.EFI starts (ADR 0108), and the menu's ALP-OS icon.
    mdir -b -i "$esp" ::/EFI/BOOT/refind_x64.efi ::/EFI/BOOT/alp-start.efi >/dev/null
fi
# With the loading screen: without these two it would come up as text.
if grep -qa 'splash plymouth\.' "$tmp/uki.efi"; then
    need+=(usr/bin/udevadm usr/lib/systemd/system/plymouth-start.service.d/50-alp.conf)
fi
python3 -I "$tests/vm/check-uki.py" modules "$tmp/uki.efi" "${need[@]}"
