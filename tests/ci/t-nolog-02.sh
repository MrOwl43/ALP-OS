#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# T-NOLOG-02 (ADR 0062): the real alpd, asked everything with made-up secrets,
# right and wrong fields alike, while every program it calls fails and repeats
# all it was given. Fails when a secret (or its base64, hex or web form) is in
# what alpd logs, in a program's arguments or environment, in an answer, or in
# a file alpd wrote that is not a secret's own.
#
# alpd runs in namespaces of its own (mounts, network, processes) with stand-ins
# for every program and an empty /run, /var and /dev: it cannot reach a disk or
# a setting of this computer. Needs root or passwordless sudo, python3, setpriv,
# unshare; the binaries from `cargo build` (ALP_BIN, default target/debug).
# Not covered: new recovery words (alpd makes none here, because every program
# that comes before them fails), what needs a real disk (T-NOLOG-01 and the crates' unit tests
# have the text of those programs), and the screen's own process.
# shellcheck disable=SC2206 # MODES is a list of words
set -euo pipefail
root=$(realpath "$(dirname "$(realpath "$0")")/../..")
# The four states of the computer next to each other: about 20 s in all.
modes=(${MODES:-setup locked open plain})
if ((${#modes[@]} > 1)); then
    t=$(mktemp -d)
    trap 'rm -rf "$t"' EXIT
    pids=()
    for m in "${modes[@]}"; do
        MODES=$m "$(realpath "$0")" >"$t/$m" 2>&1 &
        pids+=($!)
    done
    fail=0
    for p in "${pids[@]}"; do wait "$p" || fail=1; done
    for m in "${modes[@]}"; do cat "$t/$m"; done
    exit $fail
fi
bin=$(realpath "${ALP_BIN:-$root/target/debug}")
[[ -x $bin/alpd && -x $bin/alpctl ]] || { echo "FAIL: no alpd in $bin (cargo build -p alp-core -p alpctl)" >&2; exit 1; }
w=$(mktemp -d)
as_root=()
[[ $(id -u) = 0 ]] || as_root=(sudo -n)
trap '"${as_root[@]}" rm -rf "$w"' EXIT
mkdir -p "$w/bin" "$w/out"
cp "$bin/alpd" "$bin/alpctl" "$w/bin/"

# One stand-in for every program: it writes its arguments, environment and
# input where the test looks, says it all again as its error, and fails.
cat >"$w/bin/stand-in" <<'S'
#!/usr/bin/python3 -I
import os, select, subprocess, sys
me = os.path.basename(sys.argv[0])
given = b""
if not os.isatty(0):
    while select.select([0], [], [], 0.3)[0]:
        b = os.read(0, 65536)
        if not b:
            break
        given += b
with open("/out/argv.log", "a") as f:
    f.write(repr(sys.argv) + repr({k: v for k, v in os.environ.items()}) + "\n")
if given:
    with open("/out/stdin.log", "ab") as f:
        f.write(me.encode() + b": " + given + b"\n")
if me == "cryptsetup":
    # The index: encrypted (or not), and it opens with the right password.
    if "isLuks" in sys.argv:
        sys.exit(int(open("/out/plain").read()))
    if "--test-passphrase" in sys.argv:
        right, other = open("/out/secrets", "rb").read().split(b"\n")[:2]
        if given == right:
            sys.exit(0)
        # The second one: not "wrong", but a disk that fails, so that alpd
        # passes on what cryptsetup said.
        if given == other:
            os.write(2, b"Device error with " + given + b"\n")
            sys.exit(1)
        os.write(2, b"No key available with this passphrase: " + given + b"\n")
        sys.exit(2)
if me == "openssl" and "passwd" in sys.argv:
    os.write(1, subprocess.run(["/usr/bin/openssl", *sys.argv[1:]], input=given, stdout=-1).stdout)
    sys.exit(0)
if me == "iwctl":
    if "get-networks" in sys.argv:
        print("  Available networks\n----\n  Name   Security   Signal\n----\n    Home   psk   -4000\n")
        sys.exit(0)
    if "show" in sys.argv:
        print("  State   disconnected\n")
        sys.exit(0)
sys.stderr.write(f"{me}: cannot: {sys.argv[1:]}\n")
sys.stderr.flush()
os.write(2, b"was given: " + given + b"\n")
sys.exit(1)
S
chmod +x "$w/bin/stand-in"
for p in iwctl cryptsetup systemctl systemd-run systemd-cryptenroll mkpasswd gocryptfs openssl blkid lsblk sfdisk \
    udevadm btrfs mount umount mountpoint podman setpriv networkctl ip ss journalctl loginctl sync blockdev date \
    timedatectl hostnamectl curl wipefs dd kill unshare stty nft wlr-randr; do
    ln -s stand-in "$w/bin/$p"
done
# `timeout N program`: the program, through the same path.
printf '#!/bin/sh\nshift\nexec "$@"\n' >"$w/bin/timeout"
chmod +x "$w/bin/timeout"

cat >"$w/inside.sh" <<'N'
set -eu
w=$1
mount -t tmpfs none /mnt
mkdir -p /mnt/bin /mnt/out
mount --bind "$w/bin" /mnt/bin
mount --bind "$w/out" /mnt/out
mkdir -p /out && mount --bind "$w/out" /out
cp /etc/group "$w/group"
grep -q '^alp-kiosk:' "$w/group" || echo 'alp-kiosk:x:58411:' >>"$w/group"
grep -q '^www-data:' "$w/group" || echo 'www-data:x:33:' >>"$w/group"
mount --bind "$w/group" /etc/group
for d in /run /var /home /root /boot; do mount -t tmpfs none "$d"; done
mount -t tmpfs none /dev
for n in null:3 zero:5 urandom:9 random:8; do mknod -m 666 "/dev/${n%:*}" c 1 "${n#*:}"; done
mkdir -p /var/lib/alp/live /var/lib/alp-index/alp /var/lib/iwd /run/alp
ip link set lo up
# A computer with a Wi-Fi adapter that was started from the disk sda: its
# first partition is /var/lib/alp, the second the index.
state=$(stat -c %d /var/lib/alp)
mount -t tmpfs none /sys
mkdir -p /sys/class/net/wlan0/wireless /sys/block/sda/device /sys/class/block /sys/firmware/efi/efivars /run/udev/data
echo "Made up" >/sys/block/sda/device/model
echo 125000000 >/sys/block/sda/size
n=1
for part in "alp-state 11111111-0000-4000-8000-000000000001" "alp-index 22222222-0000-4000-8000-000000000002"; do
    mkdir -p "/sys/block/sda/sda$n"
    echo $n >"/sys/block/sda/sda$n/partition"
    echo 8000000 >"/sys/block/sda/sda$n/size"
    [ $n = 1 ] && dev=$((state >> 8)):$((state & 255)) || dev=8:2
    echo "$dev" >"/sys/block/sda/sda$n/dev"
    ln -s "/sys/block/sda/sda$n" "/sys/class/block/sda$n"
    printf 'E:ID_PART_ENTRY_NAME=%s\nE:ID_PART_ENTRY_UUID=%s\nE:ID_PART_ENTRY_TYPE=0\n' $part >"/run/udev/data/b$dev"
    n=$((n + 1))
done
python3 -I -c 'import sys; open(sys.argv[1], "wb").write(b"\7\0\0\0" + (sys.argv[2] + "\0").encode("utf-16-le"))' \
    "/sys/firmware/efi/efivars/$3" 11111111-0000-4000-8000-000000000001
echo 0 >/out/plain
index='partuuid = "22222222-0000-4000-8000-000000000002"'
case $2 in
    setup) ;;
    locked) echo "$index" >/var/lib/alp/live/index.toml ;;
    open) echo "$index" >/var/lib/alp/live/index.toml; mount -t tmpfs none /var/lib/alp-index ;;
    plain) # a password for the screen only, nothing encrypted (ADR 0016)
        printf '%s\nprotection = "console"\n' "$index" >/var/lib/alp/live/index.toml
        echo 1 >/out/plain
        mount -t tmpfs none /var/lib/alp-index
        mkdir -p /var/lib/alp-index/alp
        head -1 /out/secrets | /usr/bin/openssl passwd -6 -stdin >/var/lib/alp-index/alp/console.hash
        ;;
esac
export PATH=/mnt/bin:/usr/bin:/bin ALP_CONSOLE_TCP=127.0.0.1:18411 ALP_UI_DIR=/nonexistent
alpd >/out/alpd.log 2>&1 &
alpd=$!
python3 -I "$w/ask.py" "$2" || echo "ask.py failed" >/out/failed
kill -0 $alpd || echo "alpd ended" >/out/failed
# The key alpd made for itself is a secret too.
[ -s /run/alp/root.token ] && cat /run/alp/root.token >>/out/marks && echo >>/out/marks || echo "no root token" >/out/failed
sed -i '/^$/d' /out/marks
# What it wrote, for the search (the place and the text).
for f in $(find /run /var -type f -size -1024k); do
    printf '== %s\n' "$f"
    cat "$f"
    echo
done >/out/files.log 2>/dev/null
kill $alpd
N

cat >"$w/ask.py" <<'P'
import http.client, json, sys, time
from urllib.parse import quote
PW, NEW, WORDS, TOKEN = open("/out/secrets").read().split("\n")[:4]
mode = sys.argv[1]
words = WORDS.split()
cookie = f"alp_console={TOKEN}"
def ask(method, path, body=None, raw=None, headers=None):
    c = http.client.HTTPConnection("127.0.0.1", 18411, timeout=60)
    h = {"Origin": "http://127.0.0.1:8411", "Host": "127.0.0.1:8411", "Content-Type": "application/json",
         "Cookie": cookie, **(headers or {})}
    data = raw if raw is not None else (None if body is None else json.dumps(body))
    try:
        c.request(method, "/api/v1/" + path, data, h)
        r = c.getresponse()
        t = r.read()
        c.close()
        with open("/out/answers.log", "ab") as f:
            # Not the address as asked: that one is ours.
            f.write(f"{method} {'-' if '%' in path else path} {r.status} ".encode() + t + b"\n")
        global signed
        if path == "live/console/signin" and r.status == 200:
            signed = r.getheader("Set-Cookie", "").split(";")[0]
            with open("/out/marks", "a") as f:
                f.write(signed.split("=")[-1] + "\n")
        return r.status
    except OSError as e:
        with open("/out/answers.log", "a") as f:
            f.write(f"{method} - {type(e).__name__}\n")
for _ in range(100):
    if ask("GET", "live/state"):
        break
    time.sleep(0.1)
else:
    sys.exit("alpd does not answer")
def sign_in():
    global cookie
    if ask("POST", "live/console/signin", {"password": PW}) == 200:
        cookie = signed or cookie
signed = None
sign_in()
# Every route of the source, each with every secret in every field it may have.
routes = json.load(open("/out/routes"))
full = {
    "password": PW, "current": PW, "new": NEW, "new_password": NEW, "old": PW, "words": words, "recovery_key": WORDS,
    "passphrase": PW, "phrase": WORDS, "check": [{"n": 1, "word": words[0]}], "typed": words, "code": TOKEN,
    "token": TOKEN, "confirm": TOKEN, "ssid": "Home", "security": "psk", "protection": "password", "archive_name": "Photos",
    "name": "Photos", "id": TOKEN, "media": TOKEN, "pts": 0, "path": [PW], "search": PW, "relay": f"https://x.example/{TOKEN}",
    "encrypt": True, "disk": TOKEN, "disks": [TOKEN], "partuuid": TOKEN, "qr_text": "ALPARCHIVE-RECOVERY:" + "-".join(words),
    "address": PW, "mode": "manual", "gateway": PW, "dns": [PW], "zone": PW, "lines": [PW], "serial": TOKEN,
    "disk_id": TOKEN, "partuuids": [TOKEN], "erase": True,
}
slow = {"wifi/connect"}
last = ("console/", "reset/", "power/", "archive/", "password/", "unlock", "install/")
for r in sorted(routes, key=lambda r: (r.startswith(last), r)):
    if ask("POST", "live/" + r, full) == 401:
        sign_in()
        ask("POST", "live/" + r, full)
    if r in slow:
        continue
    # A value of the wrong kind, a secret as a name, a cut-off text.
    ask("POST", "live/" + r, {k: ([v] if isinstance(v, str) else str(v)) for k, v in full.items()})
    ask("POST", "live/" + r, {PW: PW, TOKEN: WORDS})
    ask("POST", "live/" + r, raw='{"password": "' + PW)
    ask("POST", "live/" + r, raw=PW)
    ask("GET", f"live/{r}?password={quote(PW)}&token={TOKEN}")
# In the wrong field: a password as the name of a network, of the archive.
ask("POST", "live/wifi/connect", {"ssid": PW, "security": "psk", "password": NEW})
ask("POST", "live/archive/name", {"name": PW, "password": PW})
ask("POST", "live/password/setup", {"password": PW, "archive_name": PW + "\n"})
# A second disk: the words as one text, and a disk that is not there.
sign_in()
for w in (WORDS, NEW):
    ask("POST", "live/archive/disk/add", {**full, "words": w, "passphrase": NEW})
ask("GET", quote(PW))
ask("POST", "live/console/signin", {"password": PW}, headers={"Host": TOKEN})
ask("POST", "live/console/signin", {"password": PW}, headers={"Origin": "http://" + TOKEN})
ask("POST", "live/console/signin", {"password": NEW})
ask("POST", "live/password/check", {"password": NEW})
time.sleep(3)
P

# Made up for this test, never used anywhere. The words are no valid code.
printf '%s\n' 'Zq7Marker Password-é' 'Zq8Marker/New+Password' \
    'zqabandon zqability zqable zqabout zqabove zqabsent zqabsorb zqabstract zqabsurd zqabuse zqaccess zqaccident' \
    'zq7markertoken0123456789abcdef' >"$w/out/secrets"
python3 -I - "$root" "$w/out" <<'P'
import base64, json, pathlib, re, sys, urllib.parse
src = pathlib.Path(sys.argv[1], "crates/alp-core/src/live_api.rs").read_text()
i = src.index('"console/signin" if post')
near = src[src.rindex("match", 0, i):i + 40000]
routes = sorted(set(re.findall(r'"([a-z-]+(?:/[a-z0-9-]+)+)"(?=[^\n]*(?:if post|=>|\|))', src[:i + 60000]))
                | {"unlock", "install/words/commit", "faces/on", "faces/off", "log/save"})
out = pathlib.Path(sys.argv[2])
(out / "routes").write_text(json.dumps(routes))
s = (out / "secrets").read_text().split("\n")[:4]
marks = set()
for t in [*s, s[2].replace(" ", "-"), *s[2].split()]:
    b = t.encode()
    marks |= {t, base64.b64encode(b).decode()[:-4], b.hex(), urllib.parse.quote(t), json.dumps(t)[1:-1], t[:14],
              ", ".join(str(x) for x in b)}  # {:?} of the bytes
(out / "marks").write_text("\n".join(sorted(m for m in marks if len(m) >= 6)) + "\n")
print(len(routes), "routes")
P

fail=0
bad() { echo "FAIL: $1" >&2; fail=1; }
var=$(sed -n 's/^ *"\(LoaderDevicePartUUID-[^"]*\)";*$/\1/p; s/.*LOADER_DEVICE_VAR.*"\(Loader[^"]*\)".*/\1/p' "$root/crates/alp-hw/src/inspect.rs" | head -1)
[[ -n $var ]] || bad "the start partition's variable was not found in inspect.rs"
for mode in "${modes[@]}"; do
    rm -f "$w"/out/{argv,stdin,alpd,answers,files}.log "$w/out/failed"
    touch "$w"/out/{argv,stdin,alpd,answers,files}.log
    "${as_root[@]}" timeout 240 unshare --mount --net --pid --fork --mount-proc sh "$w/inside.sh" "$w" "$mode" "$var"
    [[ -e $w/out/failed ]] && bad "$mode: $(cat "$w/out/failed"): $(tail -3 "$w/out/alpd.log")"
    for f in alpd argv answers; do
        if grep -qiFf "$w/out/marks" "$w/out/$f.log"; then
            bad "$mode: a secret is in ${f}.log: $(grep -iFf "$w/out/marks" "$w/out/$f.log" | cut -c1-300 | sort | uniq -c | sort -rn | head -5)"
        else
            echo "ok:   $mode: no secret in $f.log ($(wc -l <"$w/out/$f.log") lines)"
        fi
    done
    # The files that are there to hold a secret (root only, ADR 0062).
    awk '/^== /{f=$2} {print f": "$0}' "$w/out/files.log" |
        grep -vE '^(/var/lib/iwd/[^:]*\.psk|/run/alp/root\.token): ' | grep -iFf "$w/out/marks" >"$w/found" || true
    [[ -s $w/found ]] && bad "$mode: a secret is in a file: $(cut -c1-200 "$w/found" | head -5)" ||
        echo "ok:   $mode: no secret in the files alpd wrote ($(grep -c '^== ' "$w/out/files.log"))"
    echo "note: $mode: answers: $(awk '{print $3}' "$w/out/answers.log" | sort | uniq -c | tr '\n' ' '); programs given a secret on their input: $(grep -aiFf "$w/out/marks" "$w/out/stdin.log" | cut -d: -f1 | sort | uniq -c | tr '\n' ' ')"
    [[ -n ${KEEP:-} ]] && cp -r "$w/out" "$KEEP-$mode"
done
exit $fail
