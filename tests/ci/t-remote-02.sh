#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# T-REMOTE-02 (ADR 0033, field report 0.2.93): a large upload over a DIRECT
# path (phone to home) that misbehaves, as a mobile carrier's can. SCENARIO=big:
# every UDP packet above BLACKHOLE_LEN bytes is dropped from the start (a
# path-MTU black hole). SCENARIO=midway (default): the direct path dies 2 s
# into the upload (NAT binding lost) and the relay must take over. Dropped on
# the loopback; the relay (TCP) is not touched. The upload must finish inside
# 60 s (the app gives up on a request that makes no progress for 60 s).
# Needs root or CAP_NET_ADMIN (iptables) besides what T-REMOTE-01 needs.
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
    # Both scenarios' rules, so the next run and the runner's own DNS (over
    # the loopback) are not cut.
    iptables -D OUTPUT -o lo -p udp -m length --length "${BLACKHOLE_LEN:-1300}:65535" -j DROP 2>/dev/null || true
    iptables -D OUTPUT -o lo -p udp -m length --length 100:65535 -j DROP 2>/dev/null || true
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

# --- relay, home, phones.
"$relay_bin" --dev >relay.log 2>&1 &
pids+=($!)
wait_for 10 curl -s -o /dev/null http://127.0.0.1:3340/ || { echo "FAIL: the relay did not start" >&2; exit 1; }
head -c 32 /dev/urandom >tun/home.key
home=$("$bin/alp-tunnel-sim" id tun/home.key)
pa=$("$bin/alp-tunnel-sim" id phone-a.key)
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


# The phone dials the home's UDP port directly and also knows the relay.
env -u RELAY_ONLY "$bin/alp-tunnel-sim" proxy phone-a.key "$home" http://127.0.0.1:3340 127.0.0.1:18501 127.0.0.1:18415 >phone-a.key.out 2>phone-a.key.err &
pids+=($!)
wait_for 30 grep -q ready phone-a.key.out && ok "the phone connects over the direct path" || bad "phone: $(cat phone-a.key.err)"
get 18501 --cert tls/phone.crt --key tls/phone.key >/dev/null || true
head -c "${UPLOAD_BYTES:-20971520}" /dev/urandom >up.bin
want=$(sha256sum up.bin | cut -d' ' -f1)
bytes=$(stat -c %s up.bin)
case ${SCENARIO:-midway} in
    # Every UDP packet above a size is dropped from the start.
    big) iptables -A OUTPUT -o lo -p udp -m length --length "${BLACKHOLE_LEN:-1300}:65535" -j DROP ;;
    # The direct path dies while the upload runs (NAT binding lost, carrier
    # drops the flow): the relay path must take over.
    midway) (sleep 2; iptables -A OUTPUT -o lo -p udp -m length --length 100:65535 -j DROP) & ;;
esac
t0=$SECONDS
out=$(curl -s -m 60 --limit-rate "${RATE:-4M}" --resolve "alparchive.local:18501:127.0.0.1" --cacert tls/ca.crt \
    --cert tls/phone.crt --key tls/phone.key -H 'Content-Type: application/octet-stream' \
    --data-binary @up.bin "https://alparchive.local:18501/api/assets" || true)
[[ $out == "{\"bytes\":$bytes,\"sha256\":\"$want\"}" ]] &&
    ok "a ${bytes}-byte upload arrives whole in $((SECONDS - t0)) s (${SCENARIO:-midway})" || bad "upload (${SCENARIO:-midway}): '${out:0:120}' after $((SECONDS - t0)) s"
(( fail == 0 )) || { echo "--- alp-tunnel"; tail -20 tunnel.log; echo "--- phone"; tail -5 phone-a.key.err; echo "FAIL: T-REMOTE-02" >&2; exit 1; }
echo "PASS: T-REMOTE-02"
