#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Where the image loader (image/extra/usr/lib/alp/alp-immich-load) lets podman
# stage an image: in memory when there is plenty, else next to the store, and
# there too after a failed pull. Runs on the host with a stand-in for podman.
# shellcheck disable=SC2015
set -euo pipefail
src=$(realpath "$(dirname "$0")/../../image/extra/usr/lib/alp/alp-immich-load")
w=$(mktemp -d)
trap 'rm -rf "$w"' EXIT
mkdir -p "$w/bin" "$w/images/one" "$w/ram"
echo "one example/one:1 i a sha256:abc" >"$w/images/list"
echo blob >"$w/images/one/blob"
sed -e "s|/usr/lib/alp/immich-images|$w/images|; s|/run/alp/immich/load-status|$w/status|" \
    -e "s|/var/lib/alp-store/tmp|$w/store|; s|/proc/meminfo|$w/meminfo|; s|sleep 3|sleep 0.1|" "$src" >"$w/load"
cat >"$w/bin/podman" <<'P'
#!/bin/sh
case $1 in
pull) echo "$TMPDIR" >>"$W/staged"; [ ! -e "$W/fail" ] || { rm "$W/fail"; exit 1; }; echo abc ;;
image) exit 1 ;;
esac
P
chmod +x "$w/bin/podman"
fail=0
staged() { # <what> <MemAvailable kB> <folder>...
    local what=$1 got
    echo "MemAvailable:   $2 kB" >"$w/meminfo"; shift 2
    rm -f "$w/staged"
    W=$w XDG_RUNTIME_DIR=$w/ram PATH=$w/bin:$PATH sh "$w/load" >/dev/null 2>&1 || true
    got=$(cat "$w/staged" 2>/dev/null || true)
    [[ $got == "$(printf '%s\n' "$@")" ]] && echo "ok:   $what" || { echo "FAIL: $what: staged in ${got:-nothing}" >&2; fail=1; }
}
staged "plenty of memory: staged in memory" 12000000 "$w/ram"
staged "little memory: staged next to the store" 3000000 "$w/store"
touch "$w/fail"
staged "the try after a failed pull is staged next to the store" 12000000 "$w/ram" "$w/store"
exit "$fail"
