#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Guest commands are single-quoted on purpose: they expand in the VM.
# shellcheck disable=SC2016
# T-INST-06: the helper that prepares the installed archive (setup v3,
# ADR 0034) is killed in the middle, then preparing again resumes. CI only.
# Two sparse files in this script's own work directory (never a disk of
# this machine): ALPTARGET01 the system disk, ALPDATA02 a photos disk.
# 1. On the installer stick, through alpd's API (tests/lib/setup-v3.sh):
#    install, then install/prepare encrypted; while the pool is being
#    locked ("Locking your disks with a new key…", matched on "key") the helper is killed with SIGKILL (as a
#    power cut or an out-of-memory kill would end it). alpd says "failed";
#    install/prepare again resumes (the index made before is opened, the
#    LUKS mappings the killed run left are closed first), the words are
#    shown and typed back, finish closes everything.
# 2. First start of the installed disk with the same TPM: the TPM is not used
#    (ADR 0038), the ALP-OS Password opens it,
#    the archive opens, the seed is gone and the record says encrypted.
# Test data stays under 1 GB (owner rule until the beta).
#
# Usage: tests/vm/t-inst-06.sh <disk-image>
set -euo pipefail
here=$(dirname "$(realpath "$0")")
# shellcheck disable=SC1091
. "$here/../lib/qa.sh"
image=${1:?usage: t-inst-06.sh <disk-image>}
[[ -f $image ]] || { echo "FAIL: image not found: $image" >&2; exit 2; }

work=$(mktemp -d -p "$(dirname "$(realpath "$image")")" t-inst-06.XXXXXX)
trap 'rm -rf "$work"' EXIT
target="$work/target.raw" data="$work/data.raw"
truncate -s 40G "$target"
truncate -s 40G "$data"
pw=alpha-test-password-6

fail=0
expect() { # label, ERE, output
    if grep -qE -- "$2" <<<"$3"; then echo "ok:   $1"; else echo "FAIL: $1" >&2; fail=1; fi
}

# Part 1: install, prepare, kill, prepare again.
args="-drive if=none,id=tgt,format=raw,file=$target -device virtio-blk-pci,drive=tgt,serial=ALPTARGET01"
args+=" -drive if=none,id=dat,format=raw,file=$data -device virtio-blk-pci,drive=dat,serial=ALPDATA02"
probe="-/bin/bash -c \"echo $(base64 -w0 <"$here/../lib/setup-v3.sh") | base64 -d > /run/setup3.sh; SETUP3_KILL=key bash /run/setup3.sh password $pw ALPTARGET01 ALPDATA02\""
status=0
out=$(ALP_TPM=1 ALP_TPM_STATE="$work/tpm" ALP_RAM=${ALP_RAM:-2G} ALP_PROBE="$probe" ALP_PROBE_DELAY=10 ALP_QEMU_ARGS="$args" \
    "$here/run-vm.sh" "$image" 1500) || status=$?
grep -v '^SETUP3-WORDS-B64' <<<"$out"
(( status == 0 )) || { echo "FAIL: T-INST-06 (installer VM run failed)" >&2; exit 1; }
expect "installed" '^SETUP3-INSTALLED "result":"ok"' "$out"
expect "the helper was killed while it locked the disks" '^SETUP3-KILLED seen=yes killed=yes' "$out"
expect "alpd says preparing failed" '^SETUP3-AFTER-KILL failed' "$out"
expect "preparing again resumes; the words wait" '^SETUP3-TARGET words' "$out"
expect "15 recovery words" '^SETUP3-WORDS-COUNT 15' "$out"
expect "the right words confirm the code" '^SETUP3-COMMIT \{\}' "$out"
expect "ready after the words" '^SETUP3-TARGET-AFTER-WORDS ready' "$out"
expect "closed" '^SETUP3-FINISH \{\}' "$out"
expect "restart next" '^SETUP3-PLACE-AFTER "place":"installed"' "$out"
expect "no mapping left open before the restart" '^SETUP3-MAPPERS 0' "$out"
expect "no password or words in the stick's journal" '^SETUP3-JOURNAL-SECRETS no' "$out"
if grep -qF -- "$pw" <<<"$out"; then echo "FAIL: the password showed in the output" >&2; fail=1; fi
(( fail == 0 )) || { echo "FAIL: T-INST-06" >&2; exit 1; }

# Part 2: first start of the installed disk.
export ALP_OVERLAY="$work/installed.qcow2" ALP_OVERLAY_SIZE=40G ALP_TPM=1 ALP_TPM_STATE="$work/tpm"
with_data="-drive if=none,id=dat,format=raw,file=$data -device virtio-blk-pci,drive=dat,serial=ALPDATA02"
# No TPM auto-unlock (ADR 0038): the ALP-OS Password opens the archive.
unlock='-/bin/bash -c "for i in $(seq 90); do [ -S /run/alp/api/console.sock ] && break; sleep 2; done; sleep 5"'"
$(QA_HTTP_TIMEOUT=120 qa_http_probe UNLOCK POST /api/v1/live/unlock http://127.0.0.1:8411 "{\"password\":\"$pw\"}")"
probe2="$unlock
"'-/bin/bash -c "for i in $(seq 150); do mountpoint -q /var/lib/alp-pool/files && break; sleep 2; done; mountpoint -q /var/lib/alp-pool/files && echo POOL-OPEN=yes || echo POOL-OPEN=no"
-/bin/bash -c "mountpoint -q /var/lib/alp-index && echo INDEX=open || echo INDEX=closed"
-/bin/bash -c "journalctl -b -u alp-live-index.service -u alp-live-archive.service -o cat --no-pager | tail -15 | sed s/^/DIAG-LOG=/"
-/bin/bash -c "test -e /var/lib/alp/firstboot-seed.toml && echo SEED=yes || echo SEED=no"
-/bin/bash -c "sed -n s/^encrypted/RECORD-ENCRYPTED/p /var/lib/alp/pool.toml"
-/bin/bash -c "head -c 50M /dev/urandom > /var/lib/alp-pool/files/t.bin && sync && sha256sum /var/lib/alp-pool/files/t.bin | sed s/^/SUM=/"'
out=$(ALP_DISK_SERIAL=ALPTARGET01 ALP_RAM=${ALP_RAM:-2G} ALP_PROBE="$probe2" ALP_PROBE_DELAY=5 ALP_QEMU_ARGS="$with_data" \
    "$here/run-vm.sh" "$target" 900) || status=$?
echo "$out"
(( status == 0 )) || { echo "FAIL: T-INST-06 (first start failed)" >&2; exit 1; }
expect "the password opens the index" '^INDEX=open' "$out"
expect "the archive opened after the password" '^POOL-OPEN=yes' "$out"
expect "seed removed" '^SEED=no' "$out"
# An encrypted record leaves "encrypted" out (or says true); never false.
if grep -q '^RECORD-ENCRYPTED = false' <<<"$out"; then echo "FAIL: the record says not encrypted" >&2; fail=1; else echo "ok:   the record does not say unencrypted"; fi
expect "a test file lands in the archive" '^SUM=[0-9a-f]{64}' "$out"

(( fail == 0 )) || { echo "FAIL: T-INST-06" >&2; exit 1; }
echo "PASS: T-INST-06"
