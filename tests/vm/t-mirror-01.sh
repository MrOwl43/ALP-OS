#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# T-MIRROR-01: a disk of a two-disk archive drops out while photos are saved
# and comes back (ADR 0067). CI only (installed version). ALPArchive is kept
# on the USB stick with an encrypted mirror, made as in T-SCREEN-04 part A.
# Two sparse 24 GiB files in this script's own work directory (never a disk
# of this machine).
# 1. The mirror is made and a file written. Disk 1 is then taken from the
#    running system (its PCI device is removed inside the guest, so the
#    kernel and udev lose it as when a cable is pulled). The state says so
#    and that photos are still saved. A second file is written. The disk
#    comes back (PCI rescan): the alert stays and asks for a restart. The VM
#    is then cut off, like a power cut.
# 2. Restarted with both disks: the repair runs by itself, the note and the
#    alert go, the error counters are zero. A slowed down repair does not
#    keep the archive from closing, neither as Start over closes it (alpctl
#    live archive close) nor as a shutdown does (the unit); its note stays.
#    Then 100 small files are written, each synced, and the power goes while
#    they are only in the file system's log.
# 3. Started with disk 1 only (the one that was out): read-only, and both
#    files are intact, so it got what it had missed. Not one byte of the disk
#    changes, and the log stays for the next start (ADR 0072).
# 4. Started with both: the 100 files are there, also on each disk alone.
# 5. Started with both, disk 2 connected but its LUKS headers overwritten (on
#    the host, in its own file): read-only from disk 1, disk 2 named as not
#    readable (ADR 0072).
# Not covered: closing while the photo service loads its images, a USB disk or bridge that resets, a drop shorter than alpd's
# 5 s look, a disk that refuses the repair's writes (unit tests and ADR 0067).
# The password never shows in the output.
#
# Usage: tests/vm/t-mirror-01.sh <disk-image>
set -euo pipefail
here=$(dirname "$(realpath "$0")")
image=${1:?usage: t-mirror-01.sh <disk-image>}
[[ -f $image ]] || { echo "FAIL: image not found: $image" >&2; exit 2; }
work=$(mktemp -d -p "$(dirname "$(realpath "$image")")" t-mirror-01.XXXXXX)
trap 'rm -rf "$work"' EXIT
pw=alpha-test-password-m1
truncate -s 24G "$work/1.raw" "$work/2.raw"

fail=0
expect() { # label, ERE, output
    if grep -qE -- "$2" <<<"$3"; then echo "ok:   $1"; else echo "FAIL: $1" >&2; fail=1; fi
}
refuse() { # label, ERE, output: fails when a line matches
    if grep -qE -- "$2" <<<"$3"; then echo "FAIL: $1" >&2; fail=1; else echo "ok:   $1"; fi
}

# Guest side, as root, signed in as the screen is (a cookie jar).
# shellcheck disable=SC2016  # the $... must reach the guest literally
common='set -u
# A kernel message on the console could land inside a printed line.
echo 1 > /proc/sys/kernel/printk
A=http://127.0.0.1:8411/api/v1/live
MARK=/var/lib/alp/pool-repair
F=/var/lib/alp-pool/files
c() { curl --unix-socket /run/alp/api/console.sock -s -m 600 -b /run/m1-jar -c /run/m1-jar -H "Origin: http://127.0.0.1:8411" -H "Content-Type: application/json" "$@"; }
st() { c -m 60 "$A/state"; }
disk() { basename "$(readlink -f "/dev/disk/by-id/virtio-$1")"; }
opened() {
    for _ in $(seq 120); do mountpoint -q $F && break; sleep 5; done
    mountpoint -q $F && echo "M1-FILES yes" || echo "M1-FILES no"
}
alert() { echo "M1-ALERT-$1 $(st | tr -d "\n" | grep -o "archive.disk_[a-z]*\",[^}]*" | head -1 | cut -c1-420)"; }
note() { echo "M1-NOTE-$1 $(cat $MARK 2>/dev/null || echo none)"; }
signin() { echo "M1-SIGNIN $(c -o /dev/null -w "%{http_code}" -X POST "$A/console/signin" -d "{\"password\":\"$1\"}")"; }
sums() { for f in before during; do echo "M1-SUM-$f $(sha256sum < $F/$f.bin | cut -c1-64)"; done; }
cutsum() { (cd "$F/cut" && ls | wc -l && sha256sum ./*) | sha256sum | cut -c1-64; }'

out=
run() { # part disk-args guest-script timeout: sets $out
    local status=0
    out=$(ALP_OVERLAY="$work/stick.qcow2" ALP_DISK_SERIAL=ALPSTICK05 ALP_RAM=${ALP_RAM:-4G} ALP_QEMU_ARGS="$2" ALP_PROBE_DELAY=10 \
        ALP_PROBE="-/bin/bash -c \"echo $(base64 -w0 <<<"$3") | base64 -d | bash\"" \
        "$here/run-vm.sh" "$image" "$4") || status=$?
    grep -E '^M1-' <<<"$out" | tr -d '\r' || true
    if grep -qF -- "$pw" <<<"$out"; then echo "FAIL: the password showed in the output" >&2; fail=1; fi
    (( status == 0 )) || { tail -n 40 <<<"$out"; echo "FAIL: T-MIRROR-01 (part $1 VM run failed)" >&2; exit 1; }
}
disk1="-drive if=none,id=m1,format=raw,file=$work/1.raw -device virtio-blk-pci,drive=m1,serial=ALPDATA11"
disk2="-drive if=none,id=m2,format=raw,file=$work/2.raw -device virtio-blk-pci,drive=m2,serial=ALPDATA12"

read -r -d '' guest <<GUEST || true
$common
echo "M1-PW \$(c -o /dev/null -w '%{http_code}' -X POST "\$A/password/setup" -d '{"password":"$pw"}')"
d1=\$(disk ALPDATA11) d2=\$(disk ALPDATA12)
choice="\"system\":null,\"keep_running\":true,\"internal\":true,\"data\":[\"\$d1\",\"\$d2\"]"
tok=\$(c -X POST "\$A/install/plan" -d "{\$choice}" | grep -o '"confirm_token":"[0-9a-f]*"' | cut -d'"' -f4)
echo "M1-START \$(c -o /dev/null -w '%{http_code}' -X POST "\$A/install/start" -d "{\$choice,\"confirm_erase\":[\"\$d1\",\"\$d2\"],\"confirm_token\":\"\$tok\"}")"
for _ in \$(seq 150); do
    st | grep -o '"install":{"available":[a-z]*,"job":{[^}]*}' | grep -q '"running":false' && break
    sleep 2
done
c -X POST "\$A/archive/create-pool" -d '{}' >/dev/null
opened
btrfs filesystem df \$F | sed 's/^/M1-DF=/'
echo "M1-SECTOR \$(cat /sys/block/\$d2/\${d2}1/start)"
head -c 60M /dev/urandom > \$F/before.bin; sync
sleep 12
note WHOLE
alert WHOLE
# The disk drops out of the running system.
echo 1 > "\$(readlink -f "/sys/block/\$d1/device/..")/remove"
sleep 12
[ -e "/sys/block/\$d1" ] && echo "M1-DROPPED no" || echo "M1-DROPPED yes"
note OUT
alert OUT
head -c 60M /dev/urandom > \$F/during.bin && sync && echo "M1-WRITTEN yes"
findmnt -no OPTIONS /run/alp/pool | sed 's/^/M1-MOUNT /'
# And comes back.
echo 1 > /sys/bus/pci/rescan
udevadm settle --timeout=30
sleep 12
[ -e /dev/disk/by-id/virtio-ALPDATA11 ] && echo "M1-BACK yes" || echo "M1-BACK no"
alert BACK
sums
sync
GUEST
run 1 "$disk1 $disk2" "$guest" 1200
one=$out
expect "1: the mirror is made" '^M1-FILES yes' "$out"
expect "1: data is RAID1" '^M1-DF=Data, RAID1' "$out"
expect "1: nothing is noted while both disks work" '^M1-NOTE-WHOLE none' "$out"
refuse "1: and there is no alert" '^M1-ALERT-WHOLE .*archive' "$out"
expect "1: the disk is gone from the system" '^M1-DROPPED yes' "$out"
expect "1: the drop is noted" '^M1-NOTE-OUT needed' "$out"
expect "1: the alert names the disk and says photos are still saved" '^M1-ALERT-OUT .*ALPDATA11.*still saved' "$out"
refuse "1: it never says photos are not saved" '^M1-ALERT-OUT .*not saved' "$out"
expect "1: files are still written" '^M1-WRITTEN yes' "$out"
expect "1: the disk is back" '^M1-BACK yes' "$out"
expect "1: the alert stays and asks for a restart" '^M1-ALERT-BACK .*Restart the computer' "$out"
(( fail == 0 )) || { echo "FAIL: T-MIRROR-01" >&2; exit 1; }

read -r -d '' guest <<GUEST || true
$common
note START
# Without the photo service: stopped while it loads its images, it now and then
# leaves the pool held with no repair involved (seen on 0.2.94, not this test's).
systemctl mask --runtime alp-immich.service alp-immich-images.service
signin '$pw'
opened
gone() { for _ in \$(seq 300); do [ -e \$MARK ] || break; sleep 2; done; }
gone
note DONE
sleep 6
alert DONE
btrfs device stats -c /run/alp/pool >/dev/null; echo "M1-STATS \$?"
journalctl -b -u alpd.service -o cat --no-pager | grep -E 'mirror repair|damage check' | sed 's/^/M1-LOG /'
sums
alpctl live immich prepare
echo "M1-DB-FLAGS \$(lsattr -d /var/lib/alp-index/immich/postgres | cut -d' ' -f1)"
alpctl live immich cleanup
alpctl live immich cleanup-store
echo "M1-VERSIONS \$(uname -r) \$(btrfs --version | head -1)"
# A repair that would take a minute does not hold the archive open.
repairs() { systemctl list-units --no-legend --state=active 'alp-pool-check@*' | grep -q . && echo active || echo inactive; }
slow() {
    for f in /sys/fs/btrfs/*/devinfo/*/scrub_speed_max; do echo 1M > "\$f"; done
    echo "\$2" > \$MARK
    for _ in \$(seq 150); do [ "\$(repairs)" = active ] && break; sleep 2; done
    # Long enough for its place to be kept.
    sleep 20
    echo "M1-SLOW-\$1 \$(repairs)"
}
held() { echo "M1-HELD-\$1 \$(find /dev/mapper -name 'alp-pool-*' | wc -l) \$(repairs)"; }
begun() { journalctl -b -u alpd.service -o cat --no-pager | grep -c "damage check: \$1"; }
before=\$(begun start)
slow DIRECT needed
alert RUNNING
alpctl live archive close; echo "M1-CLOSE-DIRECT \$?"
held DIRECT
systemctl restart alp-live-archive.service
# It goes on from its place, as over a restart; "from the beginning" is said once.
slow UNIT needed
systemctl stop alp-live-archive.service; echo "M1-CLOSE-UNIT \$?"
held UNIT
note CLOSED
# The power cut with a log: synced files of the last seconds, not committed.
systemctl restart alp-live-archive.service
gone
note REPAIRED
echo "M1-REPAIR-STARTS \$((\$(begun start) - before)) \$(begun resume)"
mkdir \$F/cut
for i in \$(seq 100); do head -c \$((2000 + i * 40)) /dev/urandom > /run/m1-new; dd if=/run/m1-new of=\$F/cut/\$i conv=fsync status=none || echo "M1-CUT-FAILED \$i"; [ \$i = 1 ] && sync; done
echo "M1-CUT-WRITTEN \$(cutsum)"
GUEST
run 2 "$disk1 $disk2" "$guest" 1200
expect "2: the note survived the power cut" '^M1-NOTE-START needed' "$out"
expect "2: the archive opens" '^M1-FILES yes' "$out"
expect "2: the repair ran" '^M1-LOG .*mirror repair done' "$out"
expect "2: the note is gone" '^M1-NOTE-DONE none' "$out"
refuse "2: the alert is gone" '^M1-ALERT-DONE .*archive' "$out"
expect "2: the error counters are zero" '^M1-STATS 0' "$out"
expect "2: the state says it is being repaired" '^M1-ALERT-RUNNING .*being repaired' "$out"
expect "2: the gallery database keeps checksums (no chattr +C)" '^M1-DB-FLAGS [^C]+$' "$out"
for how in DIRECT UNIT; do
    expect "2: a slow repair runs ($how)" "^M1-SLOW-$how active" "$out"
    expect "2: the archive closes while it runs ($how)" "^M1-CLOSE-$how 0" "$out"
    expect "2: no mapping is left and the repair ended ($how)" "^M1-HELD-$how 0 inactive" "$out"
done
expect "2: a repair cut off stays noted" '^M1-NOTE-CLOSED needed' "$out"
expect "2: and is finished at the next opening" '^M1-NOTE-REPAIRED none' "$out"
# Begun once for the note written by hand; the two closings only paused it. The
# one for the drop does not count: it reads twice when the disk that came back
# still had an old superblock (`doubtful`, crates/alp-storage/src/scrub.rs).
expect "2: from where it stood, not from the beginning" '^M1-REPAIR-STARTS 1 [2-9]' "$out"
refuse "2: every small file is synced" '^M1-CUT-FAILED' "$out"
cut=$(sed -n 's/^M1-CUT-WRITTEN \([0-9a-f]\{64\}\).*/\1/p' <<<"$out" | head -1)
[[ -n $cut ]] || { echo "FAIL: 2: no small files written" >&2; fail=1; }
(( fail == 0 )) || { echo "FAIL: T-MIRROR-01" >&2; exit 1; }

read -r -d '' guest <<GUEST || true
$common
signin '$pw'
opened
findmnt -no OPTIONS /run/alp/pool | sed 's/^/M1-MOUNT /'
sums
alert ALONE
for m in /dev/mapper/alp-pool-*; do echo "M1-LOGROOT \$(btrfs inspect-internal dump-super "\$m" | awk '\$1 == "log_root" {print \$2}')"; done
GUEST
before=$(sha256sum <"$work/1.raw")
run 3 "$disk1" "$guest" 1200
after=$(sha256sum <"$work/1.raw")
expect "3: the archive opens with the disk that was out" '^M1-FILES yes' "$out"
expect "3: read-only" '^M1-MOUNT ro,.*degraded' "$out"
expect "3: the alert names the other disk" '^M1-ALERT-ALONE .*ALPDATA12' "$out"
# Without a log this run would prove nothing about it.
expect "3: the log of the last seconds is still on the disk" '^M1-LOGROOT [1-9]' "$out"
if [[ $before == "$after" ]]; then echo "ok:   3: not one byte of that disk changed"; else echo "FAIL: 3: the disk was written to" >&2; fail=1; fi
for f in before during; do
    want=$(sed -n "s/^M1-SUM-$f \([0-9a-f]\{64\}\).*/\1/p" <<<"$one" | head -1)
    if [[ -n $want ]] && grep -q "^M1-SUM-$f $want" <<<"$out"; then
        echo "ok:   3: the file written $f the drop is intact on that disk"
    else
        echo "FAIL: 3: the file written $f the drop is not intact on that disk" >&2; fail=1
    fi
done
(( fail == 0 )) || { echo "FAIL: T-MIRROR-01" >&2; exit 1; }

read -r -d '' guest <<GUEST || true
$common
systemctl mask --runtime alp-immich.service alp-immich-images.service
signin '$pw'
opened
echo "M1-CUT-BOTH \$(cutsum)"
btrfs device stats -c /run/alp/pool >/dev/null; echo "M1-STATS \$?"
alone() { # label, serial of the disk taken out while the archive is closed
    systemctl stop alp-live-archive.service
    echo 1 > "\$(readlink -f "/sys/block/\$(disk "\$2")/device/..")/remove"
    udevadm settle --timeout=30
    systemctl restart alp-live-archive.service
    echo "M1-CUT-\$1 \$(cutsum) \$(findmnt -no OPTIONS /run/alp/pool)"
    systemctl stop alp-live-archive.service
    echo 1 > /sys/bus/pci/rescan
    udevadm settle --timeout=30
}
alone DISK1 ALPDATA12
alone DISK2 ALPDATA11
GUEST
run 4 "$disk1 $disk2" "$guest" 1200
expect "4: the archive opens with both disks" '^M1-FILES yes' "$out"
expect "4: the error counters are zero" '^M1-STATS 0' "$out"
expect "4: the files of the last seconds are back" "^M1-CUT-BOTH $cut" "$out"
for n in 1 2; do
    expect "4: and all of them on disk $n alone" "^M1-CUT-DISK$n $cut ro,.*degraded" "$out"
done
(( fail == 0 )) || { echo "FAIL: T-MIRROR-01" >&2; exit 1; }

sector=$(sed -n 's/^M1-SECTOR \([0-9]*\).*/\1/p' <<<"$one" | head -1)
[[ -n $sector ]] || { echo "FAIL: T-MIRROR-01 (disk 2's partition not found)" >&2; exit 1; }
# Both LUKS2 headers and the key slots (16 MiB).
dd if=/dev/zero of="$work/2.raw" bs=512 seek="$sector" count=32768 conv=notrunc status=none
read -r -d '' guest <<GUEST || true
$common
signin '$pw'
opened
[ -e /dev/disk/by-id/virtio-ALPDATA12 ] && echo "M1-THERE yes" || echo "M1-THERE no"
findmnt -no OPTIONS /run/alp/pool | sed 's/^/M1-MOUNT /'
sums
alert BROKEN
echo "M1-WORDS \$(c -X POST "\$A/recovery/create" -d '{"password":"$pw","replace":true}' | grep -o '"key":"[a-z_.]*"')"
GUEST
run 5 "$disk1 $disk2" "$guest" 1200
expect "5: the broken disk is connected" '^M1-THERE yes' "$out"
expect "5: the archive opens with the good disk" '^M1-FILES yes' "$out"
expect "5: read-only" '^M1-MOUNT ro,.*degraded' "$out"
expect "5: the alert names the broken disk" '^M1-ALERT-BROKEN .*cannot be read: .*ALPDATA12' "$out"
expect "5: the recovery words cannot be changed without it" '^M1-WORDS .*recovery.disk_missing' "$out"
want=$(sed -n 's/^M1-SUM-during \([0-9a-f]\{64\}\).*/\1/p' <<<"$one" | head -1)
if [[ -n $want ]] && grep -q "^M1-SUM-during $want" <<<"$out"; then
    echo "ok:   5: the files are intact"
else
    echo "FAIL: 5: the files are not intact" >&2; fail=1
fi

(( fail == 0 )) || { echo "FAIL: T-MIRROR-01" >&2; exit 1; }
echo "PASS: T-MIRROR-01"
