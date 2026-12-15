#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Boot configuration checks without a VM or an image build:
#   - no unit has a hard dependency (Requires=, BindsTo=, Requisite=) on a
#     unit that an image profile masks (a symlink to /dev/null in
#     image/mkosi.profiles/<profile>/extra/etc/systemd/system): systemd
#     never starts the dependent unit then (field report 0.2.89: the
#     installed profile masks alp-live-protect.service, so the hardware
#     report that required it never ran and ALP-REPORT stayed empty);
#   - the hardware report starts at boot in every profile.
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

(( fail == 0 )) && echo "PASS: boot configuration"
exit "$fail"
