#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Builds the start program behind the boot menu's ALP-OS icon (ADR 0090) for
# the computer's firmware. Usage: tools/build-start.sh [folder]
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
install -m 0644 target/x86_64-unknown-uefi/release/alp-start.efi "$out/alp-start.efi"
python3 -I - "$out/alp-start.efi" <<'PY'
import struct, sys
d = open(sys.argv[1], "rb").read()
at = struct.unpack_from("<I", d, 0x3C)[0]
kind = struct.unpack_from("<H", d, at + 4)[0], struct.unpack_from("<H", d, at + 24 + 68)[0]
if d[:2] != b"MZ" or d[at:at + 4] != b"PE\0\0" or kind != (0x8664, 10):
    sys.exit(f"build-start: {sys.argv[1]} is not a program for the firmware {kind}")
PY
echo "start program in $out"
