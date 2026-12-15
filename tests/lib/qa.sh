#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Helpers shared by the Live alpha VM scenarios (T-API-01, T-IMMICH-01, T-UI-01).
# Source it: . "$(dirname "$(realpath "$0")")/../lib/qa.sh"
#
# qa_skip <why>        print "SKIP: <why>" and stop with success, so a scenario
#                      for a feature that does not exist yet does not break
#                      `just test-vm`. With ALP_QA_STRICT=1 (release gate) a
#                      skip is a failure.
# qa_image_has <regex> true if a package matching <regex> is in the image
#                      manifest next to the image (no boot needed).
# qa_free_port         print an unused TCP port on 127.0.0.1
# qa_hmp <socket> <cmd>  send one QEMU monitor command
# qa_http_probe ...    one ALP_PROBE line that does an HTTP request on the guest's loopback
# qa_phone_pw_probe [s] one ALP_PROBE line: a guest agent that waits for the phone
#                      password in live/phone/pair and writes it on the console
# qa_phone_pw [s]      in a host hook: print that phone password (fails with why)
# qa_mask_phone_pw     filter: the phone password out of VM output kept in logs

qa_skip() {
    echo "SKIP: $*"
    if [[ ${ALP_QA_STRICT:-0} == 1 ]]; then echo "FAIL: skipped under ALP_QA_STRICT=1" >&2; exit 1; fi
    exit 0
}

qa_image_has() { # image, ERE for a package name
    local manifest
    manifest="$(dirname "$(realpath "$1")")/$(basename "$1" .raw).manifest"
    if [[ ! -f $manifest ]]; then # no manifest next to the image: use the repo's package lists
        grep -rqhE "^[[:space:]]*($2)[[:space:]]*$" "$(dirname "${BASH_SOURCE[0]}")/../../image" --include='*.conf' 2>/dev/null
        return
    fi
    python3 -I -c '
import json, re, sys
names = [p["name"] for p in json.load(open(sys.argv[1]))["packages"]]
sys.exit(0 if any(re.fullmatch(sys.argv[2], n) for n in names) else 1)' "$manifest" "$2"
}

qa_free_port() {
    python3 -I -c '
import socket
s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])'
}

qa_hmp() { # socket, command
    printf '%s\n' "$2" | socat - "UNIX-CONNECT:$1" >/dev/null
}

# Guest-side HTTP request to alpd's console socket (curl --unix-socket).
# Prints "<tag>: <status line>" and the body between BEGIN/END markers on the
# serial console. Use as one ALP_PROBE line:
#   $(qa_http_probe tag GET /api/v1/live/state [Origin-value] [json-body])
qa_http_probe() { # tag, method, path, origin, body
    local tag=$1 method=$2 path=$3 origin=${4:-} body=${5:-} hdr b
    hdr="X-Alp-Test: 1"
    [[ -z $origin ]] || hdr="Origin: $origin"
    b=$(printf '%s' "$body" | base64 -w0)
    # While the answer is printed, only kernel warnings and errors go to the console (dmesg -n 4, put back
    # after): an audit line in the middle of a long JSON answer broke T-IMMICH-01 once (2026-11-15).
    # The session cookie (alp_console, set by password/setup, unlock, console/signin) is kept in
    # /run/qa-cookie for the following requests of the same boot, like a browser's cookie jar.
    printf '%s' "-/bin/bash -c 'echo ${b} | base64 -d > /run/qa-body; cut -f1 /proc/sys/kernel/printk > /run/qa-printk; dmesg -n 4; echo ${tag}-BEGIN; ck=; [ -s /run/qa-cookie ] && ck=\"Cookie: \$(cat /run/qa-cookie)\"; curl -s -i -m ${QA_HTTP_TIMEOUT:-10} --unix-socket /run/alp/api/console.sock -X ${method} -H \"${hdr}\" -H \"\$ck\" -H \"Content-Type: application/json\" --data-binary @/run/qa-body http://127.0.0.1:8411${path} | tr -d \"\\r\" | tee /run/qa-resp | head -c ${QA_HTTP_MAX:-65536}; echo; grep -i \"^set-cookie: alp_console=\" /run/qa-resp | head -1 | sed \"s/^[^:]*: *//; s/;.*//\" > /run/qa-cookie.new; [ -s /run/qa-cookie.new ] && mv /run/qa-cookie.new /run/qa-cookie; echo ${tag}-END; dmesg -n \"\$(cat /run/qa-printk)\"'"
}

# Make a sparse 24 GiB GPT disk with one big ext4 partition (stands in for the
# computer's disk) and print its partition UUID. Same layout as T-LIVE-02.
qa_make_disk() { # file
    local disk=$1 uuid=4a1d2b3c-0000-4000-8000-000000000001
    truncate -s 24G "$disk"
    sfdisk -q "$disk" <<SFDISK
label: gpt
start=2048, size=46137344, type=0FC63DAF-8483-4772-8E79-3D69D8477DE4, uuid=$uuid
SFDISK
    mkfs.ext4 -q -F -E offset=$((2048 * 512)) "$disk" $((46137344 / 2))k
    echo "$uuid"
}

# Since 0.2.89 a phone signs in to the photo service as the family account
# with its own random phone password, never the ALP-OS Password (audit 0.2.89
# H4). alpd puts it in the live/phone/pair answer only once the family
# account has it, a while after the photo service is up. The agent asks
# every 5 s (with the probe's console cookie, /run/qa-cookie) for at most
# <seconds> (default 900) and writes "PHONEPW <password>" on the console, or
# "PHONEPW-NONE" lines with the answer's photo-service block and alpd's own
# lines about the family account. The password is a throwaway of the test VM;
# qa_mask_phone_pw keeps it out of the CI log all the same.
qa_phone_pw_probe() { # [seconds]
    local agent
    # shellcheck disable=SC2016  # runs in the guest
    agent='say() { echo "$*" >/dev/console; }
end=$((SECONDS + $1)); r=
while [ "$SECONDS" -lt "$end" ]; do
    ck=; [ -s /run/qa-cookie ] && ck="Cookie: $(cat /run/qa-cookie)"
    r=$(curl -s -m 60 --unix-socket /run/alp/api/console.sock -X POST -H "Origin: http://127.0.0.1:8411" \
        -H "$ck" -H "Content-Type: application/json" -d "{}" http://127.0.0.1:8411/api/v1/live/phone/pair)
    p=$(printf %s "$r" | grep -o "\"password\":\"[^\"]*\"" | head -n 1 | cut -d "\"" -f 4)
    if [ -n "$p" ]; then say "PHONEPW $p"; exit 0; fi
    sleep 5
done
why=$(printf %s "$r" | grep -o "\"immich\":{[^}]*}" | head -n 1)
say "PHONEPW-NONE after $1 s: ${why:-$(printf %s "$r" | head -c 200)}"
journalctl -b -u alpd -o cat 2>/dev/null | grep -iE "family|phone password" | tail -n 5 | sed "s/^/PHONEPW-NONE alpd: /" >/dev/console'
    printf '%s' "-/usr/bin/systemd-run --unit=alp-phonepw /bin/bash -c 'echo $(base64 -w0 <<<"$agent") | base64 -d | bash -s ${1:-900}'"
}

qa_phone_pw() { # [seconds]: uses ALP_SERIAL_LOG (host hook of run-vm.sh)
    local i p
    for ((i = 0; i < ${1:-900}; i += 2)); do
        p=$(grep -ao 'PHONEPW [A-Za-z0-9._~+/=-]*' "$ALP_SERIAL_LOG" 2>/dev/null | tail -n 1 | cut -d' ' -f2)
        [[ -n $p ]] && { printf '%s\n' "$p"; return 0; }
        if grep -aq 'PHONEPW-NONE' "$ALP_SERIAL_LOG" 2>/dev/null; then
            sleep 2 # alpd's lines follow
            grep -a 'PHONEPW-NONE' "$ALP_SERIAL_LOG" | tr -d '\r' >&2
            return 1
        fi
        sleep 2
    done
    echo "no phone password on the console after ${1:-900} s" >&2
    return 1
}

qa_mask_phone_pw() {
    sed -E 's/PHONEPW [A-Za-z0-9._~+\/=-]+/PHONEPW <phone password>/g; s/"password":"[^"]*"/"password":"<phone password>"/g'
}
