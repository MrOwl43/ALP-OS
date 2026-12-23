#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Cuts the power, or stops the program, in the middle of work with the Secret
folder, and compares every file afterwards. Real gocryptfs, a real Btrfs or
ext4 in an image file, made-up files, a stand-in for the photo service.

A power cut is a copy of the disk's image taken at that moment: only what was
on the "disk" is in it, nothing of what was still in memory.

Started by run.sh, in namespaces of its own: it mounts over
/var/lib/alp-pool/files and /var/lib/alp-index.
"""
import hashlib, http.server, json, os, random, re, shutil, signal, subprocess, sys, threading, time

LAB = os.environ["LAB"]
BIN = os.environ["LAB_BIN"]
FS = os.environ.get("LAB_FS", "btrfs")
FILES, INDEX, SECRET = "/var/lib/alp-pool/files", "/var/lib/alp-index", "/run/alp/secret"
OUT = f"{LAB}/o"           # an outer Btrfs: its copies of a file are instant
PW, NEW = "the first long password", "another long password 2"
ENV = dict(os.environ, PATH=os.environ.get("LAB_PATH", "") + ":" + os.environ["PATH"],
           LAB_PASSWORD=PW, LAB_NEW=NEW)

def sh(*a, check=True, **k):
    r = subprocess.run(a, capture_output=True, text=True, **k)
    if check and r.returncode:
        raise SystemExit(f"{a}: {r.stderr}")
    return r

def is_mnt(p):
    return any(l.split()[4] == p for l in open("/proc/self/mountinfo"))

def digest(p):
    h = hashlib.sha256()
    with open(p, "rb") as f:
        while b := f.read(1 << 20):
            h.update(b)
    return h.hexdigest()

def tree(top, skip=()):
    """{path: sha} of every file below top."""
    got = {}
    for d, ds, fs in os.walk(top, onerror=lambda e: (_ for _ in ()).throw(e)):
        rel = os.path.relpath(d, top)
        ds[:] = [x for x in ds if os.path.normpath(os.path.join(rel, x)) not in skip]
        for f in fs:
            p = os.path.join(d, f)
            got[os.path.normpath(os.path.join(rel, f))] = digest(p)
    return got

# ------------------------------------------------------------ photo service
class Photos(http.server.BaseHTTPRequestHandler):
    db, fail, slow = {}, False, 0.0
    lock = threading.Lock()
    def log_message(self, *a): pass
    def answer(self, code, v=None):
        b = b"" if v is None else json.dumps(v).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(b)))
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(b)
    def do_GET(self):
        m = re.match(r"/api/assets/([0-9a-f-]+)$", self.path)
        if not m: return self.answer(404, {"message": "x"})
        a = self.db.get(m[1])
        if not a: return self.answer(400, {"message": "Not found or no asset.read access"})
        self.answer(200, {"id": m[1], "originalFileName": a["name"], "originalPath": "/data/" + a["at"],
                          "livePhotoVideoId": a.get("live"), "checksum": ""})
    def do_DELETE(self):
        n = int(self.headers.get("Content-Length") or 0)
        ids = json.loads(self.rfile.read(n))["ids"]
        if self.fail: return self.answer(500, {})
        if any(i not in self.db for i in ids): return self.answer(400, {})
        go = []
        for i in ids:
            a = self.db.pop(i); go.append(a["at"])
            if a.get("live") and a["live"] in self.db: go.append(self.db.pop(a["live"])["at"])
        self.answer(204)
        # The files go afterwards, as its own queue does it.
        def later():
            for g in go:
                time.sleep(self.slow)
                try: os.unlink(f"{FILES}/immich/{g}")
                except OSError: pass
        threading.Thread(target=later, daemon=True).start()

# -------------------------------------------------------------- the "disks"
def attach(img, at):
    dev = sh("losetup", "-f", "--show", img).stdout.strip()
    os.makedirs(at, exist_ok=True)
    fs = FS if at == FILES else "ext4"
    r = sh("mount", "-t", fs, "-o", "noatime", dev, at, check=False)
    if r.returncode:
        sh("losetup", "-d", dev); raise SystemExit("mount: " + r.stderr)
    return dev

def detach_all():
    subprocess.run(["pkill", "-9", "-f", "gocryptfs .*-fsname alp-secret"])
    for m in (SECRET, FILES, INDEX):
        for _ in range(50):
            if not is_mnt(m): break
            sh("umount", *(["-l"] if m == SECRET else []), m, check=False); time.sleep(.05)
        else: raise SystemExit("still mounted: " + m)
    for l in sh("losetup", "-n", "-O", "NAME,BACK-FILE").stdout.splitlines():
        n, _, b = l.partition(" ")
        if b.strip().startswith(OUT + "/"): sh("losetup", "-d", n, check=False)

def copy(a, b):
    sh("cp", "--reflink=always", a, b)

def run(*a, new=False, check=True):
    env = dict(ENV, LAB_PASSWORD=NEW) if new else ENV
    r = subprocess.run([BIN, *a], capture_output=True, text=True, env=env)
    if check and r.returncode:
        raise SystemExit(f"{a}: {r.returncode} {r.stdout} {r.stderr}")
    return r

def look(new=False, keep=False):
    """The files in the folder and its list, read through a fresh mount."""
    env = dict(ENV, LAB_PASSWORD=NEW) if new else ENV
    p = subprocess.Popen([BIN, "stay"], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=env)
    l = p.stdout.readline().strip()
    if l != "open":
        raise AssertionError("does not open: " + p.stderr.read())
    try:
        files = tree(f"{SECRET}/files", skip=(".alp-move", ".alp-import"))
        names = catalog(f"{SECRET}/alp/files.catalog")
        lists = sorted(os.listdir(f"{SECRET}/alp"))
        rest = [x for x in (".alp-move", ".alp-import") if os.path.exists(f"{SECRET}/files/{x}")]
    finally:
        p.kill(); p.wait()
    run("state")   # closes what the killed one left open
    assert not is_mnt(SECRET), "still open"
    return files, names, lists, rest

def unword(w):
    return re.sub(rb"%([0-9a-f]{2})", lambda m: bytes([int(m[1], 16)]), w.encode()).decode("utf-8", "surrogateescape")

def catalog(at):
    got = []
    if os.path.exists(at):
        for l in open(at):
            w = l.rstrip("\n").split(" ")
            if len(w) == 4: got.append((unword(w[3]), w[0], int(w[1])))
    return got

# ------------------------------------------------------------ made-up files
def make_source():
    rnd = random.Random(7)
    src = f"{LAB}/src"
    shutil.rmtree(src, ignore_errors=True)
    def put(rel, size, data=None):
        p = f"{src}/{rel}"; os.makedirs(os.path.dirname(p), exist_ok=True)
        open(p, "wb").write(rnd.randbytes(size) if data is None else data)
        os.utime(p, (1704441600, 1704441600 + rnd.randrange(1000)))
    n = int(os.environ.get("LAB_FILES", "560"))
    for i in range(n):
        size = rnd.choice([1, 4096, 4095, 30_000, 131_072, 131_073, 200_000])
        put(f"trip{i % 7}/M_{i % 90:04}.jpg", size)      # the same names in seven folders
    for i in range(60):
        put(f"home/S_{i:04}.jpg", rnd.randrange(1, 60_000))
    put("trip1/M" + "x" * 250 + ".jpg", 5000)            # 255 bytes, the longest there is
    put("trip2/M" + "x" * 250 + ".jpg", 5001)
    put("trip1/MΓοζρε οεθζυ 🏖 100%.jpg", 7000)
    put("trip1/M" + "Β" * 125 + ".jpg", 7001)            # 255 bytes, right-to-left
    same = rnd.randbytes(9000)
    put("trip3/M_twin_a.jpg", 0, same); put("trip4/M_twin_b.jpg", 0, same)
    put("trip5/M_big.mp4", 40_000_000)

def base():
    """The archive with its files, and an empty folder that was made."""
    detach_all()
    os.makedirs(f"{OUT}/base", exist_ok=True); os.makedirs(f"{OUT}/run", exist_ok=True)
    for f, s in (("pool", 8), ("index", 1)):
        p = f"{OUT}/base/{f}.img"
        if os.path.exists(p): os.unlink(p)
        open(p, "w").truncate(s << 30)
    if FS == "btrfs": sh("mkfs.btrfs", "-q", "-m", "dup", "-d", "single", f"{OUT}/base/pool.img")
    else: sh("mkfs.ext4", "-q", "-F", f"{OUT}/base/pool.img")
    sh("mkfs.ext4", "-q", "-F", f"{OUT}/base/index.img")
    attach(f"{OUT}/base/pool.img", FILES); attach(f"{OUT}/base/index.img", INDEX)
    os.makedirs(f"{INDEX}/alp/immich", exist_ok=True)
    open(f"{INDEX}/alp/immich/family-api-key", "w").write("lab")
    print(run("archive-in", f"{LAB}/src").stdout.strip())
    # The photo service's own files: photos, and live photos of two files.
    rnd, db, lines = random.Random(8), {}, []
    for i in range(int(os.environ.get("LAB_PHOTOS", "80"))):
        def one(ext, size):
            u = f"{rnd.getrandbits(32):08x}-0000-4000-8000-{rnd.getrandbits(48):012x}"
            at = f"upload/fam/{u[:2]}/{u[2:4]}/{u}.{ext}"
            p = f"{FILES}/immich/{at}"; os.makedirs(os.path.dirname(p), exist_ok=True)
            open(p, "wb").write(rnd.randbytes(size))
            return u, at
        u, at = one("heic", rnd.randrange(1000, 90_000))
        db[u] = {"name": f"IMG_{i % 50:04}.HEIC", "at": at}
        if i % 3 == 0:
            v, vt = one("mov", rnd.randrange(1000, 200_000))
            db[v] = {"name": f"IMG_{i % 50:04}.MOV", "at": vt}; db[u]["live"] = v
        size = os.path.getsize(f"{FILES}/immich/{at}")
        lines.append(f"{u} {size} {at} {db[u]['name']}")
    json.dump(db, open(f"{LAB}/photos.json", "w"))
    open(f"{LAB}/photos.list", "w").write("\n".join(lines))
    run("make")
    os.sync(); detach_all()

def begin(which="base"):
    copy(f"{OUT}/{which}/pool.img", f"{OUT}/run/pool.img"); copy(f"{OUT}/{which}/index.img", f"{OUT}/run/index.img")
    attach(f"{OUT}/run/pool.img", FILES); attach(f"{OUT}/run/index.img", INDEX)
    Photos.db = json.load(open(f"{LAB}/photos.json")); Photos.fail = False

def cut(p):
    """The power goes: only what is on the disk stays."""
    pids = [p.pid] + [int(x) for x in sh("pgrep", "-f", "gocryptfs .*-fsname alp-secret", check=False).stdout.split()]
    for i in pids:
        try: os.kill(i, signal.SIGSTOP)
        except ProcessLookupError: pass
    copy(f"{OUT}/run/pool.img", f"{OUT}/run/pool.cut"); copy(f"{OUT}/run/index.img", f"{OUT}/run/index.cut")
    if p.poll() is None: p.kill()
    subprocess.run(["pkill", "-9", "-f", "gocryptfs .*-fsname alp-secret"]); p.wait(); detach_all()
    for f in ("pool", "index"): os.replace(f"{OUT}/run/{f}.cut", f"{OUT}/run/{f}.img")
    attach(f"{OUT}/run/pool.img", FILES); attach(f"{OUT}/run/index.img", INDEX)

def archive():
    return tree(FILES, skip=(".alp-secret", ".alp-secret.new") + tuple(f".alp-secret.gone{i}" for i in range(5)))

def main():
    what, n = sys.argv[1], int(sys.argv[2]) if len(sys.argv) > 2 else 5
    if what == "base":
        make_source(); base(); return
    srv = http.server.ThreadingHTTPServer(("127.0.0.1", 2283), Photos)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    import cases
    try: cases.CASES[what](n)
    except AssertionError as e: print("FAILED", e); os._exit(9)
    detach_all()

if __name__ == "__main__":
    sys.modules["lab"] = sys.modules["__main__"]
    main()
