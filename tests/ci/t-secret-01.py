# SPDX-License-Identifier: AGPL-3.0-or-later
"""T-SECRET-01, inside the container of t-fileman-01.sh, after its own test:
the Secret folder is made, locked, opened and closed through the real alpd in
its real unit, on every file system an archive can be on."""
import json, os, pathlib, re, socket, subprocess, sys, time

P = pathlib.Path
PW, OWN = "screen-password-1", "nine char"
FILES = P("/var/lib/alp-pool/files")
failed = 0
cookie = None


def check(what, ok, more=""):
    global failed
    print(("ok:   " if ok else "FAIL: ") + what + ("" if ok or more == "" else f" ({more})"), flush=True)
    failed |= not ok
    return ok


def run(*a, check=True):
    r = subprocess.run([str(x) for x in a], capture_output=True, text=True)
    if check and r.returncode:
        sys.exit(f"FAIL: {a}: {r.stderr.strip()}")
    return r.stdout.strip()


def wait(f, secs=60):
    end = time.time() + secs
    while time.time() < end:
        try:
            if v := f():
                return v
        except (OSError, ValueError):
            pass
        time.sleep(0.3)
    return None


def api(path, body=None):
    global cookie
    s = socket.socket(socket.AF_UNIX)
    s.settimeout(180)
    s.connect("/run/alp/api/console.sock")
    d = json.dumps(body).encode() if body is not None else b""
    s.sendall((f"{'GET' if body is None else 'POST'} /api/v1/live/{path} HTTP/1.1\r\nHost: 127.0.0.1:8411\r\n"
               f"Origin: http://127.0.0.1:8411\r\nContent-Type: application/json\r\nCookie: {cookie}\r\n"
               f"Content-Length: {len(d)}\r\n\r\n").encode() + d)
    r = b""
    while c := s.recv(65536):
        r += c
    head, _, text = r.partition(b"\r\n\r\n")
    if m := re.search(rb"Set-Cookie: ([^;]+)", head):
        cookie = m[1].decode()
    return int(head.split()[1]), json.loads(text)


def phase():
    return api("state")[1]["secret"]["phase"]


def mounted():
    return any(l.split()[4] == "/run/alp/secret" for l in P("/proc/self/mountinfo").read_text().splitlines())


LOG = P("/out/alpd-secret.log")
print("--- ", run("gocryptfs", "-version"))
run("systemctl", "stop", "alpd.service", check=False)
# The unit of the image; only what it says goes to a file here.
P("/run/systemd/system/alpd.service").write_text(
    P("/usr/lib/systemd/system/alpd.service").read_text().replace("ExecStart=", f"StandardError=append:{LOG}\nExecStart=", 1))
run("systemctl", "daemon-reload")
for fs, mk, opts in (("btrfs", ["mkfs.btrfs", "-q"], []), ("ext4", ["mkfs.ext4", "-q"], []),
                     ("exfat", ["mkfs.exfat"], []), ("ntfs3", ["mkfs.ntfs", "-q", "-F", "-f"], ["-t", "ntfs3"])):
    if fs not in P("/proc/filesystems").read_text().split():
        check(f"{fs}: this computer has it", fs == "ntfs3", "missing")
        continue
    LOG.write_text("")
    img = P(f"/tmp/img/secret-{fs}")
    run("truncate", "-s", "600M", img)
    run(*mk, img)
    run("mount", "-o", "loop", *opts, img, FILES)
    run("systemctl", "start", "alpd.service")
    ok = bool(wait(lambda: api("state")[0] == 200)) and api("console/signin", {"password": PW})[0] == 200
    if not check(f"{fs}: alpd answers and the password signs in", ok):
        sys.exit(LOG.read_text()[-3000:])
    check(f"{fs}: there is none", phase() == "none", phase())
    s, v = api("secret/create", {"password": PW})
    check(f"{fs}: not with the ALP-OS Password", v.get("error", {}).get("key") == "secret.password_same", (s, v))
    check(f"{fs}: the log says why", "making it was refused: secret.password_same" in LOG.read_text())
    t = time.time()
    s, v = api("secret/create", {"password": OWN})
    if check(f"{fs}: it is made", s == 200, (s, v)):
        print(f"      in {time.time() - t:.1f} s")
        check(f"{fs}: it is open", phase() == "open" and mounted(), phase())
        s, v = api("secret/list", {"path": []})
        check(f"{fs}: its files can be listed", s == 200 and v.get("files") == [], (s, v))
        s, v = api("secret/lock", {})
        check(f"{fs}: it locks", s == 200 and bool(wait(lambda: phase() == "locked" and not mounted())), (s, v, phase()))
        s, v = api("secret/unlock", {"password": "not the one"})
        check(f"{fs}: another password does not open it", v.get("error", {}).get("key") == "password.wrong", (s, v))
        s, v = api("secret/unlock", {"password": OWN})
        check(f"{fs}: its own does", s == 200 and phase() == "open", (s, v))
        api("secret/lock", {})
        wait(lambda: not mounted())
    print("--- alpd:", *[l for l in LOG.read_text().splitlines() if "ecret" in l], sep="\n")
    check(f"{fs}: no password in the log", OWN not in LOG.read_text() and PW not in LOG.read_text())
    run("systemctl", "stop", "alpd.service")
    run("umount", FILES)
if failed:
    print("--- systemd:", run("journalctl", "-n", "60", "--no-pager", check=False))
print("FAIL: T-SECRET-01" if failed else "PASS: T-SECRET-01")
sys.exit(failed)
