#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# T-SCREEN-03: the two ways of keeping ALPArchive on the USB stick (setup v3,
# ADR 0034, ADR 0029), driven through alpd's API in the order the screen
# sends them. CI only (installed version). Each part boots the stick with a
# fresh overlay; the disks are files in this script's work directory (never
# a disk of this machine).
# A. Keep on the stick, files kept open (a password for the console only):
#    password/setup with protection "console", then archive/create on an
#    existing ext4 partition (a plain folder, nothing erased). Passes when
#    the folder's id file is on the disk, the archive is mounted, the
#    partition is still ext4 (not LUKS, not erased) and the state says
#    not encrypted.
# B. Keep on the stick, encrypted: password/setup (encrypted), then the
#    whole disk as a pool: install/plan {"system": null, "keep_running":
#    true, "data": [disk]}, install/start with the plan's token, then
#    archive/create-pool. Passes when the pool is mounted, its member is
#    LUKS with a /dev/mapper/alp-pool-* mapping, the state says
#    encrypted, and no password-reopen step is asked for.
#    B2: the same stick restarted: a wrong password sent to console/signin
#    is refused and opens nothing; the right one, sent there as the
#    screen's lock screen does, opens the index and the pool, and the
#    photos disk is listed as the archive's disk.
# C. Keep on the stick with the second copy (setup's "Keep a second copy on
#    another disk", owner 0.2.93): the same calls as B with two data disks,
#    as the screen sends them. Passes when the plan erases both and plans
#    a mirror, the disks are prepared, the pool is mounted with RAID1 data
#    and metadata, and both members are LUKS.
# The password never shows in the output.
#
# Usage: tests/vm/t-screen-03.sh <disk-image>
set -euo pipefail
here=$(dirname "$(realpath "$0")")
# shellcheck disable=SC1091
. "$here/../lib/qa.sh"
image=${1:?usage: t-screen-03.sh <disk-image>}
[[ -f $image ]] || { echo "FAIL: image not found: $image" >&2; exit 2; }

work=$(mktemp -d -p "$(dirname "$(realpath "$image")")" t-screen-03.XXXXXX)
trap 'rm -rf "$work"' EXIT
pw=alpha-test-password-s3

fail=0
expect() { # label, ERE, output
    if grep -qE -- "$2" <<<"$3"; then echo "ok:   $1"; else echo "FAIL: $1" >&2; fail=1; fi
}

# Guest side, as root: a cookie jar so the calls after the password are
# signed in, as the screen is.
# shellcheck disable=SC2016  # the $... must reach the guest literally
common='set -u
A=http://127.0.0.1:8411/api/v1/live
c() { curl --unix-socket /run/alp/api/console.sock -s -m 600 -b /run/s3-jar -c /run/s3-jar -H "Origin: http://127.0.0.1:8411" -H "Content-Type: application/json" "$@"; }
st() { c -m 30 "$A/state"; }
wait_files() {
    for _ in $(seq 120); do mountpoint -q /var/lib/alp-pool/files && break; sleep 5; done
    mountpoint -q /var/lib/alp-pool/files && echo "S3-FILES yes" || echo "S3-FILES no"
}'

# Part A: a plain folder on an existing partition.
disk="$work/external.raw"
part=$(qa_make_disk "$disk")
read -r -d '' guest_a <<GUEST || true
$common
echo "S3-PW \$(c -o /dev/null -w '%{http_code}' -X POST "\$A/password/setup" -d '{"password":"$pw","protection":"console"}')"
echo "S3-CREATE \$(c -X POST "\$A/archive/create" -d '{"partuuid":"$part"}' | head -c 200)"
for _ in \$(seq 90); do [ -f /run/alp/host/ALPArchive/plain-id.txt ] && break; sleep 5; done
[ -f /run/alp/host/ALPArchive/plain-id.txt ] && echo "S3-FOLDER yes" || echo "S3-FOLDER no"
wait_files
d=\$(blkid -t PARTUUID=$part -o device | head -1)
echo "S3-PART \$(blkid -p -o value -s TYPE "\$d")"
cryptsetup isLuks "\$d" && echo "S3-LUKS yes" || echo "S3-LUKS no"
st | grep -o '"encrypted":[a-z]*' | head -1 | sed 's/^/S3-STATE /'
journalctl -b -o cat --no-pager | grep -iE 'archive|ALP-STO' | tail -8 | sed 's/^/S3-LOG /'
GUEST
args="-drive if=none,id=ext,format=raw,file=$disk -device qemu-xhci -device usb-storage,drive=ext"
status=0
out=$(ALP_OVERLAY="$work/stick-a.qcow2" ALP_RAM=${ALP_RAM:-4G} ALP_QEMU_ARGS="$args" ALP_PROBE_DELAY=10 \
    ALP_PROBE="-/bin/bash -c \"echo $(base64 -w0 <<<"$guest_a") | base64 -d | bash\"" \
    "$here/run-vm.sh" "$image" 900) || status=$?
grep -E '^S3-' <<<"$out" | tr -d '\r' || true
(( status == 0 )) || { echo "FAIL: T-SCREEN-03 (part A VM run failed)" >&2; exit 1; }
expect "A: a console password is set on the stick" '^S3-PW 200' "$out"
expect "A: the folder is made on the disk" '^S3-FOLDER yes' "$out"
expect "A: the archive is mounted" '^S3-FILES yes' "$out"
expect "A: the partition is still ext4 (nothing erased)" '^S3-PART ext4' "$out"
expect "A: no encryption" '^S3-LUKS no' "$out"
expect "A: the state says not encrypted" '^S3-STATE "encrypted":false' "$out"

# Part B: the whole disk as an encrypted pool, still on the stick.
data="$work/data.raw"
truncate -s 24G "$data"
read -r -d '' guest_b <<GUEST || true
$common
echo "S3-PW \$(c -o /dev/null -w '%{http_code}' -X POST "\$A/password/setup" -d '{"password":"$pw"}')"
d=\$(basename "\$(readlink -f /dev/disk/by-id/virtio-ALPDATA03)")
plan=\$(c -X POST "\$A/install/plan" -d "{\"system\":null,\"keep_running\":true,\"data\":[\"\$d\"]}")
echo "S3-PLAN \$(head -c 300 <<<"\$plan")"
tok=\$(grep -o '"confirm_token":"[0-9a-f]*"' <<<"\$plan" | cut -d'"' -f4)
echo "S3-START \$(c -X POST "\$A/install/start" -d "{\"system\":null,\"keep_running\":true,\"data\":[\"\$d\"],\"confirm_erase\":[\"\$d\"],\"confirm_token\":\"\$tok\"}" | head -c 200)"
j=
for _ in \$(seq 150); do
    j=\$(st | grep -o '"install":{"available":[a-z]*,"job":{[^}]*}' | head -1)
    grep -q '"running":false' <<<"\$j" && break
    sleep 2
done
echo "S3-JOB \$(grep -o '"result":"[^"]*"' <<<"\$j")"
echo "S3-POOL-START \$(c -X POST "\$A/archive/create-pool" -d '{}' | head -c 200)"
wait_files
m=\$(blkid -t PARTLABEL=alp-data -o device | head -1)
cryptsetup isLuks "\$m" && echo "S3-LUKS yes" || echo "S3-LUKS no"
ls /dev/mapper/alp-pool-* >/dev/null 2>&1 && echo "S3-MAPPER yes" || echo "S3-MAPPER no"
st | grep -o '"encrypted":[a-z]*' | head -1 | sed 's/^/S3-STATE /'
st | grep -o '"password_reopen":[a-z]*' | head -1 | sed 's/^/S3-REOPEN /'
journalctl -b -o cat --no-pager | grep -iE 'pool|ALP-STO|ALP-INST' | tail -8 | sed 's/^/S3-LOG /'

# The photo service's images (unpacked when the index opened, before the
# pool existed) must still be known to podman once the pool's @immich is
# bound (owner report 0.2.92: "image not known" for ever).
for _ in \$(seq 120); do grep -q '^state=done' /run/alp/immich/load-status 2>/dev/null && break; sleep 3; done
echo "S3-LOAD \$(head -1 /run/alp/immich/load-status 2>/dev/null)"
mountpoint -q /var/lib/alp-store && echo "S3-STORE mounted" || echo "S3-STORE missing"
for img in ghcr.io/immich-app/immich-server:v3.3.3 'ghcr.io/immich-app/postgres:14-vectorchord0.4.3-pgvectors0.2.0' docker.io/valkey/valkey:9; do
    setpriv --reuid 50000 --regid 50000 --clear-groups -- env XDG_RUNTIME_DIR=/run/user/50000 podman image exists "\$img" && echo "S3-IMAGE known" || echo "S3-IMAGE unknown \$img"
done
GUEST
args="-drive if=none,id=dat,format=raw,file=$data -device virtio-blk-pci,drive=dat,serial=ALPDATA03"
# The stick needs a by-id name too: keeping it writes the seed onto its
# own state (ALP-INST-403 without one, CI 2026-12-05).
out=$(ALP_OVERLAY="$work/stick-b.qcow2" ALP_DISK_SERIAL=ALPSTICK01 ALP_RAM=${ALP_RAM:-4G} ALP_QEMU_ARGS="$args" ALP_PROBE_DELAY=10 \
    ALP_PROBE="-/bin/bash -c \"echo $(base64 -w0 <<<"$guest_b") | base64 -d | bash\"" \
    "$here/run-vm.sh" "$image" 1200) || status=$?
grep -E '^S3-' <<<"$out" | tr -d '\r' || true
(( status == 0 )) || { echo "FAIL: T-SCREEN-03 (part B VM run failed)" >&2; exit 1; }
expect "B: an encrypting password is set on the stick" '^S3-PW 200' "$out"
expect "B: the plan erases the photos disk" '^S3-PLAN .*"erases"' "$out"
expect "B: the disk is prepared for the pool" '^S3-JOB "result":"ok"' "$out"
expect "B: the pool is mounted" '^S3-FILES yes' "$out"
expect "B: the member is encrypted (LUKS)" '^S3-LUKS yes' "$out"
expect "B: the pool's mapping is open" '^S3-MAPPER yes' "$out"
expect "B: the state says encrypted" '^S3-STATE "encrypted":true' "$out"
expect "B: the photo images were unpacked" '^S3-LOAD state=done' "$out"
expect "B: the image store is its own mount" '^S3-STORE mounted' "$out"
if grep -qE '^S3-IMAGE unknown' <<<"$out"; then echo "FAIL: B: an image is unknown to podman after the pool was made" >&2; fail=1; fi
expect "B: the photo images are known after the pool was made" '^S3-IMAGE known' "$out"
# Owner report 0.2.92: no "Let your password reopen the backup disk" step
# for a pool (it is reopened elsewhere with the recovery words).
expect "B: no password-reopen step for the pool" '^S3-REOPEN "password_reopen":true' "$out"
(( fail == 0 )) || { echo "FAIL: T-SCREEN-03" >&2; exit 1; }

# Part B2: restart the same stick with the photos disk. The lock screen
# sends the password to console/signin (the native screen never sends
# unlock); that must open the index and then the pool (owner report
# 0.2.92: "Photo disk still stays locked after reboot").
read -r -d '' guest_b2 <<GUEST || true
$common
st | grep -o '"lock":{[^}]*}' | grep -o '"state":"[a-z]*"' | head -1 | sed 's/^/S3-B2-LOCK /'
# A wrong password first: refused, the index stays closed (the new way
# into the index checks the password like unlock does).
echo "S3-B2-WRONG \$(c -X POST "\$A/console/signin" -d '{"password":"not-the-password-b2"}' | grep -o '"key":"[a-z_.]*"' | head -1)"
mountpoint -q /var/lib/alp-index && echo "S3-B2-INDEX-AFTER-WRONG open" || echo "S3-B2-INDEX-AFTER-WRONG closed"
echo "S3-B2-SIGNIN \$(c -o /dev/null -w '%{http_code}' -X POST "\$A/console/signin" -d '{"password":"$pw"}')"
wait_files
mountpoint -q /var/lib/alp-index && echo "S3-B2-INDEX open" || echo "S3-B2-INDEX closed"
st | grep -o '"archive":{"encrypted":[a-z]*' | head -1 | sed 's/^/S3-B2-ARCHIVE /'
c "\$A/disks" | grep -o '"lock":"[a-z_]*"' | sort -u | tr '\n' ' ' | sed 's/^/S3-B2-LOCKS /'; echo
cat /run/alp/archive-open-error 2>/dev/null | sed 's/^/S3-B2-OPEN-ERROR /'

# The photo service's images (unpacked when the index opened, before the
# pool existed) must still be known to podman once the pool's @immich is
# bound (owner report 0.2.92: "image not known" for ever).
for _ in \$(seq 120); do grep -q '^state=done' /run/alp/immich/load-status 2>/dev/null && break; sleep 3; done
echo "S3-B2-LOAD \$(head -1 /run/alp/immich/load-status 2>/dev/null)"
mountpoint -q /var/lib/alp-store && echo "S3-B2-STORE mounted" || echo "S3-B2-STORE missing"
for img in ghcr.io/immich-app/immich-server:v3.3.3 'ghcr.io/immich-app/postgres:14-vectorchord0.4.3-pgvectors0.2.0' docker.io/valkey/valkey:9; do
    setpriv --reuid 50000 --regid 50000 --clear-groups -- env XDG_RUNTIME_DIR=/run/user/50000 podman image exists "\$img" && echo "S3-B2-IMAGE known" || echo "S3-B2-IMAGE unknown \$img"
done
GUEST
status=0
out=$(ALP_OVERLAY="$work/stick-b.qcow2" ALP_DISK_SERIAL=ALPSTICK01 ALP_RAM=${ALP_RAM:-4G} ALP_QEMU_ARGS="$args" ALP_PROBE_DELAY=10 \
    ALP_PROBE="-/bin/bash -c \"echo $(base64 -w0 <<<"$guest_b2") | base64 -d | bash\"" \
    "$here/run-vm.sh" "$image" 900) || status=$?
grep -E '^S3-' <<<"$out" | tr -d '\r' || true
(( status == 0 )) || { echo "FAIL: T-SCREEN-03 (part B2 VM run failed)" >&2; exit 1; }
expect "B2: after the restart the stick asks for the password" '^S3-B2-LOCK "state":"locked"' "$out"
expect "B2: a wrong password is refused" '^S3-B2-WRONG "key":"password.wrong"' "$out"
expect "B2: a wrong password leaves the index closed" '^S3-B2-INDEX-AFTER-WRONG closed' "$out"
expect "B2: the lock screen's sign-in is accepted" '^S3-B2-SIGNIN 200' "$out"
expect "B2: the sign-in opened the index" '^S3-B2-INDEX open' "$out"
expect "B2: the pool opened after the restart" '^S3-FILES yes' "$out"
expect "B2: the photos disk is the archive's disk, in use" '^S3-B2-LOCKS .*"lock":"backup"' "$out"
expect "B2: the images are in the store after the restart" '^S3-B2-LOAD state=done' "$out"
if grep -qE '^S3-B2-IMAGE unknown' <<<"$out"; then echo "FAIL: B2: an image is unknown to podman after the restart" >&2; fail=1; fi
expect "B2: the photo images are known after the restart" '^S3-B2-IMAGE known' "$out"
if grep -qF -- "$pw" <<<"$out"; then echo "FAIL: the password showed in the output" >&2; fail=1; fi
(( fail == 0 )) || { echo "FAIL: T-SCREEN-03" >&2; exit 1; }

# Part C: the second copy, two whole disks as an encrypted mirror on the
# stick (where_page.rs "Keep a second copy", install.rs erase_picked).
data_c1="$work/data-c1.raw" data_c2="$work/data-c2.raw"
truncate -s 24G "$data_c1"
truncate -s 24G "$data_c2"
read -r -d '' guest_c <<GUEST || true
$common
echo "S3C-PW \$(c -o /dev/null -w '%{http_code}' -X POST "\$A/password/setup" -d '{"password":"$pw"}')"
d1=\$(basename "\$(readlink -f /dev/disk/by-id/virtio-ALPDATA05)")
d2=\$(basename "\$(readlink -f /dev/disk/by-id/virtio-ALPDATA06)")
choice="\"system\":null,\"keep_running\":true,\"data\":[\"\$d1\",\"\$d2\"]"
plan=\$(c -X POST "\$A/install/plan" -d "{\$choice}")
n=\$(grep -o '"name":"[a-z0-9]*"' <<<"\$plan" | sort -u | grep -cE "\"(\$d1|\$d2)\"")
echo "S3C-ERASES \$n"
echo "S3C-PROFILE \$(grep -o '"data_profile":"[a-z0-9]*"' <<<"\$plan" | head -1)"
tok=\$(grep -o '"confirm_token":"[0-9a-f]*"' <<<"\$plan" | cut -d'"' -f4)
echo "S3C-START \$(c -X POST "\$A/install/start" -d "{\$choice,\"confirm_erase\":[\"\$d1\",\"\$d2\"],\"confirm_token\":\"\$tok\"}" | head -c 200)"
j=
for _ in \$(seq 150); do
    j=\$(st | grep -o '"install":{"available":[a-z]*,"job":{[^}]*}' | head -1)
    grep -q '"running":false' <<<"\$j" && break
    sleep 2
done
echo "S3C-JOB \$(grep -o '"result":"[^"]*"' <<<"\$j")"
echo "S3C-POOL-START \$(c -X POST "\$A/archive/create-pool" -d '{}' | head -c 200)"
wait_files
btrfs filesystem df /var/lib/alp-pool/files | sed 's/^/S3C-DF=/'
l=0
for m in \$(blkid -t PARTLABEL=alp-data -o device); do cryptsetup isLuks "\$m" && l=\$((l + 1)); done
echo "S3C-LUKS \$l"
journalctl -b -o cat --no-pager | grep -iE 'pool|ALP-STO|ALP-INST' | tail -8 | sed 's/^/S3C-LOG /'
GUEST
args="-drive if=none,id=c1,format=raw,file=$data_c1 -device virtio-blk-pci,drive=c1,serial=ALPDATA05"
args+=" -drive if=none,id=c2,format=raw,file=$data_c2 -device virtio-blk-pci,drive=c2,serial=ALPDATA06"
status=0
out=$(ALP_OVERLAY="$work/stick-c.qcow2" ALP_DISK_SERIAL=ALPSTICK02 ALP_RAM=${ALP_RAM:-4G} ALP_QEMU_ARGS="$args" ALP_PROBE_DELAY=10 \
    ALP_PROBE="-/bin/bash -c \"echo $(base64 -w0 <<<"$guest_c") | base64 -d | bash\"" \
    "$here/run-vm.sh" "$image" 1200) || status=$?
grep -E '^S3C-' <<<"$out" | tr -d '\r' || true
(( status == 0 )) || { echo "FAIL: T-SCREEN-03 (part C VM run failed)" >&2; exit 1; }
expect "C: an encrypting password is set on the stick" '^S3C-PW 200' "$out"
expect "C: the plan erases both disks" '^S3C-ERASES 2' "$out"
expect "C: the plan makes a mirror" '^S3C-PROFILE "data_profile":"raid1"' "$out"
expect "C: both disks are prepared for the pool" '^S3C-JOB "result":"ok"' "$out"
expect "C: the pool is mounted" '^S3-FILES yes' "$out"
expect "C: data is RAID1 (a copy on each disk)" '^S3C-DF=Data, RAID1' "$out"
expect "C: metadata is RAID1" '^S3C-DF=Metadata, RAID1' "$out"
expect "C: both members are encrypted (LUKS)" '^S3C-LUKS 2' "$out"

if grep -qF -- "$pw" <<<"$out"; then echo "FAIL: the password showed in the output" >&2; fail=1; fi
(( fail == 0 )) || { echo "FAIL: T-SCREEN-03" >&2; exit 1; }
echo "PASS: T-SCREEN-03"
