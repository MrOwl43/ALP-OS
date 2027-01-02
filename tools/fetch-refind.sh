#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Puts the pinned rEFInd start file into image/refind/build/ for the boot
# menu (ADR 0065): the author's own release, not the distribution package.
# The Ubuntu and Debian build of 0.14.2 ignores "showtools" (field report
# 0.3.4: "About rEFInd" and three empty pictures); tools/refind-label.py
# checks for that. Only the start file and the licence are taken.
# ALP_BOOT_MENU=classic: no rEFInd, the text menu stays.
set -euo pipefail
VERSION=0.14.2
URL="https://downloads.sourceforge.net/project/refind/${VERSION}/refind-bin-${VERSION}.zip"
SHA256=410c7828c4fec2f2179bd956073522415831d27c00416381b8f71153c190a311
out=image/refind/build
rm -rf "$out"
mkdir -p "$out"
if [ "${ALP_BOOT_MENU:-icons}" = classic ]; then
    echo "classic text menu (ALP_BOOT_MENU=classic)" >"$out/SKIP"
    exit 0
fi
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
curl -fsSL --proto '=https' --proto-redir '=https' --retry 5 --retry-all-errors --connect-timeout 30 -o "$tmp/refind.zip" "$URL"
echo "$SHA256  $tmp/refind.zip" | sha256sum -c --quiet
python3 -I - "$tmp/refind.zip" "$tmp" "refind-bin-$VERSION" <<'PY'
import sys, zipfile
z, to, top = sys.argv[1:]
with zipfile.ZipFile(z) as f:
    for name, new in (("refind/refind_x64.efi", "refind_x64.efi"), ("COPYING.txt", "COPYING"), ("CREDITS.txt", "CREDITS")):
        with open(f"{to}/{new}", "wb") as o:
            o.write(f.read(f"{top}/{name}"))
PY
install -m 0644 "$tmp/refind_x64.efi" "$out/refind_x64.efi"
tools/refind-label.py "$out/refind_x64.efi"
{
    cat "$tmp/CREDITS" "$tmp/COPYING"
    printf '\n%s\n%s\n%s\n' "ALP-OS changed three texts and three places in the code of this start file (2027-01-02): tools/refind-label.py" "in https://github.com/MrOwl43/ALP-OS." \
        "Its source: https://downloads.sourceforge.net/project/refind/${VERSION}/refind-src-${VERSION}.tar.gz"
} >"$out/COPYING"
echo "rEFInd $VERSION in $out"
