# SPDX-License-Identifier: AGPL-3.0-or-later
"""T-FILEMAN-01, inside the container (t-fileman-01.sh)."""
import fcntl, json, os, pathlib, re, socket, subprocess, sys, time

P = pathlib.Path
PW = "screen-password-1"
DISKS = P("/run/alp-files/disks")
UNIT = "alp-files.service"
failed = 0


def check(what, ok, more=""):
    global failed
    print(("ok:   " if ok else "FAIL: ") + what + ("" if ok or more == "" else f" ({more})"), flush=True)
    failed |= not ok
    return ok


def run(*a, **k):
    must = k.pop("check", True)
    r = subprocess.run([str(x) for x in a], capture_output=True, text=True, **k)
    if must and r.returncode:
        sys.exit(f"FAIL: {a}: {r.stderr.strip()}")
    return r.stdout.strip()


def wait(f, secs=20):
    end = time.time() + secs
    while time.time() < end:
        try:
            if v := f():
                return v
        except (OSError, ValueError):
            pass
        time.sleep(0.2)
    return None


# --- the computer: disks that are files, and what the kernel says of them.
for d in ("/sys/block", "/sys/class/block", "/sys/firmware"):
    subprocess.run(["mount", "-t", "tmpfs", "none", d], check=False)
P("/run/udev/data").mkdir(parents=True, exist_ok=True)
P("/run/alp").mkdir(exist_ok=True)
P("/tmp/img").mkdir()
LOOPS = {}
# A container has only the loop devices there were when it started.
for n in range(64):
    if not P(f"/dev/loop{n}").exists():
        os.mknod(f"/dev/loop{n}", 0o60660, os.makedev(7, n))


def disk(name, usb, parts):
    """One disk; each part: (label, fs, type, files)."""
    way = "devices/usb1/1-1" if usb else "devices/ata1"
    real = P("/tmp/sys") / way / name
    (real / "device").mkdir(parents=True)
    (real / "device/model").write_text("Made up\n")
    (real / "size").write_text("4000000\n")
    (real / "ro").write_text("0\n")
    (real / "removable").write_text("0\n")
    (real / "diskseq").write_text(f"{len(LOOPS) + 1}\n")
    P(f"/sys/block/{name}").symlink_to(real)
    P(f"/sys/class/block/{name}").symlink_to(real)
    run("truncate", "-s", "1M", f"/tmp/img/{name}")
    node(name, f"/tmp/img/{name}")
    for n, (label, fs, kind, files) in enumerate(parts, 1):
        part, img = f"{name}{n}", f"/tmp/img/{name}{n}"
        run("truncate", "-s", "64M", img)
        mk = {"vfat": ["mkfs.vfat", "-F", "32", "-n", label], "exfat": ["mkfs.exfat", "-n", label],
              "ntfs": ["mkfs.ntfs", "-q", "-F", "-f", "-L", label], "ext4": ["mkfs.ext4", "-q", "-L", label]}.get(fs)
        if mk:
            run(*mk, img)
            m = P("/tmp/fill")
            m.mkdir(exist_ok=True)
            run("mount", "-o", "loop", *(["-t", "ntfs3"] if fs == "ntfs" else []), img, m)
            for f, (text, owner, mode) in files.items():
                (m / f).parent.mkdir(parents=True, exist_ok=True)
                (m / f).write_text(text)
                if fs == "ext4":
                    top = m / P(f).parts[0]
                    os.chown(top, owner, owner)
                    os.chmod(top, mode)
            run("umount", m)
        dev = node(part, img)
        d = real / part
        d.mkdir()
        for k, v in {"partition": n, "size": 131072, "dev": dev, "ro": 0}.items():
            (d / k).write_text(f"{v}\n")
        # Whether it is locked: the kernel's own word.
        (d / "ro").unlink()
        (d / "ro").symlink_to(f"/sys/devices/virtual/block/{P(LOOPS[part]).name}/ro")
        P(f"/sys/class/block/{part}").symlink_to(d)
        uuid = f"{len(LOOPS):08d}-0000-4000-8000-000000000001"
        P(f"/run/udev/data/b{dev}").write_text(
            f"E:ID_PART_ENTRY_NAME={label}\nE:ID_PART_ENTRY_UUID={uuid}\nE:ID_PART_ENTRY_TYPE={kind}\n"
            f"E:ID_FS_TYPE={fs}\nE:ID_FS_LABEL={label}\nE:ID_FS_UUID=u{len(LOOPS)}\n")
        P("/dev/disk/by-partuuid").mkdir(parents=True, exist_ok=True)
        P(f"/dev/disk/by-partuuid/{uuid}").symlink_to(f"/dev/{part}")
        PARTUUID[part] = uuid


PARTUUID = {}


def node(name, img):
    loop = run("losetup", "-f", "--show", img)
    st = os.stat(loop).st_rdev
    P(f"/dev/{name}").unlink(missing_ok=True)
    os.mknod(f"/dev/{name}", 0o60660, st)
    LOOPS[name] = loop
    return f"{os.major(st)}:{os.minor(st)}"


BASIC = "ebd0a0a2-b9e5-4433-87c0-68b6b72699c7"
root = (0, 0o755)
disk("sdq", True, [("alp-state", "", "0", {}), ("alp-index", "", "0", {}),
                   ("ALP-REPORT", "vfat", BASIC, {"boot-log.txt": ("started\n", *root)})])
disk("sdr", False, [("Windows", "ntfs" if "ntfs3" in P("/proc/filesystems").read_text() else "exfat", BASIC,
                     {"Users/me/letter.txt": ("dear\n", *root)}),
                    ("", "BitLocker", BASIC, {})])
disk("sds", True, [("USB STICK", "exfat", BASIC, {"one.txt": ("1\n", *root), "two.txt": ("2\n", *root)})])
# Its start says exFAT, and nothing behind that is right.
disk("sdu", True, [("BROKEN ONE", "exfat", BASIC, {})])
subprocess.run(["dd", "if=/dev/zero", "of=/dev/sdu1", "bs=1M", "seek=1", "count=63", "conv=notrunc"], capture_output=True)
MANY = 6000
disk("sdt", True, [("linux", "ext4", "0", {"home/note.txt": ("private\n", 1000, 0o700),
                                          **{f"many/{n}": (f"{n}\n", 0, 0o755) for n in range(MANY)}})])
# Two partitions of one disk.
disk("sdv", True, [("PART A", "vfat", BASIC, {"a.txt": ("a\n", *root)}), ("PART B", "exfat", BASIC, {"b.txt": ("b\n", *root)}),
                   ("PART C", "exfat", BASIC, {"c.txt": ("c\n", *root)})])

# Started from sdq; an index with a password for the screen; an archive.
state = P("/var/lib/alp")
state.mkdir(parents=True, exist_ok=True)
run("mount", "-t", "tmpfs", "none", state)
st = os.stat(state).st_dev
dev = f"{os.major(st)}:{os.minor(st)}"
old = P("/sys/class/block/sdq1/dev").read_text().strip()
P("/sys/class/block/sdq1/dev").write_text(dev + "\n")
P(f"/run/udev/data/b{old}").rename(f"/run/udev/data/b{dev}")
var = P("/sys/firmware/efi/efivars")
var.mkdir(parents=True)
(var / sys.argv[1] if len(sys.argv) > 1 else var / "LoaderDevicePartUUID-4a67b082-0a4c-41cf-b6c7-440b29bb8c4f").write_bytes(
    b"\7\0\0\0" + (PARTUUID["sdq1"] + "\0").encode("utf-16-le"))
(state / "live").mkdir()
(state / "live/index.toml").write_text(f'partuuid = "{PARTUUID["sdq2"]}"\nprotection = "console"\n')
(state / "live/archive.toml").write_text(
    'partuuid = "33333333-0000-4000-8000-000000000003"\nfs_uuid = "made-up"\nformat = "plain"\narchive_id = "made-up"\n')
for d in ("/var/lib/alp-index", "/var/lib/alp-pool/files"):
    P(d).mkdir(parents=True, exist_ok=True)
    run("mount", "-t", "tmpfs", "none", d)
P("/var/lib/alp-index/alp").mkdir()
P("/var/lib/alp-index/alp/console.hash").write_text(run("openssl", "passwd", "-6", "-stdin", input=PW + "\n") + "\n")
arch = P("/var/lib/alp-pool/files")
for f in ("Cameras/Canon/IMG_1.jpg", ".alp-secret/hidden", "immich/upload/u/p.jpg", "immich/backups/db.sql"):
    (arch / f).parent.mkdir(parents=True, exist_ok=True)
    (arch / f).write_text("photo\n")
os.chmod(arch / "Cameras", 0o700)

# --- the screen: cage without a display.
P("/run/systemd/system/screen.service").parent.mkdir(parents=True, exist_ok=True)
P("/run/systemd/system/screen.service").write_text(
    "[Service]\nUser=alp-kiosk\nRuntimeDirectory=alp-kiosk\nRuntimeDirectoryMode=0700\n"
    "Environment=XDG_RUNTIME_DIR=/run/alp-kiosk WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_LIBINPUT_NO_DEVICES=1 LD_PRELOAD=/usr/lib/alp/libalp-dialogs.so\n"
    "ExecStart=/usr/bin/cage -- /usr/bin/sleep infinity\n")
P("/run/systemd/system/alpd.service").write_text("[Service]\nExecStart=/usr/bin/alpd\nStandardError=file:/out/alpd.log\n")
# Only here: what the program says is kept, to see why something fails.
P(f"/run/systemd/system/{UNIT}.d").mkdir()
P(f"/run/systemd/system/{UNIT}.d/test.conf").write_text("[Service]\nStandardError=file:/tmp/files.err\nStandardOutput=file:/tmp/files.err\n")
run("systemctl", "daemon-reload")
run("systemctl", "start", "screen.service")
if not wait(lambda: any(p.is_socket() for p in P("/run/alp-kiosk").glob("wayland-*"))):
    sys.exit("FAIL: cage gives no socket: " + run("journalctl", "-u", "screen", "-n", "30", check=False))
P("/out/alpd.log").write_text("")
run("systemctl", "start", "alpd.service")


def screen(*a):
    sock = next(p for p in P("/run/alp-kiosk").glob("wayland-*") if p.is_socket()).name
    return subprocess.run(["runuser", "-u", "alp-kiosk", "--", "env", "XDG_RUNTIME_DIR=/run/alp-kiosk",
                           f"WAYLAND_DISPLAY={sock}", *a], capture_output=True, text=True)


shots = 0


def picture(name):
    global shots
    shots += 1
    f = f"/run/alp-kiosk/p{shots}.png"
    r = screen("grim", f)
    if r.returncode:
        print("no picture:", r.stderr.strip()[:200])
    else:
        P(f"/out/{shots:02d}-{name}.png").write_bytes(P(f).read_bytes())


# A keyboard that stays: without one the window has no keys between two calls.
subprocess.Popen(["runuser", "-u", "alp-kiosk", "--", "env", "XDG_RUNTIME_DIR=/run/alp-kiosk",
                  "WAYLAND_DISPLAY=" + next(p for p in P("/run/alp-kiosk").glob("wayland-*") if p.is_socket()).name,
                  "wtype", "-s", "1800000"])


def key(*a, pause=0.8):
    r = screen("wtype", *a)
    if r.returncode:
        print("keys:", r.stderr.strip()[:200])
    time.sleep(pause)


def go(path):
    key("-M", "ctrl", "l", "-m", "ctrl")
    key("-M", "ctrl", "a", "-m", "ctrl", pause=0.2)
    key(str(path), "-k", "Return", pause=2)


cookie = None


def api(path, body=None):
    global cookie
    s = socket.socket(socket.AF_UNIX)
    s.settimeout(60)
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


def active():
    return subprocess.run(["systemctl", "is-active", "--quiet", UNIT]).returncode == 0


def mounts():
    return [l.split()[4] for l in P("/proc/self/mountinfo").read_text().splitlines() if l.split()[4].startswith("/run/alp-files/")]


def ended(why):
    before = failed
    ok = wait(lambda: not active() and not mounts() and api("state")[1]["file_manager"]["state"] == "off", 25)
    check(f"{why}: it ends and nothing stays mounted", bool(ok), (active(), mounts()))
    who = subprocess.run(["pgrep", "-u", "alp-files"], capture_output=True, text=True).stdout.split()
    check(f"{why}: no program of it is left", not who, who)
    if failed != before:
        picture("does-not-end")
        story()
        sys.exit(1)


def in_unit(cmd):
    """A command inside what the unit sees, as its user with its rights."""
    pid = run("systemctl", "show", "-P", "MainPID", UNIT)
    kid = run("pgrep", "-u", "alp-files", "-n", "nautilus")
    return subprocess.run(["nsenter", "-t", kid or pid, "-m", "setpriv", "--reuid", "58420", "--regid", "58420", "--clear-groups",
                           "--inh-caps=+dac_read_search", "--ambient-caps=+dac_read_search", "--bounding-set=-all,+dac_read_search",
                           "sh", "-c", cmd], capture_output=True, text=True)


def story():
    print("--- the program:", P("/tmp/files.err").read_text()[-3000:] if P("/tmp/files.err").exists() else "nothing")
    print("--- systemd:", run("journalctl", "-n", "40", "--no-pager", check=False))
    print("--- alpd:", P("/out/alpd.log").read_text()[-3000:], flush=True)


def start(body, what):
    s, v = api("file-manager/start", body)
    if not check(f"{what}: it opens", s == 200, (s, v)):
        story()
        sys.exit(1)
    if not check(f"{what}: the program runs", bool(wait(lambda: run("pgrep", "-u", "alp-files", "nautilus", check=False)))):
        story()
        sys.exit(1)
    time.sleep(6)
    if not check(f"{what}: it stays open", active() and run("pgrep", "-u", "alp-files", "nautilus", check=False)):
        picture("gone")
        story()
        sys.exit(1)


if not wait(lambda: api("state")[0] == 200, 60):
    sys.exit("FAIL: alpd does not answer: " + P("/out/alpd.log").read_text()[-3000:])
s, _ = api("file-manager/list", {})
check("nobody lists the disks without a sign-in", s == 401, s)
s, v = api("console/signin", {"password": PW})
check("the password signs in", s == 200, (s, v))
_, st = api("state")
check("the screen offers it", "file_manager" in st["features"])

# --- what it lists.
_, v = api("file-manager/list", {})
if "places" not in v:
    sys.exit(f"FAIL: no list: {v}\n" + P("/out/alpd.log").read_text()[-3000:])
by = {p["name"] or p["fs"]: p for p in v["places"]}
print("places:", json.dumps(v))
check("every disk has its line", set(by) == {"ALP-REPORT", "ALP-Archive", "Windows", "BitLocker", "USB STICK", "BROKEN ONE", "linux", "PART A", "PART B", "PART C"}, set(by))
check("no part of ALP-OS itself", not any("alp-state" in n or "alp-index" in n for n in by))
check("a locked disk says so", by["BitLocker"]["refused"] == "locked")
check("the archive and a Linux disk stay look-only", by["ALP-Archive"]["look_only"] == "archive" and by["linux"]["look_only"] == "kind")

# --- look-only.
start({}, "look-only")
picture("look-only")
seen = in_unit("cd /run/alp-files/disks; find . | sort").stdout
print(seen)
for f in ("ALP-REPORT/boot-log.txt", "Windows/Users/me/letter.txt", "USB STICK/one.txt", "linux/home/note.txt",
          "ALP-Archive/Cameras/Canon/IMG_1.jpg", "ALP-Archive/Gallery/u/p.jpg"):
    r = in_unit(f"cat '/run/alp-files/disks/{f}'")
    check(f"{f} can be read", r.returncode == 0 and r.stdout != "", r.stderr)
    r = in_unit(f"echo x >'/run/alp-files/disks/{f}'")
    check(f"{f} cannot be changed", r.returncode != 0)
check("the Secret folder and the databases do not show", "secret" not in seen and "db.sql" not in seen)
for p in ("/var/lib/alp-index", "/var/lib/alp", "/run/alp", "/var/lib/alp-pool", "/run/alp-kiosk", "/etc/shadow", "/dev/sdr1", "/root/.bashrc", "/run/dbus"):
    r = in_unit(f"ls -la '{p}' && head -c1 '{p}'")
    inside = in_unit(f"[ -d '{p}' ] && ls -A '{p}' || head -c1 '{p}'")
    check(f"{p} is not there for it", inside.stdout.strip() == "", inside.stdout[:200])
r = in_unit("cat /proc/net/dev; ls /proc | grep -c '^[0-9]'")
check("it has no network but its own empty one", "eth" not in r.stdout, r.stdout)
caps = P(f"/proc/{run('pgrep', '-u', 'alp-files', '-n', 'nautilus')}/status").read_text()
check("it may only read past owners, nothing else", re.search(r"CapEff:\s+0000000000000004\n", caps) and "NoNewPrivs:\t1" in caps,
      re.findall(r"Cap\w+:.*", caps))

go(DISKS / "USB STICK")
picture("usb")
key("-M", "ctrl", "a", "-m", "ctrl")
key("-k", "Delete", pause=1.5)
picture("delete-look-only")
key("-k", "Escape")
check("the keys delete nothing on a look-only disk", (DISKS / "USB STICK/one.txt").exists())

# Doing nothing: how much processor time it takes.
cpu = P(f"/sys/fs/cgroup/system.slice/{UNIT}/cpu.stat")
use = lambda: int(re.search(r"usage_usec (\d+)", cpu.read_text())[1])
time.sleep(8)
check("a disk that does not open is left out", not (DISKS / "BROKEN ONE").exists())
before = DISKS.stat().st_mtime_ns
ticks = []
for _ in range(10):
    a = use()
    time.sleep(2)
    ticks.append(use() - a)
print("processor time in 2 s of doing nothing (µs):", ticks)
check("doing nothing is not taken for use", max(ticks) < 1250, ticks)
check("a disk that does not open is not tried again and again", DISKS.stat().st_mtime_ns == before)
a = use()
key("-k", "Right", pause=1.5)
one = use() - a
print("one key (µs):", one)
key("-k", "Return", pause=2)
picture("open-a-file")
key("-k", "Escape")
check("one key is taken for use", one > 2500, one)

# A disk is pulled out, another comes.
P("/sys/block/sdt").unlink()
check("a disk that is pulled out goes", bool(wait(lambda: not (DISKS / "linux").exists(), 15)), mounts())
check("the file manager stays open", active())
P("/sys/block/sdt").symlink_to("/tmp/sys/devices/usb1/1-1/sdt")
check("a disk that is plugged in comes", bool(wait(lambda: (DISKS / "linux/home").exists(), 15)))
check("it stands at the left", "linux" in in_unit("cat /run/alp-files/places").stdout)
check("the log is still written while it is open",
      subprocess.run(["mount", "-t", "vfat", "-o", "nosuid,nodev,noexec,flush", "/dev/sdq3", "/mnt"]).returncode == 0)
subprocess.run(["umount", "/mnt"])
s, _ = api("file-manager/start", {})
check("it opens only once", s == 409, s)
began = time.time()
key("-M", "ctrl", "w", "-m", "ctrl", pause=0)
over = wait(lambda: api("file-manager/state")[1]["file_manager"]["state"] == "off")
took = time.time() - began
check("the page is usable a moment after its window closed", over and took < 5, f"{took:.1f} s")
picture("closed")
ended("its window closes")

# --- changes on one disk.
usb = by["USB STICK"]["id"]
s, _ = api("file-manager/start", {"change": [usb]})
check("no changes without the password", s in (400, 403), s)
s, _ = api("file-manager/start", {"change": [usb], "password": "wrong"})
check("no changes with a wrong password", s == 403, s)
s, v = api("file-manager/start", {"change": [usb, by["linux"]["id"]], "password": PW})
check("no changes on a disk ALP-OS cannot write to", s == 404 and v["error"]["index"] == 2, (s, v))
s, _ = api("file-manager/start", {"change": usb, "password": PW})
check("only a list says what may be changed", s == 400, s)
check("nothing opened meanwhile", not active() and not mounts())

# The archive is being closed: whoever closes it holds this lock.
with open("/run/alp/files-manager.lock", "w") as f:
    fcntl.flock(f, fcntl.LOCK_EX)
    s, v = api("file-manager/start", {})
    check("it does not open while the archive closes", s != 200 and "fileman.busy" in json.dumps(v) and not active(), (s, v))

# The same disk is open in Files, to look at.
_, st = api("state")
stick = next((m["id"] for m in st["media"] if m.get("label") == "USB STICK"), None)
check("Files knows the stick", stick is not None, st["media"])
s, v = api("media/open", {"media": stick})
check("Files opens the stick", s == 200, (s, v))
start({"change": [usb], "password": PW}, "with changes")
s, v = api("media/open", {"media": stick})
check("Files does not open it while it is changed", s != 200 and "media.busy" in json.dumps(v), (s, v))
locked = lambda: P("/sys/class/block/sds1/ro").read_text().strip() == "1"
check("the disk that is changed is not locked, although another one does not open", not locked())
go(DISKS / "ALP-REPORT")
key("-M", "ctrl", "a", "-m", "ctrl")
key("-M", "ctrl", "c", "-m", "ctrl")
go(DISKS / "USB STICK")
key("-M", "ctrl", "v", "-m", "ctrl", pause=3)
picture("copied")
on = DISKS / "USB STICK"
check("copy: a file comes from another disk", (on / "boot-log.txt").exists() and (on / "boot-log.txt").read_text() == "started\n",
      os.listdir(on))
key("-M", "ctrl", "-M", "shift", "N", "-m", "shift", "-m", "ctrl", pause=1.5)
picture("new-folder-name")
key("new folder", "-k", "Return", pause=2)
picture("new-folder")
check("a new folder", (on / "new folder").is_dir(), os.listdir(on))
key("-k", "F2", pause=1.5)
key("-M", "ctrl", "a", "-m", "ctrl", pause=0.3)
key("renamed", "-k", "Return", pause=2)
picture("renamed")
check("rename", (on / "renamed").is_dir(), os.listdir(on))
key("-k", "Delete", pause=2)
picture("delete-asks")
check("delete asks first", (on / "renamed").exists())
key("-k", "Escape", pause=1)
check("Escape deletes nothing", (on / "renamed").exists())
key("-k", "Delete", pause=2)
key("-k", "Return", pause=2)
picture("deleted")
check("delete", not (on / "renamed").exists() and (on / "one.txt").exists(), os.listdir(on))
check("no hidden bin is left on the disk", not any(n.startswith(".Trash") for n in os.listdir(on)), os.listdir(on))
check("every other disk stays look-only", in_unit(f"touch '{DISKS}/Windows/x'").returncode != 0 and in_unit(f"touch '{DISKS}/ALP-REPORT/x'").returncode != 0)

# --- the lock.
api("console/lock", {})
ended("the lock")
check("the screen can say that it may be unplugged", api("state")[1]["file_manager"]["ended"] == "written", api("state")[1]["file_manager"])
api("console/signin", {"password": PW})
run("mount", "-o", "ro", "/dev/sds1", "/mnt")
check("everything is on the disk", sorted(n for n in os.listdir("/mnt") if n.endswith(".txt")) == ["boot-log.txt", "one.txt", "two.txt"], os.listdir("/mnt"))
run("umount", "/mnt")
check("the disk is whole", subprocess.run(["fsck.exfat", "-n", "/dev/sds1"], capture_output=True).returncode == 0)
check("it is look-only again", not any(P("/run/alp/writing").glob("*")) if P("/run/alp/writing").exists() else True)

# --- the report partition may be changed too.
s, v = api("prefs", {"ui_dark": False})
check("the light look is chosen", s == 200, (s, v))
start({"change": ["report"], "password": PW}, "changes on the reports")
picture("light")
check("the reports can be changed", in_unit(f"echo y >'{DISKS}/ALP-REPORT/mine.txt'").returncode == 0)

# --- several at once: two disks, and two of the three partitions of one.
api("file-manager/stop", {})
ended("stopped")
PARTS = [by[n]["id"] for n in ("PART A", "PART B")]
start({"change": [usb, *PARTS], "password": PW}, "changes on several")
for n in ("USB STICK", "PART A", "PART B"):
    r = in_unit(f"echo z >'{DISKS}/{n}/z.txt'")
    check(f"{n} can be changed", r.returncode == 0, r.stderr)
check("what was not chosen stays look-only", in_unit(f"touch '{DISKS}/PART C/x'").returncode != 0 and in_unit(f"touch '{DISKS}/Windows/x'").returncode != 0)
check("a note for each partition", sorted(os.listdir("/run/alp/writing")) == ["sds1", "sdv1", "sdv2"], os.listdir("/run/alp/writing"))
P("/sys/block/sds").unlink()
check("one of them is pulled out", bool(wait(lambda: not on.exists(), 15)), mounts())
r = in_unit(f"echo y >'{DISKS}/PART A/y.txt'; echo y >'{DISKS}/PART B/y.txt'")
check("the others can still be changed", r.returncode == 0, r.stderr)
P("/sys/block/sds").symlink_to("/tmp/sys/devices/usb1/1-1/sds")

# --- its window closes while it copies: it goes on until everything is there.
numbers = lambda d: sum(n.isdigit() for n in os.listdir(d))
go(DISKS / "linux/many")
time.sleep(3)
key("-M", "ctrl", "a", "-m", "ctrl", pause=2)
key("-M", "ctrl", "c", "-m", "ctrl", pause=2)
go(DISKS / "PART B")
picture("before-many")
key("-M", "ctrl", "v", "-m", "ctrl", pause=0.3)
key("-M", "ctrl", "w", "-m", "ctrl", pause=1.5)
there = numbers(DISKS / "PART B") if (DISKS / "PART B").exists() else 0
print(f"copied when its window had closed: {there} of {MANY}")
picture("closed-while-copying")
now = api("file-manager/state")[1]["file_manager"]["state"]
check("the page says at once that changes are being saved", now == "closing" and active(), now)
wait(lambda: not active(), 90)
ended("after the copy")
check("the screen can say that one was pulled out", api("state")[1]["file_manager"]["ended"] == "pulled", api("state")[1]["file_manager"])
check("no note is left", not any(P("/run/alp/writing").glob("*")))
run("mount", "-o", "ro", "/dev/sdv2", "/mnt")
have = numbers("/mnt")
run("umount", "/mnt")
check("a copy that ran when the window closed is complete", have == MANY and 0 < there < MANY, (there, have))

told = [e["result"] for e in api("state")[1]["events"] if e["kind"] == "file_manager"]
check("the Notification Center knows how each one ended", told[:1] == ["written"] and told[-1:] == ["pulled"], told)

# --- pulled out while it may be changed.
start({"change": [usb], "password": PW}, "before a pull")
P("/sys/block/sds").unlink()
check("the disk that is changed is pulled out", bool(wait(lambda: not on.exists(), 15)), mounts())
api("file-manager/stop", {})
ended("after a pull")
check("the screen can say it", api("state")[1]["file_manager"]["ended"] == "pulled", api("state")[1]["file_manager"])

# --- alpd ends: so does it.
start({}, "before alpd ends")
run("systemctl", "stop", "alpd.service")
check("it ends with alpd", bool(wait(lambda: not active())))
run("systemctl", "start", "alpd.service")
check("the next alpd lets go of the disks", bool(wait(lambda: not mounts(), 30)), mounts())

log = P("/out/alpd.log").read_text()
check("no name of a file in the log", "letter" not in log and "one.txt" not in log)
check("no name of a disk in the log", not [l for l in log.splitlines() if "file manager" in l and re.search("USB STICK|BROKEN ONE|Windows|linux|PART ", l)])
check("the log says that a disk did not open, once for each start", 0 < log.count("a disk does not open: sdu1") <= 7, log.count("a disk does not open: sdu1"))
print("--- alpd:", *[l for l in log.splitlines() if "file manager" in l], sep="\n")
print("FAIL: T-FILEMAN-01" if failed else "PASS: T-FILEMAN-01")
sys.exit(failed)
