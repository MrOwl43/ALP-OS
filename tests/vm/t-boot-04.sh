#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# T-BOOT-04: the image starts on an older laptop's processor. Field report 0.2.81 and 0.2.86 (a 2011 MacBook Pro, Sandy Bridge,
# no AVX2): "No working init found" right after the kernel starts, in every
# boot menu entry. The other VM tests use the build machine's own processor
# this one uses QEMU's SandyBridge model (no AVX2, BMI or FMA). The image
# stays on virtio: OVMF did not boot it as an xHCI USB stick ("Boot0002 ...
# USB HARDDRIVE: Not Found", 2026-11-30); run-vm.sh keeps ALP_DISK_BUS=usb
# for trying that again.
# Pass = alp-healthy.target is reached; on failure the last console lines
# (with the kernel's own reason) are printed.
#
# Usage: tests/vm/t-boot-04.sh <disk-image> [timeout-seconds]
set -euo pipefail
here=$(dirname "$(realpath "$0")")
image=${1:?usage: t-boot-04.sh <disk-image> [timeout-seconds]}
timeout_s=${2:-600}
[[ -f $image ]] || { echo "FAIL: image not found: $image" >&2; exit 2; }

status=0
out=$(ALP_CPU=${ALP_CPU:-SandyBridge} ALP_DISK_BUS=${ALP_DISK_BUS:-virtio} ALP_RAM=${ALP_RAM:-4G} \
    "$here/run-vm.sh" "$image" "$timeout_s" 2>&1) || status=$?
if (( status == 0 )); then
    grep -E '^TIMING:' <<<"$out" || true
    echo "PASS: T-BOOT-04 (SandyBridge processor)"
    exit 0
fi
tail -60 <<<"$out" | tr -d '\r' >&2
grep -iE 'initramfs|failed to execute|no working init|invalid opcode|trap invalid|kernel panic' <<<"$out" | head -20 >&2 || true
echo "FAIL: T-BOOT-04 (SandyBridge processor)" >&2
exit 1
