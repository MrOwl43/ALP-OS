#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# The certificate maker (image/extra/usr/lib/alp/alp-live-tls) and the clock
# (0.2.8 security item): nothing is made on a clock before the image was
# built; the CA is never replaced because the clock says it expires; a CA
# "not valid yet" is replaced only once the network set the clock. Runs on
# the host with openssl, in a temporary folder.
# ok() never fails, so "check && ok || bad" is a plain if-else here.
# shellcheck disable=SC2015
set -euo pipefail
tool=$(realpath "$(dirname "$0")/../../image/extra/usr/lib/alp/alp-live-tls")
w=$(mktemp -d)
trap 'rm -rf "$w"' EXIT
export ALP_TLS_DIR=$w/tls ALP_TLS_PUB=$w/pub/tls ALP_TLS_FLOOR=$w/floor ALP_TLS_SYNCED=$w/synced
fail=0
ok() { echo "ok:   $1"; }
bad() { echo "FAIL: $1" >&2; fail=1; }
sha() { sha256sum "$ALP_TLS_DIR/$1" | cut -d' ' -f1; }
run() { "$tool" "$@" 2>"$w/err"; }

# A clock before the image was built: nothing is made.
touch -d '+3 days' "$w/floor"
if run 192.168.1.5; then bad "a fresh start on a wrong clock is refused"; else
    grep -q 'clock is wrong' "$w/err" && ok "a fresh start on a wrong clock is refused" || bad "clock message: $(cat "$w/err")"; fi
[[ ! -e $ALP_TLS_DIR/ca.key ]] && ok "no CA made on a wrong clock" || bad "a CA was made on a wrong clock"

# A right clock: CA and server certificate.
touch -d '-30 days' "$w/floor"
out=$(run 192.168.1.5) && [[ $out == changed ]] && ok "made on a right clock" || bad "first run: $out $(cat "$w/err")"
ca=$(sha ca.crt) srv=$(sha server.crt)
openssl verify -CAfile "$ALP_TLS_DIR/ca.crt" "$ALP_TLS_DIR/server.crt" >/dev/null && ok "server certificate verifies" || bad "verify"
out=$(run 192.168.1.5); [[ -z $out && $(sha server.crt) == "$srv" ]] && ok "nothing changes on a second run" || bad "second run changed: $out"

# The clock goes wrong (too early): a new address does not renew anything.
touch -d '+3 days' "$w/floor"
run 192.168.1.5 192.168.1.6 >/dev/null && [[ $(sha server.crt) == "$srv" && $(sha ca.crt) == "$ca" ]] &&
    ok "certificates kept on a wrong clock" || bad "changed on a wrong clock: $(cat "$w/err")"
touch -d '-30 days' "$w/floor"

# A CA close to its end (the clock says so): never replaced, phones keep it.
cd "$ALP_TLS_DIR"
cat >"$w/v3.cnf" <<CNF
[v3]
basicConstraints = critical,CA:TRUE,pathlen:0
keyUsage = critical,keyCertSign,cRLSign
subjectKeyIdentifier = hash
CNF
mkca() { # <start> <end>: re-sign the CA's own key with these dates
    mkdir -p "$w/ca" && : >"$w/ca/index"
    printf '[ca]\ndefault_ca=a\n[a]\ndatabase=%s/ca/index\nnew_certs_dir=%s/ca\nserial=%s/ca/serial\ndefault_md=sha256\npolicy=p\nunique_subject=no\n[p]\norganizationName=optional\ncommonName=supplied\n' "$w" "$w" "$w" >"$w/ca/ca.cnf"
    openssl req -new -key ca.key -subj "/O=ALPArchive/CN=test" -out "$w/ca.csr" 2>/dev/null
    openssl ca -batch -notext -config "$w/ca/ca.cnf" -rand_serial -selfsign -keyfile ca.key \
        -extfile "$w/v3.cnf" -extensions v3 -startdate "$1" -enddate "$2" -in "$w/ca.csr" -out ca.crt 2>/dev/null
}
mkca "$(date -u -d '9 years ago' +%Y%m%d%H%M%SZ)" "$(date -u -d '100 days' +%Y%m%d%H%M%SZ)"
ca=$(sha ca.crt)
run 192.168.1.5 >/dev/null && [[ $(sha ca.crt) == "$ca" ]] && ok "a CA near its end is not replaced" || bad "CA replaced near its end"
openssl verify -CAfile ca.crt server.crt >/dev/null && ok "server certificate made again under it" || bad "server not renewed under the old CA"

# A CA made while the clock was ahead ("not valid yet").
mkca "$(date -u -d '2 days' +%Y%m%d%H%M%SZ)" "$(date -u -d '10 years' +%Y%m%d%H%M%SZ)"
ca=$(sha ca.crt) srv=$(sha server.crt)
rm -f "$w/synced"
run 192.168.1.5 >/dev/null && [[ $(sha ca.crt) == "$ca" && $(sha server.crt) == "$srv" ]] &&
    ok "a future CA is kept until the network sets the clock" || bad "future CA changed without a network clock"
touch "$w/synced"
out=$(run 192.168.1.5) && [[ $out == changed && $(sha ca.crt) != "$ca" ]] && ok "a future CA is replaced once the clock is set" || bad "future CA not replaced: $out $(cat "$w/err")"
openssl verify -CAfile ca.crt server.crt >/dev/null && ok "and the server certificate verifies" || bad "verify after CA replace"

# The network time is too early (not authenticated): with a phone paired the
# CA "not valid yet" stays, and the server certificate with it.
mkca "$(date -u -d '2 days' +%Y%m%d%H%M%SZ)" "$(date -u -d '10 years' +%Y%m%d%H%M%SZ)"
ca=$(sha ca.crt) srv=$(sha server.crt)
line() { printf '{"entry":{"name":"A \\"revoked\\":true","revoked":%s,"serial":"%s"},"sig":"c2ln"}\n' "$1" "$2"; }
kept() { # <what>: with this register the CA and server certificate stay
    run 192.168.1.5 >/dev/null && [[ $(sha ca.crt) == "$ca" && $(sha server.crt) == "$srv" ]] &&
        ok "$1: the CA is kept" || bad "$1: CA or server certificate replaced: $(cat "$w/err")"
}
line false AB >devices.jsonl; kept "a phone is paired"
{ line false AB; line true AB; line false CD; } >devices.jsonl; kept "one phone of two is removed"
{ line false AB; line true AB; printf '{"entry":{"revoked":false,"ser'; } >devices.jsonl; kept "a half-written list"
rm devices.jsonl; mkdir devices.jsonl; kept "an unreadable list"
rmdir devices.jsonl; line false AB >devices.jsonl
rm server.crt server.key
run 192.168.1.5 >/dev/null && [[ $(sha ca.crt) == "$ca" && -s server.crt && -s server.key ]] &&
    ok "a missing server certificate is made under the kept CA" || bad "no server certificate: $(cat "$w/err")"
{ line false AB; line true AB; } >devices.jsonl
run 192.168.1.5 >/dev/null && [[ $(sha ca.crt) != "$ca" ]] && ok "every phone removed: the CA is replaced" || bad "CA kept with no phone paired"
rm devices.jsonl

# Remote access (ADR 0033 §7, §13): the tunnel key and its K_id-signed block.
tun() { python3 -c "import json,sys; print(json.load(open(sys.argv[1]))['tunnel'][sys.argv[2]])" "$ALP_TLS_PUB/identity.json" "$1"; }
tunsig() { # <relay>: does the published block verify under K_id?
    printf 'alparchive-tunnel-v1\n%s\n%s\n%s\n%s\n' "$(python3 -c "import json;print(json.load(open('$ALP_TLS_PUB/identity.json'))['id'])")" \
        "$(tun id)" "$1" "$(tun seq)" >"$w/t.msg"
    tun sig | base64 -d >"$w/t.sig"
    openssl pkey -in kid.key -pubout -out "$w/kid.pub" 2>/dev/null
    openssl pkeyutl -verify -pubin -inkey "$w/kid.pub" -rawin -in "$w/t.msg" -sigfile "$w/t.sig" >/dev/null 2>&1
}
run 192.168.1.5 >/dev/null || bad "run for the tunnel block: $(cat "$w/err")"
[[ -s tunnel.key && $(stat -c %a tunnel.key) == 600 ]] && ok "tunnel key made, 0600" || bad "tunnel key missing or open"
tid=$(openssl pkey -in tunnel.key -pubout -outform DER | tail -c 32 | od -An -v -tx1 | tr -d ' \n')
[[ $(tun id) == "$tid" && ${#tid} == 64 ]] && ok "the identity names the tunnel id (64 hex)" || bad "tunnel id: $(tun id)"
[[ $(tun relay) == "" && $(tun seq) == 1 ]] && tunsig "" && ok "block without a relay, seq 1, signed by K_id" || bad "first block"
run 192.168.1.5 >/dev/null; [[ $(tun seq) == 1 ]] && ok "same key and relay: same seq" || bad "seq moved: $(tun seq)"
echo "https://relay.example.org/" >tunnel.relay
run 192.168.1.5 >/dev/null; [[ $(tun relay) == https://relay.example.org/ && $(tun seq) == 2 ]] && tunsig https://relay.example.org/ &&
    ok "a new relay: seq 2, signed" || bad "relay change: $(tun relay) $(tun seq)"
echo 'http://plain.example.org/' >tunnel.relay
run 192.168.1.5 >/dev/null; [[ $(tun relay) == "" && $(tun seq) == 3 ]] && tunsig "" && ok "a non-https relay is never signed" || bad "http relay: $(tun relay)"
echo 'https://x.example.org/"evil' >tunnel.relay
run 192.168.1.5 >/dev/null; [[ $(tun relay) == "" ]] && python3 -c "import json;json.load(open('$ALP_TLS_PUB/identity.json'))" &&
    ok "a relay with odd characters is dropped; the identity stays valid JSON" || bad "odd relay: $(tun relay)"
echo 'https://' >tunnel.relay
run 192.168.1.5 >/dev/null; [[ $(tun relay) == "" ]] && ok "an https:// without a host is never signed" || bad "empty host signed: $(tun relay)"
# A leftover from a failed signing or a power cut: the number already says the
# new relay, the signed block still the old one. The next run signs again.
echo "https://new.example.org/" >tunnel.relay
read -r n _ <tunnel.seq; printf '%s %s %s\n' "$((n + 1))" "$tid" "https://new.example.org/" >tunnel.seq
run 192.168.1.5 >/dev/null; [[ $(tun relay) == https://new.example.org/ ]] && tunsig https://new.example.org/ &&
    ok "a block left behind by an interrupted signing is signed again" || bad "stale block kept: $(tun relay)"
[[ $(python3 -c "import json;print(json.load(open('$ALP_TLS_PUB/identity.json'))['seq'])") =~ ^[0-9]+$ ]] &&
    ok "the CA endorsement fields stay in the published identity" || bad "published identity lost its fields"
cd - >/dev/null

# Runs at the same time (alpd's pairing and the photo service's start): each
# one makes a new server certificate for a new address, and none fails.
pids=()
for i in 11 12 13 14 15 16; do "$tool" 192.168.1.5 "192.168.1.$i" >/dev/null 2>"$w/err$i" & pids+=($!); done
par=0; for p in "${pids[@]}"; do wait "$p" || par=1; done
(( par == 0 )) && openssl verify -CAfile "$ALP_TLS_DIR/ca.crt" "$ALP_TLS_DIR/server.crt" >/dev/null &&
    ok "runs at the same time all succeed" || bad "a run at the same time failed: $(cat "$w"/err1[1-6])"

(( fail == 0 )) || { echo "FAIL: alp-live-tls clock checks" >&2; exit 1; }
echo "PASS: alp-live-tls clock checks"
