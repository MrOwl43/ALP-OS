#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# T-PHONEPW-01 (ADR 0073): every phone signs in to the gallery with a password
# of its own. The real alpd and alp-live-tls, the image's own nginx.conf on its
# own ports and test phones with real certificates; only the photo service is a
# stand-in (accounts, sign-ins, sessions, keys), and systemctl.
#
# Checks: an index from before gets a family password nobody knows, and its
# phones stay signed in; two paired phones get different passwords, each good
# only with that phone's certificate, at home and at the tunnel door; without
# pairing a password from the screen lets one phone in, once; removing a phone
# ends its password and its sign-in and touches no other phone; alpd learns
# which phone sent each upload (ADR 0077); a family
# password changed behind alpd's back is set again; what a phone typed never
# reaches the photo service, and no password is in a log.
#
# Everything runs in namespaces of its own with an empty /run, /var and /sys.
# Needs root or passwordless sudo, nginx, openssl, curl, python3, iproute2,
# util-linux; alpd from `cargo build -p alp-core` (ALP_BIN, default target/debug).
set -euo pipefail
root=$(realpath "$(dirname "$(realpath "$0")")/../..")
bin=$(realpath "${ALP_BIN:-$root/target/debug}")
[[ -x $bin/alpd ]] || { echo "FAIL: no alpd in $bin (cargo build -p alp-core)" >&2; exit 1; }
as_root=()
[[ $(id -u) = 0 ]] || as_root=(sudo -n)
w=$(mktemp -d)
trap '"${as_root[@]}" rm -rf "$w"' EXIT
mkdir -p "$w/bin" "$w/out" "$w/nginx" "$w/share" "$w/lib"
cp "$bin/alpd" "$w/bin/"
cp "$root"/image/extra/etc/nginx/* "$w/nginx/"
# A CI machine may have no IPv6.
sed -i "/listen \[::\]/d" "$w/nginx/nginx.conf"
[[ -e /etc/nginx/mime.types ]] && cp /etc/nginx/mime.types "$w/nginx/"
cp "$root/image/extra/usr/lib/alp/alp-live-tls" "$w/lib/"
cp -r "$root/image/extra/usr/share/alp/." "$w/share/"
cat >"$w/bin/systemctl" <<'S'
#!/bin/sh
case "$*" in
    *reload*nginx*) exec nginx -s reload ;;
    "try-restart nginx"*)
        nginx -s stop
        while [ -e /run/nginx.pid ]; do sleep 0.1; done
        exec nginx -c /etc/nginx/nginx.conf ;;
    "is-active "*nginx*) exit 0 ;;
esac
exit 1
S
# No other program of the computer is started: they are not what is tested.
for p in cryptsetup podman systemd-run btrfs iwctl networkctl journalctl loginctl wlr-randr dd; do
    printf '#!/bin/sh\nexit 1\n' >"$w/bin/$p"
done
chmod +x "$w"/bin/*

cat >"$w/inside.sh" <<'N'
set -eu
w=$1
mkdir -p /mnt; mount -t tmpfs none /mnt
mkdir -p /mnt/w && mount --bind "$w" /mnt/w
w=/mnt/w
cp /etc/group "$w/group"
grep -q '^alp-kiosk:' "$w/group" || echo 'alp-kiosk:x:58411:' >>"$w/group"
grep -q '^www-data:' "$w/group" || echo 'www-data:x:33:' >>"$w/group"
mount --bind "$w/group" /etc/group
mkdir -p /etc/nginx /usr/lib/alp /usr/share/alp
mount --bind "$w/nginx" /etc/nginx
mount --bind "$w/lib" /usr/lib/alp
mount --bind "$w/share" /usr/share/alp
for d in /run /var; do mount -t tmpfs none "$d"; done
mkdir -p /var/lib/alp && mount -t tmpfs none /var/lib/alp
state=$(stat -c %d /var/lib/alp)
mkdir -p /var/lib/alp/live /var/lib/alp-index /var/lib/alp-pool/files /var/log/nginx /var/lib/nginx /run/alp
mount -t tmpfs none /var/lib/alp-index
mount -t tmpfs none /var/lib/alp-pool/files
ip link set lo up
ip link add eth0 type veth peer name home0
ip addr add 192.168.77.5/24 dev eth0
ip link set eth0 up
ip link set home0 up
mount -t tmpfs none /sys
mkdir -p /sys/class/net/eth0/device /sys/block/sda/device /sys/class/block /sys/firmware/efi/efivars /run/udev/data
# Started from the disk sda: its first partition is /var/lib/alp, the second
# the index, not encrypted, with a password for the screen (as in T-NOLOG-02).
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
    "/sys/firmware/efi/efivars/$2" 11111111-0000-4000-8000-000000000001
printf 'partuuid = "22222222-0000-4000-8000-000000000002"\nprotection = "console"\n' >/var/lib/alp/live/index.toml
printf 'partuuid = "33333333-0000-4000-8000-000000000003"\nfs_uuid = "made-up"\nformat = "plain"\narchive_id = "made-up"\n' >/var/lib/alp/live/archive.toml
mkdir -p /var/lib/alp-index/alp
echo screen-password-1 | openssl passwd -6 -stdin >/var/lib/alp-index/alp/console.hash
echo 1 >/sys/class/net/eth0/carrier
export PATH=$w/bin:/usr/sbin:/usr/bin:/sbin:/bin
exec python3 -I "$w/test.py"
N

cat >"$w/test.py" <<'PY'
import http.server, json, os, re, socket, ssl, subprocess, sys, threading, time, urllib.parse
W = "/mnt/w"
SECRETS = "/var/lib/alp-index/alp/immich"
MAIL = "family@alparchive.local"
OLD = "sharedpass23"
fail = 0
def check(what, ok, more=""):
    global fail
    print(("ok:   " if ok else "FAIL: ") + what + ("" if ok or not more else f" ({more})"), flush=True)
    fail |= not ok

# --- the photo service: what alpd uses of it.
class Photos:
    lock = threading.Lock()
    users = {"admin": {"email": "admin@alparchive.local", "pw": "x"}, "fam": {"email": MAIL, "pw": OLD}}
    keys = {"adminkey": "admin", "famkey": "fam"}
    sessions = {}   # id: {token, user, model}
    typed = []      # every password sent to a sign-in
    n = 0
    asked = 0
P = Photos
def new_session(user, model):
    P.n += 1
    s = {"token": f"tok{P.n:04d}", "user": user, "model": model}
    P.sessions[f"{P.n:08x}-0000"] = s
    return s
old_phone = new_session("fam", "Old phone")
class H(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def log_message(self, *a): pass
    def say(self, status, v, headers=()):
        b = json.dumps(v).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(b)))
        for k, x in headers: self.send_header(k, x)
        self.end_headers()
        self.wfile.write(b)
    def who(self):
        if (k := self.headers.get("x-api-key")) in P.keys: return P.keys[k], None
        t = (self.headers.get("Authorization") or "").removeprefix("Bearer ")
        for i, s in P.sessions.items():
            if s["token"] == t: return s["user"], i
        return None, None
    def do(self):
        n = int(self.headers.get("Content-Length") or 0)
        m, p = self.command, self.path.split("?")[0]
        b = self.rfile.read(n) if n else b""
        b = {} if p == "/api/assets" else json.loads(b or b"{}")
        with P.lock:
            if p == "/api/server/ping": return self.say(200, {"res": "pong"})
            if p == "/api/auth/login":
                P.typed.append(b.get("password"))
                for i, u in P.users.items():
                    if (u["email"], u["pw"]) == (b.get("email"), b.get("password")):
                        s = new_session(i, self.headers.get("deviceModel") or "")
                        return self.say(201, {"accessToken": s["token"], "userEmail": u["email"]},
                                        [("Set-Cookie", f"immich_access_token={s['token']}; Path=/; HttpOnly"),
                                         ("Set-Cookie", "immich_auth_type=password; Path=/")])
                return self.say(401, {"message": "Incorrect email or password", "statusCode": 401})
            me, sid = self.who()
            if not me: return self.say(401, {"message": "Authentication required", "statusCode": 401})
            if p == "/api/auth/logout":
                P.sessions.pop(sid, None); return self.say(200, {})
            if p == "/api/assets" and m == "POST": return self.say(201, {"id": "x", "status": "created"})
            if p == "/api/sessions" and m == "GET":
                P.asked += 1
                return self.say(200, [{"id": i, "deviceType": s["model"], "deviceOS": "Android", "appVersion": "3.3.3", "current": i == sid,
                                       "updatedAt": "2026-12-24T00:00:00.000Z"} for i, s in P.sessions.items() if s["user"] == me])
            if p == "/api/users/me": return self.say(200, {"id": me, "email": P.users[me]["email"]})
            if p == "/api/api-keys":
                if m == "GET": return self.say(200, [])
                P.n += 1; P.keys[f"key{P.n}"] = me
                return self.say(201, {"secret": f"key{P.n}"})
            if p == "/api/admin/users" and me == "admin":
                return self.say(200, [{"id": i, "email": u["email"]} for i, u in P.users.items()])
            if x := re.fullmatch(r"/api/admin/users/(\w+)", p):
                P.users[x[1]]["pw"] = b["password"]; return self.say(200, {"id": x[1]})
            if x := re.fullmatch(r"/api/admin/users/(\w+)/sessions", p):
                return self.say(200, [{"id": i, "deviceType": s["model"], "deviceOS": "Android", "appVersion": "3.3.3",
                                       "updatedAt": "2026-12-24T00:00:00.000Z"} for i, s in P.sessions.items() if s["user"] == x[1]])
            if (x := re.fullmatch(r"/api/sessions/([0-9a-f-]+)", p)) and m == "DELETE":
                return self.say(200 if P.sessions.pop(x[1], None) else 404, {})
        self.say(404, {})
    do_GET = do_POST = do_PUT = do_DELETE = do
threading.Thread(target=http.server.ThreadingHTTPServer(("127.0.0.1", 2283), H).serve_forever, daemon=True).start()

# --- an index of 0.3.5: one password for all phones.
os.makedirs(SECRETS, mode=0o700)
for f, v in {"admin-api-key": "adminkey", "family-api-key": "famkey", "phone-password": OLD, "family-has-phone-password": "1"}.items():
    open(f"{SECRETS}/{f}", "w").write(v + "\n")

log = open(f"{W}/out/alpd.log", "w")
alpd = subprocess.Popen(["alpd"], stdout=log, stderr=log)
cookie = None
def console(path, body=None):
    global cookie
    s = socket.socket(socket.AF_UNIX); s.settimeout(60); s.connect("/run/alp/api/console.sock")
    d = json.dumps(body).encode() if body is not None else b""
    s.sendall((f"{'GET' if body is None else 'POST'} /api/v1/live/{path} HTTP/1.1\r\nHost: 127.0.0.1:8411\r\nOrigin: http://127.0.0.1:8411\r\n"
               f"Content-Type: application/json\r\nCookie: {cookie}\r\nContent-Length: {len(d)}\r\n\r\n").encode() + d)
    r = b""
    while c := s.recv(65536): r += c
    head, _, text = r.partition(b"\r\n\r\n")
    if path == "console/signin":
        cookie = re.search(rb"Set-Cookie: ([^;]+)", head)[1].decode()
    return int(head.split()[1]), json.loads(text)
def wait(what, f, secs=60, why=()):
    end = time.time() + secs
    while time.time() < end:
        try:
            if v := f(): return v
        except (OSError, ValueError): pass
        time.sleep(0.3)
    check(what, False, f"waited too long {why}")
    print(open(f"{W}/out/alpd.log").read()[-3000:]); sys.exit(1)
wait("alpd answers", lambda: console("state")[0] == 200)
console("console/signin", {"password": "screen-password-1"})
subprocess.run(["/usr/lib/alp/alp-live-tls", "192.168.77.5"], check=True, stdout=subprocess.DEVNULL)
TLS = "/var/lib/alp-index/alp/tls"
# Not strict: phones without pairing may come (the default).
open("/run/alp/pairing-mode.conf", "w").write("set $alp_strict 0;\n")
ng = open(f"{W}/out/nginx.err", "w")
if subprocess.run(["nginx", "-c", "/etc/nginx/nginx.conf"], stderr=ng).returncode:
    sys.exit("FAIL: nginx does not start: " + open(f"{W}/out/nginx.err").read())

n = 10
def http_(url, body=None, phone=None, token=None, model="Test", source=None, headers=()):
    """As a phone; every call from an address of its own (nginx limits sign-ins per address)."""
    global n
    n += 1
    a = ["curl", "-sk", "-m", "30", "--interface", source or f"127.0.0.{n}", "-w", "\n%{http_code}", "-H", f"deviceModel: {model}"]
    if body is not None: a += ["-H", "Content-Type: application/json", "-d", json.dumps(body)]
    if phone: a += ["--cert", f"{W}/{phone}.crt", "--key", f"{W}/{phone}.key"]
    if token: a += ["-H", f"Authorization: Bearer {token}"]
    for h in headers: a += ["-H", h]
    t, _, code = subprocess.run(a + [url], capture_output=True, text=True).stdout.rpartition("\n")
    try: v = json.loads(t)
    except ValueError: v = {}
    return int(code or 0), v
HOME, DOOR, PLAIN = "https://127.0.0.1", "https://127.0.0.1:8414", "http://127.0.0.1"
def sign_in(pw, phone=None, base=HOME, **k):
    return http_(base + "/api/auth/login", {"email": MAIL, "password": pw}, phone, **k)
def works(token, phone=None, base=HOME):
    return http_(base + "/api/users/me", None, phone, token)[0] == 200

# --- from 0.3.5 to now.
wait("the family account gets its password", lambda: os.path.exists(f"{SECRETS}/family-has-own-password"))
inner = open(f"{SECRETS}/family-account-password").read().strip()
check("the family account has a password nobody was shown", len(inner) == 48 and P.users["fam"]["pw"] == inner)
check("the one password of all phones is gone", not os.path.exists(f"{SECRETS}/phone-password") and sign_in(OLD)[0] == 401)
check("a phone signed in from before stays signed in", works(old_phone["token"]))

# --- two phones pair.
def pair(name):
    last = []
    def code():
        last[:] = [console("pair/open", {})]
        return last[0][0] == 200 and last[0]
    s, v = wait(f"{name}: a pairing code", code, why=last)
    tok = urllib.parse.parse_qs(urllib.parse.urlsplit(v["uri"]).query)["t"][0]
    csr = subprocess.run(["openssl", "req", "-new", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-noenc",
                          "-keyout", f"{W}/{name}.key", "-subj", "/CN=phone"], capture_output=True, text=True).stdout
    s, v = http_(HOME + "/alp/pair/v1/request", {"token": tok, "name": name, "model": name, "csr": csr})
    rid = v["id"]
    before = http_(HOME + "/alp/pair/v1/status", {"id": rid})[1]
    s, v = console("pair/approve", {"id": rid})
    serial = v["device"]["serial"]
    screen = console("phone/pair", {"serial": serial})[1]["password"]
    got = wait(f"{name}: approved", lambda: (r := http_(HOME + "/alp/pair/v1/status", {"id": rid})[1]).get("state") == "approved" and r)
    open(f"{W}/{name}.crt", "w").write(got["certificate"])
    check(f"{name}: no password before the approval", "sign_in" not in before)
    check(f"{name}: the screen and the phone get the same password", screen and got["sign_in"]["password"] == screen)
    check(f"{name}: the device list holds no password", "signin" not in v["device"] and screen not in json.dumps(console("state")[1]))
    return serial, screen, rid
a, pa, ra = pair("A")
b, pb, rb = pair("B")
check("the two phones have different passwords", pa != pb and OLD not in (pa, pb))
reg = open(f"{TLS}/devices.jsonl").read()
check("the register holds hashes, no password", reg.count('"signin":"$6$') == 2 and pa not in reg and pb not in reg)

s, v = sign_in(pa, "A", model="Pixel")
ta = v.get("accessToken")
check("A signs in with its password", s == 201 and works(ta, "A"), s)
check("its sign-in is linked to its pairing", any(x["model"] == f"Pixel #alp-{a}" for x in P.sessions.values()))
s, v = sign_in(pb, "B")
tb = v.get("accessToken")
check("B signs in with its password", s == 201 and works(tb, "B"), s)
check("A cannot use B's password", sign_in(pb, "A")[0] == 401)
check("A's password without A's certificate is refused", sign_in(pa)[0] == 401)
check("a made-up serial is not believed", sign_in(pa, headers=[f"X-Alp-Serial: {a}"])[0] == 401)
check("the same on port 80", sign_in(pa, base=PLAIN, headers=[f"X-Alp-Serial: {a}"])[0] == 401)
check("a wrong password is refused", sign_in("wrong", "A")[0] == 401 and sign_in("", "A")[0] == 401)
check("the family account's own password is refused", sign_in(inner)[0] == 401)
s, v = sign_in(pa, "A", DOOR)
check("A signs in away from home (the tunnel door)", s == 201 and works(v.get("accessToken"), "A", DOOR), s)
check("B's password is refused at the tunnel door", sign_in(pb, "A", DOOR)[0] == 401)

# --- addresses that nginx and the photo service read differently.
def raw(port, line, tls):
    s = socket.create_connection(("127.0.0.1", port), 20)
    if tls:
        c = ssl.create_default_context(); c.check_hostname = False; c.verify_mode = ssl.CERT_NONE
        c.load_cert_chain(f"{W}/B.crt", f"{W}/B.key")
        s = c.wrap_socket(s)
    b = b'{"email":"x","password":"direct"}'
    s.sendall(line + b" HTTP/1.1\r\nHost: x\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: %d\r\n\r\n" % len(b) + b)
    r = b""
    try:
        while c := s.recv(65536): r += c
    except OSError: pass
    return int(r.split()[1]) if r else 0
odd = [rb"POST /api/auth\login#", rb"POST /api/auth/login\#", rb"POST /api/auth/login#", rb"POST /api/api-keys\#", rb"POST /api/trash\empty#", rb"PUT /api\users\me",
       b"POST /api/auth/login\xa0", b"POST /api/auth/login?a#b"]
for port, tls in ((443, True), (8414, True), (80, False), (8412, False)):
    got = [raw(port, l, tls) for l in odd]
    check(f"port {port} refuses odd addresses", got == [400] * len(odd), got)
check("a backslash after the ? is let through", raw(443, rb"GET /api/users/me?q=a\b", True) == 401)
check("none of them reached the photo service", "direct" not in P.typed)
# A trash by another name (audit of 0.3.65): refused at every way in.
trash = [rb"POST /api/duplicates/resolve", rb"POST /api/Duplicates/Resolve/", rb"POST /api/workflows", rb"PUT /api/plugins/x"]
for port, tls in ((443, True), (8414, True), (80, False), (8412, False)):
    got = [raw(port, l, tls) for l in trash]
    check(f"port {port} refuses the other ways to the trash", got == [403] * len(trash), got)

# --- a phone without pairing.
offer = lambda: console("phone/pair", {})[1]["password"]
one = offer()
check("the screen shows the same password until it is used", one == offer() and one not in (pa, pb))
s, v = sign_in(one, base=PLAIN, model="Immich app", source="127.0.0.200")
t1 = v.get("accessToken")
check("a phone without pairing signs in with it", s == 201 and works(t1, base=PLAIN), s)
check("another phone cannot use it again", sign_in(one, base=PLAIN, model="Other")[0] == 401)
s, v = sign_in(one, base=PLAIN, model="Immich app", source="127.0.0.200")
t2 = v.get("accessToken")
check("the same phone may repeat; its first sign-in ends", s == 201 and works(t2) and not works(t1), s)
two = offer()
check("the next phone gets a new password", two != one)
sid = next(i for i, s in P.sessions.items() if s["token"] == t2)
s, v = console("phone/devices/remove", {"id": sid})
check("the phone without pairing is removed", s == 200 and not works(t2), v)
check("it cannot repeat its password", sign_in(one, base=PLAIN, model="Immich app", source="127.0.0.200")[0] == 401)
check("the password for the next phone stays", offer() == two)
s, v = sign_in(two, base=PLAIN, model="Immich app")
t2 = v.get("accessToken")
check("the next phone signs in", s == 201 and works(t2), s)
two = offer()
# --- the family password changed behind alpd's back (a restored database).
P.users["fam"]["pw"] = "something else"
s, v = sign_in(pa, "A")
check("a changed family password is set again by itself", s == 201 and P.users["fam"]["pw"] == inner, s)

# --- several phones at once after such a change: set again only once.
# (Two keys each time: the gallery's and its live line's.)
P.users["fam"]["pw"] = "something else"
keys = len(P.keys)
got = []
ts = [threading.Thread(target=lambda: got.append(sign_in(pb, "B")[0])) for _ in range(4)]
for t in ts: t.start()
for t in ts: t.join()
check("four sign-ins at once after such a change", got == [201] * 4 and len(P.keys) == keys + 2, (got, len(P.keys) - keys))

# --- which phone sent a photo (ADR 0077): with a certificate, away from home,
# without pairing on both doors; not what was refused.
SENT = "/var/lib/alp-index/alp/gallery.sent"
def send(size, phone=None, token=None, base=HOME, headers=()):
    open(f"{W}/photo", "wb").write(os.urandom(size))
    a = ["curl", "-sk", "-m", "30", "-o", "/dev/null", "-w", "%{http_code} %{size_upload}", "-F", f"assetData=@{W}/photo"]
    if phone: a += ["--cert", f"{W}/{phone}.crt", "--key", f"{W}/{phone}.key"]
    if token: a += ["-H", f"Authorization: Bearer {token}"]
    for h in headers: a += ["-H", h]
    code, length = subprocess.run(a + [base + "/api/assets"], capture_output=True, text=True).stdout.split()
    return int(code), int(length)
def noted(): return [l.split() for l in open(SENT).read().split("\n") if l] if os.path.exists(SENT) else []
start = time.time()
sent = [send(300000, "A", ta), send(200000, "B", tb, DOOR), send(5000, None, t2), send(4000, None, t2, PLAIN)]
check("four uploads arrive", [c for c, _ in sent] == [201] * 4, sent)
check("a refused upload is refused", send(6000, None, "wrong")[0] == 401)
# An upload that breaks off is written down too, so that alpd forgets it.
lines = lambda: open("/run/alp/uploads.log").read().count("\n")
was = lines()
c = ssl.create_default_context(); c.check_hostname = False; c.verify_mode = ssl.CERT_NONE
s = c.wrap_socket(socket.create_connection(("127.0.0.1", 443)))
s.sendall(f"POST /api/assets HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {t2}\r\nContent-Length: 90000\r\n\r\nhalf".encode())
time.sleep(1); s.close()
wait("the end of a broken-off upload is written down", lambda: lines() > was, 15)
check("a made-up serial changes nothing", send(7000, None, t2, headers=[f"X-Alp-Serial: {a}", "X-Alp-Request: " + "0" * 32])[0] == 201)
got = wait("the uploads are noted", lambda: len(noted()) >= 5 and noted())
app = "Immich%20app"
want = [(str(l), who) for (_, l), who in zip(sent, ("A", "B", app, app))]
check("each with its phone and its length", [(l, p) for _, l, p in got][:4] == want and got[4][2] == app and len(got) == 5, (got, want))
check("and when", all(start - 2 <= int(t) <= time.time() + 2 for t, _, _ in got))
check("the photo service is asked once whose a sign-in is", P.asked == 1, P.asked)
os.rename("/run/alp/api/phone.sock", "/run/alp/api/away")
check("an upload does not need alpd", send(3000, "B", tb)[0] == 201)
os.rename("/run/alp/api/away", "/run/alp/api/phone.sock")
check("no sign-in is written down", not any(t in open(f).read() for t in (ta, tb, t2) for f in (SENT, "/run/alp/uploads.log")))

# --- A is removed.
s, v = console("pair/revoke", {"serial": a})
check("A is removed", s == 200, v)
time.sleep(2)
check("A's certificate is refused", sign_in(pa, "A")[0] == 403 and not works(ta, "A"))
was = lines()
check("its upload is refused", send(2000, "A", tb)[0] == 403)
time.sleep(1)
check("what nginx refused itself is not written down", lines() == was, (was, lines()))
check("A's password is refused without it too", sign_in(pa)[0] == 401 and sign_in(pa, base=PLAIN)[0] == 401)
check("A's sign-ins are over", not works(ta) and not any(f"#alp-{a}" in x["model"] for x in P.sessions.values()))
check("A can no longer ask for its password", "sign_in" not in http_(HOME + "/alp/pair/v1/status", {"id": ra})[1])
check("B stays signed in and its password stays good", works(tb, "B") and sign_in(pb, "B")[0] == 201)
check("the phones from before stay signed in", works(old_phone["token"]) and works(t2))
again = console("phone/pair", {"serial": a})[1]["password"]
check("the screen no longer has A's password", again != pa)

# --- an older system ran in between: it made one password for all again.
alpd.kill(); alpd.wait()
P.users["fam"]["pw"] = OLD
for f, v in {"phone-password": OLD, "family-has-phone-password": "1"}.items():
    open(f"{SECRETS}/{f}", "w").write(v + "\n")
alpd = subprocess.Popen(["alpd"], stdout=log, stderr=log)
wait("alpd answers again", lambda: console("state")[0] == 200)
wait("the family account gets its own password again", lambda: P.users["fam"]["pw"] == inner)
wait("the old files are gone", lambda: not os.path.exists(f"{SECRETS}/phone-password"))
check("the shared password is refused again", sign_in(OLD)[0] == 401 and not os.path.exists(f"{SECRETS}/family-has-phone-password"))
check("B's password still works", sign_in(pb, "B")[0] == 201)

# --- nothing leaks.
check("the photo service never saw what a phone typed", not {pa, pb, one, two, "wrong"} & set(P.typed))
log.flush()
logs = open(f"{W}/out/alpd.log").read() + open(f"{W}/out/nginx.err").read()
check("no password in a log", not any(x in logs for x in (pa, pb, one, two, inner, OLD)))
check("a refused sign-in is in the log", "a sign-in with a wrong password was refused" in logs)
check("alpd still runs", alpd.poll() is None)
if fail: print("--- alpd\n" + logs[-3000:])
alpd.kill()
sys.exit(1 if fail else 0)
PY

var=$(sed -n 's/^ *"\(LoaderDevicePartUUID-[^"]*\)";*$/\1/p; s/.*LOADER_DEVICE_VAR.*"\(Loader[^"]*\)".*/\1/p' "$root/crates/alp-hw/src/inspect.rs" | head -1)
"${as_root[@]}" timeout 240 unshare --mount --net --pid --fork --mount-proc sh "$w/inside.sh" "$w" "$var" ||
    { echo "FAIL: T-PHONEPW-01" >&2; exit 1; }
echo "PASS: T-PHONEPW-01"
