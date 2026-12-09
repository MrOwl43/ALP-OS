#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Guest commands are single-quoted on purpose: they expand in the VM.
# shellcheck disable=SC2016
# T-INST-05: setup v3 (ADR 0034) with no password and one disk. CI only.
# Two sparse files in this script's own work directory (never a disk of
# this machine): ALPTARGET01 the system disk, ALPDATA02 a photos disk that
# goes away between the plan and the start.
# 1. On the installer stick, through alpd's API as the screen does
#    (tests/lib/setup-v3.sh): plan the system disk and the photos disk;
#    the photos disk is then unplugged (its PCI device removed in the
#    guest). Starting with that plan is refused and nothing is erased (the
#    system disk stays blank; the photos disk file never got a block).
#    The plan is made again with "this disk" only (photos on the system
#    disk), installed, prepared with protection "none" (no password, no
#    encryption, no words), finished.
# 2. First start of the installed disk with no network (every VM run has
#    none): nothing is asked; the archive opens on the system disk's own
#    alp-data partition (Btrfs, no LUKS), the record says encrypted =
#    false, the seed is gone, and a test file lands in the archive.
# Test data stays under 1 GB (owner rule until the beta).
#
# Usage: tests/vm/t-inst-05.sh <disk-image>
set -euo pipefail
here=$(dirname "$(realpath "$0")")
# shellcheck disable=SC1091
. "$here/../lib/qa.sh"
image=${1:?usage: t-inst-05.sh <disk-image>}
[[ -f $image ]] || { echo "FAIL: image not found: $image" >&2; exit 2; }

work=$(mktemp -d -p "$(dirname "$(realpath "$image")")" t-inst-05.XXXXXX)
trap 'rm -rf "$work"' EXIT
target="$work/target.raw" data="$work/data.raw"
# "This disk" holds the system and the photos: at least 64 GB
# (profiles/generic-x86_64.toml min_single_disk_bytes).
truncate -s 80G "$target"
truncate -s 40G "$data"

origin=http://127.0.0.1:8411
state_probe() { QA_HTTP_MAX=262144 qa_http_probe STATE GET /api/v1/live/state "$origin"; }

fail=0
expect() { # label, ERE, output
    if grep -qE -- "$2" <<<"$3"; then echo "ok:   $1"; else echo "FAIL: $1" >&2; fail=1; fi
}

# Part 1: the unplugged disk, then the install on one disk.
args="-drive if=none,id=tgt,format=raw,file=$target -device virtio-blk-pci,drive=tgt,serial=ALPTARGET01"
args+=" -drive if=none,id=dat,format=raw,file=$data -device virtio-blk-pci,drive=dat,serial=ALPDATA02"
# "-" stands for no password (protection none sends none).
probe="-/bin/bash -c \"echo $(base64 -w0 <"$here/../lib/setup-v3.sh") | base64 -d > /run/setup3.sh; SETUP3_DROP=ALPDATA02 bash /run/setup3.sh none - ALPTARGET01 ALPDATA02\""
status=0
out=$(ALP_RAM=${ALP_RAM:-2G} ALP_PROBE="$probe" ALP_PROBE_DELAY=10 ALP_QEMU_ARGS="$args" \
    "$here/run-vm.sh" "$image" 1200) || status=$?
echo "$out"
(( status == 0 )) || { echo "FAIL: T-INST-05 (installer VM run failed)" >&2; exit 1; }
expect "setup starts at the place step" '^SETUP3-PLACE-BEFORE "place":"choose"' "$out"
expect "the first plan erases the system and the photos disk" '^SETUP3-PLAN .*"erases":\[\{.*\},\{' "$out"
expect "the photos disk went away" '^SETUP3-DROPPED [a-z0-9]+ gone' "$out"
if grep -qE '^SETUP3-DROP-START "result":"ok"' <<<"$out"; then
    echo "FAIL: a plan with an unplugged disk was installed" >&2; fail=1
else
    expect "a plan with an unplugged disk is refused" '^SETUP3-DROP-(ANSWER|START) .*ALP-INST-[0-9]{3}' "$out"
fi
expect "nothing was written to the system disk" '^SETUP3-SYS-AFTER-DROP blank' "$out"
blocks=$(stat -c %b "$data")
if [[ $blocks == 0 ]]; then echo "ok:   nothing was written to the unplugged disk"; else echo "FAIL: the unplugged disk has $blocks blocks written" >&2; fail=1; fi
expect "the plan again, this disk only" '^SETUP3-PLAN-AGAIN-TOKEN yes' "$out"
expect "a stale token is refused" '^SETUP3-STALE "result":"ALP-INST-401"' "$out"
expect "installed" '^SETUP3-INSTALLED "result":"ok"' "$out"
expect "then the archive is prepared, still from the stick" '^SETUP3-PLACE-INSTALLED "place":"preparing"' "$out"
expect "prepared without words (no password, open files)" '^SETUP3-TARGET (ready|done)' "$out"
expect "closed" '^SETUP3-FINISH \{\}' "$out"
expect "restart next" '^SETUP3-PLACE-AFTER "place":"installed"' "$out"
expect "no mapping left open before the restart" '^SETUP3-MAPPERS 0' "$out"
(( fail == 0 )) || { echo "FAIL: T-INST-05" >&2; exit 1; }

# Part 2: first start of the installed disk, alone, no network.
export ALP_OVERLAY="$work/installed.qcow2" ALP_OVERLAY_SIZE=80G ALP_TPM=1 ALP_TPM_STATE="$work/tpm"
probe2='-/bin/bash -c "for i in $(seq 150); do mountpoint -q /var/lib/alp-pool/files && break; sleep 2; done; mountpoint -q /var/lib/alp-pool/files && echo POOL-OPEN=yes || echo POOL-OPEN=no"
-/bin/bash -c "journalctl -b -o cat --no-pager | grep -i pool | tail -12 | sed s/^/DIAG-LOG=/"
-/bin/bash -c "d=$(blkid -t PARTLABEL=alp-data -o device | head -1); echo MEMBER-DISK=$(lsblk -no PKNAME $d)"
-/bin/bash -c "d=$(blkid -t PARTLABEL=alp-data -o device | head -1); echo MEMBER=$(blkid -p -o value -s TYPE $d)/$(blkid -p -o value -s LABEL $d)"
-/bin/bash -c "d=$(blkid -t PARTLABEL=alp-data -o device | head -1); cryptsetup isLuks $d && echo MEMBER-LUKS=yes || echo MEMBER-LUKS=no"
-/bin/bash -c "test -e /var/lib/alp/firstboot-seed.toml && echo SEED=yes || echo SEED=no"
-/bin/bash -c "sed -n s/^encrypted/RECORD-ENCRYPTED/p /var/lib/alp/pool.toml"
-/bin/bash -c "ip -o route show default | grep -q . && echo NET=yes || echo NET=no"
'"$(state_probe)"'
-/bin/bash -c "head -c 50M /dev/urandom > /var/lib/alp-pool/files/t.bin && sync && sha256sum /var/lib/alp-pool/files/t.bin | sed s/^/SUM=/"'
out=$(ALP_DISK_SERIAL=ALPTARGET01 ALP_RAM=${ALP_RAM:-2G} ALP_PROBE="$probe2" ALP_PROBE_DELAY=5 \
    "$here/run-vm.sh" "$target" 900) || status=$?
echo "$out"
(( status == 0 )) || { echo "FAIL: T-INST-05 (first start failed)" >&2; exit 1; }
expect "no network at the first start" '^NET=no' "$out"
expect "the archive opened without a question" '^POOL-OPEN=yes' "$out"
expect "the archive is on the system disk itself" '^MEMBER-DISK=vda' "$out"
expect "the member holds our Btrfs directly" '^MEMBER=btrfs/alp-pool' "$out"
expect "no LUKS header (no password, no encryption)" '^MEMBER-LUKS=no' "$out"
expect "seed removed" '^SEED=no' "$out"
expect "record says not encrypted" '^RECORD-ENCRYPTED = false' "$out"
state=$(sed -n '/STATE-BEGIN/,/STATE-END/p' <<<"$out")
expect "the state says the files are not encrypted" '"encrypted":false' "$state"
expect "a test file lands in the archive" '^SUM=[0-9a-f]{64}' "$out"

(( fail == 0 )) || { echo "FAIL: T-INST-05" >&2; exit 1; }
echo "PASS: T-INST-05"
