#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# T-OWNROOT-01: an installed system takes its root from its own disk with the
# start stick still connected (ADR 0088), and every doubt leaves things as
# they were. The program with stand-in disks; then, as root and with systemd
# 257 or later here, the real udev with two virtual disks that carry the same
# root partitions.
set -euo pipefail
cd "$(dirname "$(realpath "$0")")/../.."
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
fail=0
prog=$PWD/image/own-root/alp-own-root
own=11111111-1111-4111-8111-111111111111
stick=22222222-2222-4222-8222-222222222222
data=aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa
tree=bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb
hash=${data//-/}${tree//-/}

# udevadm test-builtin blkid <partition>, for the stand-in disks.
mkdir "$tmp/bin"
cat >"$tmp/bin/udevadm" <<'EOF'
#!/bin/bash
[[ $1 == test-builtin && $2 == blkid && -r $3/id ]] && echo "ID_PART_ENTRY_UUID=$(<"$3/id")"
EOF
chmod +x "$tmp/bin/udevadm"
new() { rm -rf "$tmp/sys" "$tmp/proc"; mkdir -p "$tmp/sys/block" "$tmp/sys/firmware/efi/efivars" "$tmp/proc"; echo "quiet roothash=$hash" >"$tmp/proc/cmdline"; }
disk() { # <name> <prefix of its partitions> <start partition's id>
    local d=$tmp/sys/devices/$1 n=0 u
    for u in "$3" "$data" "$tree"; do
        n=$((n + 1)); mkdir -p "$d/$2$n"; echo "$n" >"$d/$2$n/partition"; echo "$u" >"$d/$2$n/id"
    done
    ln -s "../devices/$1" "$tmp/sys/block/$1"
}
says() { # systemd-boot's variable: flags, then UTF-16
    { printf '\6\0\0\0'; printf '%s\0' "$1" | sed 's/./&\x00/g'; printf '\0'; } \
        >"$tmp/sys/firmware/efi/efivars/LoaderDevicePartUUID-4a67b082-0a4c-41cf-b6c7-440b29bb8c4f"
}
is() { # <what> <expected> <partition> [id]
    local got
    got=$(PATH="$tmp/bin:$PATH" ALP_SYS=$tmp/sys ALP_PROC=$tmp/proc ALP_WAIT=${WAIT-1} "$prog" "$tmp/sys/devices/$3" "${4-$data}")
    if [[ $got == "$2" ]]; then echo "ok:   $1"; else echo "FAIL: $1: $got" >&2; fail=1; fi
}

for name in "nvme0n1 nvme0n1p" "mmcblk0 mmcblk0p" "sda sda"; do
    read -r d p <<<"$name"
    new; disk "$d" "$p" "$own"; disk sdb sdb "$stick"; says "${own^^}"
    is "$d started: its root stays" keep "$d/${p}2"
    is "$d started: the stick's root is hidden" other sdb/sdb2
    is "$d started: the stick's hashes are hidden" other sdb/sdb3 "$tree"
    is "$d started: the stick's start partition is left alone" keep sdb/sdb1 "$stick"
    says "$stick"
    is "the stick started: $d's root is hidden" other "$d/${p}2"
    is "the stick started: its root stays" keep sdb/sdb2
done
new; disk sda sda "$own"; disk sdb sdb "$stick"
is "nothing says what started: all as before" keep sdb/sdb2
echo "roothash=$hash alp.esp=${own^^} initrd=x" >"$tmp/proc/cmdline"
is "the word on the command line counts (older Macs, safe graphics)" other sdb/sdb2
says "$stick"
is "that word counts more than an old variable" other sdb/sdb2
says 1234
is "a broken variable: the word on the command line" other sdb/sdb2
echo "roothash=$hash alp.esp=1234" >"$tmp/proc/cmdline"
is "a broken word: all as before" keep sdb/sdb2
echo "quiet" >"$tmp/proc/cmdline"; says "$own"
is "no root hash: all as before" keep sdb/sdb2
new; disk sdb sdb "$stick"; says "$own"
is "the disk that started never shows up: all as before" keep sdb/sdb2
# An old variable, or another system's: its disk has no ALP-OS root, and the
# stick has the only one. The answer comes at once, not after the wait.
other_os() { new; disk sda sda "$own"; echo cccccccc-cccc-4ccc-8ccc-cccccccccccc | tee "$tmp/sys/devices/sda/sda2/id" >"$tmp/sys/devices/sda/sda3/id"; disk sdb sdb "$stick"; says "$own"; }
other_os
SECONDS=0
WAIT=20 is "an old variable names a disk without this root: the stick keeps its own" keep sdb/sdb2
if ((SECONDS > 5)); then echo "FAIL: it waited for nothing" >&2; fail=1; fi
echo "roothash=$hash alp.esp=$stick" >"$tmp/proc/cmdline"
is "the same, and the command line names the stick" keep sdb/sdb2
echo "roothash=$hash alp.esp=$own" >"$tmp/proc/cmdline"
is "the same, and the command line names that disk" keep sdb/sdb2
new; disk sda sda "$own"; disk sdb sdb "$stick"; disk sdc sdc "$own"; says "$own"
is "two disks hold the start partition: all as before" keep sdb/sdb2
new; disk sdb sdb "$stick"; says "$own"
(sleep 0.6; disk sda sda "$own") &
WAIT=5 is "the disk that started shows up later" other sdb/sdb2
wait
printf '#!/bin/bash\nexit 1\n' >"$tmp/bin/udevadm"
is "udevadm fails: all as before" keep sdb/sdb2

# The start file's copy, as the image build makes it.
mkdir -p "$tmp/root/usr/bin" "$tmp/root/usr/lib/udev/rules.d" "$tmp/art" "$tmp/initrd"
build() { SOURCE_DATE_EPOCH=1700000000 BUILDROOT="$tmp/root" ARTIFACTDIR="$tmp/art" image/own-root/stage.py final; }
if build >/dev/null 2>&1; then echo "FAIL: an image without udev was accepted" >&2; fail=1; fi
touch "$tmp/root/usr/bin/"{bash,udevadm} "$tmp/root/usr/lib/udev/rules.d/60-persistent-storage.rules"
build >/dev/null
(cd "$tmp/initrd" && cpio --quiet -idm <"$tmp/art/io.mkosi.initrd/60-alp-own-root.cpio")
for at in "$tmp/root" "$tmp/initrd"; do
    if [[ -x $at/usr/lib/alp/alp-own-root ]] && cmp -s "$prog" "$at/usr/lib/alp/alp-own-root" &&
        cmp -s image/own-root/61-alp-own-root.rules "$at/usr/lib/udev/rules.d/61-alp-own-root.rules"; then
        echo "ok:   the rule and its program are in ${at##*/}"
    else
        echo "FAIL: the rule or its program is not in ${at##*/}" >&2; fail=1
    fi
done
# ALP_NEED_UDEV=1: leaving this part out is a failure. CI's own computer has
# an older systemd and a udev of its own, so it runs by hand (ADR 0088).
# The real udev, with two virtual disks: the rule is read, the link goes to
# the disk that started, also when both are triggered again.
udevd=/usr/lib/systemd/systemd-udevd
if [[ $(id -u) == 0 && -x $udevd ]] && (($(udevadm --version) >= 257)) && ! pgrep -x systemd-udevd >/dev/null; then
    export SYSTEMD_IGNORE_CHROOT=1
    loops=() pid='' had=''
    if [[ -e /usr/lib/alp/alp-own-root ]]; then had=1; else install -D "$prog" /usr/lib/alp/alp-own-root; fi
    clean() {
        mountpoint -q /proc/cmdline && umount /proc/cmdline
        for l in "${loops[@]}"; do losetup -d "$l"; done
        if [[ -n $pid ]]; then kill "$pid"; fi
        [[ -n $had ]] || rm -f /usr/lib/alp/alp-own-root
        rm -f /run/udev/rules.d/61-alp-own-root.rules "/dev/disk/by-partuuid/$data"
        rm -rf "$tmp"
    }
    trap clean EXIT
    make_disk() { # <file> <start partition's id>
        truncate -s 40M "$1"
        printf 'label: gpt\nsize=8M, type=C12A7328-F81F-11D2-BA4B-00A0C93EC93B, uuid=%s\nsize=8M, type=4F68BCE3-E8CD-4DB1-96E7-FBCAF984B709, uuid=%s\nsize=8M, type=2C7357ED-EBD2-46D9-AEC1-23D437EC2BF5, uuid=%s\n' "$2" "$data" "$tree" |
            sfdisk -q "$1"
    }
    make_disk "$tmp/own.img" "$own"
    make_disk "$tmp/stick.img" "$stick"
    cmp "$prog" /usr/lib/alp/alp-own-root
    install -D -m 0644 image/own-root/61-alp-own-root.rules /run/udev/rules.d/61-alp-own-root.rules
    "$udevd" >"$tmp/udevd.log" 2>&1 & pid=$!
    for _ in $(seq 50); do udevadm control --ping --timeout=5 2>/dev/null && break; sleep 0.1; done
    udevadm control --ping --timeout=5 || { cat "$tmp/udevd.log"; exit 1; }
    # partx: a kernel without GPT makes no partitions by itself.
    attach() { local l; l=$(losetup --show -P -f "$1"); [[ -e ${l}p2 ]] || partx -a "$l" >&2; echo "$l"; }
    link() { udevadm settle --timeout=20; readlink -f "/dev/disk/by-partuuid/$data"; }
    for started in own stick; do
        echo "roothash=$hash alp.esp=${!started}" >"$tmp/cmdline"
        mount --bind "$tmp/cmdline" /proc/cmdline
        # The other disk first, as a quick stick would be.
        other=$([[ $started == own ]] && echo stick || echo own)
        b=$(attach "$tmp/$other.img"); loops=("$b")
        sleep 1
        a=$(attach "$tmp/$started.img"); loops+=("$a")
        for how in "connected" "triggered again" "the other one changed last"; do
            case $how in
            triggered*) udevadm trigger --settle --subsystem-match=block ;;
            the*) udevadm trigger --settle --action=add "/sys/class/block/${b##*/}p2" ;;
            esac
            if [[ $(link) == "${a}p2" ]]; then echo "ok:   real udev, $started started, $how"; else
                echo "FAIL: real udev, $started started, $how: $(link)" >&2; fail=1
            fi
        done
        umount /proc/cmdline
        for l in "${loops[@]}"; do losetup -d "$l"; done
        loops=()
        udevadm settle --timeout=20
    done
elif [[ -n ${ALP_NEED_UDEV-} ]]; then
    echo "FAIL: the part with the real udev needs root, systemd 257 and no other udev" >&2; fail=1
else
    without=" (without the real udev)"
    echo "note: the part with the real udev was left out (needs root, systemd 257 and no other udev)"
fi
((fail == 0)) || { echo "FAIL: T-OWNROOT-01" >&2; exit 1; }
echo "PASS: T-OWNROOT-01${without-}"
