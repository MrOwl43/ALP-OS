#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# T-BOOT-05: the "ALP-OS (older Macs)" boot menu entry starts the system
# (ADR 0030, docs/research/macbook-uki-initrd-corrupt.md). Field report
# 0.2.86 (MacBookPro8,1): "Initramfs unpacking failed: ZSTD-compressed data
# is corrupt" in every UKI entry. This entry starts the UKI's own kernel and
# initrd through the kernel's initrd= path, which loads the initrd below
# 2 GB when it can.
#
# A copy of the image gets a test-only loader.conf line `default
# alp-os-older-macs.conf` (the image under test is not changed), and boots
# like T-BOOT-04 (SandyBridge processor, virtio disk) with 6 GB of memory, so
# there is memory above 4 GB. Pass = alp-healthy.target is reached, the
# kernel's command line has the entry's initrd= word (so this entry was
# started), and the kernel reports the initrd (RAMDISK) below 2 GB.
#
# Usage: tests/vm/t-boot-05.sh <disk-image> [timeout-seconds]
set -euo pipefail
here=$(dirname "$(realpath "$0")")
image=${1:?usage: t-boot-05.sh <disk-image> [timeout-seconds]}
timeout_s=${2:-600}
[[ -f $image ]] || { echo "FAIL: image not found: $image" >&2; exit 2; }
export MTOOLS_SKIP_CHECK=1
entry=alp-os-older-macs.conf
initrd_word='initrd=\EFI\alp-os-mac\initrd'

esp_offset=$(sfdisk --json "$image" | python3 -I -c '
import json, sys
parts = [p for p in json.load(sys.stdin)["partitiontable"]["partitions"]
         if p["type"].upper() == "C12A7328-F81F-11D2-BA4B-00A0C93EC93B"]
print(parts[0]["start"] * 512 if len(parts) == 1 else "")')
[[ -n $esp_offset ]] || { echo "FAIL: no single ESP in $image" >&2; exit 1; }

# The copy sits next to the image (the same disk; sparse, so it costs little).
work=$(mktemp -d -p "$(dirname "$(realpath "$image")")" t-boot-05.XXXXXX)
trap 'rm -rf "$work"' EXIT
cp --sparse=always --reflink=auto "$image" "$work/disk.raw"
esp="$work/disk.raw@@$esp_offset"
mtype -i "$esp" "::/loader/entries/$entry" >/dev/null ||
    { echo "FAIL: the ESP has no /loader/entries/$entry" >&2; exit 1; }
mtype -i "$esp" ::/loader/loader.conf | tr -d '\r' | grep -v '^default[[:space:]]' >"$work/loader.conf"
printf 'default %s\n' "$entry" >>"$work/loader.conf"
mcopy -o -i "$esp" "$work/loader.conf" ::/loader/loader.conf

# Read in the guest once alp-healthy.target is reached: the command line
# the kernel got and where it put the initrd. (The serial log does not
# carry the kernel's notices: run-vm.sh keeps them off the console.)
# sed, not sh's echo: dash's echo turns the "\a" of "\alp-os-mac" into a bell.
probe='/usr/bin/sed "s/^/CMDLINE: /" /proc/cmdline
/bin/sh -c "dmesg | grep -m1 RAMDISK:"'
status=0
out=$(ALP_CPU=${ALP_CPU:-SandyBridge} ALP_DISK_BUS=${ALP_DISK_BUS:-virtio} ALP_RAM=${ALP_RAM:-6G} \
    ALP_PROBE=$probe \
    "$here/run-vm.sh" "$work/disk.raw" "$timeout_s" 2>&1) || status=$?
if (( status != 0 )); then
    tail -60 <<<"$out" | tr -d '\r' >&2
    grep -iE 'initramfs|initrd|no working init|kernel panic' <<<"$out" | head -20 >&2 || true
    echo "FAIL: T-BOOT-05 (older-Macs entry did not reach alp-healthy.target)" >&2
    exit 1
fi
grep -E '^TIMING:|CMDLINE:|roothash=|RAMDISK:' <<<"$out" || true

check() { # description, command...
    local what=$1; shift
    if "$@"; then echo "  ok: $what"; else echo "  FAIL: $what" >&2; status=1; fi
}
cmdline=$(grep -m1 -oE 'CMDLINE: .*' <<<"$out" | tr -d '\r' || true)
# shellcheck disable=SC2329  # called through check
has_word() { [[ " $cmdline " == *" $1 "* ]]; }
check "started by the older-Macs entry ($initrd_word on the command line)" has_word "$initrd_word"
check "command line carries the dm-verity roothash" grep -qE 'roothash=[0-9a-f]{64}' <<<"$cmdline"
# "RAMDISK: [mem 0x7f6b1000-0x7fffefff]" (arch/x86/kernel/setup.c).
ramdisk_end=$(grep -m1 -oE 'RAMDISK: \[mem 0x[0-9a-f]+-0x[0-9a-f]+\]' <<<"$out" | grep -oE '0x[0-9a-f]+\]$' | tr -d ']' || true)
# shellcheck disable=SC2329  # called through check
below_2g() { [[ -n $ramdisk_end ]] && (( ramdisk_end < 0x80000000 )); }
check "initrd loaded below 2 GB (RAMDISK end ${ramdisk_end:-not reported})" below_2g
(( status == 0 )) && echo "PASS: T-BOOT-05 (older-Macs entry)"
exit "$status"
