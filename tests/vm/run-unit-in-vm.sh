#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Unit tests of alp-live, alp-core and alp-storage (and grow_loop) inside an
# x86_64 QEMU guest, for Apple Silicon Macs: under Docker's Rosetta the alp-live
# tests hang now and then. Docker only compiles; a Debian 13 guest runs them.
#
# Usage: tests/vm/run-unit-in-vm.sh <vm-dir> <cargo-target-volume> [test-name-filter]
# <vm-dir> keeps the guest between runs. The first run needs the network: it
# downloads Debian's cloud image (checksum checked) and installs the test tools.
# Later runs are offline. Needs macOS (hdiutil), Docker (image alp-ws:local,
# Debian 12: its programs run on the newer guest) and Homebrew qemu. ALP_BUILD_WRAP=<cmd> runs the
# compile through a build-slot wrapper.
set -euo pipefail

vm=${1:?usage: run-unit-in-vm.sh <vm-dir> <cargo-target-volume> [filter]}
volume=${2:?usage: run-unit-in-vm.sh <vm-dir> <cargo-target-volume> [filter]}
filter=${3:-}
[[ $filter =~ ^[A-Za-z0-9_:]*$ ]] || { echo "FAIL: odd filter" >&2; exit 2; }
repo=$(cd "$(dirname "$0")/../.." && pwd)
mkdir -p "$vm"
vm=$(cd "$vm" && pwd)
url=https://cloud.debian.org/images/cloud/trixie/latest
image=debian-13-generic-amd64.qcow2
work=$(mktemp -d "$vm/run.XXXXXX")
qemu_pid=
# shellcheck disable=SC2329  # invoked via trap
cleanup() {
    [[ -z $qemu_pid ]] || kill "$qemu_pid" 2>/dev/null || true
    rm -rf "$work"
}
trap cleanup EXIT

# discard=unmap: the loop files the tests delete must not stay in the overlay.
guest() { # <disk> <seconds> <console log> [extra qemu arguments]
    local disk=$1 limit=$2 log=$3
    shift 3
    qemu-system-x86_64 -machine q35 -accel tcg -cpu max -smp 4 -m 4G \
        -drive if=none,id=system,format=qcow2,discard=unmap,file="$disk" -device virtio-blk-pci,drive=system,bootindex=0 \
        -display none -monitor none -serial file:"$log" -serial file:"$log.tests" -no-reboot "$@" &
    qemu_pid=$!
    local end=$((SECONDS + limit))
    while kill -0 "$qemu_pid" 2>/dev/null; do
        if ((SECONDS >= end)); then
            tail -n 40 "$log" >&2
            echo "FAIL: the guest did not finish in ${limit}s" >&2
            exit 1
        fi
        sleep 5
    done
    wait "$qemu_pid"
    qemu_pid=
}

prepare() {
    if [[ ! -f $vm/$image ]]; then
        curl -fsSL -o "$work/$image" "$url/$image"
        curl -fsSL -o "$work/SHA512SUMS" "$url/SHA512SUMS"
        (cd "$work" && grep " $image\$" SHA512SUMS | shasum -a 512 -c -)
        mv "$work/$image" "$vm/$image"
    fi
    mkdir "$work/seed"
    printf 'instance-id: alp-unit\n' >"$work/seed/meta-data"
    cat >"$work/seed/user-data" <<'EOF'
#cloud-config
package_update: true
packages: [gocryptfs, fuse3, whois, openssl, btrfs-progs, cryptsetup-bin, curl, iproute2]
write_files:
  - path: /usr/local/sbin/alp-unit
    permissions: '0755'
    content: |
      #!/bin/sh
      # The second serial port: no login prompt there to hang it up.
      exec >/dev/ttyS1 2>&1
      dmesg -n 1
      mkdir -p /w && tar -xf /dev/disk/by-id/virtio-ALPWORK -C /w && sh /w/run.sh
      poweroff
  - path: /etc/systemd/system/alp-unit.service
    content: |
      [Unit]
      ConditionPathExists=/dev/disk/by-id/virtio-ALPWORK
      After=multi-user.target
      [Service]
      Type=idle
      ExecStart=/usr/local/sbin/alp-unit
      [Install]
      WantedBy=multi-user.target
runcmd:
  - [systemctl, enable, alp-unit.service]
  - [sh, -c, 'command -v gocryptfs mkpasswd btrfs cryptsetup && echo ALP-PREPARED >/dev/ttyS0']
  - [touch, /etc/cloud/cloud-init.disabled]
  - [poweroff]
EOF
    hdiutil makehybrid -quiet -iso -joliet -default-volume-name cidata -o "$work/seed.iso" "$work/seed"
    qemu-img create -q -f qcow2 -F qcow2 -b "$vm/$image" "$work/ready.qcow2" 40G
    guest "$work/ready.qcow2" 1800 "$vm/prepare.log" -nic user \
        -drive if=virtio,format=raw,readonly=on,file="$work/seed.iso"
    grep -q ALP-PREPARED "$vm/prepare.log" || { tail -n 40 "$vm/prepare.log" >&2; echo "FAIL: the guest was not prepared" >&2; exit 1; }
    mv "$work/ready.qcow2" "$vm/ready.qcow2"
}

build() {
    # shellcheck disable=SC2016  # expanded inside the container
    ${ALP_BUILD_WRAP:-} docker run --rm --platform linux/amd64 -e "FILTER=$filter" -e CARGO_PROFILE_DEV_DEBUG=0 \
        -v "$repo":/w -v "$volume":/w/target -v alp-cargo-reg:/usr/local/cargo/registry \
        -v "$work":/out -w /w alp-ws:local bash -euo pipefail -c '
        cargo test --no-run -q -p alp-live -p alp-core -p alp-storage --message-format=json >/tmp/build.json
        {
            echo "export ALP_REQUIRE_GOCRYPTFS=1"
            grep -E "\"profile\":[{][^}]*\"test\":true" /tmp/build.json |
                sed -nE "s/.*\"manifest_path\":\"([^\"]*)\/Cargo.toml\".*\"executable\":\"([^\"]*)\".*/\1 \2/p" |
                while read -r dir exe; do
                    name=$(basename "$exe"); name=${name%-*}
                    env=""; args=$FILTER
                    if [ "$name" = grow_loop ]; then env="ALP_LOOP_TEST=1"; args="$FILTER --ignored --test-threads=1"; fi
                    echo "echo ALP-UNIT-START $name; (cd $dir && CARGO_MANIFEST_DIR=$dir $env timeout -k 10 3000 $exe $args); echo ALP-UNIT $name rc=\$?"
                    echo "${exe#/w/}" >>/tmp/files
                done
            echo "echo ALP-UNIT-DONE"
        } >/tmp/run.sh
        [ -s /tmp/files ] || { echo "FAIL: no test programs were built" >&2; exit 1; }
        tar -cf /out/work.tar --exclude=./target --exclude=./.git --exclude=./.claude . -C /tmp run.sh -C /w -T /tmp/files'
}

[[ -f $vm/ready.qcow2 ]] || prepare
start=$SECONDS
build
echo "compiled in $((SECONDS - start))s"
start=$SECONDS
qemu-img create -q -f qcow2 -F qcow2 -b "$vm/ready.qcow2" "$work/run.qcow2"
log=$vm/last-run.log
guest "$work/run.qcow2" 7200 "$log" -nic none \
    -drive if=none,id=work,format=raw,readonly=on,file="$work/work.tar" \
    -device virtio-blk-pci,drive=work,serial=ALPWORK
echo "ran in $((SECONDS - start))s, full output: $log.tests"
tr -d '\r' <"$log.tests" | grep -aE '^ALP-UNIT|^test result|FAILED|panicked|^failures' || true
# No pipe into grep -q: under pipefail it turned a failed run into a pass.
if ! grep -q ALP-UNIT-DONE "$log.tests" || grep -aqE '^ALP-UNIT [A-Za-z0-9_-]+ rc=[1-9]' "$log.tests"; then
    tail -n 20 "$log.tests" >&2
    echo "FAIL: unit tests in the VM" >&2
    exit 1
fi
echo "PASS: unit tests in the VM"
