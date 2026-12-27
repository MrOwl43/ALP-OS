#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# T-REMOTE-01 (ADR 0033): remote access end to end on one Linux machine, no VM.
# The image's own nginx.conf (only paths and ports moved), a relay in dev
# mode, alp-tunnel (built with the feature test-switches) and test phones
# (alp-tunnel-sim) that reach the home through the relay only. A stand-in
# for the photo service answers /api/server/ping and echoes the deviceModel
# header nginx sends on /api/echo.
#
# Checks: an approved phone with its certificate reaches the photo API; no
# certificate, or one not on the allowlist, is refused at the tunnel door;
# the door has no pairing; an unknown phone is refused by alp-tunnel; a phone
# approved while it runs gets in after the reload; a removed phone's open
# tunnel closes within 10 s; an empty list lets nobody in; the status file;
# the sign-in tag (ADR 0033 §17): a listed certificate's requests carry
# " #alp-<serial>", a sent tag is dropped, port 80 never carries one;
# a 50 MB upload through the relay arrives whole, an abandoned one ends at
# the photo service, and the resend goes through.
#
# Needs: nginx, openssl, curl, python3, iroh-relay (IROH_RELAY, default on
# PATH) and the tunnel workspace's binaries (TUNNEL_BIN, default
# tunnel/target/debug; `cargo build --features alp-tunnel/test-switches`).
# ok() never fails, so "check && ok || bad" is a plain if-else here.
# shellcheck disable=SC2015
set -euo pipefail
root=$(realpath "$(dirname "$0")/../..")
bin=${TUNNEL_BIN:-$root/tunnel/target/debug}
relay_bin=${IROH_RELAY:-iroh-relay}
w=$(mktemp -d)
pids=()
cleanup() {
    for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done
    [[ -s $w/run/nginx.pid ]] && kill "$(cat "$w/run/nginx.pid")" 2>/dev/null || true
    rm -rf "$w"
}
trap cleanup EXIT
fail=0
ok() { echo "ok:   $1"; }
bad() { echo "FAIL: $1" >&2; fail=1; }
wait_for() { # <seconds> <command...>: true once the command succeeds
    local n=$(($1 * 5)); shift
    while ((n-- > 0)); do "$@" && return 0; sleep 0.2; done
    return 1
}

mkdir -p "$w/tls" "$w/run/alp/tls" "$w/tun" "$w/www/api/server"
cd "$w"

# --- PKI: the device CA, the server certificate, two phone certificates.
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 2 -subj "/CN=test CA" \
    -addext basicConstraints=critical,CA:TRUE -addext keyUsage=critical,keyCertSign \
    -keyout tls/ca.key -out tls/ca.crt 2>/dev/null
cert() { # <name> <serial hex> <extfile line>
    openssl req -new -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -subj "/CN=$1" \
        -keyout "tls/$1.key" -out "tls/$1.csr" 2>/dev/null
    printf '%s\n' "$3" >"tls/$1.ext"
    openssl x509 -req -in "tls/$1.csr" -CA tls/ca.crt -CAkey tls/ca.key -set_serial "0x$2" -days 2 \
        -extfile "tls/$1.ext" -out "tls/$1.crt" 2>/dev/null
}
cert server 1001 "subjectAltName=DNS:alparchive.local
extendedKeyUsage=serverAuth"
cert phone 1A2B3C4D "extendedKeyUsage=clientAuth"
cert stranger 5E6F7A8B "extendedKeyUsage=clientAuth"
echo '1A2B3C4D 1;' >run/alp/devices-map.conf
# shellcheck disable=SC2016  # nginx's variable, written literally
echo 'set $alp_strict 0;' >run/alp/pairing-mode.conf
echo '{"v": 1}' >run/alp/tls/identity.json

# --- nginx: the image's file, paths and ports moved here.
sed -e '/^user /d' -e '/listen \[::\]/d' \
    -e "s#/var/lib/alp-index/alp/tls#$w/tls#g" -e "s#/run/#$w/run/#g" \
    -e 's#listen 443 ssl;#listen 127.0.0.1:18443 ssl;#' -e 's#listen 80;#listen 127.0.0.1:18080;#' \
    -e 's#listen 127.0.0.1:8412;#listen 127.0.0.1:18412;#' \
    -e 's#listen 127.0.0.1:8414 ssl;#listen 127.0.0.1:18414 ssl;#' \
    -e 's#access_log syslog:[^;]*;#access_log off;#' \
    -e "s#/etc/nginx/alp-phone-#$w/alp-phone-#" \
    "$root/image/extra/etc/nginx/nginx.conf" >nginx.conf
sed "s#/run/#$w/run/#g" "$root/image/extra/etc/nginx/alp-phone-login.conf" >alp-phone-login.conf
sed "s#/run/#$w/run/#g" "$root/image/extra/etc/nginx/alp-phone-sent.conf" >alp-phone-sent.conf
sed "s#/run/#$w/run/#g" "$root/image/extra/etc/nginx/alp-phone-starting.conf" >alp-phone-starting.conf
grep -q 'listen 127.0.0.1:18414 ssl;' nginx.conf || { echo "FAIL: the tunnel door is not in nginx.conf" >&2; exit 1; }
nginx -t -p "$w" -c "$w/nginx.conf" -g "error_log $w/nginx.err warn;" 2>"$w/nginx-t.log" ||
    { cat "$w/nginx-t.log" >&2; echo "FAIL: nginx -t" >&2; exit 1; }
nginx -p "$w" -c "$w/nginx.conf" -g "error_log $w/nginx.err warn;"
ok "nginx runs the image's configuration (tunnel door on 18414)"

# --- the photo service's stand-in (Immich's port, as nginx expects).
cat >standin.py <<'PY'
import hashlib
import http.server

class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path == "/api/server/ping":
            body = b'{"res":"pong"}'
        elif self.path == "/api/echo":
            body = ("[%s]" % self.headers.get("deviceModel", "")).encode()
        else:
            self.send_error(404)
            return
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        # An upload as the phone app makes it (POST /api/assets with a body
        # of known length): read it all, answer with its length and SHA-256.
        # A body that ends early (the phone gave up) is logged to aborted.log.
        if self.path != "/api/assets":
            self.send_error(404)
            return
        left = int(self.headers.get("Content-Length", "0"))
        total, h = 0, hashlib.sha256()
        try:
            while left > 0:
                b = self.rfile.read(min(left, 1 << 20))
                if not b:
                    break
                left -= len(b)
                total += len(b)
                h.update(b)
        except OSError:
            pass
        if left > 0:
            with open("aborted.log", "a") as f:
                f.write("%d\n" % total)
            return
        body = ('{"bytes":%d,"sha256":"%s"}' % (total, h.hexdigest())).encode()
        self.send_response(201)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    protocol_version = "HTTP/1.1"


http.server.ThreadingHTTPServer(("127.0.0.1", 2283), H).serve_forever()
PY
python3 -I standin.py >"$w/www.log" 2>&1 &
pids+=($!)

# The account's password and lasting keys (audit R2): no phone changes them,
# at home (443), away (the door, 8414), over port 80 or in the gallery (8412).
mtls=(--cacert tls/ca.crt --cert tls/phone.crt --key tls/phone.key)
status() { # <method> <door> <path as sent>
    local u="https://alparchive.local:$2" o=("${mtls[@]}" --resolve "alparchive.local:$2:127.0.0.1")
    case $2 in 18080 | 18412) u="http://127.0.0.1:$2" o=() ;; esac
    curl -s -m 15 --path-as-is -o /dev/null -w '%{http_code}' "${o[@]}" -X "$1" "$u$3" || true
}
open='' shut=''
for door in 18443 18414 18080 18412; do
    for r in "POST /api/auth/change-password" "POST /api/auth/Change-Password/" "POST /api//auth/change%2Dpassword" \
        "POST /api/api-keys" "PUT /api/api-keys/0a1b" "POST /API/API-KEYS/" "POST /api/x/../api-keys" \
        "PUT /api/users/me" "PUT /api/users/me/" "PUT /api/Users//Me" "PUT /api/users/%6De" "PATCH /api/users/me"; do
        out=$(status "${r% *}" $door "${r#* }")
        [[ $out == 403 ]] || open+=" [$door $r: $out]"
    done
done
[[ -z $open ]] && ok "no door lets the password or the keys be changed" || bad "not refused:$open"
for door in 18443 18414 18080; do
    for r in "GET /api/users/me" "PUT /api/users/me/preferences" "POST /api/users/profile-image"; do
        out=$(status "${r% *}" $door "${r#* }")
        [[ $out == 403 || $out == 000 ]] && shut+=" [$door $r: $out]"
    done
done
[[ -z $shut ]] && ok "the app's own account calls still pass" || bad "refused:$shut"

# --- relay, home, phones.
"$relay_bin" --dev >relay.log 2>&1 &
pids+=($!)
wait_for 10 curl -s -o /dev/null http://127.0.0.1:3340/ || { echo "FAIL: the relay did not start" >&2; exit 1; }
head -c 32 /dev/urandom >tun/home.key
home=$("$bin/alp-tunnel-sim" id tun/home.key)
pa=$("$bin/alp-tunnel-sim" id phone-a.key)
pb=$("$bin/alp-tunnel-sim" id phone-b.key)
printf '# approved\n%s\n' "$pa" >tun/allow
ALP_TUNNEL_DIR=$w/tun ALP_TUNNEL_RELAY=http://127.0.0.1:3340 ALP_TUNNEL_TEST_PLAIN_RELAY=1 \
    ALP_TUNNEL_TARGET=127.0.0.1:18414 ALP_TUNNEL_PORT=18415 ALP_TUNNEL_STATUS=$w/status.json \
    "$bin/alp-tunnel" >tunnel.log 2>&1 &
tunnel_pid=$!
pids+=("$tunnel_pid")
wait_for 20 grep -q '"online"' status.json 2>/dev/null && ok "alp-tunnel is online at the relay" || bad "alp-tunnel not online: $(cat status.json 2>/dev/null)"

phone() { # <key> <local port>: a phone away from home (relay only)
    RELAY_ONLY=1 "$bin/alp-tunnel-sim" proxy "$1" "$home" http://127.0.0.1:3340 "127.0.0.1:$2" >"$1.out" 2>"$1.err" &
    pids+=($!)
}
get() { # <local port> [curl options...]: the photo API through that phone
    local p=$1; shift
    curl -s -m 15 --resolve "alparchive.local:$p:127.0.0.1" --cacert tls/ca.crt "$@" \
        "https://alparchive.local:$p/api/server/ping"
}
code() { local p=$1; shift; get "$p" -o /dev/null -w '%{http_code}' "$@" || true; }

phone phone-a.key 18501
wait_for 15 grep -q ready phone-a.key.out && ok "an approved phone connects through the relay only" || bad "phone A: $(cat phone-a.key.err)"
[[ $(get 18501 --cert tls/phone.crt --key tls/phone.key) == '{"res":"pong"}' ]] &&
    ok "with its certificate it reaches the photo API" || bad "phone A with certificate: $(code 18501 --cert tls/phone.crt --key tls/phone.key)"
out=$(code 18501)
[[ $out == 400 || $out == 000 ]] && ok "without a certificate the tunnel door refuses ($out)" || bad "no certificate got $out"
out=$(code 18501 --cert tls/stranger.crt --key tls/stranger.key)
[[ $out == 403 ]] && ok "a certificate not on the allowlist gets 403" || bad "stranger certificate got $out"
out=$(curl -s -m 10 -o /dev/null -w '%{http_code}' --resolve "alparchive.local:18501:127.0.0.1" --cacert tls/ca.crt \
    --cert tls/phone.crt --key tls/phone.key -X POST -d '{}' "https://alparchive.local:18501/alp/pair/v1/request" || true)
[[ $out == 404 || $out == 403 ]] && ok "no pairing through the tunnel door ($out)" || bad "pairing route through the door: $out"

# The sign-in tag (ADR 0033 §17): nginx, not the phone, names the pairing.
echo_model() { # <url> [curl options...]: the deviceModel the photo service gets
    local u=$1; shift
    curl -s -m 15 --cacert tls/ca.crt "$@" "$u/api/echo" || true
}
door=https://alparchive.local:18501
out=$(echo_model $door --resolve alparchive.local:18501:127.0.0.1 --cert tls/phone.crt --key tls/phone.key -H 'deviceModel: Pixel 8')
[[ $out == '[Pixel 8 #alp-1A2B3C4D]' ]] && ok "a listed phone's sign-in carries its serial" || bad "tag through the door: $out"
out=$(echo_model $door --resolve alparchive.local:18501:127.0.0.1 --cert tls/phone.crt --key tls/phone.key -H 'devicemodel: Pixel 8 #alp-5E6F7A8B')
# No model left: HTTP drops the leading space; the tag alone still names it.
[[ $out == '[#alp-1A2B3C4D]' || $out == '[ #alp-1A2B3C4D]' ]] && ok "a tag the phone sends is replaced by its own" || bad "sent tag through the door: $out"
out=$(echo_model https://alparchive.local:18443 --resolve alparchive.local:18443:127.0.0.1 --cert tls/phone.crt --key tls/phone.key -H 'deviceModel: Pixel 8')
[[ $out == '[Pixel 8 #alp-1A2B3C4D]' ]] && ok "the same at home (443)" || bad "tag on 443: $out"
out=$(echo_model https://alparchive.local:18443 --resolve alparchive.local:18443:127.0.0.1 -H 'deviceModel: Pixel 8 #alp-1A2B3C4D')
[[ $out == '[]' ]] && ok "no certificate: a sent tag is dropped (443)" || bad "443 without certificate: $out"
out=$(curl -s -m 15 -H 'Host: alparchive.local' -H 'deviceModel: x #alp-1A2B3C4D' http://127.0.0.1:18080/api/echo || true)
[[ $out == '[]' ]] && ok "port 80 never carries a tag" || bad "port 80: $out"

phone phone-b.key 18502
wait_for 15 grep -q 'closed by the home' phone-b.key.err && grep -q 'not approved' phone-b.key.err &&
    ok "an unknown phone is refused by alp-tunnel" || bad "phone B not refused: $(cat phone-b.key.err)"

# Large uploads away from home (field report 0.2.93: photos and videos failed
# remotely). A 50 MB body goes through the relay only, the tunnel and the
# tunnel door to the photo service, as the app's upload does (Content-Length,
# client certificate), while small requests keep working at the same time.
head -c 52428800 /dev/urandom >big.bin
want=$(sha256sum big.bin | cut -d' ' -f1)
upload() { # <local port> <file> [curl options...]: POST /api/assets through that phone
    local p=$1 f=$2; shift 2
    curl -s -m 120 --resolve "alparchive.local:$p:127.0.0.1" --cacert tls/ca.crt \
        --cert tls/phone.crt --key tls/phone.key -H 'Content-Type: application/octet-stream' \
        --data-binary "@$f" "$@" "https://alparchive.local:$p/api/assets"
}
t0=$SECONDS
upload 18501 big.bin >big.out &
up_pid=$!
small_ok=0
for _ in 1 2 3 4 5; do
    [[ $(get 18501 --cert tls/phone.crt --key tls/phone.key) == '{"res":"pong"}' ]] && small_ok=$((small_ok + 1))
done
wait "$up_pid" || true
[[ $(cat big.out) == "{\"bytes\":52428800,\"sha256\":\"$want\"}" ]] &&
    ok "a 50 MB upload arrives whole through the relay in $((SECONDS - t0)) s" || bad "50 MB upload: $(head -c 200 big.out)"
(( small_ok == 5 )) && ok "small requests keep working during the upload" || bad "small requests during the upload: $small_ok of 5"

# An upload the app gave up on (its 60 s timeout, then a resend): the home
# must see the abandoned body end, and the resend must go through.
rm -f aborted.log
upload 18501 big.bin --limit-rate 2M -m 3 >/dev/null || true
wait_for 10 test -s aborted.log && ok "an abandoned upload ends at the photo service within 10 s" ||
    bad "the abandoned upload is still open after 10 s"
[[ $(upload 18501 big.bin) == "{\"bytes\":52428800,\"sha256\":\"$want\"}" ]] &&
    ok "the resend after an abandoned upload arrives whole" || bad "resend after an abandoned upload failed"
rm -f big.bin

# Approved while running: the reload lets it in (review should-fix 2).
printf '# approved\n%s\n%s\n' "$pa" "$pb" >tun/allow
kill -HUP "$tunnel_pid"
sleep 1
phone phone-b.key 18503
wait_for 15 grep -q ready phone-b.key.out && [[ $(get 18503 --cert tls/phone.crt --key tls/phone.key) == '{"res":"pong"}' ]] &&
    ok "a phone approved while the tunnel runs gets in after the reload" || bad "phone B after approval: $(tail -2 phone-b.key.err)"
grep -q '"phones": 2' status.json || sleep 6
grep -q '"phones": 2' status.json && ok "the status counts 2 phones" || bad "status: $(cat status.json)"

# Removed while connected: its tunnel closes within 10 s.
printf '# approved\n%s\n' "$pb" >tun/allow
t0=$SECONDS
kill -HUP "$tunnel_pid"
wait_for 10 grep -q 'closed by the home: closed by peer: removed' phone-a.key.err &&
    ok "a removed phone's open tunnel closed after $((SECONDS - t0)) s" || bad "phone A still connected after 10 s"
[[ $(code 18503 --cert tls/phone.crt --key tls/phone.key) == 200 ]] && ok "the other phone keeps working" || bad "phone B lost"

# An empty list lets nobody in.
: >tun/allow
kill -HUP "$tunnel_pid"
wait_for 10 grep -q 'removed' phone-b.key.err && ok "an empty list closes every tunnel" || bad "phone B still connected with an empty list"
phone phone-a.key 18504
wait_for 15 grep -q 'not approved' phone-a.key.err && ok "and lets nobody in" || bad "a phone got in with an empty list"

# "Check Relay" (alpd runs `alp-tunnel --check-relay`): the real relay passes;
# a web server that is no relay, and a port nobody listens on, do not.
check() { ALP_TUNNEL_RELAY=$1 ALP_TUNNEL_TEST_PLAIN_RELAY=1 timeout 30 "$bin/alp-tunnel" --check-relay >check.out 2>&1; }
check http://127.0.0.1:3340 && ok "Check Relay accepts the relay" || bad "Check Relay refused the relay: $(cat check.out)"
check http://127.0.0.1:2283 && bad "Check Relay accepted a web server that is no relay" || ok "Check Relay refuses a web server that is no relay"
check http://127.0.0.1:1 && bad "Check Relay accepted a closed port" || ok "Check Relay refuses a closed port"

(( fail == 0 )) || { echo "--- alp-tunnel"; cat tunnel.log; echo "--- nginx"; cat nginx.err 2>/dev/null; echo "FAIL: T-REMOTE-01" >&2; exit 1; }
echo "PASS: T-REMOTE-01"
