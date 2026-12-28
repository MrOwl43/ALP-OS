#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# T-SAFEDEL-01 (ADR 0097): a safe delete of the archive writes over every
# partition of its disk. A file as a loop device with two partitions, the
# second one encrypted, both full of a known text and random bytes: afterwards
# neither partition holds a byte that is not zero, and the partition table is
# still there, so a delete that was cut off can run again.
# Needs: cargo, sudo, cryptsetup, sfdisk, losetup.
set -euo pipefail
cd "$(dirname "$(realpath "$0")")/../.."
test=format::tests::a_safe_delete_writes_over_every_partition
bin=$(cargo test -p alp-live --lib --locked --no-run --message-format=json |
    python3 -I -c 'import json, sys
for line in sys.stdin:
    m = json.loads(line)
    if m.get("executable") and m["target"]["name"] == "alp_live": print(m["executable"])')
[[ -x $bin ]] || { echo "FAIL: T-SAFEDEL-01: the test program was not built" >&2; exit 1; }

w=$(mktemp -d)
loop=
# shellcheck disable=SC2329  # runs from the trap
cleanup() {
    [[ -z $loop ]] || sudo losetup -d "$loop" || true
    rm -rf "$w"
}
trap cleanup EXIT
mark=ALP-OLD-PHOTO-7d1c
truncate -s 400M "$w/disk"
printf 'label: gpt\nsize=200M\n,\n' | sfdisk -q "$w/disk"
loop=$(sudo losetup --show -P -f "$w/disk")
name=${loop#/dev/}
[[ $name == loop* ]]
[[ -e /sys/block/$name/${name}p2 ]] || sudo partx -a "$loop"
# In a container the device files do not come by themselves.
for p in 1 2; do
    [[ ! -e ${loop}p$p ]] || continue
    IFS=: read -r major minor <"/sys/block/$name/${name}p$p/dev"
    sudo mknod "${loop}p$p" b "$major" "$minor"
done
# 90 MiB of data, a gap, and the known text at the very end.
for p in 1 2; do
    size=$(sudo blockdev --getsize64 "${loop}p$p")
    { printf '%s' "$mark"; head -c 90M /dev/urandom; } | sudo dd of="${loop}p$p" bs=1M status=none
    printf '%s' "$mark" | sudo dd of="${loop}p$p" bs=1 seek=$((size - ${#mark})) conv=notrunc status=none
done
head -c 32 /dev/urandom >"$w/key"
sudo cryptsetup luksFormat -q --type luks2 --pbkdf pbkdf2 --pbkdf-force-iterations 1000 "${loop}p2" "$w/key"
sync
[[ $(grep -c "$mark" -a "$w/disk") -ge 1 ]] || { echo "FAIL: T-SAFEDEL-01: the old data is not on the disk" >&2; exit 1; }

sudo env ALP_TEST_LOOP="$name" "$bin" --ignored --exact "$test" | tee "$w/out"
grep -q '1 passed' "$w/out" || { echo "FAIL: T-SAFEDEL-01: the test did not run" >&2; exit 1; }
sync
for p in 1 2; do
    if ! sudo cmp -s -n "$(sudo blockdev --getsize64 "${loop}p$p")" "${loop}p$p" /dev/zero; then
        echo "FAIL: T-SAFEDEL-01: partition $p still holds old data" >&2
        exit 1
    fi
done
if grep -qa "$mark" "$w/disk"; then echo "FAIL: T-SAFEDEL-01: old text left on the disk" >&2; exit 1; fi
echo "PASS: T-SAFEDEL-01"
