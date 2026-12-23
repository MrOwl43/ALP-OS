#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Contract check for ADR 0067: the installed version and Live never share an
# update address, an update file name or a release name, and the release job
# publishes exactly where a device of that product asks. The publish job's own
# steps are taken out of ci.yml and run here for both products, with stand-ins
# for gh and gpg (no network, no key). What a stick does with the other
# product's files: T-UPD-02.
# Usage: tests/contracts/check-update-product.sh
set -euo pipefail
cd "$(dirname "$0")/../.."
repo=$PWD
ci=$repo/.github/workflows/ci.yml
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fail=0
bad() { echo "FAIL: $*" >&2; fail=1; }

# --- The image: each product's name, release name and address.
image_id() { sed -n 's/^ImageId=//p' "$1"; }
[[ -z $(image_id image/mkosi.profiles/installed/mkosi.conf) ]] || bad "the installed profile sets an ImageId of its own"
declare -A id release
id[installed]=$(image_id image/mkosi.conf)
id[live]=$(image_id image/mkosi.profiles/live/mkosi.conf)
[[ -n ${id[installed]} && -n ${id[live]} && ${id[installed]} != "${id[live]}" ]] || bad "the two products have no ImageId of their own: '${id[installed]}', '${id[live]}'"
for p in installed live; do
    release[$p]=$(cat "image/mkosi.profiles/$p/extra/usr/lib/alp/release") || bad "$p has no release name"
    [[ $(tools/update-version.sh "${release[$p]##* }") == "$(ALP_PROFILE=$p tools/update-version.sh)" ]] || bad "tools/update-version.sh does not read the release name of $p"
done
[[ ${release[installed]% *} != "${release[live]% *}" ]] || bad "both products have the release name '${release[live]% *}'"
[[ ! -e image/extra/usr/lib/alp/release ]] || bad "image/extra has a release name for both products"
for f in image/extra/usr/lib/sysupdate.d/*.transfer; do
    src=$(sed -n '/^\[Source\]/,/^\[Target\]/p' "$f")
    grep -q '^Path=https://.*/updates-%M/$' <<<"$src" || bad "$f: the address is not the product's own (updates-%M)"
    grep -q '^MatchPattern=%M_@v' <<<"$src" || bad "$f: the file name does not start with the product (%M)"
done

# --- The release job, read from ci.yml.
job() { awk -v j="  $1:" '$0 == j {on = 1; next} on && /^  [a-z]/ {exit} on' "$ci"; }
# The run block of a step, as GitHub hands it to bash.
step() { job "$1" | awk -v n="      - name: $2" '$0 == n {on = 1; next} on && run && NF && !/^          / {exit} on && /^      - / {exit} run {print substr($0, 11)} on && /^        run: \|$/ {run = 1}'; }
# A job variable's value for a product: "${{ inputs.release_product == 'live' && 'A' || 'B' }}rest".
job_env() { # job, variable, product
    local v
    v=$(job "$1" | sed -n "s/^      $2: //p")
    # shellcheck disable=SC2016  # ${{ }} is GitHub's, not the shell's
    if [[ $3 == live ]]; then v=$(sed -E "s/\\$\{\{ inputs\.release_product == 'live' && '([^']*)' \|\| '[^']*' \}\}/\1/" <<<"$v")
    else v=$(sed -E "s/\\$\{\{ inputs\.release_product == 'live' && '[^']*' \|\| '([^']*)' \}\}/\1/" <<<"$v"); fi
    # shellcheck disable=SC2016
    echo "${v/'${{ inputs.release_version }}'/9.9.9}"
}
# shellcheck disable=SC2016
[[ $(job release-image | sed -n 's/^      ALP_PROFILE: //p') == '${{ inputs.release_product }}' ]] || bad "ci.yml: the release job does not build the product it is told"

mkdir "$work/bin"
cat > "$work/bin/gh" <<'STUB'
#!/usr/bin/env bash
echo "$*" >> "$GH_LOG"
[[ "$1 $2" == "release view" ]] || exit 0
[[ $* != *--json* ]] || echo "$GH_ASSETS"
[[ -n $GH_ASSETS ]]
STUB
cat > "$work/bin/gpg" <<'STUB'
#!/usr/bin/env bash
while (($#)); do [[ $1 != -o ]] || echo signature > "$2"; shift; done
STUB
printf '#!/bin/sh\nexit 0\n' > "$work/bin/gpgconf"
cp "$work/bin/gpgconf" "$work/bin/gpgv"
chmod +x "$work/bin/"*

# Run a step of the publish job for a product; its gh calls are in $log.
log=$work/gh.log
publish() { # step name, product, names already in the release (or nothing)
    rm -rf "$work/run" "$log"; mkdir -p "$work/run/image/keys" "$work/tmp"; rm -rf "$work/tmp/gnupg"
    cp -r "$work/handover" "$work/run/handover"
    echo key > "$work/run/image/keys/update-signing.asc"
    : > "$log"
    step release-publish "$1" > "$work/step.sh"
    [[ -s $work/step.sh ]] || { bad "ci.yml: the publish job has no step '$1'"; return 1; }
    (cd "$work/run" && env PATH="$work/bin:$PATH" GH_LOG="$log" GH_ASSETS="${3:-}" RUNNER_TEMP="$work/tmp" UPDATE_SIGNING_KEY=test \
        GITHUB_SHA=0123456789abcdef GITHUB_REF_NAME=main VERSION=9.9.9 TITLE="$(job_env release-publish TITLE "$2")" \
        IMAGE_NAME="$(job_env release-publish IMAGE_NAME "$2")" IMAGE_ID="$(job_env release-publish IMAGE_ID "$2")" \
        bash -e "$work/step.sh") > "$work/out" 2>&1
}
handover() { # products whose update files the build handed over
    local p
    rm -rf "$work/handover"; mkdir "$work/handover"
    (cd "$work/handover" && for p in "$@"; do for f in 1.root.raw.xz 2.verity.raw.xz; do echo "$p" > "${id[$p]}_9.9.90_$f"; done; echo "$p" > "${id[$p]}_9.9.90.efi"; done
        sha256sum ./*_* | sed 's|\./||' > SHA256SUMS)
}

for p in installed live; do
    other=installed; [[ $p == live ]] || other=live
    for j in release-image release-publish; do
        [[ $(job_env "$j" TITLE "$p") == "${release[$p]% *}" ]] || bad "ci.yml: $j calls $p '$(job_env "$j" TITLE "$p")', the image '${release[$p]% *}'"
    done
    handover "$p"
    # The stick image: the title says the product; never over another one's.
    publish 'Publish (pre-release)' "$p" || bad "$p: the stick image is not published: $(cat "$work/out")"
    grep -q -- "--title ${release[$p]% *} 9.9.9 " "$log" || bad "$p: the release's title is not '${release[$p]% *} 9.9.9'"
    if publish 'Publish (pre-release)' "$p" "something-else.img.xz"; then bad "$p: a release without this product's image is taken as published"; fi
    grep -q 'other product.*cut off' "$work/out" || bad "$p: the refusal does not name both reasons: $(cat "$work/out")"
    # The update files: published at the address the product's devices ask.
    asked=updates-${id[$p]}
    publish 'Update files (signed)' "$p" || bad "$p: its own update files are not published: $(cat "$work/out")"
    grep -q "^release upload $asked .*SHA256SUMS.gpg" "$log" || bad "$p: the signed list is not published at $asked"
    if grep -vE "^release (view|create|upload) $asked( |\$)" "$log" >&2; then bad "$p: publishes somewhere else than $asked"; fi
    # Files of the other product, alone or beside its own: refused, nothing published.
    for given in "$other" "$p $other"; do
        # shellcheck disable=SC2086  # one or two products
        handover $given
        if publish 'Update files (signed)' "$p" || [[ -s $log ]]; then bad "$p: update files of '$given' are not refused"; fi
    done
done

(( fail == 0 )) || exit 1
echo "ok: update product contract"
