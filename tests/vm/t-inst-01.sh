#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# T-INST-01: one-disk install (plan docs/plans/0.2.8-installer.md, VM tests).
# CI only. Boots the installer image with two virtual disks, both sparse
# files in this script's own work directory (never a disk of this machine):
#   64 GiB, empty: the install target (serial ALPTARGET01);
#   40 GiB, a fake Windows disk (GPT: ESP with a Windows boot loader
#   file, Microsoft reserved, NTFS; serial ALPWINDOWS01).
# Kernel names (vda, vdb, ...) follow PCI order and are not fixed, so the
# guest finds the target by its serial (/dev/disk/by-id/virtio-ALPTARGET01)
# and the checks match disks by size. The guest runs:
#   alp-installer list
#   alp-installer install ... --confirm-token <wrong>  (must refuse: ALP-INST-401)
#   alp-installer plan --system <target>   (prints confirm_token)
#   alp-installer install --system <target> --confirm-erase <target> --confirm-token <token>
# No --data: the photos stay on the system disk ("this disk"; setup v3,
# ADR 0034: an install never leaves them for later).
# Passes when:
#   - the Windows disk is listed as not usable (holds_windows),
#   - the Windows disk is bit-for-bit unchanged afterwards,
#   - the installer reports RESULT ok and the target holds exactly the partitions of
#     the disk-layout contract: esp, slot 1 filled (alp-os_<version> and its
#     _verity), slot 2 _empty (root and verity), alp-state, alp-index,
#     ALP-REPORT, alp-data;
#   - the seed on the target's alp-state names the system disk's own
#     alp-data partition as the one member, with a plan digest (never
#     archive = "choose");
#   - the installed disk then starts on its own (stick removed): root from
#     slot 1, the first-boot seed on its alp-state, Windows disk unchanged;
#   - first start of this CLI install (the screen prepares the archive
#     from the stick, T-INST-02/04): password, then create-pool; the pool
#     opens on the system disk's alp-data, the seed is gone, the Windows
#     disk is unchanged;
#   - over both starts of the installed disk (parts 2 and 3, same network
#     card), the DHCP client ID is the card's address and the same each time
#     (ADR 0031: the router then gives the same address; before, it was made
#     from the machine ID, new on every start), the machine ID is the same
#     (taken from the firmware UUID), and avahi answers to alparchive.local
#     with the DHCP address and announces no services.
# Until block 4's pool plan digest exists the installer refuses before any
# write with ALP-INST-407; the script then checks that the target is unchanged too
# and exits 3 (not ready), not 0.
# The image must ship /usr/bin/alp-installer, /usr/lib/alp/install-layout and
# the install-time sysupdate definitions (stream A); without the binary the
# script exits 3 as well.
#
# Usage: tests/vm/t-inst-01.sh <disk-image>
set -euo pipefail
here=$(dirname "$(realpath "$0")")
image=${1:?usage: t-inst-01.sh <disk-image>}
[[ -f $image ]] || { echo "FAIL: image not found: $image" >&2; exit 2; }

work=$(mktemp -d -p "$(dirname "$(realpath "$image")")" t-inst-01.XXXXXX)
trap 'rm -rf "$work"' EXIT
target="$work/target.raw" windows="$work/windows.raw"

truncate -s 64G "$target"
target_before=$(sha256sum "$target" | cut -d' ' -f1)

# Fake Windows disk (same recipe as T-LIVE-02, plus Microsoft reserved).
truncate -s 40G "$windows"
sfdisk -q "$windows" <<SFDISK
label: gpt
start=2048, size=131072, type=C12A7328-F81F-11D2-BA4B-00A0C93EC93B
start=133120, size=32768, type=E3C9E316-0B5C-4DB8-817D-F92DF00215AE
start=165888, size=1900000, type=EBD0A0A2-B9E5-4433-87C0-68B6B72699C7
SFDISK
mkfs.vfat -F 32 --offset 2048 "$windows" 65536 >/dev/null
mmd -i "$windows@@$((2048 * 512))" ::/EFI ::/EFI/Microsoft ::/EFI/Microsoft/Boot
echo MZ >"$work/bootmgfw.efi"
mcopy -i "$windows@@$((2048 * 512))" "$work/bootmgfw.efi" ::/EFI/Microsoft/Boot/bootmgfw.efi
dd if=/dev/zero of="$work/ntfs.img" bs=512 count=1900000 conv=sparse status=none
mkfs.ntfs -q -F -L Windows "$work/ntfs.img"
dd if="$work/ntfs.img" of="$windows" bs=512 seek=165888 conv=notrunc status=none
rm -f "$work/ntfs.img"
windows_before=$(sha256sum "$windows" | cut -d' ' -f1)

# Serials give the disks /dev/disk/by-id names; the installer refuses a
# disk without one (ALP-INST-403). VERIFY: virtio-blk-pci serial= property.
args="-drive if=none,id=tgt,format=raw,file=$target -device virtio-blk-pci,drive=tgt,serial=ALPTARGET01"
args+=" -drive if=none,id=win,format=raw,file=$windows -device virtio-blk-pci,drive=win,serial=ALPWINDOWS01"

# shellcheck disable=SC2016  # the $(...) must reach the guest literally
probe='-/usr/bin/sh -c "test -x /usr/bin/alp-installer && echo INSTALLER=yes || echo INSTALLER=no"
-/usr/bin/alp-installer list
-/usr/bin/sh -c "t=$(basename $(readlink -f /dev/disk/by-id/virtio-ALPTARGET01)); /usr/bin/alp-installer install --system $t --confirm-erase $t --confirm-token 0000000000000000000000000000000000000000000000000000000000000000 | sed s/^RESULT/STALE-RESULT/"
-/usr/bin/sh -c "t=$(basename $(readlink -f /dev/disk/by-id/virtio-ALPTARGET01)); tok=$(/usr/bin/alp-installer plan --system $t | grep -o confirm_token.:.[0-9a-f]* | cut -c17-); /usr/bin/alp-installer install --system $t --confirm-erase $t --confirm-token $tok"
-/usr/bin/sh -c "cd /sys/firmware/efi/efivars; echo BOOT-NEXT=$(od -An -tx1 -j4 -N2 BootNext-*) BOOT-FIRST=$(od -An -tx1 -j4 -N2 BootOrder-*)"'

status=0
out=$(ALP_RAM=${ALP_RAM:-2G} ALP_PROBE="$probe" ALP_PROBE_DELAY=10 ALP_QEMU_ARGS="$args" \
    "$here/run-vm.sh" "$image" 900) || status=$?
echo "$out"
(( status == 0 )) || { echo "FAIL: T-INST-01 (VM run failed)" >&2; exit 1; }

fail=0
expect() {
    if grep -qE -- "$2" <<<"$out"; then echo "ok:   $1"; else echo "FAIL: $1" >&2; fail=1; fi
}
same() { # label, file, hash before
    if [[ $(sha256sum "$2" | cut -d' ' -f1) == "$3" ]]; then echo "ok:   $1 unchanged"; else echo "FAIL: $1 changed" >&2; fail=1; fi
}

if grep -q 'INSTALLER=no' <<<"$out"; then
    echo "NOT READY: the image has no /usr/bin/alp-installer (stream A)" >&2
    same "Windows disk" "$windows" "$windows_before"
    same "target disk" "$target" "$target_before"
    exit 3
fi

expect "Windows disk is greyed out" '^DISK vd[a-z] 42949672960 .*not usable: holds_windows'
expect "target disk is offered" '^DISK vd[a-z] 68719476736 .*usable \[SystemAndData'
same "Windows disk" "$windows" "$windows_before"

if grep -q '^RESULT ALP-INST-407' <<<"$out"; then
    same "target disk" "$target" "$target_before"
    (( fail == 0 )) || { echo "FAIL: T-INST-01" >&2; exit 1; }
    echo "NOT READY: installer refused before writing (block 4 plan digest missing)" >&2
    exit 3
fi
expect "a plan not confirmed is refused before writing" '^STALE-RESULT ALP-INST-401'
expect "installer finished" '^RESULT ok'
expect "the firmware has the new disk first" '^start entry of vd[a-z]+: First, for the next start: Ok'
expect "the next start is named, and it is that entry" '^BOOT-NEXT= ?([0-9a-f]{2} [0-9a-f]{2}) BOOT-FIRST= ?\1'
expect "progress reached the end" '^PROGRESS 100 .*install\.done'

if python3 -I - "$target" <<'PY'
import json, re, subprocess, sys
parts = json.loads(subprocess.run(["sfdisk", "--json", sys.argv[1]], check=True,
                                  capture_output=True, text=True).stdout)["partitiontable"]["partitions"]
want = [r"esp", r"alp-os_[0-9.]+", r"alp-os_[0-9.]+_verity", r"_empty", r"_empty",
        r"alp-state", r"alp-index", r"ALP-REPORT", r"alp-data"]
got = [p.get("name", "") for p in parts]
print("partitions:", got)
ok = len(got) == len(want) and all(re.fullmatch(w, g) for w, g in zip(want, got))
sys.exit(0 if ok else 1)
PY
then echo "ok:   target has the contract layout"; else echo "FAIL: target layout" >&2; fail=1; fi

# The seed must be on the target's alp-state (6th partition), read
# without mounting (debugfs reads the image at an offset).
read -r st_start st_size < <(sfdisk --json "$target" | python3 -Ic '
import json, sys
p = json.load(sys.stdin)["partitiontable"]["partitions"][5]
print(p["start"], p["size"])')
dd if="$target" of="$work/state.img" bs=512 skip="$st_start" count="$st_size" status=none
if debugfs -R "stat /firstboot-seed.toml" "$work/state.img" 2>/dev/null | grep -q '^Inode:'; then
    echo "ok:   the seed was written to the target's alp-state"
else
    echo "FAIL: no seed on the target's alp-state" >&2
    debugfs -R "ls -l /" "$work/state.img" 2>&1 | head -20 >&2
    fail=1
fi
seed=$(debugfs -R "cat /firstboot-seed.toml" "$work/state.img" 2>/dev/null || true)
if ! grep -q '^archive' <<<"$seed" && [[ $(grep -c '^\[\[members\]\]' <<<"$seed") == 1 ]] && grep -q '^plan_digest' <<<"$seed"; then
    echo "ok:   the seed names the system disk's photos partition"
else
    echo "FAIL: the seed is not a one-member seed: $seed" >&2; fail=1
fi
rm -f "$work/state.img"

# The installed ESP gets the stick's loader.conf: menu editor off, a menu
# timeout (the "safe graphics" entry can be picked).
esp_start=$(sfdisk --json "$target" | python3 -Ic '
import json, sys
print(json.load(sys.stdin)["partitiontable"]["partitions"][0]["start"] * 512)')
loader=$(mtype -i "$target@@$esp_start" ::/loader/loader.conf 2>&1 || true)
if grep -qE '^editor[[:space:]]+no' <<<"$loader" && grep -qE '^timeout[[:space:]]+[1-9]' <<<"$loader"; then
    echo "ok:   the installed ESP has the stick's loader.conf"
else
    echo "FAIL: the installed ESP's loader.conf: $loader" >&2; fail=1
fi

(( fail == 0 )) || { echo "FAIL: T-INST-01" >&2; exit 1; }

# Part 2: start the installed disk on its own, the stick taken out (the
# Windows disk stays in). Fresh firmware variables, so the firmware finds
# systemd-boot by the fallback path EFI/BOOT/BOOTX64.EFI, as on a laptop
# whose boot entries were never written. The root must come from the
# installed slot 1, and the seed must be on the installed alp-state.
probe2='-/usr/bin/sh -c "lsblk -rnso PARTLABEL /dev/mapper/root | tr -s [:space:] , | sed s/^/ROOT-FROM=/; echo"
-/usr/bin/sh -c "test -s /var/lib/alp/firstboot-seed.toml && echo SEED=yes || echo SEED=no"
-/usr/bin/sh -c "findmnt -no SOURCE,TARGET /var/lib/alp | sed s/^/STATE-MNT=/; echo"
-/usr/bin/sh -c "systemctl is-active alp-live-state.service | sed s/^/STATE-UNIT=/"
-/usr/bin/sh -c "journalctl -b -u alp-live-state.service -o cat --no-pager | tail -5 | sed s/^/STATE-LOG=/"
-/usr/bin/sh -c "ls -la /var/lib/alp | sed s/^/STATE-LS=/"'
# Network identity (ADR 0031), the same in parts 2 and 3. The machine ID
# itself is never printed (machine-id(5): treat as confidential), only
# whether it changed. The DHCP client ID is the network card's address, so
# it is not secret.
# shellcheck disable=SC2016  # the $(...) must reach the guest literally
netprobe='-/usr/lib/systemd/systemd-networkd-wait-online --ipv4 --timeout=90
-/usr/bin/sh -c "grep -h -e ^ADDRESS= -e ^CLIENTID= /run/systemd/netif/leases/* | sed s/^/LEASE-/"
-/usr/bin/sh -c "echo MACHINEID-SUM=$(sha256sum /etc/machine-id | cut -c1-16)"
-/usr/bin/sh -c "echo AVAHI=$(systemctl is-active avahi-daemon.service)"
-/usr/bin/sh -c "for n in 1 2 3 4 5 6 7 8 9 10; do busctl call -- org.freedesktop.Avahi / org.freedesktop.Avahi.Server ResolveHostName iisiu -1 0 alparchive.local 0 0 | grep -vF 127.0.0. && break; sleep 3; done | sed s/^/MDNS=/"
-/usr/bin/sh -c "nft list chain inet alp input | grep -c dport.5353 | sed s/^/MDNS-RULES=/"
-/usr/bin/sh -c "echo AVAHI-SERVICES=$(ls -A /etc/avahi/services | wc -l) AVAHI-ALIAS=$(systemctl show -p Id --value dbus-org.freedesktop.Avahi.service)"
-/usr/bin/sh -c "grep -qw systemd.machine_id=firmware /proc/cmdline && echo MID-FIRMWARE=yes || echo MID-FIRMWARE=no"'
probe2+=$'\n'"$netprobe"
# First start, "this disk": password, then the pool on the system disk's
# own alp-data partition (chosen at the install).
# shellcheck disable=SC1091
. "$here/../lib/qa.sh"
origin=http://127.0.0.1:8411
probe2+=$'\n'"$(QA_HTTP_TIMEOUT=90 qa_http_probe SETUP POST /api/v1/live/password/setup "$origin" '{"password":"alpha-test-password-1"}')"
probe2+=$'\n'"$(QA_HTTP_TIMEOUT=30 qa_http_probe POOL POST /api/v1/live/archive/create-pool "$origin" '{}')"
# The seed goes only after the mount, the gallery and the record (alp-live
# pool.rs, contract rule 4): wait for it rather than look once just after
# the mount appears (CI run 50968248787 looked in between).
# shellcheck disable=SC2016  # the $(...) must reach the guest literally
# -d: only the partition itself, not the opened volume under it (that row
# named the partition as its parent: "DATA-ON=vda vda8", CI 2026-12-01).
probe2+=$'\n''-/bin/bash -c "for i in $(seq 150); do mountpoint -q /var/lib/alp-pool/files && break; sleep 2; done; mountpoint -q /var/lib/alp-pool/files && echo POOL-OPEN=yes || echo POOL-OPEN=no"
-/bin/bash -c "for i in $(seq 60); do test -e /var/lib/alp/firstboot-seed.toml || break; sleep 1; done; test -e /var/lib/alp/firstboot-seed.toml && echo SEED-AFTER=yes || echo SEED-AFTER=no"
-/bin/bash -c "d=$(blkid -t PARTLABEL=alp-data -o device | head -1); echo DATA-ON=$(lsblk -ndo PKNAME $d) SYSTEM-ON=$(lsblk -ndo PKNAME $(findmnt -no SOURCE /var/lib/alp))"'
# The same network card (fixed MAC) and the same firmware system UUID in
# both starts, as on a laptop. restrict=on: the guest reaches nothing
# outside QEMU's own DHCP/DNS (nothing here needs the internet).
nic="-nic user,restrict=on,model=virtio-net-pci,mac=52:54:00:12:34:56 -uuid 6a1c3e1e-0031-4031-8031-000000000031"
args2="-drive if=none,id=win,format=raw,file=$windows -device virtio-blk-pci,drive=win,serial=ALPWINDOWS01 $nic"
status=0
out=$(ALP_DISK_SERIAL=ALPTARGET01 ALP_RAM=${ALP_RAM:-2G} ALP_PROBE="$probe2" ALP_PROBE_DELAY=5 ALP_QEMU_ARGS="$args2" ALP_OVERLAY_SIZE=64G \
    "$here/run-vm.sh" "$target" 900) || status=$?
echo "$out"
(( status == 0 )) || { echo "FAIL: T-INST-01 (the installed disk did not start)" >&2; exit 1; }
expect "the installed disk starts on its own" 'Reached alp-healthy.target'
expect "the root is the installed slot 1" '^ROOT-FROM=.*alp-os_[0-9.]+'
expect "the first-boot seed is on the installed alp-state" '^SEED=yes'
expect "create-pool accepted" '"job"'
expect "the pool opened" '^POOL-OPEN=yes'
expect "seed removed" '^SEED-AFTER=no'
if grep -qE '^DATA-ON=([a-z0-9]+) SYSTEM-ON=\1' <<<"$out"; then
    echo "ok:   the photos are on the system disk"
else
    echo "FAIL: the photos are not on the system disk: $(grep '^DATA-ON' <<<"$out")" >&2; fail=1
fi
same "Windows disk" "$windows" "$windows_before"
lease2=$(grep -E '^LEASE-(ADDRESS|CLIENTID)=' <<<"$out" | tr -d '\r' | sort -u || true)
mid2=$(grep -m1 -o 'MACHINEID-SUM=[0-9a-f]*' <<<"$out" || true)
network_checks() { # which start
    # The client ID is the real assertion: QEMU's user network hands out
    # 10.0.2.15 to any client, so the address alone proves nothing. A home
    # router keys its leases on this ID: 01 = Ethernet, then the card's
    # address (RFC 2132 option 61).
    expect "DHCP client ID is the network card's address ($1)" '^LEASE-CLIENTID=01525400123456'
    expect "address from DHCP ($1)" '^LEASE-ADDRESS=10\.0\.2\.15'
    expect "avahi announces no services ($1)" 'AVAHI-SERVICES=0 '
    expect "avahi's D-Bus name is an alias of its service ($1)" 'AVAHI-ALIAS=avahi-daemon\.service'
    expect "the machine ID comes from the firmware's system UUID ($1)" '^MID-FIRMWARE=yes'
    expect "avahi runs ($1)" '^AVAHI=active'
    expect "alparchive.local resolves to the DHCP address ($1)" '^MDNS=.*"alparchive\.local" 0 "10\.0\.2\.15"'
    expect "the firewall lets mDNS in ($1)" '^MDNS-RULES=2'
}
network_checks "first start"

# Part 3: the stick left in after the install. The computer starts from the
# installed disk (first in the boot order), but the stick carries the same
# root partitions. Root (ADR 0088) and state (keys, seed) must come from the
# disk that started (LoaderDevicePartUUID), never from the stick; the stick is
# attached read-only and must stay unchanged.
image_before=$(sha256sum "$image" | cut -d' ' -f1)
# shellcheck disable=SC2016  # the $(...) must reach the guest literally
probe3='-/usr/bin/sh -c "test -s /var/lib/alp/firstboot-seed.toml && echo SEED=yes || echo SEED=no"
-/usr/bin/sh -c "s=$(readlink -f /dev/disk/by-id/virtio-ALPSTICK01); d=$(lsblk -ndo PKNAME $(findmnt -no SOURCE /var/lib/alp)); test /dev/$d = $s && echo STATE-ON-STICK=yes || echo STATE-ON-STICK=no"
-/usr/bin/sh -c "d=$(lsblk -rnso NAME,TYPE /dev/mapper/root | sed -n s/.disk.*//p | head -1); echo ROOT-DISK=$(cat /sys/block/$d/serial)"
-/usr/bin/sh -c "bootctl status 2>/dev/null | grep -i partition | sed s/^/BOOT-FROM=/; lsblk -rno NAME,PARTUUID,PARTLABEL | sed s/^/PARTS=/"'
probe3+=$'\n'"$netprobe"
# The stick sits on the last PCI slot, so fresh firmware starts the installed
# disk (a -device without addr= may get a lower slot than the main disk).
args3="$args2 -drive if=none,id=stk,format=raw,readonly=on,file=$image -device virtio-blk-pci,drive=stk,serial=ALPSTICK01,addr=0x1e"
status=0
out=$(ALP_DISK_SERIAL=ALPTARGET01 ALP_RAM=${ALP_RAM:-2G} ALP_PROBE="$probe3" ALP_PROBE_DELAY=5 ALP_QEMU_ARGS="$args3" ALP_OVERLAY_SIZE=64G \
    "$here/run-vm.sh" "$target" 600) || status=$?
echo "$out"
(( status == 0 )) || { echo "FAIL: T-INST-01 (start with the stick still in failed)" >&2; exit 1; }
expect "starts with the stick still in" 'Reached alp-healthy.target'
expect "the state is the installed disk's, not the stick's" '^STATE-ON-STICK=no'
expect "the installed seed is used with the stick in" '^SEED=yes'
expect "the root is read from the installed disk, not from the stick (ADR 0088)" '^ROOT-DISK=ALPTARGET01'
same "USB stick" "$image" "$image_before"
network_checks "after the restart"
lease3=$(grep -E '^LEASE-(ADDRESS|CLIENTID)=' <<<"$out" | tr -d '\r' | sort -u || true)
mid3=$(grep -m1 -o 'MACHINEID-SUM=[0-9a-f]*' <<<"$out" || true)
if [[ -n $lease2 && $lease2 == "$lease3" ]]; then
    echo "ok:   same DHCP client ID and address after the restart"
else
    echo "FAIL: DHCP identity changed across the restart: [${lease2//$'\n'/ }] then [${lease3//$'\n'/ }]" >&2; fail=1
fi
# systemd.machine_id=firmware (ADR 0031): the same firmware UUID gives the
# same machine ID. (In a VM systemd would use the UUID anyway; the kernel
# command line check above covers the laptop case.)
if [[ -n $mid2 && $mid2 == "$mid3" ]]; then
    echo "ok:   same machine ID after the restart"
else
    echo "FAIL: the machine ID changed across the restart (${mid2:-none} then ${mid3:-none}, hashes)" >&2; fail=1
fi

# Part 4: the other way round. The computer starts from the stick with the
# installed disk connected: the root must be the stick's (ADR 0088).
# shellcheck disable=SC2016  # the $(...) must reach the guest literally
probe4='-/usr/bin/sh -c "d=$(lsblk -rnso NAME,TYPE /dev/mapper/root | sed -n s/.disk.*//p | head -1); echo ROOT-DISK=$(cat /sys/block/$d/serial)"'
target_before=$(sha256sum "$target" | cut -d' ' -f1)
args4="-drive if=none,id=tgt,format=raw,readonly=on,file=$target -device virtio-blk-pci,drive=tgt,serial=ALPTARGET01,addr=0x1e"
status=0
out=$(ALP_DISK_SERIAL=ALPSTICK01 ALP_RAM=${ALP_RAM:-2G} ALP_PROBE="$probe4" ALP_PROBE_DELAY=5 ALP_QEMU_ARGS="$args4" \
    "$here/run-vm.sh" "$image" 600) || status=$?
echo "$out"
(( status == 0 )) || { echo "FAIL: T-INST-01 (start from the stick with the installed disk connected failed)" >&2; exit 1; }
expect "started from the stick, the root is the stick's" '^ROOT-DISK=ALPSTICK01'
same "installed disk" "$target" "$target_before"

(( fail == 0 )) || { echo "FAIL: T-INST-01" >&2; exit 1; }
echo "PASS: T-INST-01"
