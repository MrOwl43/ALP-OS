#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Guest commands are single-quoted on purpose: they expand in the VM.
# shellcheck disable=SC2016
# T-IMMICH-03: the gallery comes back after the system disk is lost, on the
# installed system (plan docs/plans/0.2.8-reopen-archive.md, the VERIFY on
# Immich's admin account; restore flow of ADR 0025). CI only.
# 1. Install from the stick on a system disk with one data disk.
# 2. First start: password, pool, a recovery code (12 words); upload photos
#    as a phone through the HTTPS proxy on 443; wait for the database backup
#    on the pool.
# 3. Install again on a NEW blank system disk with --reopen (the data disk is
#    never erased).
# 4. First start: password, the 12 words open the pool. Cut off (as by a
#    power cut) while the restore waits and Postgres already runs.
# 5. Next start: the database is made anew and the gallery restored; alpd has
#    its key again. Cut off the moment the restore's note is gone.
# 6. One more start: the note stays gone and the database is kept. The old
#    gallery is there: the same photo ids answer with the same bytes, small
#    pictures are made again (ADR 0065).
# The hook and the in-guest agent are T-IMMICH-02's, with the two cuts added.
# Runs only with ALP_ALLOW_IMMICH=1. Test data stays far under 1 GB.
#
# Usage: tests/vm/t-immich-03.sh <disk-image>
set -euo pipefail
here=$(dirname "$(realpath "$0")")
# shellcheck disable=SC1091,SC2153
. "$here/../lib/qa.sh"
image=${1:?usage: t-immich-03.sh <disk-image>}
[[ -f $image ]] || { echo "FAIL: image not found: $image" >&2; exit 2; }
if [[ ${ALP_ALLOW_IMMICH:-0} != 1 ]]; then
    echo "SKIP: T-IMMICH-03 runs only with ALP_ALLOW_IMMICH=1 (CI sets it; it can crash a small VM)"
    exit 0
fi
qa_image_has "$image" 'podman' || qa_skip "T-IMMICH-03: no podman/Immich in the image manifest yet"

work=$(mktemp -d -p "$(dirname "$(realpath "$image")")" t-immich-03.XXXXXX)
trap 'rm -rf "$work"' EXIT
export T_WORK=$work
target="$work/target.raw" target2="$work/target2.raw" data="$work/data.raw"
truncate -s 40G "$target"
truncate -s 40G "$target2"
truncate -s 40G "$data"
pw=alpha-test-password-2
origin=http://127.0.0.1:8411
dat="-drive if=none,id=dat,format=raw,file=$data -device virtio-blk-pci,drive=dat,serial=ALPDATA02"

# Photos: real 32x32 PNG pictures with random pixels, so every file is unique
# and the photo service can make a small picture of each.
mkdir -p "$work/photos"
python3 -I - "$work/photos" <<'PNG'
import os, struct, sys, zlib
def chunk(kind, data):
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
for i in (1, 2, 3):
    rows = b"".join(b"\0" + os.urandom(32 * 3) for _ in range(32))
    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 32, 32, 8, 2, 0, 0, 0)) \
        + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b"")
    open(os.path.join(sys.argv[1], f"IMG_000{i}.png"), "wb").write(png)
PNG
( cd "$work/photos" && sha256sum ./*.png >../hashes.txt )

# Runs on the host once the guest is up (ALP_HOST_HOOK).
# shellcheck disable=SC2153
hook() {
    local base="https://127.0.0.1:$PORT" c="curl -sk -m 60" tries=0 code
    mark() { # word, seconds: wait for "RESTAGENT <word>" on the console
        local i
        for ((i = 0; i < $2; i++)); do
            grep -a "RESTAGENT $1" "$ALP_SERIAL_LOG" 2>/dev/null | tail -n 1 | tr -d '\r' | grep . && return 0
            sleep 1
        done
        return 1
    }
    small() { # base, token, id: wait for the asset's small picture; sets code
        local _t
        for _t in $(seq 48); do
            code=$(curl -sk -m 60 -H "Authorization: Bearer $2" -o /dev/null -w '%{http_code}' "$1/api/assets/$3/thumbnail")
            [[ $code == 200 ]] && return 0
            sleep 5
        done
        return 1
    }
    local said
    if [[ $ROUND == 2 ]]; then
        said=$(mark PENDING 900) || { echo "FAIL: no restore was waiting in 15 minutes" >&2
            grep -a 'IMMDIAG' "$ALP_SERIAL_LOG" | tr -d '\r' | tail -n 120 >&2; return 1; }
        ! mark BACK 1 >/dev/null || { echo "FAIL: the restore ended before the cut (this run proves nothing)" >&2; return 1; }
        echo "ok:   cut off while the restore waits (${said#*RESTAGENT })"
        return 0
    elif [[ $ROUND == 3 ]]; then
        # Cut off at once: nothing else may bring the note's end to the disk.
        said=$(mark BACK 900) || { echo "FAIL: the restore did not end in 15 minutes" >&2; grep -aE 'RESTAGENT|IMMDIAG' "$ALP_SERIAL_LOG" | tr -d '\r' | tail -n 150 >&2; return 1; }
        [[ $said == *"seen=1 remade="[1-9]*" key=1"* ]] || { echo "FAIL: not a restore into a new database after the cut (${said#*RESTAGENT })" >&2; return 1; }
        echo "ok:   the cut-off restore was done again and alpd has its key"
        return 0
    fi
    until code=$($c -o /dev/null -w '%{http_code}' "$base/api/server/ping"); [[ $code == 200 ]]; do
        (( ++tries < 450 )) || { echo "FAIL: Immich does not answer on 443 in 15 minutes (last answer: $code)" >&2
            grep -a 'IMMDIAG' "$ALP_SERIAL_LOG" | tr -d '\r' | tail -n 120 >&2; return 1; }
        sleep 2
    done
    echo "ok:   Immich answers through the proxy on 443 (round $ROUND)"
    if [[ $ROUND == 4 ]]; then
        said=$(mark AGAIN 300) || { echo "FAIL: the database did not start in 5 minutes" >&2; return 1; }
        [[ $said == *"note=0 remade=0"* ]] || { echo "FAIL: the restored database was not kept (${said#*RESTAGENT })" >&2; return 1; }
        echo "ok:   the next start keeps the restored database"
    fi
    # Since 0.2.89 a phone signs in with the phone password from the pairing
    # answer, never the ALP-OS Password (qa_phone_pw_probe in the probe).
    local token _try phonepw
    phonepw=$(qa_phone_pw 900) || { echo "FAIL: the pairing answer gave no phone password (round $ROUND)" >&2; return 1; }
    for _try in $(seq 30); do
        token=$($c -H 'Content-Type: application/json' -d "$(jq -nc --arg p "$phonepw" '{email:"family@alparchive.local",password:$p}')" \
            "$base/api/auth/login" | jq -r .accessToken 2>/dev/null || true)
        [[ -n $token && $token != null ]] && break
        sleep 10
    done
    [[ -n $token && $token != null ]] || { echo "FAIL: phone login refused (round $ROUND)" >&2; return 1; }
    echo "ok:   phone login works (round $ROUND)"
    local f id n=0
    if [[ $ROUND == 1 ]]; then
        for f in "$T_WORK"/photos/*.png; do
            id=$($c -H "Authorization: Bearer $token" -F deviceAssetId="$(basename "$f")" -F deviceId=alp-qa \
                -F fileCreatedAt=2026-01-01T00:00:00.000Z -F fileModifiedAt=2026-01-01T00:00:00.000Z \
                -F assetData=@"$f" "$base/api/assets" | jq -r .id)
            [[ -n $id && $id != null ]] || { echo "FAIL: upload of $f refused" >&2; return 1; }
            echo "$id $(basename "$f")" >>"$T_WORK/ids.txt"; n=$((n + 1))
        done
        echo "ok:   $n photos uploaded"
        id=$(head -n1 "$T_WORK/ids.txt" | cut -d' ' -f1)
        small "$base" "$token" "$id" || { echo "FAIL: the first stick made no small picture (answer $code)" >&2; return 1; }
        echo "ok:   the first stick made the small pictures"
        local dump
        dump=$(mark DUMP 420) || { echo "FAIL: no backup of the gallery's database on the disk after 7 minutes" >&2; return 1; }
        echo "ok:   alpd asked for a backup after the upload (${dump#*DUMP })"
        return 0
    fi
    local want got bad=0
    while read -r id f; do
        want=$(grep " \./$f\$" "$T_WORK/hashes.txt" | cut -d' ' -f1)
        got=$($c -H "Authorization: Bearer $token" "$base/api/assets/$id/original" | sha256sum | cut -d' ' -f1)
        [[ $want == "$got" ]] || { echo "FAIL: $f is not in the gallery of the new stick (id $id)" >&2; bad=1; }
    done <"$T_WORK/ids.txt"
    (( bad == 0 )) || return 1
    echo "ok:   the gallery is back: the same photos under the same ids"
    n=$($c -H "Authorization: Bearer $token" "$base/api/assets/statistics" | jq -r '.images // .total')
    [[ $n == 3 ]] || { echo "FAIL: the gallery holds $n photos, not 3 (uploaded again, or lost)" >&2; return 1; }
    echo "ok:   3 photos, none twice"
    id=$(head -n1 "$T_WORK/ids.txt" | cut -d' ' -f1)
    small "$base" "$token" "$id" || { echo "FAIL: no small picture after 4 minutes (answer $code)" >&2; return 1; }
    echo "ok:   the small pictures are made again"
}
export -f hook qa_phone_pw

# In the guest: say on the console when the backup file is there (boot 1),
# when a restore waits with Postgres running (boot 2), when the restore ended
# (boot 3), and what the start after that found (boot 4).
read -r -d '' agent <<'AGENT' || true
say() { echo "RESTAGENT $*" >/dev/console; }
dir=/var/lib/alp-pool/files/immich/backups
if [ "$1" = 1 ]; then
  for i in $(seq 240); do
    f=$(ls "$dir" 2>/dev/null | grep '^immich-db-backup-.*\.sql\.gz$' | tail -n 1)
    [ -n "$f" ] && [ -s "$dir/$f" ] && break
    sleep 2
  done
  sync
  say "DUMP ${f:-none}"
  [ -n "$f" ] || journalctl -b -u alpd --no-pager | grep -i gallery | tail -n 20 | sed 's/^/RESTAGENT LOG /' >/dev/console
else
  mark=/var/lib/alp-index/alp/immich/restore-pending
  remade() { journalctl -b --no-pager | grep -c 'starting again with a new database'; }
  end=$((SECONDS + 880)) seen=0 told=0
  while [ "$SECONDS" -lt "$end" ]; do
    if [ -e "$mark" ]; then seen=1; elif [ "$seen" = 1 ]; then break; fi
    if [ "$told" = 0 ] && pgrep -x postgres >/dev/null; then
      told=1
      [ "$1" = 2 ] && [ "$seen" = 1 ] && say "PENDING $(head -n 1 "$mark")"
      [ "$1" = 4 ] && { say "AGAIN note=$seen remade=$(remade)"; exit; }
    fi
    sleep 0.2
  done
  key=0; [ -s /var/lib/alp-index/alp/immich/admin-api-key ] && key=1
  [ -e "$mark" ] || say "BACK seen=$seen remade=$(remade) key=$key"
  journalctl -b --no-pager | grep -i 'gallery' | tail -n 25 | sed 's/^/RESTAGENT LOG /' >/dev/console
fi
AGENT
agent_b64=$(base64 -w0 <<<"$agent")

do_install() { # <target file> <serial> <installer arguments, with $t and $a>
    local args="-drive if=none,id=tgt,format=raw,file=$1 -device virtio-blk-pci,drive=tgt,serial=$2 $dat" out st=0
    local probe="-/usr/bin/sh -c \"n() { basename \$(readlink -f /dev/disk/by-id/virtio-\$1); }; t=\$(n $2); a=\$(n ALPDATA02); tok=\$(/usr/bin/alp-installer plan $3 | grep -o confirm_token.:.[0-9a-f]* | cut -c17-); /usr/bin/alp-installer install $3 --confirm-erase $4 --confirm-token \$tok\""
    out=$(ALP_OVERLAY='' ALP_OVERLAY_SIZE='' ALP_TPM='' ALP_RAM=2G ALP_PROBE="$probe" ALP_PROBE_DELAY=10 ALP_QEMU_ARGS="$args" "$here/run-vm.sh" "$image" 900) || st=$?
    echo "$out"
    if (( st != 0 )) || ! grep -q '^RESULT ok' <<<"$out"; then echo "FAIL: T-IMMICH-03 (install on $2)" >&2; exit 1; fi
    echo "ok:   installed on $2"
}

# The recovery code (T42 flow, as in T-INST-02 part 3), printed for the host.
read -r -d '' rec_script <<'SH' || true
req() {
    curl -s -m 180 --unix-socket /run/alp/api/console.sock -X "$1" -H 'Origin: http://127.0.0.1:8411' -H 'Content-Type: application/json' -H "Cookie: $(cat /run/qa-cookie)" \
        -d "$3" "http://127.0.0.1:8411/api/v1/live/$2"
}
for i in $(seq 150); do mountpoint -q /var/lib/alp-pool/files && break; sleep 2; done
r=$(req POST recovery/create "{\"password\":\"$1\"}")
read -r -a w <<<"$(grep -o '"words":\[[^]]*\]' <<<"$r" | sed 's/^"words"://' | grep -o '"[a-z]*"' | tr -d '"' | tr '\n' ' ')"
body=""
for i in $(grep -o '"check":\[[0-9,]*\]' <<<"$r" | grep -o '[0-9]\+'); do
    body+="${body:+,}\"$i\":\"${w[i-1]}\""
done
echo "REC-COMMIT $(req POST recovery/commit "{\"words\":{$body}}")" >/dev/console
echo "REC-WORDLIST ${w[*]}" >/dev/console
SH
# Reopen with the words, waiting for the job (as in T-INST-02 part 5).
read -r -d '' reo_script <<'SH' || true
req() {
    curl -s -m 180 --unix-socket /run/alp/api/console.sock -X "$1" -H 'Origin: http://127.0.0.1:8411' -H 'Content-Type: application/json' -H "Cookie: $(cat /run/qa-cookie)" \
        -d "$3" "http://127.0.0.1:8411/api/v1/live/$2"
}
echo "REO-POST $(req POST archive/reopen-pool "{\"words\":\"$1\"}" | head -c 200)" >/dev/console
for i in $(seq 150); do mountpoint -q /var/lib/alp-pool/files && break; sleep 2; done
mountpoint -q /var/lib/alp-pool/files && echo REO-OPEN=yes >/dev/console || echo REO-OPEN=no >/dev/console
SH

# In the guest: every minute, the photo service's state on the console
# (printed by the hook when the gallery does not answer).
read -r -d '' diag <<'DIAG' || true
for t in 240 300; do
    sleep "$t"
    {
        echo "units $(systemctl is-active alp-immich.service alp-live-archive.service alpd.service user@50000.service | tr '\n' ' ')"
        for m in /var/lib/alp-pool/files /var/lib/alp-index/immich /run/alp/immich/originals; do
            echo "mount $m: $(findmnt -n -o SOURCE,FSTYPE "$m" | tr '\n' ' ')"
        done
        journalctl -b -o short-monotonic --no-pager -u alp-immich.service -u alp-live-archive.service -u user@50000.service | grep -v podman | head -n 30
        echo "times immich=$(systemctl show -p ActiveEnterTimestampMonotonic --value alp-immich.service) manager=$(systemctl show -p ActiveEnterTimestampMonotonic --value user@50000.service)"
        m=$(pgrep -u 50000 -x systemd | head -1); [ -n "$m" ] && echo "manager-sees $(grep -c alp/immich/originals /proc/$m/mountinfo) $(readlink /proc/$m/ns/mnt) host $(readlink /proc/1/ns/mnt)"
        journalctl -b _UID=50000 -o short-monotonic --no-pager 2>/dev/null | grep -iE 'immich|condition|fail' | tail -n 12
        journalctl -b -u alpd -o short-monotonic --no-pager | grep -iE 'immich|gallery|pool|archive' | tail -n 12
        journalctl -b -o short-monotonic --no-pager | grep -iE 'maintenance|restor|psql|pg_|terminat|out of memory|FATAL' | tail -n 25
    } | sed 's/^/IMMDIAG /' >/dev/console
done
DIAG
diag_b64=$(base64 -w0 <<<"$diag")

# 1. Install.
do_install "$target" ALPTARGET01 '--system $t --data $a' '$t,$a'

# 2. First start: pool, recovery code, photos, database backup.
export ALP_OVERLAY="$work/installed.qcow2" ALP_OVERLAY_SIZE=40G ALP_TPM=1 ALP_TPM_STATE="$work/tpm"
status=0
port=$(qa_free_port)
args="$dat -nic user,model=virtio-net-pci,hostfwd=tcp:127.0.0.1:$port-:443"
probe="$(QA_HTTP_TIMEOUT=90 qa_http_probe SETUP POST /api/v1/live/password/setup "$origin" "{\"password\":\"$pw\"}")
$(QA_HTTP_TIMEOUT=30 qa_http_probe POOL POST /api/v1/live/archive/create-pool "$origin" '{}')
-/bin/bash -c \"echo $(base64 -w0 <<<"$rec_script") | base64 -d > /run/t-rec.sh; bash /run/t-rec.sh $pw\"
-/usr/bin/systemd-run --unit=alp-immich-diag /bin/bash -c 'echo $diag_b64 | base64 -d | bash'
-/usr/bin/systemd-run --unit=alp-restore-agent /bin/bash -c 'echo $agent_b64 | base64 -d | bash -s 1'
$(qa_phone_pw_probe 1500)
/bin/bash -c 'sleep 60'"
out=$(ROUND=1 PORT=$port PW=$pw ALP_RAM=${ALP_IMMICH_RAM:-4G} ALP_PROBE="$probe" ALP_PROBE_DELAY=20 ALP_QEMU_ARGS="$args" \
    ALP_HOST_HOOK=hook "$here/run-vm.sh" "$target" 1500) || status=$?
words=$(sed -n 's/^.*REC-WORDLIST //p' <<<"$out" | tr -d '\r' | head -1)
grep -v 'REC-WORDLIST' <<<"$out" | qa_mask_phone_pw
(( status == 0 )) || { echo "FAIL: T-IMMICH-03 (first start)" >&2; exit 1; }
[[ $words =~ ^[a-z]+( [a-z]+){11}$ ]] || { echo "FAIL: no recovery code made" >&2; exit 1; }
echo "ok:   recovery code made"

# 3. The system disk is lost: install on a new one, the data disk reopened.
do_install "$target2" ALPTARGET04 '--system $t --reopen $a' '$t'

# 4. First start with the words: a restore waits, and the power goes.
export ALP_OVERLAY="$work/installed2.qcow2" ALP_TPM_STATE="$work/tpm2"
start() { # round, probe: a start of the new system disk; sets $out
    port=$(qa_free_port)
    args="$dat -nic user,model=virtio-net-pci,hostfwd=tcp:127.0.0.1:$port-:443"
    out=$(ROUND=$1 PORT=$port PW=$pw ALP_RAM=${ALP_IMMICH_RAM:-4G} ALP_PROBE="$2" ALP_PROBE_DELAY=20 ALP_QEMU_ARGS="$args" \
        ALP_HOST_HOOK=hook "$here/run-vm.sh" "$target2" 1500) || status=$?
    echo "${out//$words/<words>}" | qa_mask_phone_pw
    (( status == 0 )) || { echo "FAIL: T-IMMICH-03 (start $1)" >&2; exit 1; }
}
restagent() { echo "-/usr/bin/systemd-run --unit=alp-restore-agent /bin/bash -c 'echo $agent_b64 | base64 -d | bash -s $1'"; }
diagnose="-/usr/bin/systemd-run --unit=alp-immich-diag /bin/bash -c 'echo $diag_b64 | base64 -d | bash'"
start 2 "$(QA_HTTP_TIMEOUT=90 qa_http_probe SETUP POST /api/v1/live/password/setup "$origin" "{\"password\":\"$pw\"}")
$(restagent 2)
$diagnose
-/bin/bash -c \"echo $(base64 -w0 <<<"$reo_script") | base64 -d > /run/t-reo.sh; bash /run/t-reo.sh '$words'\""
grep -q 'REO-OPEN=yes' <<<"$out" || { echo "FAIL: the words did not open the pool" >&2; exit 1; }
echo "ok:   the words opened the pool on the new system disk"

# 5. and 6. Started again after each cut: the gallery comes back and stays.
signin=$(QA_HTTP_TIMEOUT=120 qa_http_probe SIGNIN POST /api/v1/live/console/signin "$origin" "{\"password\":\"$pw\"}")
start 3 "$signin
$(restagent 3)
$diagnose"
start 4 "$signin
$(restagent 4)
$diagnose
$(qa_phone_pw_probe 1500)"
echo "PASS: T-IMMICH-03"
