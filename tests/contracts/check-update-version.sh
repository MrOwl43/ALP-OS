#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Contract check for tools/update-version.sh: it must keep the release-name
# rule of update::sortable (crates/alp-live/src/update.rs, same cases).
# Usage: tests/contracts/check-update-version.sh
set -euo pipefail
repo=$(cd "$(dirname "$0")/../.." && pwd)
script=${UPDATE_VERSION:-$repo/tools/update-version.sh}
failures=()

# Prints the version for a release name; exit status is the script's.
version() { "$script" "$1" 2>/dev/null; }

for pair in 0.2.7=0.2.70 0.2.61=0.2.61 0.3=0.3.00 0.2.0=0.2.00; do
    name=${pair%=*} want=${pair#*=}
    got=$(version "$name") || got="(refused)"
    [[ $got == "$want" ]] || failures+=("FAIL: $name gave '$got', expected '$want'")
done

for name in 0.2.100 0.2.10 0.2.05 0.2.x 0.2.7.1; do
    if got=$(version "$name"); then
        failures+=("FAIL: $name should be refused, gave '$got'")
    fi
done

# Releases in the order they were made must sort strictly ascending.
prev=""
for name in 0.2.5 0.2.51 0.2.6 0.2.61 0.2.7 0.2.71 0.2.8 0.3; do
    got=$(version "$name") || { failures+=("FAIL: $name refused in the order check"); continue; }
    if [[ -n $prev ]] && [[ $prev == "$got" || $(printf '%s\n' "$prev" "$got" | sort -V | head -n1) != "$prev" ]]; then
        failures+=("FAIL: $got ($name) does not sort after $prev")
    fi
    prev=$got
done

if ((${#failures[@]})); then
    printf '%s\n' "${failures[@]}" >&2
    exit 1
fi
echo "ok: update-version contract"
