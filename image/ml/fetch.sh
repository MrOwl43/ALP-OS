#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Download the smart search models pinned in models.lock into <out-dir>.
# Every file is checked against its size and SHA-256; a file already present
# and correct is not downloaded again; a wrong file is never kept. Nothing
# on the box ever downloads a model: the files go into the image (ADR 0056,
# like ADR 0015 and 0052).
#
# Usage: image/ml/fetch.sh <out-dir> [small|medium|all]   (default: small)
set -euo pipefail
here=$(dirname "$(realpath "$0")")
out=${1:?usage: fetch.sh <out-dir> [small|medium|all]}
want=${2:-small}
case $want in small|medium|all) ;; *) echo "unknown tier $want" >&2; exit 2;; esac

ok() { # <file> <size> <sha256>
    [[ -f $1 ]] && [[ $(stat -c %s "$1") == "$2" ]] && [[ $(sha256sum "$1" | cut -d' ' -f1) == "$3" ]]
}

grep -v '^\s*#' "$here/models.lock" | while read -r tier file size sha url; do
    [[ -n $tier ]] || continue
    [[ $want == all || $want == "$tier" ]] || continue
    case $file in /*|*..*) echo "FAIL: bad path $file in models.lock" >&2; exit 1;; esac
    mkdir -p "$out/$(dirname "$file")"
    if ok "$out/$file" "$size" "$sha"; then echo "ok: $file (cached)"; continue; fi
    # A name of its own for each run: two builds may fill one folder at once.
    part=$(mktemp "$out/$file.XXXXXX.part")
    if ! curl -fsSL --retry 6 --retry-delay 20 --retry-all-errors -o "$part" "$url"; then
        rm -f "$part"
        exit 1
    fi
    if ! ok "$part" "$size" "$sha"; then
        echo "FAIL: $file does not match models.lock (size or SHA-256)" >&2
        rm -f "$part"
        exit 1
    fi
    chmod 0644 "$part"
    mv "$part" "$out/$file"
    echo "ok: $file"
done
