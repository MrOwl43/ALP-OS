#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Boot configuration checks without a VM or an image build:
#   - no unit has a hard dependency (Requires=, BindsTo=, Requisite=) on a
#     unit that an image profile masks (a symlink to /dev/null in
#     image/mkosi.profiles/<profile>/extra/etc/systemd/system): systemd
#     never starts the dependent unit then (field report 0.2.89: the
#     installed profile masks alp-live-protect.service, so the hardware
#     report that required it never ran and ALP-REPORT stayed empty);
#   - the hardware report starts at boot in every profile;
#   - one console font from the first kernel line to the screen (owner,
#     0.2.89: the start text changed size and font three times): the
#     kernel command line of the normal entries sets fbcon=font:TER16x32
#     once and has no earlycon= (the firmware's early console draws with a
#     font of its own); earlycon stays in the "show start errors only"
#     entry; no vconsole.conf or console-setup/kbd package sets another
#     font later;
#   - the ALP-REPORT drive of the start stick is made with a 512-byte FAT
#     sector size: systemd-repart's default for an image file is 4096,
#     which gives a 64M FAT32 only 16,320 clusters (FAT32 needs 65,525) and
#     macOS refuses to mount it (owner, 0.2.92).
#
# Usage: tests/ci/check-boot.sh [repo-root]
set -euo pipefail
root=${1:-$(realpath "$(dirname "$(realpath "$0")")/../..")}
img=$root/image
fail=0
ok() { echo "ok:   $1"; }
bad() { echo "FAIL: $1" >&2; fail=1; }

# Every unit file and drop-in the image can carry (any profile).
mapfile -t units < <(find "$img/units" "$img/extra" "$img/mkosi.profiles" "$img/terminal" \
    \( -name '*.service' -o -name '*.target' -o -name '*.socket' -o -name '*.timer' \
       -o -name '*.mount' -o -name '*.path' -o -name '*.conf' -o -name '*.container' \) \
    -type f 2>/dev/null | sort)

for profile_dir in "$img"/mkosi.profiles/*/; do
    profile=$(basename "$profile_dir")
    masks=$profile_dir/extra/etc/systemd/system
    [[ -d $masks ]] || continue
    while IFS= read -r link; do
        [[ $(readlink "$link") == /dev/null ]] || continue
        masked=$(basename "$link")
        hits=$(grep -lE "^[[:space:]]*(Requires|BindsTo|Requisite)=(.*[[:space:]])?${masked//./\\.}([[:space:]]|$)" \
            "${units[@]}" 2>/dev/null || true)
        hits=${hits//"$root"\//}
        if [[ -z $hits ]]; then
            ok "$profile: nothing requires the masked $masked"
        else
            bad "$profile masks $masked, but these units require it (they would never start): ${hits//$'\n'/ }"
        fi
    done < <(find "$masks" -maxdepth 1 -type l | sort)
done

report=alp-live-report.service
if [[ -L $img/units/multi-user.target.wants/$report ]]; then
    ok "$report starts at boot"
else
    bad "$report is not in multi-user.target.wants (no hardware report on ALP-REPORT)"
fi

# The normal entries' command line: every KernelCommandLine= of the image
# (both profiles; the UKI profiles in mkosi.uki-profiles only add to it).
cmdline=$(cat "$img/mkosi.conf" "$img"/mkosi.conf.d/*.conf "$img"/mkosi.profiles/*/mkosi.conf |
    sed -n 's/^KernelCommandLine=//p' | tr -s '[:space:]' '\n')
fonts=$(grep -c '^fbcon=font:' <<<"$cmdline" || true)
if [[ $fonts == 1 ]] && grep -qx 'fbcon=font:TER16x32' <<<"$cmdline"; then
    ok "the normal entries set one console font (TER16x32)"
else
    bad "the normal entries must set fbcon=font:TER16x32 exactly once (found: $(grep '^fbcon=' <<<"$cmdline" | tr '\n' ' '))"
fi
if grep -q '^earlycon' <<<"$cmdline"; then
    bad "earlycon= on the normal entries: the early console's own font makes the start text change size"
else
    ok "no early firmware console on the normal entries"
fi
if grep -qE '^Cmdline=.*earlycon=efifb' "$img/mkosi.uki-profiles/errors-only.conf"; then
    ok "the \"show start errors only\" entry keeps the early firmware console"
else
    bad "errors-only.conf lost earlycon=efifb (diagnosis of a start that stops early)"
fi
vconsole=$(find "$img" -name vconsole.conf 2>/dev/null)
packages=$(cat "$img/mkosi.conf" "$img"/mkosi.conf.d/*.conf "$img"/mkosi.profiles/*/mkosi.conf |
    grep -v '^[[:space:]]*#' | grep -ow -E 'console-setup|console-setup-linux|kbd' || true)
if [[ -z $vconsole && -z $packages ]]; then
    ok "nothing sets another console font after the kernel"
else
    bad "a later console font setter: ${vconsole} ${packages}"
fi

# The loading screen (ADR 0075): the installed profile asks for it and keeps
# the serial console's lines; the two entries for finding faults switch it
# off and show the kernel's messages again.
inst=$(sed -n 's/^KernelCommandLine=//p' "$img/mkosi.profiles/installed/mkosi.conf" | tr -s '[:space:]' '\n')
gone=
for w in quiet loglevel=1 splash systemd.show_status=1 plymouth.ignore-serial-consoles \
    vt.color=0xf0 fbcon=margin:15 vt.global_cursor_default=0; do
    grep -qx "$w" <<<"$inst" || gone+=" $w"
done
for f in safe-graphics errors-only; do
    line=$(grep '^Cmdline=' "$img/mkosi.uki-profiles/$f.conf")
    [[ $line == *plymouth.enable=0* && $line == *loglevel=* && $line == *"vt.color=7 fbcon=margin:0"* ]] || gone+=" $f.conf"
done
if [[ -z $gone ]] && grep -q '^After=plymouth-quit.service$' "$img/mkosi.profiles/installed/extra/usr/lib/systemd/system/alp-screen.service"; then
    ok "the loading screen: on in the normal entries, off in the two for finding faults, gone before the screen"
else
    bad "the loading screen's settings are not complete (ADR 0075):$gone"
fi

# It draws on the firmware's screen at once, and stays until the screen's
# programs are in memory.
sysd=$img/mkosi.profiles/installed/extra/usr/lib/systemd/system
if grep -qxE 'DeviceTimeout=0\.[0-9]*[1-9]' "$img/bootload/plymouthd.conf" &&
    grep -q '^ExecStartPre=-/usr/bin/udevadm wait .*/dev/fb0$' "$img/bootload/plymouth-start.conf" &&
    grep -q '^After=.*alp-screen-warm.service' "$sysd/plymouth-quit.service.d/alp.conf" &&
    grep -q '^Wants=.*alp-screen-warm.service' "$sysd/plymouth-quit.service.d/alp.conf" &&
    grep -q '^TimeoutStartSec=' "$sysd/alp-screen-warm.service" &&
    ! grep -rq 'alp-screen-warm' "$sysd/alp-screen.service" "$sysd/alp-screen.service.d"; then
    ok "the loading screen comes at once and stays until the screen can start quickly"
else
    bad "the loading screen comes late or goes early (ADR 0075)"
fi

# A kernel that stopped starts again by itself, except where a person looks
# for the fault (review 2026-12-25, R22).
if grep -qx 'KernelCommandLine=panic=30' "$img/mkosi.conf" &&
    grep -q '^Cmdline=.*panic=0' "$img/mkosi.uki-profiles/errors-only.conf"; then
    ok "after a kernel panic the computer starts again"
else
    bad "panic=30 is not on the kernel command line, or errors-only.conf does not stop there"
fi

if grep -qx 'FileSystemSectorSize=512' "$img/repart.d/30-live-report.conf"; then
    ok "ALP-REPORT FAT sector size is 512"
else
    bad "image/repart.d/30-live-report.conf needs FileSystemSectorSize=512 (4096 gives an invalid FAT32 that macOS refuses)"
fi

(( fail == 0 )) && echo "PASS: boot configuration"
exit "$fail"
