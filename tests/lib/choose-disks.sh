#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Guest side, first start of an installed system whose seed says
# archive = "choose" (ADR 0032): picks where the photos are kept through
# alpd's API, as the screen does after the password:
#   install/plan {"first_start": true, ...}  -> confirm_token
#   install/start with a wrong token         -> must be refused, nothing erased
#   install/start with the plan's token      -> the installer prepares the disks
# then waits for the install job and prints the pool state that follows.
# The session cookie of password/setup is read from /run/qa-cookie
# (tests/lib/qa.sh). Prints CHOOSE-* lines on stdout.
#
# Usage (in the guest): choose-disks.sh this
#                       choose-disks.sh data <serial>...
#                       choose-disks.sh reopen <serial>...
set -u
req() { # method, path, body: prints the answer's body
    exec 3<>/dev/tcp/127.0.0.1/8411
    printf '%s /api/v1/live/%s HTTP/1.0\r\nHost: 127.0.0.1:8411\r\nOrigin: http://127.0.0.1:8411\r\nCookie: %s\r\nContent-Type: application/json\r\nContent-Length: %s\r\n\r\n%s' \
        "$1" "$2" "$(cat /run/qa-cookie 2>/dev/null)" "${#3}" "$3" >&3
    timeout 180 cat <&3 | tr -d '\r' | sed '1,/^$/d'
    exec 3<&-
}
pool() { req GET state "" | grep -o '"pool":"[a-z]*"' | head -n 1; }
kind=${1:?this, data or reopen}
shift
list=""
for s in "$@"; do
    n=$(basename "$(readlink -f "/dev/disk/by-id/virtio-$s")")
    list+="${list:+,}\"$n\""
done
case $kind in
    this) body='{"first_start":true}' erase='[]' ;;
    data) body="{\"first_start\":true,\"data\":[$list]}" erase="[$list]" ;;
    reopen) body="{\"first_start\":true,\"reopen\":[$list]}" erase='[]' ;;
    *) echo "CHOOSE-USAGE $kind"; exit 0 ;;
esac
echo "CHOOSE-POOL-BEFORE $(pool)"
plan=$(req POST install/plan "$body")
echo "CHOOSE-PLAN $(head -c 600 <<<"$plan")"
tok=$(grep -o '"confirm_token":"[0-9a-f]*"' <<<"$plan" | cut -d'"' -f4)
start() { # token
    req POST install/start "${body%\}},\"confirm_erase\":$erase,\"confirm_token\":\"$1\"}"
}
job() { req GET state "" | grep -o '"install":{"available":[a-z]*,"job":{[^}]*}'; }
wait_job() {
    local j=""
    for _ in $(seq 150); do
        j=$(job)
        grep -q '"running":false' <<<"$j" && break
        sleep 2
    done
    printf '%s' "$j"
}
# A plan the person did not see (wrong token): refused before any write.
start 0000000000000000000000000000000000000000000000000000000000000000 >/dev/null
echo "CHOOSE-STALE $(wait_job | grep -o '"result":"[^"]*"')"
echo "CHOOSE-POOL-AFTER-STALE $(pool)"
echo "CHOOSE-START $(start "$tok" | head -c 300)"
echo "CHOOSE-RESULT $(wait_job | grep -o '"result":"[^"]*"')"
echo "CHOOSE-POOL-AFTER $(pool)"
# Chosen once: asking again is refused.
echo "CHOOSE-AGAIN $(req POST install/plan "$body" | head -c 200)"
