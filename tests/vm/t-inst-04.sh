#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Guest commands are single-quoted on purpose: they expand in the VM.
# shellcheck disable=SC2016
# T-INST-04: install with no encryption (ADR 0029 decision 3). CI only. Two
# sparse 40 GiB files in this script's own work directory (never a disk of
# this machine): ALPTARGET01 system disk, ALPDATA02 a dedicated data disk.
# 1. The installer image installs the system disk only (--system <target>;
#    the photos disk is chosen at the first start, ADR 0032).
# 2. First start: password with protection "console" (the files are not
#    encrypted), then the data disk is chosen and prepared through the API
#    (first_start, as the screen does), then archive/create-pool. Passes
#    when the alp-data
#    partition holds Btrfs labelled alp-pool directly (no LUKS header, no
#    /dev/mapper/alp-pool-*), the record says encrypted = false, the seed is
#    gone, state.archive.encrypted is false, recovery/create answers
#    recovery.not_encrypted (no recovery step), and a test file lands in
#    the archive.
# 3. Restart: the pool opens by itself without a key; the file is intact.
# 4. The system disk is lost: install on a new blank disk (system only);
#    at the first start the data disk is chosen as the old archive to open
#    (first_start with reopen, never erased). The first start never asks
#    for recovery words (state pool is not "reopen"); create-pool mounts
#    the old archive as it is, the record says encrypted = false and the
#    file is intact.
# Test data stays under 1 GB (owner rule until the beta).
#
# Usage: tests/vm/t-inst-04.sh <disk-image>
set -euo pipefail
here=$(dirname "$(realpath "$0")")
# shellcheck disable=SC1091
. "$here/../lib/qa.sh"
image=${1:?usage: t-inst-04.sh <disk-image>}
[[ -f $image ]] || { echo "FAIL: image not found: $image" >&2; exit 2; }

work=$(mktemp -d -p "$(dirname "$(realpath "$image")")" t-inst-04.XXXXXX)
trap 'rm -rf "$work"' EXIT
target="$work/target.raw" data="$work/data.raw"
truncate -s 40G "$target"
truncate -s 40G "$data"

origin=http://127.0.0.1:8411
pw=alpha-test-password-4
post() { qa_http_probe "$1" POST "$2" "$origin" "$3"; }
state_probe() { QA_HTTP_MAX=262144 qa_http_probe STATE GET /api/v1/live/state "$origin"; }

fail=0
expect() { # label, ERE, output
    if grep -qE -- "$2" <<<"$3"; then echo "ok:   $1"; else echo "FAIL: $1" >&2; fail=1; fi
}

# Part 1: install.
args="-drive if=none,id=tgt,format=raw,file=$target -device virtio-blk-pci,drive=tgt,serial=ALPTARGET01"
args+=" -drive if=none,id=dat,format=raw,file=$data -device virtio-blk-pci,drive=dat,serial=ALPDATA02"
probe='-/usr/bin/sh -c "n() { basename $(readlink -f /dev/disk/by-id/virtio-$1); }; t=$(n ALPTARGET01); tok=$(/usr/bin/alp-installer plan --system $t | grep -o confirm_token.:.[0-9a-f]* | cut -c17-); /usr/bin/alp-installer install --system $t --confirm-erase $t --confirm-token $tok"'
status=0
out=$(ALP_RAM=${ALP_RAM:-2G} ALP_PROBE="$probe" ALP_PROBE_DELAY=10 ALP_QEMU_ARGS="$args" \
    "$here/run-vm.sh" "$image" 900) || status=$?
echo "$out"
(( status == 0 )) || { echo "FAIL: T-INST-04 (installer VM run failed)" >&2; exit 1; }
expect "installer finished" '^RESULT ok' "$out"
(( fail == 0 )) || { echo "FAIL: T-INST-04" >&2; exit 1; }
choose() { # this | data <serial>... | reopen <serial>...: one probe line
    printf '%s' "-/bin/bash -c \"echo $(base64 -w0 <"$here/../lib/choose-disks.sh") | base64 -d > /run/choose.sh; bash /run/choose.sh $*\""
}

# Parts 2-3 boot the installed disk; its overlay and the TPM state are kept.
export ALP_OVERLAY="$work/installed.qcow2" ALP_OVERLAY_SIZE=40G ALP_TPM=1 ALP_TPM_STATE="$work/tpm"
with_data="-drive if=none,id=dat,format=raw,file=$data -device virtio-blk-pci,drive=dat,serial=ALPDATA02"
wait_open='-/bin/bash -c "for i in $(seq 150); do mountpoint -q /var/lib/alp-pool/files && break; sleep 2; done; mountpoint -q /var/lib/alp-pool/files && echo POOL-OPEN=yes || echo POOL-OPEN=no"'
show='-/bin/bash -c "d=$(blkid -t PARTLABEL=alp-data -o device | head -1); echo MEMBER=$(blkid -p -o value -s TYPE $d)/$(blkid -p -o value -s LABEL $d)"
-/bin/bash -c "d=$(blkid -t PARTLABEL=alp-data -o device | head -1); cryptsetup isLuks $d && echo MEMBER-LUKS=yes || echo MEMBER-LUKS=no"
-/bin/bash -c "ls /dev/mapper/alp-pool-* >/dev/null 2>&1 && echo POOL-MAPPER=yes || echo POOL-MAPPER=no"
-/bin/bash -c "btrfs filesystem df /run/alp/pool | sed s/^/DF=/"
-/bin/bash -c "findmnt -no OPTIONS /run/alp/pool | tr , \"\\n\" | grep -qx ro && echo POOL-RO=yes || echo POOL-RO=no"
-/bin/bash -c "test -e /var/lib/alp/firstboot-seed.toml && echo SEED=yes || echo SEED=no"
-/bin/bash -c "sed -n s/^encrypted/RECORD-ENCRYPTED/p /var/lib/alp/pool.toml"'

# Part 2: first start, protection "console".
probe2="$(QA_HTTP_TIMEOUT=90 post SETUP /api/v1/live/password/setup "{\"password\":\"$pw\",\"protection\":\"console\"}")
$(choose data ALPDATA02)
$(QA_HTTP_TIMEOUT=30 post POOL /api/v1/live/archive/create-pool '')
$wait_open
-/bin/bash -c \"journalctl -b -o cat --no-pager | grep -iE 'pool|ALP-STO' | tail -12 | sed s/^/DIAG-LOG=/\"
$show
$(state_probe)
$(QA_HTTP_TIMEOUT=30 post REC /api/v1/live/recovery/create "{\"password\":\"$pw\"}")
-/bin/bash -c \"head -c 100M /dev/urandom > /var/lib/alp-pool/files/t.bin && sync && sha256sum /var/lib/alp-pool/files/t.bin | sed s/^/SUM=/\""
out=$(ALP_DISK_SERIAL=ALPTARGET01 ALP_RAM=${ALP_RAM:-2G} ALP_PROBE="$probe2" ALP_PROBE_DELAY=5 ALP_QEMU_ARGS="$with_data" \
    "$here/run-vm.sh" "$target" 900) || status=$?
echo "$out"
(( status == 0 )) || { echo "FAIL: T-INST-04 (first start failed)" >&2; exit 1; }
expect "the first start waits for the photos disk" '^CHOOSE-POOL-BEFORE "pool":"choose"' "$out"
expect "a plan the person did not confirm is refused" '^CHOOSE-STALE "result":"ALP-INST-401"' "$out"
expect "the data disk was prepared" '^CHOOSE-RESULT "result":"ok"' "$out"
expect "create-pool accepted" '"job"' "$(sed -n '/POOL-BEGIN/,/POOL-END/p' <<<"$out")"
expect "pool opened" '^POOL-OPEN=yes' "$out"
expect "the member holds our Btrfs directly" '^MEMBER=btrfs/alp-pool' "$out"
expect "no LUKS header on the member" '^MEMBER-LUKS=no' "$out"
expect "no LUKS mapping" '^POOL-MAPPER=no' "$out"
expect "one disk is dup" '^DF=Data, DUP' "$out"
expect "seed removed" '^SEED=no' "$out"
expect "record says not encrypted" '^RECORD-ENCRYPTED = false' "$out"
state=$(sed -n '/STATE-BEGIN/,/STATE-END/p' <<<"$out")
expect "the state says the files are not encrypted" '"encrypted":false' "$state"
expect "no recovery code for unencrypted files" '"recovery.not_encrypted"' \
    "$(sed -n '/REC-BEGIN/,/REC-END/p' <<<"$out")"
sum=$(sed -n 's/^SUM=\([0-9a-f]\{64\}\).*/\1/p' <<<"$out" | head -1)
if [[ -n $sum ]]; then echo "ok:   test file written"; else echo "FAIL: test file written" >&2; fail=1; fi
(( fail == 0 )) || { echo "FAIL: T-INST-04" >&2; exit 1; }

# Part 3: restart; the pool opens by itself, without a key.
probe3="$wait_open
$show
-/bin/bash -c \"sha256sum /var/lib/alp-pool/files/t.bin | sed s/^/SUM=/\""
out=$(ALP_DISK_SERIAL=ALPTARGET01 ALP_RAM=${ALP_RAM:-2G} ALP_PROBE="$probe3" ALP_PROBE_DELAY=5 ALP_QEMU_ARGS="$with_data" \
    "$here/run-vm.sh" "$target" 900) || status=$?
echo "$out"
(( status == 0 )) || { echo "FAIL: T-INST-04 (restart failed)" >&2; exit 1; }
expect "pool opened after restart" '^POOL-OPEN=yes' "$out"
expect "read-write after restart" '^POOL-RO=no' "$out"
expect "still no LUKS mapping" '^POOL-MAPPER=no' "$out"
expect "file intact after restart" "^SUM=$sum" "$out"
(( fail == 0 )) || { echo "FAIL: T-INST-04" >&2; exit 1; }

# Part 4: the system disk is lost. A new blank system disk, the same data
# disk: install with --reopen (never erased), then the first start opens
# the unencrypted archive without words.
target2="$work/target2.raw"
truncate -s 40G "$target2"
args="-drive if=none,id=tgt,format=raw,file=$target2 -device virtio-blk-pci,drive=tgt,serial=ALPTARGET04 $with_data"
probe='-/usr/bin/sh -c "n() { basename $(readlink -f /dev/disk/by-id/virtio-$1); }; t=$(n ALPTARGET04); tok=$(/usr/bin/alp-installer plan --system $t | grep -o confirm_token.:.[0-9a-f]* | cut -c17-); /usr/bin/alp-installer install --system $t --confirm-erase $t --confirm-token $tok"'
out=$(ALP_OVERLAY='' ALP_OVERLAY_SIZE='' ALP_TPM='' ALP_RAM=${ALP_RAM:-2G} ALP_PROBE="$probe" ALP_PROBE_DELAY=10 ALP_QEMU_ARGS="$args" \
    "$here/run-vm.sh" "$image" 900) || status=$?
echo "$out"
(( status == 0 )) || { echo "FAIL: T-INST-04 (reopen install failed)" >&2; exit 1; }
expect "reopen install finished" '^RESULT ok' "$out"
(( fail == 0 )) || { echo "FAIL: T-INST-04" >&2; exit 1; }

export ALP_OVERLAY="$work/installed2.qcow2" ALP_TPM_STATE="$work/tpm2"
probe5="$(QA_HTTP_TIMEOUT=90 post SETUP /api/v1/live/password/setup "{\"password\":\"$pw\",\"protection\":\"console\"}")
$(choose reopen ALPDATA02)
$(state_probe)
$(QA_HTTP_TIMEOUT=30 post POOL /api/v1/live/archive/create-pool '')
$wait_open
-/bin/bash -c \"journalctl -b -o cat --no-pager | grep -iE 'reopen|pool|ALP-STO' | tail -12 | sed s/^/DIAG-LOG=/\"
$show
-/bin/bash -c \"sha256sum /var/lib/alp-pool/files/t.bin | sed s/^/SUM=/\""
out=$(ALP_DISK_SERIAL=ALPTARGET04 ALP_RAM=${ALP_RAM:-2G} ALP_PROBE="$probe5" ALP_PROBE_DELAY=5 ALP_QEMU_ARGS="$with_data" \
    "$here/run-vm.sh" "$target2" 900) || status=$?
echo "$out"
(( status == 0 )) || { echo "FAIL: T-INST-04 (reopen first start failed)" >&2; exit 1; }
expect "the plan opens the data disk again, erasing none" '^CHOOSE-PLAN .*"erases":\[\].*"reopen":\["vd[a-z]+"' "$out"
expect "the old archive's disk was found" '^CHOOSE-RESULT "result":"ok"' "$out"
state=$(sed -n '/STATE-BEGIN/,/STATE-END/p' <<<"$out")
expect "no recovery words asked for an unencrypted archive" '"pool":"waiting"' "$state"
expect "create-pool accepted" '"job"' "$(sed -n '/POOL-BEGIN/,/POOL-END/p' <<<"$out")"
expect "the old archive opened" '^POOL-OPEN=yes' "$out"
expect "read-write" '^POOL-RO=no' "$out"
expect "the member is unchanged (our Btrfs, no LUKS)" '^MEMBER=btrfs/alp-pool' "$out"
expect "no LUKS mapping" '^POOL-MAPPER=no' "$out"
expect "seed removed" '^SEED=no' "$out"
expect "record says not encrypted" '^RECORD-ENCRYPTED = false' "$out"
expect "the test file from part 2 is intact" "^SUM=$sum" "$out"

(( fail == 0 )) || { echo "FAIL: T-INST-04" >&2; exit 1; }
echo "PASS: T-INST-04"
