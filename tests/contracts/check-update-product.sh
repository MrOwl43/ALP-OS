#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Contract check for ADR 0067: the installed version and Live never share an
# update address or an update file name, and the release job publishes under
# the name of the product it builds. (What a stick does with the other
# product's files: T-UPD-02.)
# Usage: tests/contracts/check-update-product.sh
set -euo pipefail
cd "$(dirname "$0")/../.."
fail=0
bad() { echo "FAIL: $*" >&2; fail=1; }

image_id() { sed -n 's/^ImageId=//p' "$1"; }
installed=$(image_id image/mkosi.conf)
live=$(image_id image/mkosi.profiles/live/mkosi.conf)
[[ -n $installed && -n $live && $installed != "$live" ]] || bad "the two products have no ImageId of their own: '$installed', '$live'"
[[ -z $(image_id image/mkosi.profiles/installed/mkosi.conf) ]] || bad "the installed profile sets an ImageId of its own"

for f in image/extra/usr/lib/sysupdate.d/*.transfer; do
    src=$(sed -n '/^\[Source\]/,/^\[Target\]/p' "$f")
    grep -q '^Path=https://.*/updates-%M/$' <<<"$src" || bad "$f: the address is not the product's own (updates-%M)"
    grep -q '^MatchPattern=%M_@v' <<<"$src" || bad "$f: the file name does not start with the product (%M)"
done

ci=.github/workflows/ci.yml
grep -qF "ALP_PROFILE: \${{ inputs.release_product }}" "$ci" || bad "$ci: the release job does not name the product it builds"
grep -qF "IMAGE_ID: \${{ inputs.release_product == 'live' && '$live' || '$installed' }}" "$ci" || bad "$ci: the publish job's IMAGE_ID is not the image's"
if grep -E 'gh release (view|create|upload) updates' "$ci" >&2; then bad "$ci: publishes to the old shared address"; fi

(( fail == 0 )) || exit 1
echo "ok: update product contract"
