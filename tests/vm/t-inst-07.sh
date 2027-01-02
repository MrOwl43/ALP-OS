#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# T-INST-07: "Install on this computer" from a stick that has its archive
# open: the archive comes along untouched (ADR 0109). CI only (installed
# version), and not run before the owner says so. Three sparse files in this
# script's own work directory (never a disk of this machine): ALPDATA21 and
# ALPDATA22 hold an encrypted mirror, ALPTARGET07 is the computer's blank
# disk.
# 1. The mirror is made from the stick and a file is written. Then:
#    - the disk list says which disks are the archive's;
#    - a plan that puts ALP-OS on one of them is refused;
#    - a start with a token nobody confirmed closes the archive, is refused by
#      the installer with nothing written to the blank disk, and the archive is
#      open again with its file;
#    - a photo is put into the gallery after that, so that no backup of the
#      gallery holds it yet;
#    - the real start installs: the gallery is saved, phone uploads are paused,
#      the archive is closed, stays closed, and its disks' partition tables and
#      LUKS headers are byte for byte the same.
# 2. The stick is started with one disk of the archive missing: the install is
#    refused before anything is closed or written.
# 3. The installed disk starts without the stick: it asks for the archive, a
#    wrong password is refused, the ALP-OS Password opens it, the file is
#    intact and the gallery holds the photo. Before that no key of the archive
#    was on the disk.
# Part 2 uses a second blank disk, so the installed one stays as it is.
# The password never shows in the output.
#
# Usage: tests/vm/t-inst-07.sh <disk-image>
set -euo pipefail
here=$(dirname "$(realpath "$0")")
image=${1:?usage: t-inst-07.sh <disk-image>}
[[ -f $image ]] || { echo "FAIL: image not found: $image" >&2; exit 2; }
work=$(mktemp -d -p "$(dirname "$(realpath "$image")")" t-inst-07.XXXXXX)
trap 'rm -rf "$work"' EXIT
pw=alpha-test-password-i7
truncate -s 24G "$work/1.raw" "$work/2.raw"
truncate -s 40G "$work/target.raw" "$work/blank.raw"
# A real picture of 8x8 random pixels, small enough for the guest's script.
photo=$(python3 -I - <<'PNG'
import base64, os, struct, zlib
def chunk(kind, data):
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
rows = b"".join(b"\0" + os.urandom(8 * 3) for _ in range(8))
png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 8, 8, 8, 2, 0, 0, 0)) \
    + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b"")
print(base64.b64encode(png).decode())
PNG
)
photo_sum=$(base64 -d <<<"$photo" | sha256sum | cut -c1-64)

fail=0
expect() { # label, ERE, output
    if grep -qE -- "$2" <<<"$3"; then echo "ok:   $1"; else echo "FAIL: $1" >&2; fail=1; fi
}
stop_if_failed() { (( fail == 0 )) || { echo "FAIL: T-INST-07" >&2; exit 1; }; }

# Guest side, as root, signed in as the screen is (a cookie jar).
# shellcheck disable=SC2016  # the $... must reach the guest literally
common='set -u
echo 1 > /proc/sys/kernel/printk
A=http://127.0.0.1:8411/api/v1/live
F=/var/lib/alp-pool/files
c() { curl --unix-socket /run/alp/api/console.sock -s -m 600 -b /run/i7-jar -c /run/i7-jar -H "Origin: http://127.0.0.1:8411" -H "Content-Type: application/json" "$@"; }
st() { c -m 60 "$A/state"; }
disk() { basename "$(readlink -f "/dev/disk/by-id/virtio-$1")"; }
key() { grep -o "\"key\":\"[a-z_.]*\"" | head -1; }
signin() { echo "I7-SIGNIN $(c -o /dev/null -w "%{http_code}" -X POST "$A/console/signin" -d "{\"password\":\"$1\"}")"; }
opened() { # label
    for _ in $(seq 120); do mountpoint -q $F && break; sleep 2; done
    mountpoint -q $F && echo "I7-FILES-$1 yes" || echo "I7-FILES-$1 no"
}
sum() { echo "I7-SUM-$1 $(sha256sum < $F/keep.bin | cut -c1-64)"; }
job() { # waits for the end of the install: its result
    local j=""
    for _ in $(seq 300); do
        j=$(st | grep -o "\"install\":{\"available\":[a-z]*,\"job\":{[^}]*}" | head -1)
        grep -q "\"running\":false" <<<"$j" && break
        sleep 2
    done
    grep -o "\"result\":\"[^\"]*\"" <<<"$j"
}
# The gallery, with the key of alpd.
I=http://127.0.0.1:2283/api
g() { curl -s -m 60 -H "x-api-key: $(cat /var/lib/alp-index/alp/immich/admin-api-key 2>/dev/null)" "$@"; }
gallery() { # label: waits until it answers with that key
    local c=""
    for _ in $(seq 450); do
        c=$(g -o /dev/null -w "%{http_code}" "$I/server/statistics"); [ "$c" = 200 ] && break; sleep 2
    done
    echo "I7-GALLERY-$1 $c"
}
paused() { [ -e /run/alp/uploads-paused ] && echo "I7-PAUSED-$1 yes" || echo "I7-PAUSED-$1 no"; }
token() { grep -o "\"confirm_token\":\"[0-9a-f]*\"" | cut -d"\"" -f4; }
blank() { blkid -p "/dev/$1" >/dev/null 2>&1 && echo written || echo blank; }
# The first 48 MiB: the partition table and the LUKS headers with the slots.
heads() { for s in ALPDATA21 ALPDATA22; do head -c 48M "/dev/$(disk $s)" | sha256sum | cut -c1-64; done | paste -sd/; }'

out=
run() { # part image overlay serial disks guest-script: sets $out
    local status=0
    out=$(ALP_OVERLAY="$work/$3.qcow2" ALP_DISK_SERIAL="$4" ALP_RAM=${ALP_RAM:-4G} ALP_QEMU_ARGS="$5" ALP_PROBE_DELAY=10 \
        ALP_PROBE="-/bin/bash -c \"echo $(base64 -w0 <<<"$6") | base64 -d | bash\"" \
        "$here/run-vm.sh" "$2" 2700) || status=$?
    grep -E '^I7-' <<<"$out" | tr -d '\r' || true
    if grep -qF -- "$pw" <<<"$out"; then echo "FAIL: the password showed in the output" >&2; fail=1; fi
    (( status == 0 )) || { tail -n 40 <<<"$out"; echo "FAIL: T-INST-07 (part $1 VM run failed)" >&2; exit 1; }
}
drive() { # id file serial
    echo "-drive if=none,id=$1,format=raw,file=$work/$2.raw -device virtio-blk-pci,drive=$1,serial=$3"
}
data1=$(drive m1 1 ALPDATA21)
data2=$(drive m2 2 ALPDATA22)

read -r -d '' guest <<GUEST || true
$common
echo "I7-PW \$(c -o /dev/null -w '%{http_code}' -X POST "\$A/password/setup" -d '{"password":"$pw"}')"
d1=\$(disk ALPDATA21) d2=\$(disk ALPDATA22) t=\$(disk ALPTARGET07)
choice="\"system\":null,\"keep_running\":true,\"internal\":true,\"data\":[\"\$d1\",\"\$d2\"]"
tok=\$(c -X POST "\$A/install/plan" -d "{\$choice}" | token)
c -o /dev/null -X POST "\$A/install/start" -d "{\$choice,\"confirm_erase\":[\"\$d1\",\"\$d2\"],\"confirm_token\":\"\$tok\"}"
echo "I7-MADE \$(job)"
c -X POST "\$A/archive/create-pool" -d '{}' >/dev/null
opened MADE
gallery MADE
for _ in \$(seq 60); do st | grep -q '"encrypted":' && break; sleep 2; done
head -c 60M /dev/urandom > \$F/keep.bin; sync
sum MADE
echo "I7-OWN \$(c "\$A/install/disks" | grep -o '"own_archive":true' | wc -l)"
echo "I7-ON-ARCHIVE \$(c -X POST "\$A/install/plan" -d "{\"system\":\"\$d1\",\"keep_archive\":true}" | key)"
keep="\"system\":\"\$t\",\"keep_archive\":true"
plan=\$(c -X POST "\$A/install/plan" -d "{\$keep}")
tok=\$(token <<<"\$plan")
echo "I7-TOKEN \$([ -n "\$tok" ] && echo yes || echo no)"
start() { c -o /dev/null -w '%{http_code}' -X POST "\$A/install/start" -d "{\$keep,\"confirm_erase\":[\"\$t\"],\"confirm_token\":\"\$1\"}"; }
before=\$(heads)
echo "I7-STALE-START \$(start 0000000000000000000000000000000000000000000000000000000000000000)"
echo "I7-STALE \$(job)"
echo "I7-STALE-DISK \$(blank "\$t")"
opened STALE
sum STALE
for _ in \$(seq 60); do st | grep -q '"encrypted":' && break; sleep 2; done
gallery STALE
paused STALE
echo $photo | base64 -d > /run/i7.png
at=2026-01-01T00:00:00.000Z
echo "I7-PHOTO \$(g -F deviceAssetId=i7.png -F deviceId=alp-qa -F fileCreatedAt=\$at -F fileModifiedAt=\$at -F assetData=@/run/i7.png "\$I/assets" | grep -o '"id":"[0-9a-f-]*"' | cut -d'"' -f4)"
echo "I7-START \$(start "\$tok")"
echo "I7-INSTALLED \$(job)"
paused START
# It must not open here again.
sleep 20
mountpoint -q \$F && echo "I7-CLOSED no" || echo "I7-CLOSED yes"
echo "I7-MAPPINGS \$(find /dev/mapper -name 'alp-pool-*' | wc -l)"
[ "\$before" = "\$(heads)" ] && echo "I7-HEADS same" || echo "I7-HEADS changed"
echo "I7-PLACE \$(st | grep -o '"place":"[a-z]*"' | head -1)"
journalctl -b -u alpd.service -o cat --no-pager | grep -iE 'install|ALP-' | tail -12 | sed 's/^/I7-LOG /'
GUEST
run 1 "$image" stick ALPSTICK07 "$data1 $data2 $(drive tg target ALPTARGET07)" "$guest"
one=$out
expect "1: the mirror is made" '^I7-MADE "result":"ok"' "$out"
expect "1: and open" '^I7-FILES-MADE yes' "$out"
expect "1: and its gallery runs" '^I7-GALLERY-MADE 200' "$out"
expect "1: the disk list names both disks of the archive" '^I7-OWN 2' "$out"
expect "1: ALP-OS never goes on a disk of the archive" '^I7-ON-ARCHIVE "key":"install.refused"' "$out"
expect "1: the computer's own disk can be planned" '^I7-TOKEN yes' "$out"
expect "1: a start nobody confirmed ends with an error" '^I7-STALE "result":"ALP-INST-401"' "$out"
expect "1: with nothing written" '^I7-STALE-DISK blank' "$out"
expect "1: and the archive is open again" '^I7-FILES-STALE yes' "$out"
expect "1: and its gallery runs again" '^I7-GALLERY-STALE 200' "$out"
expect "1: and phones may send again" '^I7-PAUSED-STALE no' "$out"
expect "1: a photo is in the gallery" '^I7-PHOTO [0-9a-f-]{36}' "$out"
expect "1: the confirmed start installs" '^I7-INSTALLED "result":"ok"' "$out"
expect "1: phones send nothing more" '^I7-PAUSED-START yes' "$out"
expect "1: the archive stays closed" '^I7-CLOSED yes' "$out"
expect "1: no mapping is left" '^I7-MAPPINGS 0' "$out"
expect "1: the partition tables and LUKS headers did not change" '^I7-HEADS same' "$out"
expect "1: a restart comes next" '^I7-PLACE "place":"installed"' "$out"
sum=$(sed -n 's/^I7-SUM-MADE \([0-9a-f]\{64\}\).*/\1/p' <<<"$one" | head -1)
id=$(sed -n 's/^I7-PHOTO \([0-9a-f-]\{36\}\).*/\1/p' <<<"$one" | head -1)
[[ -n $sum ]] || { echo "FAIL: 1: no test file" >&2; fail=1; }
expect "1: the file is intact after the refused start" "^I7-SUM-STALE $sum" "$out"
stop_if_failed

read -r -d '' guest <<GUEST || true
$common
signin '$pw'
opened ALONE
b=\$(disk ALPTARGET08)
echo "I7-MISSING \$(c -X POST "\$A/install/plan" -d "{\"system\":\"\$b\",\"keep_archive\":true}" | key)"
echo "I7-MISSING-DISK \$(blank "\$b")"
mountpoint -q \$F && echo "I7-STILL-OPEN yes" || echo "I7-STILL-OPEN no"
GUEST
run 2 "$image" stick ALPSTICK07 "$data1 $(drive bl blank ALPTARGET08)" "$guest"
expect "2: the archive opens with one disk" '^I7-FILES-ALONE yes' "$out"
expect "2: a missing disk stops the install" '^I7-MISSING "key":"install.keep_not_whole"' "$out"
expect "2: with nothing written" '^I7-MISSING-DISK blank' "$out"
expect "2: and the archive still open" '^I7-STILL-OPEN yes' "$out"
stop_if_failed

read -r -d '' guest <<GUEST || true
$common
echo "I7-POOL \$(st | grep -o '"pool":"[a-z]*"' | head -1)"
echo "I7-KEY-FILES \$(find /var/lib/alp /var/lib/alp-index -name pool.key 2>/dev/null | wc -l)"
echo "I7-PW \$(c -o /dev/null -w '%{http_code}' -X POST "\$A/password/setup" -d '{"password":"$pw"}')"
reopen() { # label body
    c -X POST "\$A/archive/reopen-pool" -d "\$2" >/dev/null
    for _ in \$(seq 90); do
        st | grep -o '"id":"archive.reopen"[^{}]*' | grep -qE '"state":"(done|failed)"' && break
        sleep 2
    done
    echo "I7-REOPEN-\$1 \$(st | grep -o '"id":"archive.reopen"[^{}]*' | grep -o '"state":"[a-z]*"' | head -1)"
}
echo "I7-WRONG \$(c -X POST "\$A/archive/reopen-pool" -d '{"password":"not-the-password-1"}' | key)"
mountpoint -q \$F && echo "I7-WRONG-OPENED yes" || echo "I7-WRONG-OPENED no"
reopen RIGHT '{"password":"$pw"}'
opened INSTALLED
sum INSTALLED
for _ in \$(seq 450); do [ "\$(g -o /dev/null -w '%{http_code}' "\$I/assets/$id")" = 200 ] && break; sleep 2; done
echo "I7-PHOTO-INSTALLED \$(g "\$I/assets/$id/original" | sha256sum | cut -c1-64)"
btrfs filesystem df \$F | sed 's/^/I7-DF=/'
GUEST
run 3 "$work/target.raw" installed ALPTARGET07 "$data1 $data2" "$guest"
expect "3: the installed system asks for the archive" '^I7-POOL "pool":"reopen"' "$out"
expect "3: no key of the archive came with it" '^I7-KEY-FILES 0' "$out"
expect "3: a wrong password opens nothing" '^I7-WRONG-OPENED no' "$out"
expect "3: the ALP-OS Password opens it" '^I7-REOPEN-RIGHT "state":"done"' "$out"
expect "3: it is open" '^I7-FILES-INSTALLED yes' "$out"
expect "3: still a mirror" '^I7-DF=Data, RAID1' "$out"
expect "3: the file is intact" "^I7-SUM-INSTALLED $sum" "$out"
expect "3: the gallery came along with its last photo" "^I7-PHOTO-INSTALLED $photo_sum" "$out"
stop_if_failed
echo "PASS: T-INST-07"
