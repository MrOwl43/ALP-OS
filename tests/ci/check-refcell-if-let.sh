#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Check for RefCell borrows held through the block in if/while/match statements.
# This can cause panics when a nested borrow_mut() is taken while a borrow() is still alive.
# Usage: tests/ci/check-refcell-if-let.sh
set -euo pipefail
repo=$(cd "$(dirname "$0")/../.." && pwd)
cd "$repo"

allowlist_file="tests/ci/refcell-if-let.allow"
declare -A allowed
while IFS= read -r line; do
    [[ -z "$line" || "${line:0:1}" == "#" ]] && continue
    allowed["$line"]=1
done < "$allowlist_file"

any_failure=0

while IFS= read -r hit; do
    if [[ -z "${allowed[$hit]+_}" ]]; then
        any_failure=1
        path=${hit%%:*}
        line_text=${hit#*:}
        echo "FAIL: ${path}: borrow held through the block: ${line_text}" >&2
        echo "  take the value out first: let v = x.borrow().clone(); if let Some(f) = v { ... }" >&2
    fi
done < <(grep -HE '\b(if let|while let|match)\b[^{]*\.borrow(_mut)?\(\)' crates/alp-screen/src/*.rs || true)

if [[ $any_failure -ne 0 ]]; then
    exit 1
fi

echo "ok: refcell if-let"