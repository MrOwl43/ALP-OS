#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Download the face models pinned in models.lock into <out-dir>. Every file is
# checked against its size and SHA-256; a file already present and correct is
# not downloaded again; a wrong file is never kept. Nothing on the box ever
# downloads a model: the files go into the image (ADR 0052, like ADR 0015).
#
# Usage: image/faces/fetch.sh <out-dir>
set -euo pipefail
here=$(dirname "$(realpath "$0")")
out=${1:?usage: fetch.sh <out-dir>}
mkdir -p "$out"

ok() { # <file> <size> <sha256>
    [[ -f $1 ]] && [[ $(stat -c %s "$1") == "$2" ]] && [[ $(sha256sum "$1" | cut -d' ' -f1) == "$3" ]]
}

grep -v '^\s*#' "$here/models.lock" | while read -r file size sha url; do
    [[ -n $file ]] || continue
    if ok "$out/$file" "$size" "$sha"; then echo "ok: $file (cached)"; continue; fi
    curl -fsSL --retry 6 --retry-delay 20 --retry-all-errors -o "$out/$file.part" "$url"
    if ! ok "$out/$file.part" "$size" "$sha"; then
        echo "FAIL: $file does not match models.lock (size or SHA-256)" >&2
        rm -f "$out/$file.part"
        exit 1
    fi
    mv "$out/$file.part" "$out/$file"
    echo "ok: $file"
done
