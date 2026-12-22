#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Interactive local VM on macOS (Homebrew qemu): a window, two data disks, and
# state that survives between runs. Based on the Windows QEMU scripts in
# "VM testing/" (ALP-OS.cmd, ALP-OS-Unet.cmd). For automated tests use run-vm.sh.
#
# Usage: tests/vm/run-local.sh [--reset] <disk-image>
#   --reset   delete this image's saved state (system overlay, data disks,
#             firmware settings, TPM) and start clean
# Env:   ALP_RAM=<size>      guest memory (default 4G, the ALP-OS minimum)
#        ALP_DATA_SIZE=<s>   size of each data disk, sparse (default 80G: the installer wants 64G+)
#        ALP_VM_DIR=<dir>    where state lives (default <workspace>/builds/vm-local,
#                            outside git, shared by all checkouts)
#        ALP_HEADLESS=1      no window: drive it with tests/lib/vmctl.py (screenshots,
#                            keys, clicks) through the control socket <state>/qmp.sock
#        ALP_TPM=1           attach a virtual TPM 2.0 (swtpm)
#        ALP_SSH_PORT=<n>    host port forwarded to guest port 22 (default 3622)
#        ALP_QEMU_ARGS=<a>   extra QEMU arguments, whitespace-separated
# Every disk gets a serial number, so the guest has /dev/disk/by-id names as on real
# hardware (the installer refuses disks without one: ALP-INST-403).
# State is kept per image name in <ALP_VM_DIR>/<image-name>/. The image itself
# is never written: the system disk is an overlay on top of it.
# x86 guests run in software emulation (TCG) on Apple Silicon: slow, see
# docs/streams/local-vm-macos.md. Close the window or press Ctrl-C to stop.
set -euo pipefail

reset=0
if [[ ${1:-} == --reset ]]; then reset=1; shift; fi
image=${1:?usage: run-local.sh [--reset] <disk-image>}
[[ -f $image ]] || { echo "FAIL: image not found: $image" >&2; exit 2; }
image=$(realpath "$image")
command -v qemu-system-x86_64 >/dev/null || { echo "FAIL: run 'brew install qemu'" >&2; exit 2; }

here=$(dirname "$(realpath "$0")")
vm_dir=${ALP_VM_DIR:-$(realpath "$here/../../..")/builds/vm-local}
state="$vm_dir/$(basename "$image")"
share=$(dirname "$(command -v qemu-system-x86_64)")/../share/qemu
ram=${ALP_RAM:-4G}
data_size=${ALP_DATA_SIZE:-80G}

if (( reset )); then rm -rf "$state"; echo "State deleted: $state"; fi
mkdir -p "$state"
[[ -f $state/vars.fd ]] || cp "$share/edk2-i386-vars.fd" "$state/vars.fd"
[[ -f $state/system.qcow2 ]] || qemu-img create -q -f qcow2 -F raw -b "$image" "$state/system.qcow2" 16G
for n in 1 2; do
    [[ -f $state/data$n.qcow2 ]] || qemu-img create -q -f qcow2 "$state/data$n.qcow2" "$data_size"
done

if [[ $(uname -m) == x86_64 ]]; then accel=(-accel hvf -cpu host); else accel=(-accel tcg -cpu max); fi
extra=()
read -r -a user_args <<<"${ALP_QEMU_ARGS:-}"
[[ ${#user_args[@]} -eq 0 ]] || extra+=("${user_args[@]}")

swtpm_pid=
cleanup() { [[ -z $swtpm_pid ]] || kill "$swtpm_pid" 2>/dev/null || true; }
trap cleanup EXIT
if [[ ${ALP_TPM:-0} == 1 ]]; then
    command -v swtpm >/dev/null || { echo "FAIL: run 'brew install swtpm'" >&2; exit 2; }
    mkdir -p "$state/tpm"
    rm -f "$state/swtpm.sock"
    swtpm socket --tpm2 --tpmstate "dir=$state/tpm" --ctrl "type=unixio,path=$state/swtpm.sock" \
        >"$state/swtpm.log" 2>&1 &
    swtpm_pid=$!
    for _ in $(seq 50); do [[ -S $state/swtpm.sock ]] && break; sleep 0.1; done
    [[ -S $state/swtpm.sock ]] || { echo "FAIL: swtpm did not start" >&2; exit 2; }
    extra+=(-chardev "socket,id=chrtpm,path=$state/swtpm.sock"
            -tpmdev "emulator,id=tpm0,chardev=chrtpm" -device "tpm-tis,tpmdev=tpm0")
fi

display=cocoa
[[ ${ALP_HEADLESS:-0} != 1 ]] || display=none
rm -f "$state/qmp.sock"
echo "Control socket: $state/qmp.sock  (python3 tests/lib/vmctl.py shot out.png)"
echo "State: $state  (RAM $ram, data disks $data_size each, SSH on 127.0.0.1:${ALP_SSH_PORT:-3622})"
qemu-system-x86_64 \
    -machine q35 "${accel[@]}" -smp 2 -m "$ram" \
    -drive if=pflash,format=raw,readonly=on,file="$share/edk2-x86_64-code.fd" \
    -drive if=pflash,format=raw,file="$state/vars.fd" \
    -drive if=none,id=sys,format=qcow2,file="$state/system.qcow2" \
    -drive if=none,id=data1,format=qcow2,file="$state/data1.qcow2" \
    -drive if=none,id=data2,format=qcow2,file="$state/data2.qcow2" \
    -device virtio-blk-pci,drive=sys,serial=ALPSYS001,bootindex=0 \
    -device virtio-blk-pci,drive=data1,serial=ALPDATA001 \
    -device virtio-blk-pci,drive=data2,serial=ALPDATA002 \
    -device virtio-vga -display "$display" \
    -qmp "unix:$state/qmp.sock,server,nowait" \
    -device qemu-xhci -device usb-kbd -device usb-tablet \
    -nic "user,hostfwd=tcp:127.0.0.1:${ALP_SSH_PORT:-3622}-:22" \
    ${extra[@]+"${extra[@]}"}
