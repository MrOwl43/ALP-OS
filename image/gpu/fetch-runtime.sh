#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Puts ONNX Runtime for graphics cards (runtime.lock, ADR 0060) into
# <out-dir>: libonnxruntime.so.1.27.0 and its licence texts. The download is
# checked against its size and SHA-256 and kept in <cache-dir>; a wrong one
# keeps the name *.part and is written over the next time.
#
# Usage: image/gpu/fetch-runtime.sh <cache-dir> <out-dir>
set -euo pipefail
here=$(dirname "$(realpath "$0")")
cache=${1:?usage: fetch-runtime.sh <cache-dir> <out-dir>}
out=${2:?usage: fetch-runtime.sh <cache-dir> <out-dir>}
mkdir -p "$cache" "$out"
read -r file size sha url < <(grep -v '^#' "$here/runtime.lock")

ok() { [[ -f $1 && $(stat -c %s "$1") == "$size" && $(sha256sum "$1" | cut -d' ' -f1) == "$sha" ]]; }

if ! ok "$cache/$file"; then
    curl -fsSL --retry 6 --retry-delay 20 --retry-all-errors -o "$cache/$file.part" "$url"
    ok "$cache/$file.part" || { echo "FAIL: $file does not match runtime.lock (size or SHA-256)" >&2; exit 1; }
    mv "$cache/$file.part" "$cache/$file"
fi
python3 -I - "$cache/$file" "$out" <<'PY'
import sys, zipfile
from pathlib import Path

wheel, out = zipfile.ZipFile(sys.argv[1]), Path(sys.argv[2])
for name in ("capi/libonnxruntime.so.1.27.0", "LICENSE", "ThirdPartyNotices.txt"):
    (out / Path(name).name).write_bytes(wheel.read("onnxruntime/" + name))
PY
echo "ok: ONNX Runtime for graphics cards in $out"
