#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# T-NOLOG-01 (ADR 0062): no password, key or code in a log. Runs the image's
# own files, not copies of them, with made-up secrets that cannot be
# overlooked, makes things fail, and searches everything that was written.
#   1. the terminals' shells: secrets as arguments, alone at the prompt, in
#      front of a command, piped to sudo;
#   2. the web server: secrets in the query, the path, headers, a cookie and
#      the body, with the photo service down, refused and too many requests;
#   3. sudo, in a mount namespace of its own (needs root or passwordless
#      sudo; else only the settings are checked): a refused command;
#   4. the settings that keep whole requests, command lines and memory dumps
#      out of the journal.
# Every part also checks that the harmless half of the line IS logged, so a
# log that is simply off does not pass (sudo's is off on purpose).
#
# Needs: bash, script (bsdutils), nginx, openssl, curl, python3, sudo.
# ok() never fails, so "check && ok || bad" is a plain if-else here; cleanup
# runs from the trap.
# shellcheck disable=SC2015,SC2317
set -euo pipefail
root=${1:-$(realpath "$(dirname "$(realpath "$0")")/../..")}
etc=$root/image/extra/etc
lib=$root/image/extra/usr/lib
w=$(mktemp -d)
cleanup() {
    [[ -s $w/run/nginx.pid ]] && kill "$(cat "$w/run/nginx.pid")" 2>/dev/null
    rm -rf "$w"
}
trap cleanup EXIT
fail=0
ok() { echo "ok:   $1"; }
bad() { echo "FAIL: $1" >&2; fail=1; }

# Made up for this test, never used anywhere.
pw='Zq7Marker.Password'
words='abandon-ability-able-about-above-absent'
token='zq7markertoken0123456789abcdef'
# Each secret, and how it looks in base64, hex and a web address.
python3 -I - "$pw" "$words" "$token" >"$w/marks" <<'PY'
import base64, sys, urllib.parse
for s in sys.argv[1:]:
    b = s.encode()
    # The middle of the base64 text does not depend on what follows it.
    for form in (s, s.lower(), base64.b64encode(b).decode()[:-4], b.hex(), b.hex().upper(),
                 urllib.parse.quote(s, safe=""), s.replace("-", " "), s[:12]):
        print(form)
PY
clean() { # <what> <file...>: no secret in any of them
    local what=$1; shift
    if grep -qiFf "$w/marks" -- "$@"; then
        bad "$what: a secret is in the log: $(grep -hiFf "$w/marks" -- "$@" | head -3)"
    else
        ok "$what: no secret in the log"
    fi
}
# The search itself finds what it must (else every check below is worth nothing).
printf 'x %s y\n' "$(printf 'user:%s' "$pw" | base64)" >"$w/self"
printf 'x %s y\n' "$(printf '%s' "$pw" | base64)" >>"$w/self"
[[ $(grep -ciFf "$w/marks" "$w/self") -ge 1 ]] && ok "the search finds a secret in base64" || bad "the search finds nothing"

# --- 1. the terminals' shells, with logger replaced by a file.
mkdir -p "$w/bin"
cat >"$w/bin/logger" <<LOGGER
#!/bin/sh
printf '%s\n' "\$*" >>"$w/shell.log"
LOGGER
printf '#!/bin/sh\nexit 1\n' >"$w/bin/iwctl"
printf '#!/bin/sh\nexit 1\n' >"$w/bin/sudo"
chmod +x "$w"/bin/*
for rc in alp-admin alp-term alp-user; do
    : >"$w/shell.log"
    mkdir -p "$w/home"
    printf '%s\n' "$pw" "$pw and more" "echo $pw" "iwctl --passphrase $pw station wlan0 connect Home" \
        "echo $pw | sudo -S iwctl" "PASS=$pw iwctl" "sudo iwctl --passphrase $pw" "sudo -u root iwctl $pw" \
        "/bin/echo $words" "cat <<<'$token'" "sudo $pw" " echo $pw" exit |
        HOME=$w/home PATH=$w/bin:$PATH script -qec "bash --noprofile --rcfile $lib/alp/$rc.bashrc -i" /dev/null \
            >/dev/null 2>&1 || true
    find "$w/home" -type f -exec cat {} + >"$w/shell.kept"
    clean "$rc" "$w/shell.log" "$w/shell.kept"
    if [[ $rc == alp-user ]]; then
        [[ -s $w/shell.log || -s $w/shell.kept ]] && bad "$rc: something was kept" || ok "$rc: keeps nothing"
    else
        for p in echo iwctl "sudo iwctl" sudo cat; do
            grep -q -- "program: $p\$" "$w/shell.log" && ok "$rc: \"$p\" is logged by name" || bad "$rc: \"$p\" is not logged"
        done
    fi
done

# --- 2. the web server: the image's file, paths and ports moved, the logs
# into files with the levels and the format it has.
mkdir -p "$w/tls" "$w/run/alp/tls"
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 2 -subj "/CN=test" \
    -keyout "$w/tls/server.key" -out "$w/tls/server.crt" 2>/dev/null
cp "$w/tls/server.crt" "$w/tls/ca.crt"
# shellcheck disable=SC2016  # nginx's variable, written literally
echo 'set $alp_strict 0;' >"$w/run/alp/pairing-mode.conf"
sed -e '/^user /d' -e '/listen \[::\]/d' \
    -e "s#/var/lib/alp-index/alp/tls#$w/tls#g" -e "s#/run/#$w/run/#g" \
    -e 's#listen 443 ssl;#listen 127.0.0.1:18443 ssl;#' -e 's#listen 80;#listen 127.0.0.1:18080;#' \
    -e 's#listen 127.0.0.1:8412;#listen 127.0.0.1:18412;#' \
    -e 's#listen 127.0.0.1:8414 ssl;#listen 127.0.0.1:18414 ssl;#' \
    -e 's#127.0.0.1:2283#127.0.0.1:12283#' \
    -e "s#error_log stderr#error_log $w/error.log#" \
    -e "s#access_log syslog:[^ ]* alp #access_log $w/access.log alp #" \
    "$etc/nginx/nginx.conf" >"$w/nginx.conf"
grep -q "error_log $w/error.log" "$w/nginx.conf" && grep -q "access_log $w/access.log alp if" "$w/nginx.conf" ||
    bad "nginx.conf: its log lines have changed; this test must follow"
nginx -p "$w" -c "$w/nginx.conf" 2>"$w/nginx.err" || { cat "$w/nginx.err" >&2; bad "nginx does not start"; }
ask() { curl -sk -m 5 -o /dev/null "$@" || true; }
for base in http://127.0.0.1:18080 https://127.0.0.1:18443 https://127.0.0.1:18414 http://127.0.0.1:18412; do
    ask "$base/api/assets/1/thumbnail?sessionKey=$token&key=$token&password=$pw"
    ask "$base/$pw"
    ask "$base/share/$token?password=$pw"
    ask "$base/s/$words"
    ask "$base/api/%2e%2e/$pw"
    ask -X DELETE "$base/api/admin/x?apiKey=$token"
    ask -H "x-api-key: $token" -H "Authorization: Bearer $token" -H "Cookie: immich_access_token=$token" \
        -A "$pw" -e "http://x/$token" "$base/api/users/me"
    ask -H "Host: $token" "$base/api/users/me"
    for _ in 1 2 3 4 5 6 7 8; do
        ask -H 'Content-Type: application/json' -d "{\"email\":\"$pw\",\"password\":\"$pw\"}" "$base/api/auth/login?p=$pw"
    done
    ask -d "$words" "$base/alp/pair/v1/request?code=$token"
done
sleep 0.5
clean "nginx" "$w/access.log" "$w/error.log" "$w/nginx.err"
grep -q '"GET /api/assets/1/thumbnail" 502 .* upstream=502$' "$w/access.log" &&
    ok "nginx: the photo service that does not answer is in the log" || bad "nginx: no 502 line"
grep -q '"POST /api/auth/login" 429 ' "$w/access.log" && ok "nginx: too many sign-ins are in the log" || bad "nginx: no 429 line"
grep -q '"GET (other)" 404 ' "$w/access.log" && ok "nginx: an unknown path is logged without its text" || bad "nginx: no (other) line"

# --- 3. sudo: nobody stands in for admin; the log socket, the settings and
# the PAM stack are only this namespace's.
as_root=()
[[ $(id -u) = 0 ]] || as_root=(sudo -n)
if "${as_root[@]}" unshare -m true 2>/dev/null; then
    sed 's/\<admin\>/nobody/g' "$etc/sudoers.d/alp-admin" >"$w/sudoers"
    cat >"$w/sudo.sh" <<'NS'
set -eu
w=$1 pw=$2
log=$(readlink -f /dev/log || true)
[ -n "$log" ] && [ -e "$log" ] || { log=/dev/log; made=1; : >/dev/log; }
python3 -I -c '
import socket, sys
s = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)
s.bind(sys.argv[1] + "/log.sock")
f = open(sys.argv[1] + "/sudo.log", "ab", 0)
while True:
    f.write(s.recv(65536) + b"\n")
' "$w" &
sink=$!
while [ ! -S "$w/log.sock" ]; do sleep 0.1; done
chmod 0666 "$w/log.sock"
chmod 0755 "$w"
mount --bind "$w/log.sock" "$log"
mount -t tmpfs -o mode=0755 none /etc/sudoers.d
install -m 0440 "$w/sudoers" /etc/sudoers.d/alp-admin
[ -z "${SUDO_LOG:-}" ] || echo 'Defaults syslog' >/etc/sudoers.d/zz-log
# A refused password, then no password at all: sudo logs both by default.
printf '%s\n%s\n%s\n' "$pw" "$pw" "$pw" |
    setpriv --reuid nobody --regid nogroup --clear-groups sudo -S -- /bin/echo --passphrase "$pw" >/dev/null 2>&1 || true
setpriv --reuid nobody --regid nogroup --clear-groups sudo -n -- /bin/echo --passphrase "$pw" >/dev/null 2>&1 || true
sleep 0.5
kill $sink
umount "$log"
[ -z "${made:-}" ] || rm -f /dev/log
NS
    # First with sudo's log on, as it was: the test must see the secret.
    : >"$w/sudo.log"
    "${as_root[@]}" env SUDO_LOG=1 unshare -m sh "$w/sudo.sh" "$w" "$pw"
    "${as_root[@]}" rm -f "$w/log.sock"
    grep -qF "$pw" "$w/sudo.log" && ok "sudo: with its log on, the test sees the secret" || bad "sudo: the test sees nothing; it proves nothing"
    "${as_root[@]}" sh -c ": >'$w/sudo.log'"
    "${as_root[@]}" unshare -m sh "$w/sudo.sh" "$w" "$pw"
    clean "sudo" "$w/sudo.log"
    grep -q 'sudo' "$w/sudo.log" && ok "sudo: the refused password itself is still logged (by PAM)" || bad "sudo: nothing was logged at all"
    "${as_root[@]}" rm -rf "$w/log.sock" "$w/sudo.log"
else
    echo "note: sudo: not run (no root)"
fi

# --- 4. settings.
has() { grep -qE -- "$2" "$1" && ok "$3" || bad "NOT: $3 ($1)"; }
has "$etc/sudoers.d/alp-admin" '^Defaults !syslog\b' "sudo keeps no command lines"
has "$lib/systemd/journald.conf.d/50-alp.conf" '^Audit=no$' "the journal turns no kernel audit on"
has "$lib/sysctl.d/50-alp-live.conf" '^kernel\.core_pattern = \|/bin/false$' "no memory dumps"
for u in "$root"/image/units/{alpd,alp-kiosk,alp-pool-check@}.service \
    "$root/image/mkosi.profiles/installed/extra/usr/lib/systemd/system/alp-screen.service"; do
    has "$u" '^LimitCORE=0$' "$(basename "$u"): no memory dump"
done
has "$etc/containers/systemd/users/50000/immich-server.container" 'IMMICH_LOG_LEVEL=(log|warn|error)\b' \
    "the photo service does not log requests (debug, verbose)"
# Never these formats: they carry each program's whole command line (_CMDLINE).
if python3 -I - "$root" <<'PY'
import pathlib, re, sys
bad = n = 0
for f in pathlib.Path(sys.argv[1], "crates").rglob("*.rs"):
    for m in re.finditer(r'"journalctl"(.{0,600}?)\]', f.read_text(), re.S):
        n += 1
        if re.search(r'"(verbose|export|json[a-z-]*)"|--output', m[1]):
            bad += 1
            print(f"{f}: {m[0][:200]}", file=sys.stderr)
sys.exit(1 if bad or n < 5 else 0)
PY
then
    ok "no journal reader uses a format with command lines"
else
    bad "a journal reader uses a format with command lines (or none was found)"
fi
exit $fail
