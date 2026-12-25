#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# T-UPDFILES-01: tools/update-files.sh makes update files of the "installed"
# image only (ADR 0026), on small stand-in images, and the release job builds
# that image. The frozen Live image offered as an update would replace the
# system on every stick.
set -euo pipefail
cd "$(dirname "$(realpath "$0")")/../.."
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
export MTOOLS_SKIP_CHECK=1
bad() { echo "FAIL: $1" >&2; exit 1; }

image() { # command line
    local img="$tmp/a.raw"
    rm -rf "$img" "$tmp/out"
    truncate -s 44M "$img"
    sfdisk -q "$img" <<'EOF'
label: gpt
start=2048, size=69632, type=C12A7328-F81F-11D2-BA4B-00A0C93EC93B
start=71680, size=2048, type=4F68BCE3-E8CD-4DB1-96E7-FBCAF984B709
start=73728, size=2048, type=2C7357ED-EBD2-46D9-AEC1-23D437EC2BF5
EOF
    mformat -i "$img@@1048576" -T 69632 -F ::
    mmd -i "$img@@1048576" ::/EFI ::/EFI/Linux
    printf 'MZ console=tty0 %s' "$1" >"$tmp/uki"
    mcopy -i "$img@@1048576" "$tmp/uki" ::/EFI/Linux/alp.efi
}
word=$(grep -h '^KernelCommandLine=alp\.image=' image/mkosi.profiles/*/mkosi.conf)
[[ $word == KernelCommandLine=alp.image=installed ]] || bad "one profile, and only that, says alp.image=installed (found: $word)"

image "alp.image=installed roothash=abc"
tools/update-files.sh "$tmp/a.raw" 9.9.9 "$tmp/out" >/dev/null || bad "the installed image was refused"
(cd "$tmp/out" && sha256sum --check --strict --quiet SHA256SUMS) || bad "SHA256SUMS does not fit"
[[ $(find "$tmp/out" -name 'alp-os_9.9.9*' | wc -l) == 3 ]] || bad "expected three update files"
image "roothash=abc"
if tools/update-files.sh "$tmp/a.raw" 9.9.9 "$tmp/out" >/dev/null 2>&1; then bad "the Live image became an update"; fi
[[ -z $(ls -A "$tmp/out") ]] || bad "files were left behind"
echo "  ok: update files of the installed image only"

python3 -I - .github/workflows/ci.yml <<'PY' || bad "the release job does not build the installed image"
import re, sys
job = re.search(r"\n  release-image:\n(.*?)(?=\n  [a-z-]+:\n)", open(sys.argv[1]).read(), re.S)[1]
build = job.split("- run: just build-image\n", 1)[1].split("      - ", 1)[0]
sys.exit(not re.search(r"^          ALP_PROFILE: installed$", build, re.M))
PY
echo "  ok: the release job builds the installed image"
echo "PASS: T-UPDFILES-01"
