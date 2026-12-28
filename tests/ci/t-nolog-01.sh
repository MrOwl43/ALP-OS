#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# T-NOLOG-01 (ADR 0062): no password, key or code in a log. Runs the image's
# own files, not copies of them, with made-up secrets that cannot be
# overlooked, makes things fail, and searches everything that was written.
#   1. the terminals' shells: secrets as arguments, alone at the prompt, in
#      front of a command, piped to sudo, in a shell started from the shell;
#   2. the web server: secrets in the query, the path, the method, headers, a
#      cookie and the body, with the photo service down, refused and too many
#      requests; and its own troubles are still logged;
#   3. sudo, with a real journald in namespaces of its own (needs root or
#      passwordless sudo; else only the settings are checked): what the
#      journal keeps of a refused command, with all fields of every line;
#   4. the settings that keep whole requests, command lines and memory dumps
#      out of the journal.
# Each part first shows that the test sees a secret that is there.
#
# Needs: bash, script (bsdutils), nginx, openssl, curl, python3, sudo, systemd.
# ok() never fails, so "check && ok || bad" is a plain if-else here; cleanup
# runs from the trap.
# shellcheck disable=SC2015,SC2317,SC2329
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

# --- 1. the terminals' shells; the programs that write to a log are replaced
# by one that writes to a file.
mkdir -p "$w/bin"
cat >"$w/bin/logger" <<LOGGER
#!/bin/sh
{ printf '%s\n' "\$*"; [ -t 0 ] || cat; } >>"$w/shell.log"
LOGGER
cp "$w/bin/logger" "$w/bin/systemd-cat"
printf '#!/bin/sh\nexit 1\n' >"$w/bin/iwctl"
printf '#!/bin/sh\nexit 1\n' >"$w/bin/sudo"
chmod +x "$w"/bin/*
# A shell that logs and keeps its lines: the test sees it.
# shellcheck disable=SC2016  # for the shell that is started
echo 'PROMPT_COMMAND='\''logger -- "$(history 1)"'\' >"$w/talks.bashrc"
type_in() { # <rc file>: what the shell logs and keeps
    rm -rf "${w:?}/home"; mkdir -p "$w/home"; : >"$w/shell.log"
    printf '%s\n' "$pw" "$pw and more" "echo $pw" "iwctl --passphrase $pw station wlan0 connect Home" \
        "echo $pw | sudo -S iwctl" "PASS=$pw iwctl" "sudo iwctl --passphrase $pw" "sudo -u root iwctl $pw" \
        "/bin/echo $words" "cat <<<'$token'" "sudo $pw" " echo $pw" "bash --norc" "echo inner $pw" exit exit |
        HOME=$w/home PATH=$w/bin:$PATH script -qec "bash --noprofile --rcfile $1 -i" /dev/null >"$w/shell.out" 2>&1 || true
    grep -q "inner $pw" "$w/shell.out" || bad "$1: the shell did not run what was typed"
    find "$w/home" -type f -exec cat {} + >"$w/shell.kept"
}
type_in "$w/talks.bashrc"
grep -qF "$pw" "$w/shell.log" && grep -qF "$pw" "$w/shell.kept" &&
    ok "the test sees what a shell logs and keeps" || bad "the test does not see what a shell logs or keeps"
for rc in alp-admin alp-term alp-user; do
    type_in "$lib/alp/$rc.bashrc"
    [[ -s $w/shell.log || -s $w/shell.kept ]] && bad "$rc: something typed was logged or kept" ||
        ok "$rc: nothing is logged and no history is kept, also of a shell in it"
    grep -nE '^[^#]*(logger|systemd-cat|PROMPT_COMMAND|/dev/log|trap .*DEBUG)' "$lib/alp/$rc.bashrc" && bad "$rc: it logs" || true
done
# A login shell (Ctrl+Alt+F2) reads this one.
[[ $(HISTFILE=/x sh -c ". '$etc/profile.d/alp-no-history.sh'; env | grep ^HISTFILE=") == HISTFILE= ]] &&
    ok "login shells keep no history" || bad "login shells keep a history"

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
    -e "s#error_log stderr warn;#error_log $w/own.log warn;#" -e "s#error_log stderr emerg;#error_log $w/error.log emerg;#" \
    -e "s#access_log syslog:[^ ]* alp #access_log $w/access.log alp #" \
    -e "s#/etc/nginx/alp-phone-#$w/alp-phone-#" \
    "$etc/nginx/nginx.conf" >"$w/nginx.conf"
sed "s#/run/#$w/run/#g" "$etc/nginx/alp-phone-login.conf" >"$w/alp-phone-login.conf"
sed "s#/run/#$w/run/#g" "$etc/nginx/alp-phone-sent.conf" >"$w/alp-phone-sent.conf"
sed "s#/run/#$w/run/#g" "$etc/nginx/alp-phone-starting.conf" >"$w/alp-phone-starting.conf"
# A place that logs nothing ("off") is no log line.
[[ $(grep -cE '^[^#]*error_log ' "$w/nginx.conf") == 2 && $(grep -E '^[^#]*access_log ' "$w/nginx.conf" | grep -vc 'access_log off;') == 2 ]] &&
    grep -q "error_log $w/own.log" "$w/nginx.conf" && grep -q "^    error_log $w/error.log emerg;" "$w/nginx.conf" &&
    grep -q "access_log $w/access.log alp if" "$w/nginx.conf" && grep -q "log_format alp_sent '\$request_id \$content_length \$msec \$status';" "$w/nginx.conf" || bad "nginx.conf: its log lines have changed; this test must follow"
nginx -p "$w" -c "$w/nginx.conf" 2>"$w/nginx.err" || { cat "$w/nginx.err" >&2; bad "nginx does not start"; }
ask() { curl -sk -m 5 -o /dev/null "$@" || true; }
for base in http://127.0.0.1:18080 https://127.0.0.1:18443 https://127.0.0.1:18414 http://127.0.0.1:18412; do
    ask "$base/api/assets/1/thumbnail?sessionKey=$token&key=$token&password=$pw"
    ask "$base/$pw"
    ask "$base/share/$token?password=$pw"
    ask "$base/s/$words"
    ask "$base/api/%2e%2e/$pw"
    ask "$base/api/$pw"
    ask "$base/api/shared-links/$token"
    ask "$base/api/assets/$pw/thumbnail"
    ask "$base/alp/pair/v1/$token"
    ask "$base/.well-known/$pw"
    ask -X "$(tr -dc A-Za-z <<<"$token" | tr '[:lower:]' '[:upper:]')" "$base/api/users/me"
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
kill -SEGV "$(pgrep -P "$(cat "$w/run/nginx.pid")" | head -1)"
sleep 0.5
clean "nginx" "$w/access.log" "$w/error.log" "$w/own.log" "$w/nginx.err"
grep -qi 'zq7markertoken' <(tr -d '0-9' <"$w/access.log") && bad "nginx: a made-up method is in the log" || ok "nginx: a made-up method is not in the log"
grep -q 'exited on signal 11' "$w/own.log" && ok "nginx: a worker that died is in the log" || bad "nginx: a worker's death is not logged"
grep -q '"GET /api/assets" 503 .* upstream=502$' "$w/access.log" &&
    ok "nginx: the photo service that does not answer is in the log" || bad "nginx: no 502 line"
grep -q '"POST /api/auth/login" 429 ' "$w/access.log" && ok "nginx: too many sign-ins are in the log" || bad "nginx: no 429 line"
grep -q '"GET (other)" 404 ' "$w/access.log" && ok "nginx: an unknown path is logged without its text" || bad "nginx: no (other) line"

# --- 3. sudo, with nobody in admin's place, and a real journald. The leak is
# not only in sudo's own line: PAM logs from inside sudo, and journald keeps
# the sender's whole command line (_CMDLINE) with every line.
as_root=()
[[ $(id -u) = 0 ]] || as_root=(sudo -n)
shell_unit=$root/image/units/alp-admin-shell@.service
login=$root/image/units/getty@tty2.service.d/50-alp-no-log.conf
if [[ -x /usr/lib/systemd/systemd-journald ]] && "${as_root[@]}" unshare -m true 2>/dev/null; then
    sed 's/\<admin\>/nobody/g' "$etc/sudoers.d/alp-admin" >"$w/sudoers"
    cat >"$w/sudo.sh" <<'NS'
set -u
w=$1 pw=$2 way=$3
cg=/sys/fs/cgroup/unified; [ -d $cg ] || cg=/sys/fs/cgroup
cg=$cg/alp-nolog-$$.slice unit=alp-admin-shell@9.service
mount -t tmpfs none /run
mount -t tmpfs -o mode=0755 none /etc/sudoers.d
mkdir -p /run/systemd/journal /run/systemd/units /run/log/journal /run/systemd/journald.conf.d
printf '[Journal]\nStorage=volatile\nAudit=no\nReadKMsg=no\n' >/run/systemd/journald.conf.d/t.conf
install -m 0440 "$w/sudoers" /etc/sudoers.d/alp-admin
[ "$way" != log ] || echo 'Defaults syslog' >/etc/sudoers.d/zz-log
/usr/lib/systemd/systemd-journald >/dev/null 2>&1 &
journald=$!
n=0
while [ ! -S /run/systemd/journal/dev-log ] && [ $n -lt 50 ]; do sleep 0.1; n=$((n + 1)); done
[ -e /dev/log ] || { ln -s /run/systemd/journal/dev-log /dev/log; made=1; }
# How systemd tells journald of LogLevelMax=emerg.
[ "$way" != level ] || ln -s 0 "/run/systemd/units/log-level-max:$unit"
mkdir -p "$cg/$unit"
WAY=$way unshare -m sh -c '
    echo $$ >"$1/cgroup.procs"
    # What InaccessiblePaths= does to the login.
    [ "$WAY" != hidden ] || mount -t tmpfs -o mode=0 none /run/systemd/journal
    printf "%s\n%s\n%s\n" "$2" "$2" "$2" |
        setpriv --reuid nobody --regid nogroup --clear-groups sudo -S -- /bin/echo --passphrase "$2"
    setpriv --reuid nobody --regid nogroup --clear-groups sudo -n -- /bin/echo --passphrase "$2"
    exec sleep 0.5' sh "$cg/$unit" "$pw" >/dev/null 2>&1
logger alp-nolog-outside
sleep 0.5
journalctl -D /run/log/journal --no-pager -o export >"$w/journal.$way" 2>/dev/null
kill $journald
[ -z "${made:-}" ] || rm -f /dev/log
rmdir "$cg/$unit" "$cg"
NS
    for way in log none level hidden; do
        : >"$w/journal.$way"
        # Its own mounts, so the four can run next to each other.
        "${as_root[@]}" timeout 60 unshare -m --propagation private sh "$w/sudo.sh" "$w" "$pw" "$way" &
    done
    wait
    if ! grep -q '^_SYSTEMD_UNIT=alp-admin-shell@9' "$w/journal.none"; then
        echo "note: sudo: not run (this computer's journald does not see the test's unit)"
    else
        grep -q "^MESSAGE=.*COMMAND=.*$pw" "$w/journal.log" && ok "sudo: with its log on, the test sees the secret" ||
            bad "sudo: with its log on the test sees nothing; it proves nothing"
        grep -q "^MESSAGE=.*$pw" "$w/journal.none" && bad "sudo: its own line has the command" || ok "sudo: no line of its own"
        grep -q "^_CMDLINE=.*$pw" "$w/journal.none" && ok "sudo: without the units' settings PAM's line brings the command along" ||
            bad "sudo: PAM's line has no command; the next two prove nothing"
        for way in level hidden; do
            grep -q alp-nolog-outside "$w/journal.$way" || bad "sudo: $way: the journal is empty"
        done
        clean "sudo in the maintenance terminal (LogLevelMax=)" "$w/journal.level"
        clean "sudo in the login on tty2 (InaccessiblePaths=)" "$w/journal.hidden"
    fi
    "${as_root[@]}" rm -f "$w"/journal.*
else
    echo "note: sudo: not run (no root)"
fi

# --- 4. settings.
has() { grep -qE -- "$2" "$1" && ok "$3" || bad "NOT: $3 ($1)"; }
has "$etc/sudoers.d/alp-admin" '^Defaults !syslog\b' "sudo keeps no command lines"
grep -rnE '^[^#]*\b(logfile|log_input|log_output|log_format|log_servers|iolog|mailto|mail_)' "$etc/sudoers.d" && bad "sudo writes a log" || true
has "$etc/sudoers.d/alp-admin" '^Defaults env_keep \+= "HISTFILE"$' "a root shell keeps no history"
has "$shell_unit" '^LogLevelMax=emerg$' "the maintenance terminal's programs write nothing to the journal"
has "$login" '^InaccessiblePaths=-/run/systemd/journal -/var/log/btmp$' "nor does the login on tty2, and it keeps no list of failed names"
has "$root/image/units/dbus.service.d/50-alp-no-log.conf" '^LogLevelMax=err$' "the bus logs no sender's command line"
for u in alp-user-shell@.service user@58415.service.d/50-alp-user.conf; do
    has "$root/image/units/$u" '^LogLevelMax=emerg$' "$u: nothing the limited user runs writes to the journal"
done
grep -hE '^[^#]*(pam_systemd|@include common-session|common-session$)' "$etc"/pam.d/{sudo,sudo-i,su,su-l} && bad "a root shell leaves the terminal's unit" ||
    ok "a root shell stays in the terminal's unit"
has "$etc/pam.d/sudo" '^session +required +pam_unix.so quiet$' "PAM writes no line for each sudo"
grep -qE '^[^#]*systemd/journal' "$root/image/units/alp-terminal.service" && bad "the plain Terminal reaches the journal" ||
    ok "the plain Terminal has no way to the journal"
for u in alp-user-shell@.service user@58415.service.d/50-alp-user.conf; do
    has "$root/image/units/$u" 'CONTAINERS_CONF_OVERRIDE=/usr/lib/alp/alp-user-containers.conf' "$u: podman keeps its events out of the journal"
done
has "$lib/alp/alp-user-containers.conf" '^events_logger = "file"$' "podman's events go to a file of the user"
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
