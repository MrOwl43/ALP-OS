#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# T-MIRROR-02: a broken disk of a two-disk archive is replaced (ADR 0068), and
# both disks are compared after a power cut (ADR 0067). CI only (installed
# version). ALPArchive is kept on the USB stick with an encrypted mirror, made
# as in T-MIRROR-01. Three sparse files in this script's own work directory
# (never a disk of this machine); the third one is smaller.
# 1. The mirror is made and a file written. The VM is then cut off, like a
#    power cut.
# 2. Started with both: a compare is owed, runs when asked for, and is owed no
#    more, also not after the archive was closed and opened. A replacement is not offered while both disks work. Files are
#    written, synced only into the log, and the power goes again.
# 3. Disk 2 never comes back; disk 3 is there. The answers name the lost disk
#    and the sizes. A wrong password erases nothing. Disk 3 takes its place,
#    new files are saved at once, and the power goes a moment later.
# 4. Started with disk 2 connected again: the copying goes on without it and
#    ends; both disks are compared; the archive is a mirror of 1 and 3.
# 5. Started with disk 3 alone: every file is there. Not a byte of disk 2
#    changed since it was lost.
# 6. A new archive on disk 4 gets disk 5, and disk 4 drops out while files are
#    copied. Nothing may end then: not the copy, and nobody goes back to one
#    disk. Disk 4 comes back and is repaired; the archive then ends by itself as
#    a mirror, and the files of the time without disk 4 are there.
# Not covered: going back to one disk after such a repair, a disk that fails
# while it is written to, damaged files on the good disk, power cuts during the
# copying itself, recovery words (the loop tests,
# crates/alp-storage/tests/grow_loop.rs, and unit tests).
# The password never shows in the output.
#
# Usage: tests/vm/t-mirror-02.sh <disk-image>
set -euo pipefail
here=$(dirname "$(realpath "$0")")
image=${1:?usage: t-mirror-02.sh <disk-image>}
[[ -f $image ]] || { echo "FAIL: image not found: $image" >&2; exit 2; }
work=$(mktemp -d -p "$(dirname "$(realpath "$image")")" t-mirror-02.XXXXXX)
trap 'rm -rf "$work"' EXIT
pw=alpha-test-password-m2
truncate -s 24G "$work/1.raw" "$work/2.raw"
truncate -s 20G "$work/3.raw"
truncate -s 24G "$work/4.raw" "$work/5.raw"
stick=stick

fail=0
expect() { # label, ERE, output
    if grep -qE -- "$2" <<<"$3"; then echo "ok:   $1"; else echo "FAIL: $1" >&2; fail=1; fi
}
refuse() { # label, ERE, output: fails when a line matches
    if grep -qE -- "$2" <<<"$3"; then echo "FAIL: $1" >&2; fail=1; else echo "ok:   $1"; fi
}
stop_here() { (( fail == 0 )) || { echo "FAIL: T-MIRROR-02" >&2; exit 1; }; }

# Guest side, as root, signed in as the screen is (a cookie jar).
# shellcheck disable=SC2016  # the $... must reach the guest literally
common='set -u
# A kernel message on the console could land inside a printed line.
echo 1 > /proc/sys/kernel/printk
A=http://127.0.0.1:8411/api/v1/live
F=/var/lib/alp-pool/files
c() { curl --unix-socket /run/alp/api/console.sock -s -m 600 -b /run/m2-jar -c /run/m2-jar -H "Origin: http://127.0.0.1:8411" -H "Content-Type: application/json" "$@"; }
st() { c -m 60 "$A/state" | tr -d "\n"; }
disk() { basename "$(readlink -f "/dev/disk/by-id/virtio-$1")"; }
opened() {
    for _ in $(seq 120); do mountpoint -q $F && break; sleep 5; done
    mountpoint -q $F && echo "M2-FILES yes" || echo "M2-FILES no"
    findmnt -no OPTIONS /run/alp/pool | sed "s/^/M2-MOUNT /"
}
owed() { echo "M2-OWED-$1 $(cat /var/lib/alp/pool-unclean 2>/dev/null || echo none)"; }
# Asked for, so it does not wait for ten quiet minutes.
compare() {
    for _ in $(seq 30); do
        echo "M2-ASKED $(c -o /dev/null -w "%{http_code}" -X POST "$A/archive/check" -d "{}")" | grep " 202" && break
        sleep 10
    done
    for _ in $(seq 60); do [ -e /var/lib/alp/pool-unclean ] || break; sleep 10; done
}
# A key of the state that is one word or null.
key() { st | grep -oE "\"$1\":(\"[^\"]*\"|null|true|false)" | head -1; }
signin() { echo "M2-SIGNIN $(c -o /dev/null -w "%{http_code}" -X POST "$A/console/signin" -d "{\"password\":\"$1\"}")"; }
sums() { for f in $F/*.bin; do echo "M2-SUM $(basename "$f") $(sha256sum < "$f" | cut -c1-64)"; done; }'

out=
run() { # part disk-args guest-script timeout: sets $out
    local status=0
    out=$(ALP_OVERLAY="$work/$stick.qcow2" ALP_DISK_SERIAL=ALPSTICK06 ALP_RAM=${ALP_RAM:-4G} ALP_QEMU_ARGS="$2" ALP_PROBE_DELAY=10 \
        ALP_PROBE="-/bin/bash -c \"echo $(base64 -w0 <<<"$3") | base64 -d | bash\"" \
        "$here/run-vm.sh" "$image" "$4") || status=$?
    grep -E '^M2-' <<<"$out" | tr -d '\r' || true
    if grep -qF -- "$pw" <<<"$out"; then echo "FAIL: the password showed in the output" >&2; fail=1; fi
    (( status == 0 )) || { tail -n 40 <<<"$out"; echo "FAIL: T-MIRROR-02 (part $1 VM run failed)" >&2; exit 1; }
}
disk1="-drive if=none,id=m1,format=raw,file=$work/1.raw -device virtio-blk-pci,drive=m1,serial=ALPDATA21"
disk2="-drive if=none,id=m2,format=raw,file=$work/2.raw -device virtio-blk-pci,drive=m2,serial=ALPDATA22"
disk3="-drive if=none,id=m3,format=raw,file=$work/3.raw -device virtio-blk-pci,drive=m3,serial=ALPDATA23"
disk4="-drive if=none,id=m4,format=raw,file=$work/4.raw -device virtio-blk-pci,drive=m4,serial=ALPDATA24"
# Slow, so that the copying does not end before the script looks.
disk5="-drive if=none,id=m5,format=raw,file=$work/5.raw,throttling.bps-write=31457280 -device virtio-blk-pci,drive=m5,serial=ALPDATA25"
# The files of $1 all read back the same in $2.
same() { # label, output with the sums wanted, output with the sums found
    local want n=0
    while read -r want; do
        n=$((n + 1))
        grep -qF -- "$want" <<<"$3" || { echo "FAIL: $1: ${want%% *}" >&2; fail=1; return; }
    done < <(tr -d '\r' <<<"$2" | sed -n 's/^M2-SUM //p')
    if (( n > 0 )); then echo "ok:   $1 ($n files)"; else echo "FAIL: $1: no files" >&2; fail=1; fi
}

read -r -d '' guest <<GUEST || true
$common
echo "M2-PW \$(c -o /dev/null -w '%{http_code}' -X POST "\$A/password/setup" -d '{"password":"$pw"}')"
d1=\$(disk ALPDATA21) d2=\$(disk ALPDATA22)
choice="\"system\":null,\"keep_running\":true,\"internal\":true,\"data\":[\"\$d1\",\"\$d2\"]"
tok=\$(c -X POST "\$A/install/plan" -d "{\$choice}" | grep -o '"confirm_token":"[0-9a-f]*"' | cut -d'"' -f4)
echo "M2-START \$(c -o /dev/null -w '%{http_code}' -X POST "\$A/install/start" -d "{\$choice,\"confirm_erase\":[\"\$d1\",\"\$d2\"],\"confirm_token\":\"\$tok\"}")"
for _ in \$(seq 150); do
    st | grep -o '"install":{"available":[a-z]*,"job":{[^}]*}' | grep -q '"running":false' && break
    sleep 2
done
c -X POST "\$A/archive/create-pool" -d '{}' >/dev/null
opened
btrfs filesystem df \$F | sed 's/^/M2-DF=/'
head -c 60M /dev/urandom > \$F/before.bin; sync
sums
sync
GUEST
run 1 "$disk1 $disk2" "$guest" 1200
expect "1: the mirror is made" '^M2-FILES yes' "$out"
expect "1: data is RAID1" '^M2-DF=Data, RAID1' "$out"
one=$out
stop_here

read -r -d '' guest <<GUEST || true
$common
systemctl mask --runtime alp-immich.service alp-immich-images.service
signin '$pw'
opened
owed CUT
# The first look at the disks comes within a minute; "check" is null before it.
for _ in \$(seq 30); do st | grep -q '"check":{' && break; sleep 5; done
echo "M2-ALONE \$(st | grep -oE '"check":\{[^}]*' | grep -oE '"state":"[a-z]*"')"
compare
owed COMPARED
systemctl stop alp-live-archive.service
echo "M2-CLOSED \$(ls /var/lib/alp/pool-open 2>/dev/null || echo closed)"
systemctl restart alp-live-archive.service
opened
owed CLEAN
btrfs device stats -c /run/alp/pool >/dev/null; echo "M2-STATS \$?"
echo "M2-REFUSED \$(key add_disk_refused)"
echo "M2-REPLACES \$(key replaces)"
sync
for i in 1 2 3; do head -c 3M /dev/urandom | dd of=\$F/last\$i.bin conv=fsync status=none; done
sums
GUEST
run 2 "$disk1 $disk2" "$guest" 1500
expect "2: the archive opens" '^M2-FILES yes' "$out"
expect "2: the power cut is noted" '^M2-OWED-CUT new' "$out"
expect "2: and no check begins by itself (ADR 0082)" '^M2-ALONE "state":"none"' "$out"
expect "2: and is owed no more when it is done" '^M2-OWED-COMPARED none' "$out"
expect "2: closed as it should be" '^M2-CLOSED closed' "$out"
expect "2: and nothing is owed after that" '^M2-OWED-CLEAN none' "$out"
expect "2: the error counters are zero" '^M2-STATS 0' "$out"
expect "2: no disk is replaced while both work" '^M2-REFUSED .*two_disks' "$out"
expect "2: and none is named for it" '^M2-REPLACES .*null' "$out"
same "2: the first file is there" "$one" "$out"
two=$out
stop_here

old_was=$(sha256sum <"$work/2.raw")
read -r -d '' guest <<GUEST || true
$common
systemctl mask --runtime alp-immich.service alp-immich-images.service
signin '$pw'
opened
look=\$(c "\$A/archive/disk/add" | tr -d '\n')
echo "M2-LOOK \$(grep -oE '"(can|replaces|room_bytes|used_bytes|words)":("[^"]*"|[a-z0-9]+)' <<<"\$look" | tr '\n' ' ')"
d3=\$(disk ALPDATA23)
card=\$(sed 's/"disk_id"/\n&/g' <<<"\$look" | grep "\"name\":\"\$d3\"" | head -1)
echo "M2-CARD \$(grep -oE '"room_after_bytes":[0-9]+' <<<"\$card")"
id=\$(grep -oE '^"disk_id":"[^"]*"' <<<"\$card") parts=\$(grep -oE '"partuuids":\[[^]]*\]' <<<"\$card")
ask() { c -X POST "\$A/archive/disk/add/check" -d "{\$id,\$parts}" | tr -d '\n'; }
sure=\$(ask)
echo "M2-SURE \$(grep -oE '"(replaces|room_after_bytes|room_bytes|used_bytes|erases)":("[^"]*"|[a-z0-9]+)' <<<"\$sure" | tr '\n' ' ')"
add() { # password
    c -w ' %{http_code}' -X POST "\$A/archive/disk/add" -d "{\$id,\$parts,\$(grep -oE '"confirm":"[^"]*"' <<<"\$sure"),\"password\":\"\$1\",\"erase\":true,\"os_erase\":true}" | tr -d '\n'
}
echo "M2-WRONG \$(add not-the-password | grep -oE '[0-9]{3}$')"
echo "M2-EMPTY \$(blkid -p /dev/\$d3 >/dev/null; echo \$?)"
sure=\$(ask)
echo "M2-ADD \$(add '$pw' | grep -oE '[0-9]{3}$')"
for _ in \$(seq 150); do
    job=\$(st | grep -oE '"job":\{[^}]*"id":"disk.add"[^}]*\}' | head -1)
    [ -n "\$job" ] && ! grep -qE '"state":"(running|cancelling)"' <<<"\$job" && break
    sleep 2
done
echo "M2-JOB \$job"
opened
echo "M2-ADDING \$(st | grep -oE '"adding":\{[^}]*\}' | head -1)"
echo "M2-SAFETY \$(key disks)"
head -c 40M /dev/urandom | dd of=\$F/new.bin bs=1M conv=fsync status=none && echo "M2-WRITTEN yes"
sums
GUEST
run 3 "$disk1 $disk3" "$guest" 1200
expect "3: opened only to look at first" '^M2-MOUNT ro,.*degraded' "$out"
expect "3: the lost disk is named" '^M2-LOOK .*"can":true.*"replaces":"[^"]*ALPDATA22' "$out"
expect "3: what is used is told" '^M2-LOOK .*"used_bytes":[1-9]' "$out"
now=$(sed -n 's/^M2-LOOK .*"room_bytes":\([0-9]*\).*/\1/p' <<<"$out" | head -1)
after=$(sed -n 's/^M2-CARD .*"room_after_bytes":\([0-9]*\).*/\1/p' <<<"$out" | head -1)
if [[ -n $now && -n $after ]] && (( after < now )); then
    echo "ok:   3: the smaller disk makes the archive smaller, and that is told ($now, then $after)"
else
    echo "FAIL: 3: sizes: now '$now', after '$after'" >&2; fail=1
fi
expect "3: and told again before the password" "^M2-SURE .*\"replaces\":\"[^\"]*ALPDATA22.*\"room_after_bytes\":$after" "$out"
expect "3: a wrong password is refused" '^M2-WRONG 4' "$out"
expect "3: and nothing was written to the new disk" '^M2-EMPTY 2' "$out"
expect "3: the new disk is taken" '^M2-ADD 202' "$out"
expect "3: the archive is writable again" '^M2-MOUNT rw' "$out"
expect "3: the state names both" '^M2-ADDING .*ALPDATA23.*"replaces":"[^"]*ALPDATA22' "$out"
expect "3: it is still one full copy" '^M2-SAFETY .*one_disk' "$out"
expect "3: new files are saved" '^M2-WRITTEN yes' "$out"
same "3: the files of the last seconds are there" "$two" "$out"
three=$out
stop_here

read -r -d '' guest <<GUEST || true
$common
systemctl mask --runtime alp-immich.service alp-immich-images.service
signin '$pw'
opened
[ -e /dev/disk/by-id/virtio-ALPDATA22 ] && echo "M2-OLD-THERE yes"
for _ in \$(seq 120); do
    a=\$(st | grep -oE '"adding":(null|\{[^}]*\})' | head -1)
    # Something was missed meanwhile: it is read again, and not in ten minutes.
    grep -q '"state":"checking"' <<<"\$a" && c -X POST "\$A/archive/check" -d '{}' >/dev/null
    [ "\$a" = '"adding":null' ] && break
    sleep 10
done
echo "M2-ADDING \$a"
sleep 15
opened
compare
owed END
btrfs device stats -c /run/alp/pool >/dev/null; echo "M2-STATS \$?"
btrfs filesystem df \$F | sed 's/^/M2-DF=/'
echo "M2-MEMBERS \$(btrfs filesystem show /run/alp/pool | grep -c devid) \$(find /dev/mapper -name 'alp-pool-*' | wc -l)"
for m in 0 1; do echo "M2-ON \$(lsblk -dno PKNAME "\$(cryptsetup status alp-pool-\$m | sed -n 's/^ *device: *//p')") \$(disk ALPDATA21) \$(disk ALPDATA23)"; done
echo "M2-SAFETY \$(key disks)"
echo "M2-NOTE \$(cat /var/lib/alp/pool-repair 2>/dev/null || echo none)"
st | grep -oE '"alerts":\[[^]]*\]' | sed 's/^/M2-ALERTS /'
sums
systemctl stop alp-live-archive.service; echo "M2-CLOSE \$?"
sync
GUEST
run 4 "$disk1 $disk2 $disk3" "$guest" 1800
expect "4: the old disk is connected again" '^M2-OLD-THERE yes' "$out"
expect "4: the replacement ended" '^M2-ADDING "adding":null' "$out"
if [[ $(grep '^M2-MOUNT' <<<"$out" | tail -1) =~ ^M2-MOUNT\ rw ]] && ! grep '^M2-MOUNT' <<<"$out" | tail -1 | grep -q degraded; then
    echo "ok:   4: and the archive is open as a whole mirror"
else
    echo "FAIL: 4: the archive is not open as a whole mirror" >&2; fail=1
fi
expect "4: both disks were compared after the power cuts" '^M2-OWED-END none' "$out"
expect "4: the error counters are zero" '^M2-STATS 0' "$out"
refuse "4: nothing is kept once" '^M2-DF=(Data|Metadata|System), (single|DUP)' "$out"
expect "4: it has two disks" '^M2-MEMBERS 2 2' "$out"
if tr -d '\r' <<<"$out" | awk '/^M2-ON/ { if ($2 == $3) a = 1; else if ($2 == $4) b = 1; else c = 1 } END { exit !(a && b && !c) }'; then
    echo "ok:   4: disks 1 and 3"
else
    echo "FAIL: 4: not disks 1 and 3" >&2; fail=1
fi
expect "4: two full copies" '^M2-SAFETY .*mirror' "$out"
expect "4: no repair is noted" '^M2-NOTE none' "$out"
refuse "4: and no alert about a disk" '^M2-ALERTS .*(archive\.disk_|disk_add\.)' "$out"
same "4: every file is there" "$three" "$out"
expect "4: it closes" '^M2-CLOSE 0' "$out"
if [[ $(sha256sum <"$work/2.raw") == "$old_was" ]]; then
    echo "ok:   4: not one byte of the replaced disk changed"
else
    echo "FAIL: 4: the replaced disk was written to" >&2; fail=1
fi
stop_here

read -r -d '' guest <<GUEST || true
$common
systemctl mask --runtime alp-immich.service alp-immich-images.service
signin '$pw'
opened
sums
GUEST
run 5 "$disk3" "$guest" 1200
expect "5: the archive opens with the new disk alone" '^M2-FILES yes' "$out"
expect "5: read-only" '^M2-MOUNT ro,.*degraded' "$out"
same "5: and it has every file" "$three" "$out"
stop_here

# alpd is frozen while the script brings the copying to a known point: every
# piece is on both disks, but nobody knows yet that the copying is done. (With
# a piece on disk 4 only, CI saw the write refused: ADR 0068.)
stick=stick6
read -r -d '' guest <<GUEST || true
$common
P=/run/alp/pool
echo "M2-PW \$(c -o /dev/null -w '%{http_code}' -X POST "\$A/password/setup" -d '{"password":"$pw"}')"
d4=\$(disk ALPDATA24) d5=\$(disk ALPDATA25)
choice="\"system\":null,\"keep_running\":true,\"internal\":true,\"data\":[\"\$d4\"]"
tok=\$(c -X POST "\$A/install/plan" -d "{\$choice}" | grep -o '"confirm_token":"[0-9a-f]*"' | cut -d'"' -f4)
echo "M2-START \$(c -o /dev/null -w '%{http_code}' -X POST "\$A/install/start" -d "{\$choice,\"confirm_erase\":[\"\$d4\"],\"confirm_token\":\"\$tok\"}")"
for _ in \$(seq 150); do
    st | grep -o '"install":{"available":[a-z]*,"job":{[^}]*}' | grep -q '"running":false' && break
    sleep 2
done
c -X POST "\$A/archive/create-pool" -d '{}' >/dev/null
opened
systemctl mask --runtime --now alp-immich.service alp-immich-images.service
head -c 1500M /dev/urandom > \$F/before.bin; sync
card=\$(c "\$A/archive/disk/add" | tr -d '\n' | sed 's/"disk_id"/\n&/g' | grep "\"name\":\"\$d5\"" | head -1)
id=\$(grep -oE '^"disk_id":"[^"]*"' <<<"\$card") parts=\$(grep -oE '"partuuids":\[[^]]*\]' <<<"\$card")
sure=\$(c -X POST "\$A/archive/disk/add/check" -d "{\$id,\$parts}" | tr -d '\n' | grep -oE '"confirm":"[^"]*"')
echo "M2-ADD \$(c -o /dev/null -w '%{http_code}' -X POST "\$A/archive/disk/add" -d "{\$id,\$parts,\$sure,\"password\":\"$pw\",\"erase\":true,\"os_erase\":true}")"
for _ in \$(seq 600); do
    st | grep -oE '"job":\{[^}]*"id":"disk.add"[^}]*\}' | head -1 | grep -qE '"state":"(running|cancelling)"' || break
    sleep 0.5
done
systemctl freeze alpd.service
systemctl stop 'alp-pool-copy@*.service'
btrfs balance cancel \$P
btrfs balance start -dconvert=raid1,soft -mconvert=raid1,soft \$P
btrfs filesystem df \$P | sed 's/^/M2-HALF=/'
echo 1 > "\$(readlink -f "/sys/block/\$d4/device/..")/remove"
sleep 2
[ -e "/sys/block/\$d4" ] && echo "M2-DROPPED no" || echo "M2-DROPPED yes"
wrote=\$(head -c 40M /dev/urandom | dd of=\$F/during.bin bs=1M conv=fsync status=none 2>&1 && echo yes)
echo "M2-WRITTEN \$wrote"
sync
echo "M2-MOUNT-AWAY \$(findmnt -no OPTIONS \$P)"
dmesg | grep -i btrfs | tail -n 15 | sed 's/^/M2-KERNEL=/'
systemctl thaw alpd.service
leave() { c -w ' %{http_code}' -X POST "\$A/archive/disk/add/leave" -d '{"password":"$pw"}' | tr -d '\n'; }
echo "M2-LEAVE-AWAY \$(leave)"
sleep 45
echo "M2-NOTE-AWAY \$(cat /var/lib/alp/pool-repair 2>/dev/null || echo none)"
echo "M2-ADDING-AWAY \$(st | grep -oE '"adding":\{[^}]*\}' | head -1)"
echo 1 > /sys/bus/pci/rescan
udevadm settle --timeout=30
for _ in \$(seq 900); do [ -e /var/lib/alp/pool-repair ] || break; sleep 1; done
# Everything is on both disks already, so nothing is left to go back from. The
# check at the end begins after ten quiet minutes.
for _ in \$(seq 120); do st | grep -q '"adding":null' && break; sleep 10; done
echo "M2-ADDING \$(st | grep -oE '"adding":(null|\{[^}]*\})' | head -1)"
sleep 15
opened
btrfs filesystem df \$P | sed 's/^/M2-DF=/'
echo "M2-MEMBERS \$(btrfs filesystem show \$P | grep -c devid)"
echo "M2-ON \$(lsblk -dno PKNAME "\$(cryptsetup status alp-pool-0 | sed -n 's/^ *device: *//p')") \$(disk ALPDATA24)"
owed ONE
echo "M2-NOTE \$(cat /var/lib/alp/pool-repair 2>/dev/null || echo none)"
echo 3 > /proc/sys/vm/drop_caches
echo "M2-DURING \$(stat -c %s \$F/during.bin) \$(cat \$F/*.bin >/dev/null && echo read)"
GUEST
run 6 "$disk4 $disk5" "$guest" 2400
expect "6: the second disk is taken" '^M2-ADD 202' "$out"
expect "6: new files go to both disks" '^M2-HALF=Data, RAID1' "$out"
refuse "6: and the archive does not need the first disk to go on" '^M2-HALF=(Data|Metadata|System), (single|DUP)' "$out"
expect "6: the first disk is gone" '^M2-DROPPED yes' "$out"
expect "6: files are still written" '^M2-WRITTEN yes' "$out"
expect "6: nobody goes back to the first disk now" '^M2-LEAVE-AWAY .*disk_add\.behind' "$out"
expect "6: it is noted" '^M2-NOTE-AWAY needed [0-9a-f-]{36}' "$out"
expect "6: the copying waits for the repair" '^M2-ADDING-AWAY .*"state":"repairing"' "$out"
expect "6: and going back is not offered" '^M2-ADDING-AWAY .*"can_leave":false' "$out"
expect "6: repaired, checked and ended by itself" '^M2-ADDING "adding":null' "$out"
expect "6: two full copies" '^M2-DF=Data, RAID1' "$out"
refuse "6: nothing is kept once" '^M2-DF=(Data|Metadata|System), (single|DUP)' "$out"
expect "6: it has two disks" '^M2-MEMBERS 2' "$out"
if tr -d '\r' <<<"$out" | awk '/^M2-ON/ { ok = $2 != "" && $2 == $3 } END { exit !ok }'; then
    echo "ok:   6: disk 4 is the first of them"
else
    echo "FAIL: 6: not disk 4" >&2; fail=1
fi
expect "6: nothing is owed" '^M2-OWED-ONE none' "$out"
expect "6: no repair is noted" '^M2-NOTE none' "$out"
expect "6: every file reads back whole" '^M2-DURING 41943040 read' "$out"
stop_here
echo "PASS: T-MIRROR-02"
