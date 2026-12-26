#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# T-GALLERY-01: the gallery as the console shows it, with nothing standing in
# for the parts that failed in the field (0.3.4: "Failed to search smart"):
#   - the real photo service, database and cache (image/immich/images.lock) in
#     a rootless pod with the image's own network setting (immich.pod);
#   - the real model server under its own unit with its real models, started
#     with what alpd writes (image/ml/alp-ml.service, models.lock);
#   - the image's nginx.conf in front, and the family key's own rights.
# Only alpd is a stand-in: it hands nginx the key.
#
# Checks, for the small and the medium model: photos get their numbers, "car"
# finds the cars, "View similar photos" finds more of the same. Then every
# button of the gallery's pages (t-gallery-01.mjs).
#
# For a throwaway machine only (GitHub's runner): it installs units and an
# nginx configuration. Needs podman, passt, nginx, jq, playwright
# (NODE_PATH), alp-ml in target/release, ONNX Runtime 1.21 (ALP_ORT).
set -euo pipefail
[[ ${GITHUB_ACTIONS:-} == true ]] || { echo "SKIP: only on a throwaway CI machine"; exit 0; }
cd "$(dirname "$(realpath "$0")")/../.."
w=$(mktemp -d)
chmod 755 "$w"
say() { echo "== $(date -u +%T) $*"; }
counts() {
    curl -s -m 10 "${au[@]}" "$A/jobs" | jq -c 'to_entries[] | select([.value.jobCounts[]] | add > 0) | [.key, .value.jobCounts]'
    podman exec immich-postgres psql -U postgres -d immich -Atc 'select (select count(*) from smart_search), (select count(*) from asset)'
}
bad() {
    echo "FAIL: $1" >&2
    sudo systemctl status --no-pager -n 40 alp-ml.service >&2 || true
    podman logs immich-server 2>&1 | grep -vE 'RouterExplorer|RoutesResolver|geodata' | tail -60 >&2 || true
    counts >&2 || true
    exit 1
}

say "models"
image/ml/fetch.sh out/ml-models all
sudo mkdir -p /usr/lib/alp /run/alp
sudo cp -r out/ml-models /usr/lib/alp/ml
sudo chmod -R a+rX /usr/lib/alp
sudo install -m 0755 target/release/alp-ml /usr/bin/alp-ml
sudo install -m 0644 "${ALP_ORT:?}" /usr/lib/x86_64-linux-gnu/libonnxruntime.so.1.21
sudo ldconfig
sudo install -m 0644 image/ml/alp-ml.sysusers.conf /usr/lib/sysusers.d/alp-ml.conf
sudo systemd-sysusers alp-ml.conf
sudo install -m 0644 image/ml/alp-ml.service /etc/systemd/system/alp-ml.service
sudo systemctl daemon-reload
# The firewall's two lines for the model server, with this machine's user in
# the place of the photo service's.
{
    echo 'table inet alp_ml_test { chain output { type filter hook output priority filter; policy accept;'
    grep 'dport 3003' image/extra/etc/nftables.conf | sed "s/\$IMMICH_UID/$(id -u)/"
    printf '%s\n' '}' '}'
} >"$w/nft"
[[ $(grep -c 3003 "$w/nft") == 2 ]] || bad "the firewall's lines for 3003 are not there"
sudo nft -f "$w/nft"

server() { # <Immich model name>
    printf 'ALP_ML_RATING=8\nALP_ML_MODEL=%s\n' "$1" | sudo tee /run/alp/ml.env >/dev/null
    sudo systemctl restart alp-ml.service
    for _ in $(seq 30); do
        if [[ $(sudo curl -s -m 2 http://127.0.0.1:3003/ping) == pong ]]; then return 0; fi
        sleep 1
    done
    bad "the model server does not answer with $1"
}
SMALL=ViT-B-16-SigLIP2__webli
MEDIUM=ViT-L-16-SigLIP2-256__webli
say "model server"
server "$SMALL"
if curl -s -m 2 http://127.0.0.1:3003/ping >/dev/null && sudo -u nobody curl -s -m 2 http://127.0.0.1:3003/ping >/dev/null; then
    bad "another user reaches the model server"
fi

say "how much a search finds"
sed '/^#/d;/^document/d;/^night/d' tools/ml/topics.txt >"$w/topics"
printf '%s\n' "people people - Quality_images_of_people Portrait_photographs" "night night - Night_photography Fireworks Night" \
    "document document - Receipts Invoices Handwritten_documents" "boat boat - Quality_images_of_boats Quality_images_of_ships Boats" \
    "airplane airplane - Quality_images_of_aircraft Airplanes" "wedding wedding - Weddings Brides" "baby baby - Babies Infants" "guitar guitar - Guitars Acoustic_guitars" >>"$w/topics"
python3 tools/ml/fetch-public-photos.py out/cut-photos --per-topic 10 --topics "$w/topics"
sudo python3 tools/ml/search-cut.py out/cut-photos "$SMALL" || bad "the small model finds too little"
server "$MEDIUM"
sudo python3 tools/ml/search-cut.py out/cut-photos "$MEDIUM" || bad "the medium model finds too little"
server "$SMALL"

say "photos"
printf '%s\n' "dog dog - Quality_images_of_dogs" "car car - Quality_images_of_automobiles" \
    "beach beach - Quality_images_of_beaches" "flower flowers - Quality_images_of_flowers" \
    "food food - Quality_images_of_food Pizza" "people people - Quality_images_of_people Portrait_photographs" \
    "night night - Night_photography Fireworks Night" "document document - Receipts Invoices Handwritten_documents" >"$w/topics"
python3 tools/ml/fetch-public-photos.py out/gallery-photos --per-topic 4 --topics "$w/topics"

say "photo service"
net=$(sed -n 's/^Network=//p' image/extra/etc/containers/systemd/users/50000/immich.pod)
[[ $net == *3003* ]] || bad "the pod has no way to the model server"
lock() { grep -v '^#' image/immich/images.lock | awk -v n="$1" '$1 == n {print $2 "@" $4}'; }
mkdir -p "$w"/{data,pg,vk}
settings() { target/release/alp-ml immich-config --model "$1" <image/extra/usr/share/alp/immich/immich.json >"$w/immich.json"; }
settings "$SMALL"
podman pod create --name immich --network "$net" -p 127.0.0.1:2283:2283 --shm-size 128m >/dev/null
podman run -d --pod immich --name immich-postgres -e POSTGRES_USER=postgres -e POSTGRES_PASSWORD=test -e POSTGRES_DB=immich \
    -e POSTGRES_INITDB_ARGS=--data-checksums -v "$w/pg:/var/lib/postgresql/data" "$(lock immich-postgres)" >/dev/null
podman run -d --pod immich --name immich-valkey -v "$w/vk:/data" "$(lock immich-valkey)" >/dev/null
for _ in $(seq 60); do podman exec immich-postgres pg_isready -h 127.0.0.1 -d immich -U postgres >/dev/null 2>&1 && break; sleep 1; done
cut_at=$(sed -n 's/^Environment=NODE_OPTIONS=--import=//p' image/extra/etc/containers/systemd/users/50000/immich-server.container)
grep -q "^Volume=.*alp-search-cut.mjs:$cut_at:ro$" image/extra/etc/containers/systemd/users/50000/immich-server.container || bad "the search's end is not there"
podman run -d --pod immich --name immich-server --restart on-failure -e DB_HOSTNAME=127.0.0.1 -e DB_USERNAME=postgres -e DB_PASSWORD=test \
    -e DB_DATABASE_NAME=immich -e REDIS_HOSTNAME=127.0.0.1 -e IMMICH_CONFIG_FILE=/config/immich.json -e NO_COLOR=true \
    -e IMMICH_TRUSTED_PROXIES=127.0.0.1 -v "$w/immich.json:/config/immich.json:ro" \
    -v "$PWD/image/extra/usr/share/alp/immich/alp-search-cut.mjs:$cut_at:ro" -e "NODE_OPTIONS=--import=$cut_at" -v "$w/data:/data" "$(lock immich-server)" >/dev/null
A=http://127.0.0.1:2283/api
ready() {
    for _ in $(seq 180); do
        if [[ $(curl -s -m 3 $A/server/ping | jq -r .res 2>/dev/null) == pong ]]; then return 0; fi
        sleep 1
    done
    bad "the photo service does not answer"
}
ready
[[ $(podman exec immich-server curl -s -m 5 http://127.0.0.1:3003/ping) == pong ]] ||
    bad "the photo service's pod does not reach the model server"
echo "ok: the photo service reaches the model server"
if podman logs immich-server 2>&1 | grep alp-search-cut; then bad "the search's end does not fit this photo service"; fi

j() { curl -s -m 120 -H 'Content-Type: application/json' "$@"; }
j -d '{"email":"a@test.local","password":"test-only-1","name":"a"}' $A/auth/admin-sign-up >/dev/null
T=$(j -d '{"email":"a@test.local","password":"test-only-1"}' $A/auth/login | jq -r .accessToken)
au=(-H "Authorization: Bearer $T")
rights=$(python3 -I - <<'PY'
import json, re
s = open("crates/alp-live/src/immich.rs").read()
print(json.dumps(re.findall(r'"([\w.]+)"', re.search(r"FAMILY_PERMISSIONS: &\[&str\] = &\[(.*?)\];", s, re.S)[1])))
PY
)
K=$(j "${au[@]}" -d "{\"name\":\"family\",\"permissions\":$rights}" $A/api-keys | jq -r .secret)
[[ ${#K} -gt 20 ]] || bad "no key with the family's rights"
# The live line's own key (immich.rs, live_line_key).
L=$(j "${au[@]}" -d '{"name":"line","permissions":["all"]}' $A/api-keys | jq -r .secret)
[[ ${#L} -gt 20 ]] || bad "no key for the live line"
fam=(-H "x-api-key: $K")
n=0
for f in out/gallery-photos/*/*.jpg; do
    name=$(basename "$(dirname "$f")")-$(basename "$f")
    when=$(printf '2026-%02d-10T10:00:00.000Z' $((n % 12 + 1)))
    code=$(curl -s -m 120 -o "$w/up" -w '%{http_code}' "${fam[@]}" -F deviceAssetId="$name" -F deviceId=test -F filename="$name" \
        -F fileCreatedAt="$when" -F fileModifiedAt="$when" -F "assetData=@$f;filename=$name" $A/assets)
    [[ $code == 20[01] ]] || bad "upload of $name: $code $(cat "$w/up")"
    n=$((n + 1))
done
echo "ok: $n photos"

idle() {
    for _ in $(seq 400); do
        busy=$(curl -s -m 10 "${au[@]}" $A/jobs | jq '[.[].jobCounts | .active + .waiting + .delayed + .paused] | add')
        if [[ $busy == 0 ]]; then sleep 2; return 0; fi
        sleep 2
    done
    bad "the photo service does not finish"
}
search() { # <what> <topic>  the first three must be of the topic
    local got
    got=$(j "${fam[@]}" -w '\n%{http_code}' -d "$1" $A/search/smart)
    [[ ${got##*$'\n'} == 200 ]] || bad "search $1: $got"
    got=$(jq -r '.assets.items[].originalFileName' <<<"${got%$'\n'*}" | head -3)
    [[ $(grep -c "^$2-" <<<"$got") -ge 3 ]] || bad "search $1 found: $(tr '\n' ' ' <<<"$got")"
    echo "ok: $1 -> $(tr '\n' ' ' <<<"$got")"
}
# A search ends where photos no longer fit (ADR 0084): the photo service alone
# returns all of them, whatever is typed.
ends() { # <search> <at most>
    local got
    got=$(j "${fam[@]}" -d "{\"query\":\"$1\",\"size\":100}" $A/search/smart | jq -r '.assets | "\(.items | length) \(.nextPage)"')
    [[ ${got% *} =~ ^[0-9]+$ && ${got% *} -le $2 && ${got#* } == null ]] || bad "search \"$1\" returns $got of $n photos"
    echo "ok: search \"$1\" returns ${got% *} of $n photos"
}
whole() { # <model>
    say "$1"
    idle
    # As alpd does it (immich.rs, start_smart_search).
    code=$(j "${au[@]}" -X PUT -o /dev/null -w '%{http_code}' -d "{\"command\":\"start\",\"force\":$2}" $A/jobs/smartSearch)
    [[ $code == 20* ]] || bad "the job did not start: $code"
    sleep 2
    idle
    echo "numbers for photos, photos: $(counts | tr '\n' ' ')"
    # What alpd counts (immich.rs): all, can be searched, left out.
    local sql got
    sql=$(sed -n 's/^const LOOKED_SQL: &str = r#"\(.*\)"#;$/\1/p' crates/alp-live/src/immich.rs)
    got=$(podman exec immich-postgres psql -U postgres -d immich -At -c "$sql")
    [[ -n $sql && $got == "$n|$n|0" ]] || bad "alpd counts $got, not $n|$n|0"
    echo "ok: every photo is counted as looked at"
    search '{"query":"car","size":10}' car
    search '{"query":"dog","size":10}' dog
    search '{"query":"beach","size":10}' beach
    ends car 10
    ends dog 10
    ends elephant 2
    ends guitar 2
    local id
    id=$(j "${fam[@]}" -d '{"originalFileName":"car-000.jpg"}' $A/search/metadata | jq -r '.assets.items[0].id')
    # The photo itself first; a street by night or by the sea is like it too, so
    # the other cars need only be among the ten. Never cut.
    local like
    like=$(j "${fam[@]}" -d "{\"queryAssetId\":\"$id\",\"size\":10}" $A/search/smart | jq -r '.assets.items[].originalFileName')
    [[ $(head -1 <<<"$like") == car-000.* && $(wc -l <<<"$like") == 10 && $(grep -c "^car-" <<<"$like") -ge 2 ]] ||
        bad "similar photos: $(tr '\n' ' ' <<<"$like")"
    echo "ok: similar to car-000 -> $(tr '\n' ' ' <<<"$like")"
    echo "memory: $(systemctl show -p MemoryPeak --value alp-ml.service)"
}
whole "$SMALL" false

say "the scan stops and goes on, and its numbers"
queue() { curl -s -m 10 "${au[@]}" $A/queues | jq -r '.[] | select(.name == "smartSearch") | "\(.isPaused) \(.statistics.active + .statistics.waiting + .statistics.paused)"'; }
pause() { j "${au[@]}" -X PUT -o /dev/null -w '%{http_code}' -d "{\"isPaused\":$1}" $A/queues/smartSearch; }
[[ $(pause true) == 20* && $(queue) == "true 0" ]] || bad "the scan does not stop: $(queue)"
search '{"query":"dog","size":10}' dog
j "${au[@]}" -X PUT -o /dev/null -d '{"command":"start","force":false}' $A/jobs/smartSearch
sleep 2
[[ $(queue) == "true 1" ]] || bad "a stopped scan works: $(queue)"
[[ $(pause false) == 20* ]] || bad "the scan does not go on"
sleep 2
[[ $(queue) == "false 0" ]] || bad "the scan does not go on: $(queue)"
[[ $(sudo curl -s -m 5 http://127.0.0.1:3003/status | jq -r .files) == ok ]] || bad "the model server does not say that its models are complete"
echo "ok: the scan stops and goes on"
settings "$MEDIUM"
server "$MEDIUM"
podman restart immich-server >/dev/null
sleep 5
ready
whole "$MEDIUM" true

say "the console's gallery"
sudo mkdir -p /var/lib/alp-index/alp/tls /run/alp/api /usr/share/alp/immich
sudo openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 2 -subj /CN=test \
    -keyout /var/lib/alp-index/alp/tls/server.key -out /var/lib/alp-index/alp/tls/server.crt 2>/dev/null
sudo cp /var/lib/alp-index/alp/tls/server.crt /var/lib/alp-index/alp/tls/ca.crt
sudo cp -r image/extra/usr/share/alp/immich/. /usr/share/alp/immich/
sudo cp image/extra/etc/nginx/* /etc/nginx/
# Only the port's address differs here: some runners have a program of their
# own on 127.0.0.2:443, and nginx cannot take 443 on every address then.
sudo sed -i 's/listen 443 ssl;/listen 127.0.0.1:443 ssl;/' /etc/nginx/nginx.conf
echo '{"state":"all","done":9,"total":9,"stopped":false,"failed":false}' >"$w/said.json"
# alpd's stand-in: the key for the gate, and yes to "move to the trash".
# shellcheck disable=SC2024  # the log is ours
sudo python3 -I - "$K" "$L" "$w/said.json" >"$w/alpd.log" 2>&1 <<'PY' &
import http.server, os, socketserver, sys, threading
class S(socketserver.ThreadingMixIn, socketserver.UnixStreamServer):
    daemon_threads = True
class H(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def address_string(self): return "nginx"
    def do(self):
        self.rfile.read(int(self.headers.get("Content-Length") or 0))
        # How much a search can find: what the page test wrote last.
        if self.path == "/api/v1/live/gallery/search":
            said = open(sys.argv[3], "rb").read()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(said)))
            self.end_headers()
            self.wfile.write(said)
            return
        self.send_response(204)
        self.send_header("X-Alp-Gallery-Key", sys.argv[1])
        self.send_header("X-Alp-Live-Line-Key", sys.argv[2])
        self.end_headers()
    do_GET = do_DELETE = do_POST = do
p = "/run/alp/api/phone.sock"
s = S(p, H)
os.chmod(p, 0o666)
s.serve_forever()
PY
for _ in $(seq 50); do sudo test -S /run/alp/api/phone.sock && break; sleep 0.1; done
# A phone may upload without a certificate here (alpd writes this file).
printf 'set $%s 0;\n' alp_strict | sudo tee /run/alp/pairing-mode.conf >/dev/null
sudo systemctl stop nginx 2>/dev/null || true
sudo nginx || { sudo ss -Htlnp "sport = :443"; bad "nginx did not start"; }
code=$(curl -s -o /dev/null -w '%{http_code}' http://127.0.0.1:8412/api/users/me)
[[ $code == 200 ]] || bad "the console's gallery answers $code"
# Only at that address, however it is written.
for p in /api/api-keys /api/socket.io/../api-keys /api/socket.io/%2e%2e/api-keys /api/socket.io/x; do
    code=$(curl -s -o /dev/null -w '%{http_code}' --path-as-is "http://127.0.0.1:8412$p")
    [[ $code == 40[0-9] ]] || bad "the live line's key reaches $p: $code"
done
echo "ok: the live line's key opens nothing else"
photos=(out/gallery-photos/*/*.jpg)
cp "${photos[0]}" "$w/late.jpg"
printf 'late' >>"$w/late.jpg"
# Which phone sent a photo (crates/alp-live/src/whose.rs) is told by nginx's line
# about the upload and the photo service's own entry: they must fit as it reckons.
cp "$w/late.jpg" "$w/sent.jpg"; printf 'sent' >>"$w/sent.jpg"
now=$(date -u +%Y-%m-%dT%H:%M:%S.000Z)
# As a phone sends it: through the door for phones.
sent=$(curl -sk -H "Authorization: Bearer $T" -F "assetData=@$w/sent.jpg;filename=IMG-20261219-WA0003.jpg" -F deviceAssetId=1 -F deviceId=phone -F "fileCreatedAt=$now" \
    -F "fileModifiedAt=$now" -F isFavorite=false -F duration=0 -F 'metadata=[{"key":"mobile-app","value":{"iCloudId":"x"}}]' \
    https://127.0.0.1/api/assets)
sent=$(jq -r .id <<<"$sent" 2>/dev/null || echo "$sent")
[[ ${#sent} == 36 ]] || bad "an upload through nginx: $sent"
sleep 1
read -r _ len end status < <(sudo tail -n 1 /run/alp/uploads.log)
made=$(j "${au[@]}" -d "{\"filter\":{\"id\":{\"eq\":\"$sent\"}},\"size\":1}" $A/search/metadata | jq -r '.assets.items[0].createdAt')
size=$(stat -c %s "$w/sent.jpg") made=$(date -ud "$made" +%s) end=${end%.*}
echo "ok: an upload: status $status, form $((len - size)), made $((end - made)) s before its end"
((status / 10 == 20 && len - size >= 200 && len - size <= 6000 && end - made <= 60 && made - end <= 3)) || bad "which phone sent a photo cannot be told"
SAID="$w/said.json" LATE="$w/late.jpg" KEY="$K" node tests/ci/t-gallery-01.mjs || bad "the gallery's pages"
echo "PASS: T-GALLERY-01"
