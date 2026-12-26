#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# T-BOOT-01: the image boots headless (QEMU, OVMF) to alp-healthy.target, and
# the running root is the read-only EROFS filesystem on the dm-verity device
# with the roothash on the kernel command line. Before booting, it checks that
# the boot menu editor is disabled in the ESP's loader.conf, the menu shows,
# the start file has the "safe graphics" entry, and the "older Macs" entry
# matches the start file (ADR 0030).
#
# Usage: tests/vm/t-boot-01.sh <disk-image> [timeout-seconds | --print-probe]
# Env:   ALP_SHARED_OUT=<file>  use this probe output instead of booting
set -euo pipefail
here=$(dirname "$(realpath "$0")")
image=${1:?usage: t-boot-01.sh <disk-image> [timeout-seconds]}

probe=$'/usr/bin/findmnt -no SOURCE,FSTYPE,OPTIONS /\n/bin/cat /proc/cmdline'
probe+=$'\n/bin/systemctl show -p Requires boot-complete.target'
# The initrd is not probed: it has no repart.d definitions, so its
# systemd-repart (if present) has nothing to do.
probe+=$'\n-/bin/systemctl is-enabled systemd-repart.service'
if [[ ${2:-} == --print-probe ]]; then printf '%s\n' "$probe"; exit 0; fi

esp_offset=$(sfdisk --json "$image" | python3 -I -c '
import json, sys
parts = [p for p in json.load(sys.stdin)["partitiontable"]["partitions"]
         if p["type"].upper() == "C12A7328-F81F-11D2-BA4B-00A0C93EC93B"]
print(parts[0]["start"] * 512 if len(parts) == 1 else "")')
[[ -n $esp_offset ]] || { echo "FAIL: no single ESP in $image" >&2; exit 1; }
if mtype -i "$image@@$esp_offset" ::/loader/loader.conf | grep -qE '^editor[[:space:]]+no'; then
    echo "  ok: boot menu editor disabled (loader.conf)"
else
    echo "FAIL: loader.conf on the ESP does not say 'editor no'" >&2; exit 1
fi
# Field bug 0.2.7 (old laptops, blinking cursor): the menu shows, and the
# start file has the "safe graphics" entry (UKI profile with nomodeset).
if mtype -i "$image@@$esp_offset" ::/loader/loader.conf | grep -qE '^timeout[[:space:]]+[1-9]'; then
    echo "  ok: boot menu shows (loader.conf timeout)"
elif refind=$(mtype -i "$image@@$esp_offset" ::/EFI/BOOT/refind.conf 2>/dev/null) &&
    grep -qE '^timeout 10$' <<<"$refind" && grep -qE '^hideui .*editor' <<<"$refind" &&
    grep -qxF 'include safe.conf' <<<"$refind" &&
    mtype -i "$image@@$esp_offset" ::/EFI/BOOT/safe.conf | grep -qF nomodeset &&
    mtype -i "$image@@$esp_offset" ::/loader/loader-installed.conf | grep -qE '^timeout[[:space:]]+[1-9]'; then
    # ADR 0065: the icon menu (rEFInd) shows instead, with no option
    # editor, a safe graphics entry, and the text menu kept for installs.
    echo "  ok: icon boot menu shows (refind.conf), text menu kept for installs"
else
    echo "FAIL: loader.conf on the ESP has no menu timeout" >&2; exit 1
fi
uki_name=$(mdir -b -i "$image@@$esp_offset" ::/EFI/Linux | grep -i '\.efi$' | head -1)
[[ -n $uki_name ]] || { echo "FAIL: no start file in the ESP's EFI/Linux" >&2; exit 1; }
uki_copy=$(mktemp)
trap 'rm -f "$uki_copy"' EXIT
mcopy -o -n -i "$image@@$esp_offset" "$uki_name" "$uki_copy"
# The profile's own command line (the kernel also contains "nomodeset").
python3 -I "$here/check-uki.py" profile "$uki_copy" safe-graphics nomodeset || exit 1
python3 -I "$here/check-uki.py" profile "$uki_copy" errors-only loglevel=3 || exit 1
# The early firmware console (its own font) only in the diagnosis entry;
# the normal entries keep one console font (tests/ci/check-boot.sh).
python3 -I "$here/check-uki.py" profile "$uki_copy" errors-only earlycon=efifb || exit 1
# The initrd finds the root on common disks (image/mkosi.conf
# KernelInitrdModules=; the start file must stay small for old firmware).
python3 -I "$here/check-uki.py" modules "$uki_copy" sd_mod usb_storage uas xhci_pci nvme ahci \
    mmc_block sdhci_pci dm_verity erofs virtio_blk hv_storvsc vmw_pvscsi \
    usr/lib/alp/alp-own-root usr/lib/udev/rules.d/61-alp-own-root.rules \
    efivarfs usr/lib/alp/alp-early-start || exit 1
# The "ALP-OS (older Macs)" entry (ADR 0030): the same kernel, initrd and
# command line as the start file, byte for byte, through initrd=.
mac_dir=$(mktemp -d)
trap 'rm -f "$uki_copy"; rm -rf "$mac_dir"' EXIT
for f in /loader/entries/alp-os-older-macs.conf /EFI/alp-os-mac/linux.efi /EFI/alp-os-mac/initrd; do
    mcopy -o -n -i "$image@@$esp_offset" "::$f" "$mac_dir/${f##*/}" ||
        { echo "FAIL: the ESP has no $f (older-Macs entry)" >&2; exit 1; }
done
python3 -I "$here/check-uki.py" older-macs "$uki_copy" "$mac_dir/alp-os-older-macs.conf" \
    "$mac_dir/linux.efi" "$mac_dir/initrd" || exit 1
rm -f "$uki_copy"
rm -rf "$mac_dir"

if [[ -n ${ALP_SHARED_OUT:-} ]]; then
    # Shared boot (tests/vm/t-core.sh): the probe output is already there.
    out=$(<"$ALP_SHARED_OUT")
else
    out=$(ALP_PROBE=$probe \
        "$here/run-vm.sh" "$image" "${2:-180}") || { echo "$out"; echo "FAIL: T-BOOT-01" >&2; exit 1; }
fi
echo "$out"

status=0
check() { # description, ERE that must appear in the probe output
    if grep -qE "$2" <<<"$out"; then echo "  ok: $1"; else echo "  FAIL: $1" >&2; status=1; fi
}
check "root is /dev/mapper/root (dm-verity)" '/dev/mapper/root[[:space:]]+erofs'
check "root is mounted read-only" '/dev/mapper/root[[:space:]]+erofs[[:space:]]+ro[,[:space:]]'
check "kernel command line carries roothash" 'roothash=[0-9a-f]{64}'
check "boot-complete.target requires alp-healthy.target" 'Requires=.*alp-healthy\.target'
check "systemd-repart never runs at boot" 'masked|No such file|not-found'
(( status == 0 )) && echo "PASS: T-BOOT-01"
exit "$status"
