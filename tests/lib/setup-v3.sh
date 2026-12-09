#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Guest side, setup v3 (ADR 0034) on the installer stick: every choice is
# made first, then alpd's API is driven as the screen's loading page does:
#   install/plan {"system", "data"}        -> confirm_token and erase list
#   install/start with a wrong token       -> refused, nothing erased
#   install/start with the plan's token    -> the system and photos disks
#   install/prepare {protection, password} -> the archive, still from the stick
#   install/words + install/words/commit   -> the 15 words (encrypting only)
#   install/finish                         -> closed; setup.place "installed"
# Prints SETUP3-* lines on stdout; never the password or the words.
#
# Usage (in the guest): setup-v3.sh <password|console|none> <password> <system-serial> [data-serial...]
set -u
req() { # method, path, body: prints the answer's body
    exec 3<>/dev/tcp/127.0.0.1/8411
    printf '%s /api/v1/live/%s HTTP/1.0\r\nHost: 127.0.0.1:8411\r\nOrigin: http://127.0.0.1:8411\r\nContent-Type: application/json\r\nContent-Length: %s\r\n\r\n%s' \
        "$1" "$2" "${#3}" "$3" >&3
    timeout 600 cat <&3 | tr -d '\r' | sed '1,/^$/d'
    exec 3<&-
}
name() { basename "$(readlink -f "/dev/disk/by-id/virtio-$1")"; }
level=${1:?protection} pw=${2-} sys=$(name "${3:?system serial}")
shift 3
data=""
for s in "$@"; do data+="${data:+,}\"$(name "$s")\""; done
body="{\"system\":\"$sys\",\"data\":[$data]}"
state() { req GET state ""; }
place() { state | grep -o '"place":"[a-z]*"' | head -n 1; }
echo "SETUP3-PLACE-BEFORE $(place)"
plan=$(req POST install/plan "$body")
echo "SETUP3-PLAN $(head -c 600 <<<"$plan")"
tok=$(grep -o '"confirm_token":"[0-9a-f]*"' <<<"$plan" | cut -d'"' -f4)
erase=$(grep -o '"name":"[a-z0-9]*"' <<<"$plan" | cut -d'"' -f4 | sed 's/.*/"&"/' | paste -sd, -)
start() { req POST install/start "${body%\}},\"confirm_erase\":[$erase],\"confirm_token\":\"$1\"}"; }
# serde_json sorts keys: install{available, job{...}, target{encrypted, error, message, state}}.
job() { state | grep -o '"install":{"available":[a-z]*,"job":{[^}]*}' | head -n 1; }
wait_job() {
    local j=""
    for _ in $(seq 300); do
        j=$(job)
        grep -q '"running":false' <<<"$j" && break
        sleep 2
    done
    printf '%s' "$j"
}
if [[ -n ${SETUP3_DROP:-} ]]; then
    # T-INST-05: the disk SETUP3_DROP goes away after the plan (as if
    # unplugged; the guest removes its PCI device). The plan's token must be
    # refused and nothing erased; then the plan is made again without it.
    gone=$(name "$SETUP3_DROP")
    echo 1 >"$(dirname "$(readlink -f "/sys/block/$gone/device")")/remove"
    sleep 3
    echo "SETUP3-DROPPED $gone $([ -e "/sys/block/$gone" ] && echo still-there || echo gone)"
    echo "SETUP3-DROP-ANSWER $(start "$tok" | head -c 300)"
    sleep 2
    for _ in $(seq 150); do
        state | grep -o '"install":{"available":[a-z]*,"job":{[^}]*}' | grep -q '"running":false' && break
        sleep 2
    done
    echo "SETUP3-DROP-START $(state | grep -o '"install":{"available":[a-z]*,"job":{[^}]*}' | grep -o '"result":"[^"]*"')"
    echo "SETUP3-SYS-AFTER-DROP $(blkid -p "/dev/$sys" >/dev/null 2>&1 && echo written || echo blank)"
    data=""
    for s in "$@"; do [[ $s == "$SETUP3_DROP" ]] || data+="${data:+,}\"$(name "$s")\""; done
    body="{\"system\":\"$sys\",\"data\":[$data]}"
    plan=$(req POST install/plan "$body")
    echo "SETUP3-PLAN-AGAIN $(head -c 600 <<<"$plan")"
    tok=$(grep -o '"confirm_token":"[0-9a-f]*"' <<<"$plan" | cut -d'"' -f4)
    erase=$(grep -o '"name":"[a-z0-9]*"' <<<"$plan" | cut -d'"' -f4 | sed 's/.*/"&"/' | paste -sd, -)
    echo "SETUP3-PLAN-AGAIN-TOKEN $([[ -n $tok ]] && echo yes || echo no) erase=$erase"
fi
start 0000000000000000000000000000000000000000000000000000000000000000 >/dev/null
echo "SETUP3-STALE $(wait_job | grep -o '"result":"[^"]*"')"
echo "SETUP3-START $(start "$tok" | head -c 200 | grep -o '"running":[a-z]*')"
echo "SETUP3-INSTALLED $(wait_job | grep -o '"result":"[^"]*"')"
echo "SETUP3-PLACE-INSTALLED $(place)"
target() { state | grep -o '"target":{.*' | grep -o '"state":"[a-z]*"' | head -n 1 | cut -d'"' -f4; }
if [[ $level == none ]]; then
    p='{"protection":"none"}'
else
    p="{\"protection\":\"$level\",\"password\":\"$pw\"}"
fi
if [[ -n ${SETUP3_KILL:-} ]]; then
    # T-INST-06: the helper is killed while it makes the pool (as a power
    # cut or an out-of-memory kill would); preparing again resumes.
    req POST install/prepare "$p" >/dev/null
    seen=no
    for _ in $(seq 600); do
        msg=$(state | grep -o '"target":{.*' | grep -o '"message":"[^"]*"' | head -n 1)
        if [[ $msg == *"$SETUP3_KILL"* ]]; then seen=yes; break; fi
        [[ $(target) == running ]] || break
        sleep 0.5
    done
    pkill -KILL -f 'alpctl live target prepare' && killed=yes || killed=no
    echo "SETUP3-KILLED seen=$seen killed=$killed"
    t=""
    for _ in $(seq 60); do
        t=$(target)
        [[ $t == running ]] || break
        sleep 1
    done
    echo "SETUP3-AFTER-KILL $t mappers=$(ls /dev/mapper | grep -c '^alp-')"
    echo "SETUP3-AFTER-KILL-PROCS $(pgrep -a 'cryptsetup|cryptenroll|mkfs|btrfs|alpctl' | tr '\n' ';')"
fi
echo "SETUP3-PREPARE $(req POST install/prepare "$p" | grep -o '"target":{.*' | grep -o '"state":"[a-z]*"' | head -n 1)"
t=""
for _ in $(seq 300); do
    t=$(target)
    [[ $t == running ]] || break
    sleep 2
done
echo "SETUP3-TARGET $t"
[[ $t == failed ]] && echo "SETUP3-ERROR $(state | grep -o '"target":{.*' | head -c 400)"
if [[ $t == words ]]; then
    w=$(req POST install/words '{}')
    echo "SETUP3-WORDS-COUNT $(grep -o '"words":\[[^]]*\]' <<<"$w" | tr ',' '\n' | grep -c '[a-z]')"
    # One wrong try, then the right words.
    check=$(grep -o '"check":\[[0-9,]*\]' <<<"$w" | grep -o '[0-9]\+' | paste -sd' ' -)
    list=$(grep -o '"words":\[[^]]*\]' <<<"$w" | sed 's/^"words":\[//; s/\]$//' | tr -d '"' | tr ',' ' ')
    read -r -a all <<<"$list"
    # For the test's later checks (recovery/check on the installed system);
    # encoded, so a plain-text search of the output still finds a leak.
    echo "SETUP3-WORDS-B64 $(printf '%s' "$list" | base64 -w0)"
    right="" wrong=""
    for n in $check; do
        right+="${right:+,}\"$n\":\"${all[$((n - 1))]}\""
        wrong+="${wrong:+,}\"$n\":\"zzz\""
    done
    echo "SETUP3-COMMIT-WRONG $(req POST install/words/commit "{\"words\":{$wrong}}" | grep -o '"key":"[^"]*"')"
    echo "SETUP3-COMMIT $(req POST install/words/commit "{\"words\":{$right}}" | head -c 100)"
    echo "SETUP3-TARGET-AFTER-WORDS $(target)"
fi
echo "SETUP3-FINISH $(req POST install/finish '{}' | head -c 100)"
echo "SETUP3-PLACE-AFTER $(place)"
echo "SETUP3-MAPPERS $(ls /dev/mapper | grep -c '^alp-')"
# The password and the words never reach the journal: not the password,
# not the phrase, and no line with three or more of the words.
journalctl -b -o cat --no-pager >/run/setup3-journal.txt 2>/dev/null
leak=no
[[ ${#pw} -ge 8 ]] && grep -qF -- "$pw" /run/setup3-journal.txt && leak=password
if [[ -n ${list:-} ]]; then
    grep -qF -- "$list" /run/setup3-journal.txt && leak=words
    awk -v w="$list" 'BEGIN { n = split(w, a, " "); for (i = 1; i <= n; i++) s[a[i]] = 1 }
        { delete seen; c = 0; m = split(tolower($0), t, /[^a-z]+/)
          for (i = 1; i <= m; i++) if ((t[i] in s) && !(t[i] in seen)) { seen[t[i]] = 1; c++ }
          if (c >= 3) f = 1 }
        END { exit !f }' /run/setup3-journal.txt && leak=words
fi
echo "SETUP3-JOURNAL-SECRETS $leak"
echo "SETUP3-STICK-LOCK $(state | grep -o '"lock":{[^}]*' | grep -o '"state":"[a-z]*"' | head -n 1)"
