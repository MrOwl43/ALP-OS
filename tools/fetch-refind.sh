#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Puts the pinned rEFInd start file into image/refind/build/ for the boot
# menu (ADR 0065). rEFInd is not installed into the image (its package
# script would try to change this machine's own EFI partition); only its
# start file and licence are taken out of the package, after its SHA-256
# matched. ALP_BOOT_MENU=classic: no rEFInd, the text menu stays.
set -euo pipefail
VERSION=0.14.2-2.1
URL="https://archive.ubuntu.com/ubuntu/pool/universe/r/refind/refind_${VERSION}_amd64.deb"
SHA256=89591c162e65a21c3cfa80cd8e051382c4ddabe531664a81c6417c47b6698d42
out=image/refind/build
rm -rf "$out"
mkdir -p "$out"
if [ "${ALP_BOOT_MENU:-icons}" = classic ]; then
    echo "classic text menu (ALP_BOOT_MENU=classic)" >"$out/SKIP"
    exit 0
fi
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
curl -fsSL --retry 3 -o "$tmp/refind.deb" "$URL"
echo "$SHA256  $tmp/refind.deb" | sha256sum -c --quiet
dpkg-deb -x "$tmp/refind.deb" "$tmp/x"
install -m 0644 "$tmp/x/usr/share/refind/refind/refind_x64.efi" "$out/refind_x64.efi"
tools/refind-label.py "$out/refind_x64.efi"
install -m 0644 "$tmp/x/usr/share/doc/refind/copyright" "$out/COPYING"
printf '\n%s\n' "ALP-OS changed one menu text in this start file (tools/refind-label.py, 2026-12-24)." >>"$out/COPYING"
echo "rEFInd $VERSION in $out"
