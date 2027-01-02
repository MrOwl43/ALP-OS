#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Guest commands are single-quoted on purpose: they expand in the VM.
# shellcheck disable=SC2016
# T-INST-04: install with no encryption (ADR 0029 decision 3). CI only. Two
# sparse 40 GiB files in this script's own work directory (never a disk of
# this machine): ALPTARGET01 system disk, ALPDATA02 a dedicated data disk.
# 1. Setup v3 (ADR 0034) on the installer stick, through alpd's API as the
#    screen's loading page does (tests/lib/setup-v3.sh): plan system and
#    data disk, a stale token refused, install, then install/prepare with
#    protection "console" (the files are not encrypted) still from the
#    stick, no words, install/finish (every mapping closed, the stick keeps
#    no password).
# 2. First start of the installed disk (no network, as every VM run): no
#    question; passes when the alp-data partition holds Btrfs labelled
#    alp-pool directly (no LUKS header, no /dev/mapper/alp-pool-*), the
#    record says encrypted = false, the seed is gone,
#    state.archive.encrypted is false, recovery/create answers
#    recovery.not_encrypted (no recovery step), and a test file lands in
#    the archive.
# 3. Restart: the pool opens by itself without a key; the file is intact.
# 4. The system disk is lost: install on a new blank disk with the data
#    disk as the old archive to open (--reopen, never erased). The first
#    start never asks for recovery words (state pool is not "reopen");
#    create-pool mounts the old archive as it is, the record says
#    encrypted = false and the file is intact.
# 5. An archive of two disks, made from the stick like part 1. On a new
#    blank system disk a plan that opens one of them again is refused while
#    the other one is connected and not named, and while it is away; with
#    both named it is a plan (R06 7). Nothing is written by any of them.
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
setup3() { # protection password serial...: one probe line
    printf '%s' "-/bin/bash -c \"echo $(base64 -w0 <"$here/../lib/setup-v3.sh") | base64 -d > /run/setup3.sh; bash /run/setup3.sh $*\""
}
probe="$(setup3 console "$pw" ALPTARGET01 ALPDATA02)"
status=0
out=$(ALP_RAM=${ALP_RAM:-2G} ALP_PROBE="$probe" ALP_PROBE_DELAY=10 ALP_QEMU_ARGS="$args" \
    "$here/run-vm.sh" "$image" 1200) || status=$?
echo "$out"
(( status == 0 )) || { echo "FAIL: T-INST-04 (installer VM run failed)" >&2; exit 1; }
expect "setup starts at the place step" '^SETUP3-PLACE-BEFORE "place":"choose"' "$out"
expect "the plan erases the system and the data disk" '^SETUP3-PLAN .*"erases":\[\{.*\},\{' "$out"
expect "a plan the person did not confirm is refused" '^SETUP3-STALE "result":"ALP-INST-401"' "$out"
expect "installed" '^SETUP3-INSTALLED "result":"ok"' "$out"
expect "then the archive is prepared, still from the stick" '^SETUP3-PLACE-INSTALLED "place":"preparing"' "$out"
expect "prepared without words (open files)" '^SETUP3-TARGET (ready|done)' "$out"
expect "closed" '^SETUP3-FINISH \{\}' "$out"
expect "restart next" '^SETUP3-PLACE-AFTER "place":"installed"' "$out"
expect "no mapping left open before the restart" '^SETUP3-MAPPERS 0' "$out"
expect "the stick itself keeps no password" '^SETUP3-STICK-LOCK "state":"setup"' "$out"
if grep -qF -- "$pw" <<<"$out"; then echo "FAIL: the password showed in the output" >&2; fail=1; fi
(( fail == 0 )) || { echo "FAIL: T-INST-04" >&2; exit 1; }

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

# Part 2: first start of the installed disk: nothing is asked. The
# password was set on the stick (setup v3), so this boot signs in first,
# as the screen does, before asking for a recovery code.
probe2="$wait_open
-/bin/bash -c \"journalctl -b -o cat --no-pager | grep -iE 'pool|ALP-STO' | tail -12 | sed s/^/DIAG-LOG=/\"
$show
$(state_probe)
$(post SIGNIN /api/v1/live/console/signin "{\"password\":\"$pw\"}")
$(QA_HTTP_TIMEOUT=30 post REC /api/v1/live/recovery/create "{\"password\":\"$pw\"}")
-/bin/bash -c \"head -c 100M /dev/urandom > /var/lib/alp-pool/files/t.bin && sync && sha256sum /var/lib/alp-pool/files/t.bin | sed s/^/SUM=/\""
out=$(ALP_DISK_SERIAL=ALPTARGET01 ALP_RAM=${ALP_RAM:-2G} ALP_PROBE="$probe2" ALP_PROBE_DELAY=5 ALP_QEMU_ARGS="$with_data" \
    "$here/run-vm.sh" "$target" 900) || status=$?
echo "$out"
(( status == 0 )) || { echo "FAIL: T-INST-04 (first start failed)" >&2; exit 1; }
expect "pool opened" '^POOL-OPEN=yes' "$out"
expect "the member holds our Btrfs directly" '^MEMBER=btrfs/alp-pool' "$out"
expect "no LUKS header on the member" '^MEMBER-LUKS=no' "$out"
expect "no LUKS mapping" '^POOL-MAPPER=no' "$out"
expect "one disk: one copy of the data" '^DF=Data, single' "$out"
expect "one disk: the metadata twice" '^DF=Metadata, DUP' "$out"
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
probe='-/usr/bin/sh -c "n() { basename $(readlink -f /dev/disk/by-id/virtio-$1); }; t=$(n ALPTARGET04); d=$(n ALPDATA02); tok=$(/usr/bin/alp-installer plan --system $t --reopen $d | grep -o confirm_token.:.[0-9a-f]* | cut -c17-); /usr/bin/alp-installer install --system $t --reopen $d --confirm-erase $t --confirm-token $tok"'
out=$(ALP_OVERLAY='' ALP_OVERLAY_SIZE='' ALP_TPM='' ALP_RAM=${ALP_RAM:-2G} ALP_PROBE="$probe" ALP_PROBE_DELAY=10 ALP_QEMU_ARGS="$args" \
    "$here/run-vm.sh" "$image" 900) || status=$?
echo "$out"
(( status == 0 )) || { echo "FAIL: T-INST-04 (reopen install failed)" >&2; exit 1; }
expect "reopen install finished" '^RESULT ok' "$out"
(( fail == 0 )) || { echo "FAIL: T-INST-04" >&2; exit 1; }

export ALP_OVERLAY="$work/installed2.qcow2" ALP_TPM_STATE="$work/tpm2"
probe5="$(QA_HTTP_TIMEOUT=90 post SETUP /api/v1/live/password/setup "{\"password\":\"$pw\",\"protection\":\"console\"}")
$(state_probe)
$(QA_HTTP_TIMEOUT=30 post POOL /api/v1/live/archive/create-pool '{}')
$wait_open
-/bin/bash -c \"journalctl -b -o cat --no-pager | grep -iE 'reopen|pool|ALP-STO' | tail -12 | sed s/^/DIAG-LOG=/\"
$show
-/bin/bash -c \"sha256sum /var/lib/alp-pool/files/t.bin | sed s/^/SUM=/\""
out=$(ALP_DISK_SERIAL=ALPTARGET04 ALP_RAM=${ALP_RAM:-2G} ALP_PROBE="$probe5" ALP_PROBE_DELAY=5 ALP_QEMU_ARGS="$with_data" \
    "$here/run-vm.sh" "$target2" 900) || status=$?
echo "$out"
(( status == 0 )) || { echo "FAIL: T-INST-04 (reopen first start failed)" >&2; exit 1; }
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

# Part 5: an old archive of two disks is opened whole or not at all.
unset ALP_OVERLAY ALP_OVERLAY_SIZE ALP_TPM ALP_TPM_STATE
target3="$work/target3.raw" target4="$work/target4.raw" one="$work/one.raw" two="$work/two.raw"
for f in "$target3" "$target4" "$one" "$two"; do truncate -s 40G "$f"; done
disk() { # id, file, serial
    printf ' -drive if=none,id=%s,format=raw,file=%s -device virtio-blk-pci,drive=%s,serial=%s' "$1" "$2" "$1" "$3"
}
out=$(ALP_RAM=${ALP_RAM:-2G} ALP_PROBE="$(setup3 console "$pw" ALPTARGET05 ALPDATA06 ALPDATA07)" ALP_PROBE_DELAY=10 \
    ALP_QEMU_ARGS="$(disk t5 "$target3" ALPTARGET05)$(disk d6 "$one" ALPDATA06)$(disk d7 "$two" ALPDATA07)" \
    "$here/run-vm.sh" "$image" 1200) || status=$?
echo "$out"
(( status == 0 )) || { echo "FAIL: T-INST-04 (two-disk setup failed)" >&2; exit 1; }
expect "an archive on two disks" '^SETUP3-TARGET (ready|done)' "$out"
expect "closed" '^SETUP3-FINISH \{\}' "$out"

names='n() { basename $(readlink -f /dev/disk/by-id/virtio-$1); }; t=$(n ALPTARGET08); a=$(n ALPDATA06); b=$(n ALPDATA07)'
blank='echo BLANK=$(blkid -p -o value -s PTTYPE /dev/$t)end'
probe="-/bin/bash -c '$names; alp-installer plan --system \$t --reopen \$a 2>&1 | sed s/^/ONE=/; alp-installer plan --system \$t --reopen \$a --reopen \$b 2>&1 | sed s/^/BOTH=/; $blank'"
out=$(ALP_RAM=${ALP_RAM:-2G} ALP_PROBE="$probe" ALP_PROBE_DELAY=10 \
    ALP_QEMU_ARGS="$(disk t8 "$target4" ALPTARGET08)$(disk d6 "$one" ALPDATA06)$(disk d7 "$two" ALPDATA07)" \
    "$here/run-vm.sh" "$image" 900) || status=$?
echo "$out"
(( status == 0 )) || { echo "FAIL: T-INST-04 (two-disk plans failed)" >&2; exit 1; }
expect "one of two named: refused" '^ONE=.*ALP-INST-402' "$out"
expect "both named: a plan" '^BOTH=.*"confirm_token"' "$out"
expect "nothing written" '^BLANK=end' "$out"

probe="-/bin/bash -c '$names; alp-installer plan --system \$t --reopen \$a 2>&1 | sed s/^/AWAY=/; $blank'"
out=$(ALP_RAM=${ALP_RAM:-2G} ALP_PROBE="$probe" ALP_PROBE_DELAY=10 \
    ALP_QEMU_ARGS="$(disk t8 "$target4" ALPTARGET08)$(disk d6 "$one" ALPDATA06)" \
    "$here/run-vm.sh" "$image" 900) || status=$?
echo "$out"
(( status == 0 )) || { echo "FAIL: T-INST-04 (plan without the other disk failed)" >&2; exit 1; }
expect "the other one is away: refused" '^AWAY=.*ALP-INST-402' "$out"
expect "nothing written" '^BLANK=end' "$out"

(( fail == 0 )) || { echo "FAIL: T-INST-04" >&2; exit 1; }
echo "PASS: T-INST-04"
