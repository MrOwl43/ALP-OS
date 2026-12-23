#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Guest commands are single-quoted on purpose: they expand in the VM.
# shellcheck disable=SC2016
# T-INST-02: install with two data disks and the encrypted pool, prepared
# from the stick before the restart (setup v3, ADR 0034). CI only. Three sparse
# 40 GiB files in this script's own work directory (never a disk of this
# machine): ALPTARGET01 system disk; ALPDATA02 and ALPDATA03 dedicated data
# disks (with dedicated data disks the system disk is not in the pool).
# 1. On the installer stick with a TPM, through alpd's API as the screen's
#    loading page does (tests/lib/setup-v3.sh): plan system and both data
#    disks (a stale token refused), install, install/prepare with the
#    password (encrypted index, TPM slot sealed from the stick, LUKS2 pool),
#    the 12 words (one wrong check refused, then confirmed), install/finish.
# 2. The installed disk starts (stick out, no network) with both data disks
#    and the same TPM: the TPM is not used (ADR 0038), the ALP-OS Password
#    sent to live/console/signin (as the screen's lock screen) opens the index; passes when the pool is RAID1 for data and metadata,
#    the seed is gone, the record is written, and a 200 MB test file lands
#    in the archive.
# 3. Restart: the password opens the index and the pool, the
#    file is intact; the recovery code is replaced through the API.
# 4. Restart without the second data disk: read-only (degraded),
#    the file is still readable.
# 5. The system disk is lost: install on a new blank disk with the two data
#    disks as the old archive to open (--reopen, never erased); at the first
#    start a wrong code is refused, the recovery words from part 3 open the
#    old archive and the file is intact.
# Test data stays under 1 GB (owner rule until the beta).
#
# Usage: tests/vm/t-inst-02.sh <disk-image>
set -euo pipefail
here=$(dirname "$(realpath "$0")")
# shellcheck disable=SC1091
. "$here/../lib/qa.sh"
image=${1:?usage: t-inst-02.sh <disk-image>}
[[ -f $image ]] || { echo "FAIL: image not found: $image" >&2; exit 2; }

work=$(mktemp -d -p "$(dirname "$(realpath "$image")")" t-inst-02.XXXXXX)
trap 'rm -rf "$work"' EXIT
target="$work/target.raw" data="$work/data.raw" data2="$work/data2.raw"
truncate -s 40G "$target"
truncate -s 40G "$data"
truncate -s 40G "$data2"

origin=http://127.0.0.1:8411
pw=alpha-test-password-2
post() { qa_http_probe "$1" POST "$2" "$origin" "$3"; }

fail=0
expect() { # label, ERE, output
    if grep -qE -- "$2" <<<"$3"; then echo "ok:   $1"; else echo "FAIL: $1" >&2; fail=1; fi
}

# Part 1: setup v3 on the stick, with the TPM the installed disk uses.
args="-drive if=none,id=tgt,format=raw,file=$target -device virtio-blk-pci,drive=tgt,serial=ALPTARGET01"
args+=" -drive if=none,id=dat,format=raw,file=$data -device virtio-blk-pci,drive=dat,serial=ALPDATA02"
args+=" -drive if=none,id=da2,format=raw,file=$data2 -device virtio-blk-pci,drive=da2,serial=ALPDATA03"
setup3() { # protection password serial...: one probe line
    printf '%s' "-/bin/bash -c \"echo $(base64 -w0 <"$here/../lib/setup-v3.sh") | base64 -d > /run/setup3.sh; bash /run/setup3.sh $*\""
}
probe="$(setup3 password "$pw" ALPTARGET01 ALPDATA02 ALPDATA03)"
status=0
out=$(ALP_TPM=1 ALP_TPM_STATE="$work/tpm" ALP_RAM=${ALP_RAM:-2G} ALP_PROBE="$probe" ALP_PROBE_DELAY=10 ALP_QEMU_ARGS="$args" \
    "$here/run-vm.sh" "$image" 1500) || status=$?
echo "$out"
(( status == 0 )) || { echo "FAIL: T-INST-02 (installer VM run failed)" >&2; exit 1; }
expect "a plan the person did not confirm is refused" '^SETUP3-STALE "result":"ALP-INST-401"' "$out"
expect "installed" '^SETUP3-INSTALLED "result":"ok"' "$out"
expect "then the archive is prepared, still from the stick" '^SETUP3-PLACE-INSTALLED "place":"preparing"' "$out"
expect "prepared; the words wait" '^SETUP3-TARGET words' "$out"
expect "12 recovery words" '^SETUP3-WORDS-COUNT 12' "$out"
expect "wrong words refused" '^SETUP3-COMMIT-WRONG "key":"recovery.commit_wrong"' "$out"
expect "the right words confirm the code" '^SETUP3-COMMIT \{\}' "$out"
expect "ready after the words" '^SETUP3-TARGET-AFTER-WORDS ready' "$out"
expect "closed" '^SETUP3-FINISH \{\}' "$out"
expect "restart next" '^SETUP3-PLACE-AFTER "place":"installed"' "$out"
expect "no mapping left open before the restart" '^SETUP3-MAPPERS 0' "$out"
expect "the stick itself keeps no password" '^SETUP3-STICK-LOCK "state":"setup"' "$out"
expect "no password or words in the stick's journal" '^SETUP3-JOURNAL-SECRETS no' "$out"
if grep -qF -- "$pw" <<<"$out"; then echo "FAIL: the password showed in the output" >&2; fail=1; fi
# The words made on the stick, for recovery/check on the installed system.
stick_words=$(sed -n 's/^SETUP3-WORDS-B64 //p' <<<"$out" | tr -d '\r' | tail -1)
if [[ -n $stick_words ]] && grep -qF -- "$(base64 -d <<<"$stick_words")" <<<"$out"; then
    echo "FAIL: the recovery words showed in the output" >&2; fail=1
fi
(( fail == 0 )) || { echo "FAIL: T-INST-02" >&2; exit 1; }

# Parts 2-4 boot the installed disk; its overlay and the TPM state are kept.
export ALP_OVERLAY="$work/installed.qcow2" ALP_OVERLAY_SIZE=40G ALP_TPM=1 ALP_TPM_STATE="$work/tpm"
one_data="-drive if=none,id=dat,format=raw,file=$data -device virtio-blk-pci,drive=dat,serial=ALPDATA02"
with_data="$one_data -drive if=none,id=da2,format=raw,file=$data2 -device virtio-blk-pci,drive=da2,serial=ALPDATA03"
wait_open='-/bin/bash -c "for i in $(seq 150); do mountpoint -q /var/lib/alp-pool/files && break; sleep 2; done; mountpoint -q /var/lib/alp-pool/files && echo POOL-OPEN=yes || echo POOL-OPEN=no"'
show='-/bin/bash -c "btrfs filesystem df /run/alp/pool | sed s/^/DF=/"
-/bin/bash -c "findmnt -no OPTIONS /run/alp/pool | tr , \"\\n\" | grep -qx ro && echo POOL-RO=yes || echo POOL-RO=no"
-/bin/bash -c "test -e /var/lib/alp/firstboot-seed.toml && echo SEED=yes || echo SEED=no"
-/bin/bash -c "sed -n s/^data_profile/RECORD-PROFILE/p /var/lib/alp/pool.toml"
-/bin/bash -c "grep -q ALPDATA03 /var/lib/alp/pool.toml && echo RECORD-NAMES=yes || echo RECORD-NAMES=no"
-/bin/bash -c "findmnt -no SOURCE /var/lib/alp-index/immich | grep -q @immich && echo IMMICH-ON-POOL=yes || echo IMMICH-ON-POOL=no"'

# No TPM auto-unlock (ADR 0038): every start of the encrypted archive
# asks for the ALP-OS Password. The native screen's lock screen sends it to
# live/console/signin (never live/unlock), so that call must open the index
# and the pool (owner report 0.2.92: the photo disk stayed locked after
# every restart, because sign-in only checked the password).
unlock='-/bin/bash -c "for i in $(seq 90); do [ -S /run/alp/api/console.sock ] && break; sleep 2; done; sleep 5"'"
$(QA_HTTP_TIMEOUT=120 post UNLOCK /api/v1/live/console/signin "{\"password\":\"$pw\"}")"
# The web console still opens it with live/unlock (ui/live/api.js): part 3.
unlock_web='-/bin/bash -c "for i in $(seq 90); do [ -S /run/alp/api/console.sock ] && break; sleep 2; done; sleep 5"'"
$(QA_HTTP_TIMEOUT=120 post UNLOCK /api/v1/live/unlock "{\"password\":\"$pw\"}")"

# Part 2: first start of the installed disk: the password is asked (a TPM
# is present but not used) and opens the index.
diag='-/bin/bash -c "for u in alp-live-index alp-live-archive alp-immich; do echo DIAG-UNIT $u $(systemctl is-active $u.service); done"
-/bin/bash -c "journalctl -b -u alp-live-index.service -u alp-live-archive.service -o cat --no-pager | tail -15 | sed s/^/DIAG-LOG=/"
-/bin/bash -c "cat /run/alp/archive-open-error 2>/dev/null | sed s/^/DIAG-OPEN-ERROR=/; mountpoint -q /var/lib/alp-index && echo DIAG-INDEX=open || echo DIAG-INDEX=closed"'
probe2="$unlock
$wait_open
$diag
$show
-/bin/bash -c \"head -c 200M /dev/urandom > /var/lib/alp-pool/files/t.bin && sync && sha256sum /var/lib/alp-pool/files/t.bin | sed s/^/SUM=/\""
out=$(ALP_DISK_SERIAL=ALPTARGET01 ALP_RAM=${ALP_RAM:-2G} ALP_PROBE="$probe2" ALP_PROBE_DELAY=5 ALP_QEMU_ARGS="$with_data" \
    "$here/run-vm.sh" "$target" 900) || status=$?
echo "$out"
(( status == 0 )) || { echo "FAIL: T-INST-02 (first start failed)" >&2; exit 1; }
expect "the password unlocks the installed system" '^UNLOCK-BEGIN' "$out"
expect "the password opens the index" '^DIAG-INDEX=open' "$out"
expect "pool opened" '^POOL-OPEN=yes' "$out"
expect "data is RAID1" '^DF=Data, RAID1' "$out"
expect "metadata is RAID1" '^DF=Metadata, RAID1' "$out"
expect "seed removed" '^SEED=no' "$out"
expect "record written" '^RECORD-PROFILE = "raid1"' "$out"
expect "record names the disks" '^RECORD-NAMES=yes' "$out"
expect "photo service data is on the pool" '^IMMICH-ON-POOL=yes' "$out"
sum=$(sed -n 's/^SUM=\([0-9a-f]\{64\}\).*/\1/p' <<<"$out" | head -1)
if [[ -n $sum ]]; then echo "ok:   test file written"; else echo "FAIL: test file written" >&2; fail=1; fi
(( fail == 0 )) || { echo "FAIL: T-INST-02" >&2; exit 1; }

# Part 3: restart; the password opens the index (sent to live/unlock, as
# the web console does), the pool follows.
probe3="$unlock_web
$wait_open
$diag
$show
-/bin/bash -c \"sha256sum /var/lib/alp-pool/files/t.bin | sed s/^/SUM=/\""
# Also the recovery code made at setup is replaced through the API (T42:
# create with replace, type three words back, commit): one recovery slot
# on every member again, and the new words open the pool (recovery/check).
read -r -d '' rec_script <<'SH' || true
req() { # method, path, body: prints the answer's body
    curl -s -m 180 --unix-socket /run/alp/api/console.sock -X "$1" -H 'Origin: http://127.0.0.1:8411' -H 'Content-Type: application/json' -H "Cookie: $(cat /run/qa-cookie)" \
        -d "$3" "http://127.0.0.1:8411/api/v1/live/$2"
}
slots() { for m in /dev/mapper/alp-pool-*; do
    d=$(cryptsetup status "${m##*/}" | sed -n 's/^ *device: *//p')
    echo "REC-SLOTS $(cryptsetup luksDump "$d" | sed -n '/^Keyslots:/,/^[A-Z]/p' | grep -cE '^  [0-9]+: luks2')"
done; }
# The words made on the stick open the installed pool, before anything
# replaces them (review should-fix 6).
sw=$(base64 -d <<<"$2")
echo "REC-CHECK-STICK $(req POST recovery/check "{\"recovery_key\":\"$sw\"}")"
r=$(req POST recovery/create "{\"password\":\"$1\",\"replace\":true}")
read -r -a w <<<"$(grep -o '"words":\[[^]]*\]' <<<"$r" | sed 's/^"words"://' | grep -o '"[a-z]*"' | tr -d '"' | tr '\n' ' ')"
echo "REC-WORDS ${#w[@]}"
echo "REC-WORDLIST ${w[*]}"
body=""
for i in $(grep -o '"check":\[[0-9,]*\]' <<<"$r" | grep -o '[0-9]\+'); do
    body+="${body:+,}\"$i\":\"${w[i-1]}\""
done
slots | sed 's/^REC-SLOTS/REC-SLOTS-PENDING/'
echo "REC-COMMIT $(req POST recovery/commit "{\"words\":{$body}}")"
slots
echo "REC-CHECK $(req POST recovery/check "{\"recovery_key\":\"${w[*]}\"}")"
# Never in the installed system's journal: the password, either phrase, or
# a line with three or more words of a phrase.
journalctl -o cat --no-pager >/run/t-rec-journal.txt 2>/dev/null
leak=no
grep -qF -- "$1" /run/t-rec-journal.txt && leak=password
for list in "$sw" "${w[*]}"; do
    grep -qF -- "$list" /run/t-rec-journal.txt && leak=words
    awk -v w="$list" 'BEGIN { n = split(w, a, " "); for (i = 1; i <= n; i++) s[a[i]] = 1 }
        { delete seen; c = 0; m = split(tolower($0), t, /[^a-z]+/)
          for (i = 1; i <= m; i++) if ((t[i] in s) && !(t[i] in seen)) { seen[t[i]] = 1; c++ }
          if (c >= 3) f = 1 }
        END { exit !f }' /run/t-rec-journal.txt && leak=words
done
echo "REC-JOURNAL-SECRETS $leak"
SH
rec_probe="-/bin/bash -c \"echo $(base64 -w0 <<<"$rec_script") | base64 -d > /run/t-rec.sh; bash /run/t-rec.sh $pw $stick_words\""
probe3b="$probe3
$(post SIGNIN /api/v1/live/console/signin "{\"password\":\"$pw\"}")
$rec_probe"
out=$(ALP_DISK_SERIAL=ALPTARGET01 ALP_RAM=${ALP_RAM:-2G} ALP_PROBE="$probe3b" ALP_PROBE_DELAY=5 ALP_QEMU_ARGS="$with_data" \
    "$here/run-vm.sh" "$target" 900) || status=$?
# The words of this throw-away test pool are kept for part 5, not printed.
words=$(sed -n 's/^REC-WORDLIST //p' <<<"$out" | tr -d '\r' | head -1)
grep -v '^REC-WORDLIST' <<<"$out"
[[ $words =~ ^[a-z]+( [a-z]+){11}$ ]] || { echo "FAIL: no 12 recovery words for part 5" >&2; fail=1; }
(( status == 0 )) || { echo "FAIL: T-INST-02 (restart failed)" >&2; exit 1; }
expect "recovery code made (12 words)" '^REC-WORDS 12' "$out"
# Each member also has a slot for the ALP-OS Password (ADR 0041).
expect "pending code: pool key + password + setup code + new slot" '^REC-SLOTS-PENDING 4' "$out"
expect "three words typed back accepted" '^REC-COMMIT \{\}' "$out"
if [[ $(grep -c '^REC-SLOTS 3$' <<<"$out") == 2 ]]; then
    echo "ok:   both members hold the pool key, the password and one recovery slot"
else
    echo "FAIL: recovery slots per member: $(grep '^REC-SLOTS' <<<"$out" | tr '\n' ' ')" >&2; fail=1
fi
expect "the words made on the stick open the installed pool" '^REC-CHECK-STICK .*"opens":true' "$out"
expect "the recovery words open the pool" '^REC-CHECK .*"opens":true' "$out"
expect "no password or words in the installed system's journal" '^REC-JOURNAL-SECRETS no' "$out"
expect "pool opened after restart" '^POOL-OPEN=yes' "$out"
expect "read-write with both disks" '^POOL-RO=no' "$out"
expect "file intact after restart" "^SUM=$sum" "$out"

# Part 4: the second data disk is missing: read-only, degraded, file readable,
# and the state names the missing disk for the home screen (ALP-STO-001).
probe4="$probe3
$(post SIGNIN /api/v1/live/console/signin "{\"password\":\"$pw\"}")
$(QA_HTTP_MAX=262144 qa_http_probe STATE GET /api/v1/live/state "$origin")"
out=$(ALP_DISK_SERIAL=ALPTARGET01 ALP_RAM=${ALP_RAM:-2G} ALP_PROBE="$probe4" ALP_PROBE_DELAY=5 ALP_QEMU_ARGS="$one_data" \
    "$here/run-vm.sh" "$target" 900) || status=$?
echo "$out"
(( status == 0 )) || { echo "FAIL: T-INST-02 (start without the data disk failed)" >&2; exit 1; }
expect "pool opened with one data disk missing" '^POOL-OPEN=yes' "$out"
expect "read-only when a disk is missing" '^POOL-RO=yes' "$out"
expect "file readable when a disk is missing" "^SUM=$sum" "$out"
state=$(sed -n '/STATE-BEGIN/,/STATE-END/p' <<<"$out")
expect "the state names the missing disk" '"missing_disks":\["[^"]*ALPDATA03' "$state"
expect "the home screen alert is ALP-STO-001" '"code":"ALP-STO-001"' "$state"

(( fail == 0 )) || { echo "FAIL: T-INST-02" >&2; exit 1; }

# Part 5: the system disk is lost. A new blank system disk, the same two
# data disks: install with --reopen (the data disks are never erased), then
# the first start opens the old archive with the recovery words from part 3
# (plan docs/plans/0.2.8-reopen-archive.md). A wrong code first is refused
# and changes nothing.
target2="$work/target2.raw"
truncate -s 40G "$target2"
args="-drive if=none,id=tgt,format=raw,file=$target2 -device virtio-blk-pci,drive=tgt,serial=ALPTARGET04 $with_data"
probe='-/usr/bin/sh -c "n() { basename $(readlink -f /dev/disk/by-id/virtio-$1); }; t=$(n ALPTARGET04); a=$(n ALPDATA02); b=$(n ALPDATA03); tok=$(/usr/bin/alp-installer plan --system $t --reopen $a --reopen $b | grep -o confirm_token.:.[0-9a-f]* | cut -c17-); /usr/bin/alp-installer install --system $t --reopen $a --reopen $b --confirm-erase $t --confirm-token $tok"'
out=$(ALP_OVERLAY='' ALP_OVERLAY_SIZE='' ALP_TPM='' ALP_RAM=${ALP_RAM:-2G} ALP_PROBE="$probe" ALP_PROBE_DELAY=10 ALP_QEMU_ARGS="$args" \
    "$here/run-vm.sh" "$image" 900) || status=$?
echo "$out"
(( status == 0 )) || { echo "FAIL: T-INST-02 (reopen install failed)" >&2; exit 1; }
expect "reopen install finished" '^RESULT ok' "$out"
(( fail == 0 )) || { echo "FAIL: T-INST-02" >&2; exit 1; }

read -r -d '' reo_script <<'SH' || true
req() { # method, path, body: prints the answer's body
    curl -s -m 180 --unix-socket /run/alp/api/console.sock -X "$1" -H 'Origin: http://127.0.0.1:8411' -H 'Content-Type: application/json' -H "Cookie: $(cat /run/qa-cookie)" \
        -d "$3" "http://127.0.0.1:8411/api/v1/live/$2"
}
slots() { for d in $(blkid -t PARTLABEL=alp-data -o device | sort); do
    echo -n "$(cryptsetup luksDump "$d" | sed -n '/^Keyslots:/,/^[A-Z]/p' | grep -cE '^  [0-9]+: luks2')/"
done; echo; }
wait_job() { # until archive.reopen is done or failed: prints the state
    local s=""
    for _ in $(seq 120); do
        s=$(req GET state "")
        grep -o '"id":"archive.reopen"[^{}]*' <<<"$s" | grep -qE '"state":"(done|failed)"' && break
        sleep 2
    done
    printf '%s' "$s"
}
s=$(req GET state "")
echo "REO-POOL $(grep -o '"pool":"[a-z]*"' <<<"$s" | head -1)"
echo "REO-SLOTS-BEFORE $(slots)"
wrong="abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon address"
echo "REO-WRONG-POST $(req POST archive/reopen-pool "{\"words\":\"$wrong\"}" | head -c 300)"
grep -q '"recovery.wrong"' <<<"$(wait_job)" && echo REO-WRONG=refused || echo REO-WRONG=other
echo "REO-SLOTS-AFTER-WRONG $(slots)"
test -e /var/lib/alp/firstboot-seed.toml && echo REO-SEED-KEPT=yes || echo REO-SEED-KEPT=no
echo "REO-POST $(req POST archive/reopen-pool "{\"words\":\"$1\"}" | head -c 300)"
s=$(wait_job)
grep -q '"recovery.wrong"' <<<"$s" && echo REO-RESULT=wrong
grep -o '"message":"[^"]*"' <<<"$s" | head -3 | sed 's/^/REO-MSG=/'
echo "REO-SLOTS-AFTER $(slots)"
SH
export ALP_OVERLAY="$work/installed2.qcow2" ALP_TPM_STATE="$work/tpm2"
probe5="$(QA_HTTP_TIMEOUT=90 post SETUP /api/v1/live/password/setup "{\"password\":\"$pw\"}")
-/bin/bash -c \"echo $(base64 -w0 <<<"$reo_script") | base64 -d > /run/t-reo.sh; bash /run/t-reo.sh '$words'\"
$wait_open
-/bin/bash -c \"journalctl -b -o cat --no-pager | grep -iE 'reopen|pool|ALP-STO|luks' | tail -12 | sed s/^/DIAG-LOG=/\"
$show
-/bin/bash -c \"sha256sum /var/lib/alp-pool/files/t.bin | sed s/^/SUM=/\""
out=$(ALP_DISK_SERIAL=ALPTARGET04 ALP_RAM=${ALP_RAM:-2G} ALP_PROBE="$probe5" ALP_PROBE_DELAY=5 ALP_QEMU_ARGS="$with_data" \
    "$here/run-vm.sh" "$target2" 900) || status=$?
echo "${out//$words/<words>}"
(( status == 0 )) || { echo "FAIL: T-INST-02 (reopen first start failed)" >&2; exit 1; }
expect "the first start asks for the recovery words" '^REO-POOL "pool":"reopen"' "$out"
expect "a wrong code is refused" '^REO-WRONG=refused' "$out"
before=$(sed -n 's/^REO-SLOTS-BEFORE //p' <<<"$out" | tr -d '\r')
after=$(sed -n 's/^REO-SLOTS-AFTER-WRONG //p' <<<"$out" | tr -d '\r')
if [[ -n $before && $before == "$after" ]]; then echo "ok:   a wrong code changes nothing ($before)"
else echo "FAIL: key slots changed after a wrong code: '$before' -> '$after'" >&2; fail=1; fi
expect "the seed stays after a wrong code" '^REO-SEED-KEPT=yes' "$out"
expect "the words are accepted" '^REO-POST .*"job"' "$out"
expect "both members keep the new key, the password and the recovery slot" '^REO-SLOTS-AFTER 3/3/' "$out"
expect "the old archive opened" '^POOL-OPEN=yes' "$out"
expect "read-write with both disks" '^POOL-RO=no' "$out"
expect "data is still RAID1" '^DF=Data, RAID1' "$out"
expect "seed removed" '^SEED=no' "$out"
expect "record written" '^RECORD-PROFILE = "raid1"' "$out"
expect "photo service data is on the pool" '^IMMICH-ON-POOL=yes' "$out"
expect "the test file from part 2 is intact" "^SUM=$sum" "$out"

(( fail == 0 )) || { echo "FAIL: T-INST-02" >&2; exit 1; }
echo "PASS: T-INST-02"
