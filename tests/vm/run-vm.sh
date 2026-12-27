#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Shared VM runner for the scenarios in tests/vm/t-*.sh.
# Boots a disk image headless in QEMU with OVMF (UEFI) and watches the serial
# console for the marker printed when systemd reaches alp-healthy.target.
#
# Usage: tests/vm/run-vm.sh <disk-image> [timeout-seconds]
# Env:   OVMF_CODE, OVMF_VARS  override firmware paths
#        ALP_ALLOW_TCG=1       run without KVM (software emulation, very slow)
#        ALP_RAM=<size>        guest memory (default 4G, the ALP-OS minimum)
#        ALP_CPU=<model>       QEMU CPU model instead of the host's (e.g.
#                              SandyBridge: an older laptop's processor)
#        ALP_DISK_BUS=usb      attach the image as a USB stick (xHCI), as
#                              on a real computer, instead of virtio
#        ALP_EXPECT_FAIL=<ERE> negative test: pass only if <ERE> appears on the
#                              console and alp-healthy.target is still not
#                              reached when QEMU exits or the timeout expires
#        ALP_PROBE=<commands>  newline-separated absolute commands run in the
#                              guest after alp-healthy.target by a test-only
#                              unit injected as systemd credentials (the image
#                              is unchanged); their output is printed between
#                              ALP-PROBE-BEGIN and ALP-PROBE-END on stdout.
#                              '%' and '$' are escaped, so systemd runs each
#                              command literally (no specifiers or variables).
#        ALP_PROBE_DELAY=<s>   seconds to wait before the probe runs (default 0)
#        ALP_QEMU_ARGS=<args>  extra QEMU arguments, whitespace-separated
#        ALP_OVERLAY=<file>    keep the image overlay in <file> across runs
#        ALP_HOST_HOOK=<cmd>   run on the host (bash -c) once alp-healthy.target is
#                              reached (and the probe is done), with the VM still
#                              running; the VM stops when it ends and its exit
#                              status is the result. Gets ALP_MONITOR_SOCK (QEMU
#                              HMP socket, for screendump) and ALP_SERIAL_LOG.
#        ALP_TPM=1             attach a virtual TPM 2.0 (swtpm). Its state lives in
#                              ALP_TPM_STATE=<dir> if set (kept across boots of the
#                              same stick, the caller deletes it), else it is thrown away
#        ALP_SETTLE_MAX=<s>    wait up to <s> (default 120) for the host to calm
#                              down before booting: at least 30% CPU idle and enough
#                              free memory for the guest (after an image build)
#        ALP_SETTLE_SKIP=1     do not wait
#        ALP_SERIAL_COPY=<file> copy the whole serial console there at the end
#        ALP_RESTART_WAIT=<s>  the probe asks for a restart: once it is done, wait up
#                              to <s> for the VM to end by itself (exit status 3).
#                              Not read from the console: loglevel=1 (ADR 0075)
#                              hides the kernel's "Restarting system"
#        ALP_FAIL_GRACE=<s>    with ALP_EXPECT_FAIL: seconds to keep watching after
#                              the expected message before passing (default 30)
# Prints one "TIMING:" line at the end: settle wait, boot time, peak host
# memory (resident set of QEMU, MiB).
set -euo pipefail

# At most one test VM at a time on this machine (tests/lib/locks.sh).
if [[ -z ${ALP_VM_SLOT_HELD:-} ]]; then
    ALP_VM_SLOT_HELD=1 exec "$(dirname "$(realpath "$0")")/../lib/locks.sh" vm "$0" "$@"
fi

image=${1:?usage: run-vm.sh <disk-image> [timeout-seconds]}
timeout_s=${2:-180}
marker='ALP-OS: alp-healthy.target reached'
# macOS (Homebrew qemu): firmware ships with QEMU; no KVM, so x86 guests run in
# software emulation (TCG) on Apple Silicon. Slow: see docs/streams/local-vm.md.
host_os=$(uname -s)
if [[ $host_os == Darwin ]]; then
    qemu_share=$(dirname "$(command -v qemu-system-x86_64)")/../share/qemu
    ovmf_code=${OVMF_CODE:-$qemu_share/edk2-x86_64-code.fd}
    ovmf_vars=${OVMF_VARS:-$qemu_share/edk2-i386-vars.fd}
    ALP_ALLOW_TCG=${ALP_ALLOW_TCG:-1}
    ALP_SETTLE_SKIP=${ALP_SETTLE_SKIP:-1}
else
    ovmf_code=${OVMF_CODE:-/usr/share/OVMF/OVMF_CODE_4M.fd}
    ovmf_vars=${OVMF_VARS:-/usr/share/OVMF/OVMF_VARS_4M.fd}
fi
b64() { base64 | tr -d '\n'; }
expect_fail=${ALP_EXPECT_FAIL:-}
probe=${ALP_PROBE:-}

[[ -f $image ]] || { echo "FAIL: image not found: $image (run 'just build-image')" >&2; exit 2; }
for f in "$ovmf_code" "$ovmf_vars"; do
    [[ -f $f ]] || { echo "FAIL: OVMF firmware not found: $f" >&2; exit 2; }
done

if [[ $host_os == Darwin && $(uname -m) == x86_64 && ${ALP_ALLOW_TCG:-0} != force ]]; then
    accel=(-accel hvf -cpu "${ALP_CPU:-host}")
elif [[ -w /dev/kvm ]]; then
    accel=(-accel kvm -cpu "${ALP_CPU:-host}")
elif [[ ${ALP_ALLOW_TCG:-0} == 1 ]]; then
    echo "WARNING: /dev/kvm unavailable, using slow software emulation" >&2
    accel=(-accel tcg -cpu "${ALP_CPU:-max}")
    timeout_s=$((timeout_s * 10))
else
    echo "FAIL: /dev/kvm is missing or not writable." >&2
    echo "      Enable nested virtualization for this VM (see docs/PROGRESS.md)," >&2
    echo "      or set ALP_ALLOW_TCG=1 to try slow software emulation." >&2
    exit 2
fi

ram_mib=1024
# 4G is the ALP-OS minimum (owner, 2026-12-17). Older default 2G: the initrd (~240 MB with the kiosk drivers) does not load in 1G
# ("EFI stub: Failed to load initrd: Out of resources").
ram=${ALP_RAM:-4G}
case $ram in *G) ram_mib=$(( ${ram%G} * 1024 )) ;; *M) ram_mib=${ram%M} ;; esac
# Wait until the machine is calm: right after an image build the page cache and
# build processes hold memory, and a VM started then can time out.
settle_start=$SECONDS
if [[ ${ALP_SETTLE_SKIP:-0} != 1 ]]; then
    settle_max=${ALP_SETTLE_MAX:-120}
    # A guest only touches what it uses: about 1.2 GiB resident, even with 4 GiB.
    need_kib=$(( ((ram_mib < 1536 ? ram_mib : 1536) + 700) * 1024 ))
    while :; do
        # Busy now = less than 30 percent of the CPU idle over a 3 s sample
        # (the 1-minute load average lags and stays high long after a build).
        read -r _ u1 n1 s1 i1 _ </proc/stat; sleep 3; read -r _ u2 n2 s2 i2 _ </proc/stat
        t1=$((u1 + n1 + s1 + i1)); t2=$((u2 + n2 + s2 + i2))
        idle_pct=$(( 100 * (i2 - i1) / (t2 - t1 + 1) ))
        avail=$(awk '/^MemAvailable:/ {print $2}' /proc/meminfo)
        if (( idle_pct >= 30 && avail >= need_kib )); then break; fi
        if (( SECONDS - settle_start >= settle_max )); then
            echo "WARNING: host still busy after ${settle_max}s (CPU idle ${idle_pct}%, ${avail} kB free); booting anyway" >&2
            break
        fi
    done
fi
settle_s=$((SECONDS - settle_start))

work=$(mktemp -d)
qemu_pid=
swtpm_pid=
# shellcheck disable=SC2329  # invoked via trap
cleanup() {
    # QEMU first: swtpm does not end on SIGTERM while QEMU holds its socket,
    # so waiting for it first hung the run after the probe (T-UI-02).
    if [[ -n $qemu_pid ]]; then kill "$qemu_pid" 2>/dev/null || true; wait "$qemu_pid" 2>/dev/null || true; fi
    if [[ -n ${swtpm_pid:-} ]]; then kill "$swtpm_pid" 2>/dev/null || true; wait "$swtpm_pid" 2>/dev/null || true; fi
    # ALP_SERIAL_COPY=<file>: keep the whole console for the caller.
    if [[ -n ${ALP_SERIAL_COPY:-} && -f $work/serial.log ]]; then cp "$work/serial.log" "$ALP_SERIAL_COPY" 2>/dev/null || true; fi
    rm -rf "$work"
}
trap cleanup EXIT

cp "$ovmf_vars" "$work/vars.fd"
# Boot a throwaway overlay so the test never modifies the image under test.
# ALP_OVERLAY=<file> keeps the overlay between runs (a second boot of the
# same stick); the caller deletes it.
overlay=${ALP_OVERLAY:-$work/disk.qcow2}
[[ -f $overlay ]] || qemu-img create -q -f qcow2 -F raw -b "$(realpath "$image")" "$overlay" "${ALP_OVERLAY_SIZE:-8G}"  # sparse; room for the index partition
serial_log="$work/serial.log"
monitor=(-monitor none)
if [[ -n ${ALP_HOST_HOOK:-} ]]; then monitor=(-monitor "unix:$work/monitor.sock,server,nowait"); fi
read -r -a extra_args <<<"${ALP_QEMU_ARGS:-}"
if [[ ${ALP_TPM:-0} == 1 ]]; then
    tpm_dir=${ALP_TPM_STATE:-$work/tpm}
    mkdir -p "$tpm_dir"
    swtpm socket --tpm2 --tpmstate "dir=$tpm_dir" --ctrl "type=unixio,path=$work/swtpm.sock" >"$work/swtpm.log" 2>&1 &
    swtpm_pid=$!
    for _ in $(seq 50); do [[ -S $work/swtpm.sock ]] && break; sleep 0.1; done
    [[ -S $work/swtpm.sock ]] || { echo "FAIL: swtpm did not start" >&2; cat "$work/swtpm.log" >&2; exit 2; }
    extra_args+=(-chardev "socket,id=chrtpm,path=$work/swtpm.sock")
    extra_args+=(-tpmdev "emulator,id=tpm0,chardev=chrtpm" -device "tpm-tis,tpmdev=tpm0")
fi

if [[ -n $probe ]]; then
    unit="[Unit]
Description=ALP test-only probe
After=alp-healthy.target
ConditionPathExists=!/etc/initrd-release
[Service]
Type=oneshot
StandardOutput=tty
TTYPath=/dev/console
ExecStartPre=/bin/sleep ${ALP_PROBE_DELAY:-0}
ExecStartPre=-/bin/sh -c 'dmesg -n 4'
ExecStart=/bin/echo ALP-PROBE-BEGIN"
    while IFS= read -r cmd; do
        [[ -z $cmd ]] && continue
        cmd=${cmd//%/%%}; cmd=${cmd//\$/\$\$}
        unit+=$'\n'"ExecStart=$cmd"
    done <<<"$probe"
    # The kernel writes to the same console: a line of its own (the audit
    # line about this very unit, for one) landed inside the end marker now
    # and then, and the runner waited for a marker that never came whole
    # (T-UI-02 and T-LIVE-02 failing once in a while, 2026-11-16). So the
    # kernel's notices are kept off the console from here on (errors still
    # show), and the end marker is written twice.
    unit+=$'\n'"ExecStart=/bin/echo ALP-PROBE-END"
    unit+=$'\n'"ExecStart=/bin/sleep 1"
    unit+=$'\n'"ExecStart=/bin/echo ALP-PROBE-END"
    dropin=$'[Unit]\nWants=alp-test-probe.service'
    cred=io.systemd.credential.binary
    # QEMU's SMBIOS tables hold 64 KiB in all: a bigger probe is dropped
    # without a word and the run only times out (T-TERM-01, CI 50215647086).
    probe_b64=$(printf '%s\n' "$unit" | b64)
    if (( ${#probe_b64} > 56000 )); then
        echo "FAIL: the probe is too big for SMBIOS (${#probe_b64} bytes of base64; compress it)" >&2
        exit 2
    fi
    extra_args+=(
        -smbios "type=11,value=$cred:systemd.extra-unit.alp-test-probe.service=$probe_b64"
        -smbios "type=11,value=$cred:systemd.unit-dropin.alp-healthy.target=$(printf '%s\n' "$dropin" | b64)"
    )
fi

# shellcheck disable=SC2054  # QEMU options: the commas belong to one argument
if [[ ${ALP_DISK_BUS:-virtio} == usb ]]; then
    disk=(-device qemu-xhci,id=xhci -drive if=none,id=stick,format=qcow2,file="$overlay"
          -device usb-storage,bus=xhci.0,drive=stick,removable=on)
elif [[ -n ${ALP_DISK_SERIAL:-} ]]; then
    # A serial gives the disk a /dev/disk/by-id name, as every real disk
    # has (the installer refuses a disk without one, ALP-INST-403).
    disk=(-drive if=none,id=boot,format=qcow2,file="$overlay"
          -device virtio-blk-pci,drive=boot,serial="$ALP_DISK_SERIAL")
else
    disk=(-drive if=virtio,format=qcow2,file="$overlay")
fi
qemu-system-x86_64 \
    -machine q35 "${accel[@]}" -smp 2 -m "$ram" \
    -drive if=pflash,format=raw,readonly=on,file="$ovmf_code" \
    -drive if=pflash,format=raw,file="$work/vars.fd" \
    "${disk[@]}" \
    -display none -serial file:"$serial_log" "${monitor[@]}" \
    -nic none -no-reboot "${extra_args[@]}" &
qemu_pid=$!

peak_kib=0
boot_start=$SECONDS
sample_peak() {
    local v
    if [[ $host_os == Darwin ]]; then
        v=$(ps -o rss= -p "$qemu_pid" 2>/dev/null | tr -d ' ') || return 0
        [[ -n $v ]] && (( v > peak_kib )) && peak_kib=$v
        return 0
    fi
    v=$(awk '/^VmHWM:/ {print $2}' "/proc/$qemu_pid/status" 2>/dev/null) || return 0
    [[ -n $v ]] && peak_kib=$v
    return 0
}
timing() { echo "TIMING: settle ${settle_s}s, boot ${1}s, guest ${ram_mib} MiB, peak host RSS $((peak_kib / 1024)) MiB"; }
run_hook() {
    local rc=0
    ALP_MONITOR_SOCK="$work/monitor.sock" ALP_SERIAL_LOG="$serial_log" bash -c "$ALP_HOST_HOOK" || rc=$?
    sample_peak
    timing $((SECONDS - boot_start))
    exit "$rc"
}
# Without the minute timer's audit pairs, which pushed a test's own progress
# lines out of view (CI run 50210311284: 40 lines, all alp-live-bootlog).
console_tail() {
    echo "Progress lines (*-STEP):" >&2
    grep -a -- '-STEP ' "$serial_log" | tail -n 60 >&2 || true
    echo "Last console lines:" >&2
    grep -av -e 'unit=alp-live-bootlog' -e 'alp-live-bootlog.service' "$serial_log" | tail -n 40 >&2 || true
}
# The VM ended by itself after the probe began (ALP_RESTART_WAIT).
# shortcut: a power-off looks the same; read QEMU's QMP events if that matters.
restarted() {
    if grep -qF 'Kernel panic' "$serial_log"; then
        echo "FAIL: the VM ended in a kernel panic." >&2
        console_tail
        exit 1
    fi
    echo "The VM restarted by itself."
    exit 3
}
seen() { grep -qE "$1" "$serial_log" 2>/dev/null; }

deadline=$((SECONDS + timeout_s))
fail_seen=
while (( SECONDS < deadline )); do
    sample_peak
    if grep -qF "$marker" "$serial_log" 2>/dev/null; then
        if [[ -n ${ALP_HOST_HOOK:-} && -z $expect_fail ]] && { [[ -z $probe ]] || seen 'ALP-PROBE-END'; }; then
            [[ -z $probe ]] || sed -n '/ALP-PROBE-BEGIN/,/ALP-PROBE-END/p' "$serial_log" | tr -d '\r'
            run_hook
        fi
        if [[ -n $expect_fail ]]; then
            echo "FAIL: reached alp-healthy.target but a failure was expected" >&2
            exit 1
        fi
        if [[ -z $probe ]]; then
            echo "PASS: reached alp-healthy.target in $((SECONDS - boot_start))s"
            timing $((SECONDS - boot_start))
            exit 0
        fi
        if seen 'ALP-PROBE-END'; then
            echo "Reached alp-healthy.target; probe output:"
            sed -n '/ALP-PROBE-BEGIN/,/ALP-PROBE-END/p' "$serial_log" | tr -d '\r'
            timing $((SECONDS - boot_start))
            # The probe can end before the restart it asked for is done.
            for ((i = 0; i < ${ALP_RESTART_WAIT:-0}; i++)); do
                kill -0 "$qemu_pid" 2>/dev/null || restarted
                sleep 1
            done
            if [[ -n ${ALP_RESTART_WAIT:-} ]]; then
                echo "The VM still runs ${ALP_RESTART_WAIT}s after the probe."
                console_tail
            fi
            exit 0
        fi
    fi
    if [[ -n $expect_fail && -z $fail_seen ]] && seen "$expect_fail"; then
        fail_seen=1
        fail_at=$SECONDS
        grep -m1 -E "$expect_fail" "$serial_log" | tr -d '\r' | sed 's/^/  console: /'
    fi
    # Negative test: once the expected failure is on the console, a boot that is
    # going to reach alp-healthy.target does so within a few seconds. Wait
    # ALP_FAIL_GRACE (default 30) seconds, then pass; do not wait for the full timeout.
    if [[ -n $fail_seen ]] && (( SECONDS - fail_at >= ${ALP_FAIL_GRACE:-30} )); then
        echo "PASS: expected failure seen; alp-healthy.target not reached ${ALP_FAIL_GRACE:-30}s later"
        exit 0
    fi
    if ! kill -0 "$qemu_pid" 2>/dev/null; then
        if [[ -n $fail_seen ]]; then
            echo "PASS: expected failure seen; the VM stopped without reaching alp-healthy.target"
            exit 0
        fi
        [[ -z ${ALP_RESTART_WAIT:-} ]] || ! seen 'ALP-PROBE-BEGIN' || restarted
        echo "FAIL: QEMU exited before alp-healthy.target." >&2
        console_tail
        exit 1
    fi
    sleep 2
done
if [[ -n $fail_seen ]]; then
    echo "PASS: expected failure seen; alp-healthy.target not reached within ${timeout_s}s"
    exit 0
fi
echo "FAIL: timed out after ${timeout_s}s." >&2
console_tail
exit 1
