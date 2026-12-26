#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# T-LIVE-03: encrypting an archive in place is switched off (ADR 0018, owner
# 2026-12-12). An unprotected stick (ADR 0016 level 1) with a plain archive
# and a test photo refuses archive/encrypt, and nothing changed: the index is
# not LUKS, the archive is still the plain folder, the photo reads back.
#
# Usage: tests/vm/t-live-03.sh <disk-image>
set -euo pipefail
here=$(dirname "$(realpath "$0")")
# shellcheck disable=SC1091
. "$here/../lib/qa.sh"
image=${1:?usage: t-live-03.sh <disk-image>}
[[ -f $image ]] || { echo "FAIL: image not found: $image" >&2; exit 2; }
work=$(mktemp -d -p "$(dirname "$(realpath "$image")")" t-live-03.XXXXXX)
trap 'rm -rf "$work"' EXIT
disk="$work/external.raw"
part=$(qa_make_disk "$disk")
pw=alpha-test-password-1
args="-drive if=none,id=ext,format=raw,file=$disk -device qemu-xhci -device usb-storage,drive=ext"
export ALP_OVERLAY="$work/stick.qcow2"

# Runs in the guest as root; ok:/FAIL: lines between ENC-BEGIN/END.
read -r -d '' guest <<GUEST || true
set -u
A=http://127.0.0.1:8411/api/v1/live
c() { curl --unix-socket /run/alp/api/console.sock -s -m 60 -b /run/enc-jar -c /run/enc-jar -H 'Origin: http://127.0.0.1:8411' -H 'Content-Type: application/json' "\$@"; }
ok() { echo "ok:   \$1"; }
bad() { echo "FAIL: \$1"; }
echo ENC-BEGIN
c -X POST \$A/password/setup -d '{"password":"","protection":"none"}' >/dev/null
c -X POST \$A/archive/create -d '{"partuuid":"$part"}' >/dev/null
# The archive is made (its id file is on the disk) and mounted.
for i in \$(seq 90); do [ -f /run/alp/host/ALPArchive/plain-id.txt ] && mountpoint -q /var/lib/alp-pool/files && break; sleep 5; done
echo encrypt-me > /var/lib/alp-pool/files/test.txt; sync
r=\$(c -X POST \$A/archive/encrypt -d '{"password":"$pw"}')
echo "\$r" | grep -q 'encrypt.off' && ok "encrypting in place is refused" || bad "not refused: \$r"
idx=\$(lsblk -nrpo NAME,PARTTYPE | awk 'toupper(\$2)=="A3E1C6B2-5B7E-4F0A-9C1D-6B2F0E8A4D11"{print \$1}' | head -1)
[ -b "\$idx" ] && ! cryptsetup isLuks "\$idx" && ok "the index was not changed" || bad "the index is LUKS or missing (\$idx)"
[ -d /run/alp/host/ALPArchive/files ] && [ ! -e /run/alp/host/ALPArchive/data ] && [ ! -e /run/alp/host/ALPArchive/data.partial ] && ok "the archive is still the plain folder" || bad "the archive folder changed: \$(ls /run/alp/host/ALPArchive | tr '\n' ' ')"
[ "\$(cat /var/lib/alp-pool/files/test.txt 2>/dev/null)" = encrypt-me ] && ok "the photo reads back" || bad "the photo is missing"
echo ENC-END
GUEST

b64=$(base64 -w0 <<<"$guest")
probe="-/bin/bash -c 'echo $b64 | base64 -d | bash'"
status=0
out=$(ALP_RAM=${ALP_IMMICH_RAM:-4G} ALP_PROBE="$probe" ALP_PROBE_DELAY=15 ALP_QEMU_ARGS="$args" \
    "$here/run-vm.sh" "$image" 900 2>&1) || status=$?
res=$(sed -n '/ENC-BEGIN/,/ENC-END/p' <<<"$out" | tr -d '\r' | grep -E '^(ok|FAIL):' || true)
echo "$res"
if (( status != 0 )) || [[ -z $res ]]; then tail -n 40 <<<"$out"; echo "FAIL: T-LIVE-03" >&2; exit 1; fi

! grep -q '^FAIL:' <<<"$res" || { echo "FAIL: T-LIVE-03" >&2; exit 1; }
echo "PASS: T-LIVE-03"
