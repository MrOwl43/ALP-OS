#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# T-PAUSE-01: with the file /run/alp/uploads-paused the web server refuses new
# photos and nothing else, at once and without a reload; and while the photo
# service starts, every way in says so. The image's own nginx.conf, with paths
# and ports moved and a stand-in for the photo service.
# Needs: nginx, openssl, curl, python3.
set -euo pipefail
root=$(realpath "$(dirname "$(realpath "$0")")/../..")
etc=$root/image/extra/etc/nginx
w=$(mktemp -d)
photos=
# shellcheck disable=SC2329  # runs from the trap
cleanup() {
    if [[ -s $w/run/nginx.pid ]]; then kill "$(cat "$w/run/nginx.pid")" 2>/dev/null || true; fi
    [[ -z $photos ]] || kill "$photos" 2>/dev/null || true
    rm -rf "$w"
}
trap cleanup EXIT
mkdir -p "$w/tls" "$w/run/alp/tls"
chmod 0755 "$w" "$w/run" "$w/run/alp"
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 2 -subj "/CN=test" \
    -keyout "$w/tls/server.key" -out "$w/tls/server.crt" 2>/dev/null
cp "$w/tls/server.crt" "$w/tls/ca.crt"
# shellcheck disable=SC2016  # nginx's variable, written literally
echo 'set $alp_strict 0;' >"$w/run/alp/pairing-mode.conf"
sed -e '/^user /d' -e '/listen \[::\]/d' \
    -e "s#/var/lib/alp-index/alp/tls#$w/tls#g" -e "s#/run/#$w/run/#g" \
    -e 's#listen 443 ssl;#listen 127.0.0.1:19443 ssl;#' -e 's#listen 80;#listen 127.0.0.1:19080;#' \
    -e 's#listen 127.0.0.1:8412;#listen 127.0.0.1:19412;#' \
    -e 's#listen 127.0.0.1:8414 ssl;#listen 127.0.0.1:19414 ssl;#' \
    -e 's#127.0.0.1:2283#127.0.0.1:19283#' -e 's#access_log syslog:[^;]*;#access_log off;#' \
    -e "s#/etc/nginx/alp-phone-#$w/alp-phone-#" "$etc/nginx.conf" >"$w/nginx.conf"
for f in login sent starting; do
    sed "s#/run/#$w/run/#g" "$etc/alp-phone-$f.conf" >"$w/alp-phone-$f.conf"
done
nginx -p "$w" -c "$w/nginx.conf" -g "error_log $w/err warn;" 2>"$w/start" || { cat "$w/start" >&2; exit 1; }

# <what> <wanted: "status Retry-After"> <curl arguments>
want() {
    local what=$1 wanted=$2 got; shift 2
    got=$(curl -sk -m 5 -o /dev/null -w '%{http_code} %header{retry-after}' "$@")
    [[ $got == "$wanted" ]] || { echo "FAIL: $what: \"$got\", not \"$wanted\"" >&2; exit 1; }
    echo "ok: $what"
}
doors=(https://127.0.0.1:19443 http://127.0.0.1:19080)
for d in "${doors[@]}"; do
    want "$d: the photo service starts" "503 30" "$d/api/server/ping"
    want "$d: a photo meanwhile" "503 30" -X POST -d x "$d/api/assets"
done
# The tunnel door asks for a paired phone's certificate, which is not here:
# that it has the same answer is read from the file.
[[ $(grep -c 'error_page 502 = @alp_starting;' "$w/nginx.conf") == 8 && $(grep -c 'alp-phone-starting.conf;' "$w/nginx.conf") == 3 ]] ||
    { echo "FAIL: a door without the answer that the photo service starts" >&2; exit 1; }

python3 -I - 19283 <<'PY' &
import http.server, sys
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.rfile.read(int(self.headers.get("Content-Length") or 0))
        self.send_response(200)
        self.send_header("Content-Length", "0")
        self.end_headers()
    do_POST = do_PUT = do_GET
    def log_message(self, *a): pass
http.server.ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), H).serve_forever()
PY
photos=$!
for _ in $(seq 50); do curl -s -o /dev/null http://127.0.0.1:19283/ && break; sleep 0.1; done
for state in open paused open; do
    code=200
    if [[ $state == paused ]]; then : >"$w/run/alp/uploads-paused"; code=503; else rm -f "$w/run/alp/uploads-paused"; fi
    for d in "${doors[@]}"; do
        want "$d, $state: a new photo" "$code " -X POST -d x "$d/api/assets"
        want "$d, $state: a changed photo" "$code " -X PUT -d x "$d/api/assets/1/original"
        want "$d, $state: looking and downloading" "200 " "$d/api/assets/1/original"
        want "$d, $state: a search" "200 " -X POST -d x "$d/api/search/metadata"
    done
done
echo "T-PAUSE-01 passed"
