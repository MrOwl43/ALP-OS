#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Builds the two start programs for the computer's firmware: the one before the
# boot menu (ADR 0108) and the one behind its ALP-OS icon (ADR 0090). Usage: tools/build-start.sh [folder]
# (default image/refind/build, where the image build looks for it).
set -euo pipefail
out=${1:-$(dirname "$0")/../image/refind/build}
mkdir -p "$out"
out=$(realpath "$out")
cd "$(dirname "$(realpath "$0")")/.."
# /Brepro, /DEBUG:NONE: no time and no debug number in the file, so that two builds are the same.
# wcslen: the compiler would put in a call to a C function that firmware
# programs do not have (the build stops then).
export CARGO_PROFILE_RELEASE_STRIP=symbols
export RUSTFLAGS="--remap-path-prefix=$PWD=/alp-os --remap-path-prefix=$HOME/.cargo=/cargo -Clink-arg=/Brepro -Clink-arg=/DEBUG:NONE -Cllvm-args=--disable-loop-idiom-wcslen"
tests/lib/locks.sh cargo cargo build --release --locked --target x86_64-unknown-uefi -p alp-start
install -m 0644 target/x86_64-unknown-uefi/release/alp-{menu,start}.efi "$out/"
python3 -I - "$out/alp-menu.efi" "$out/alp-start.efi" <<'PY'
import struct, sys
for name in sys.argv[1:]:
    d = open(name, "rb").read()
    at = struct.unpack_from("<I", d, 0x3C)[0]
    kind = struct.unpack_from("<H", d, at + 4)[0], struct.unpack_from("<H", d, at + 24 + 68)[0]
    if d[:2] != b"MZ" or d[at:at + 4] != b"PE\0\0" or kind != (0x8664, 10):
        sys.exit(f"build-start: {name} is not a program for the firmware {kind}")
PY
echo "start programs in $out"
