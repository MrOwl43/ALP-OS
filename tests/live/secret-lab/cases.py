# SPDX-License-Identifier: AGPL-3.0-or-later
"""What lab.py does (see run.sh)."""
import glob, json, os, random, subprocess, time
from lab import *
import lab

def before():
    begin(); a = archive(); detach_all(); return a

def full(op, new=False, base="base", args=()):
    """How long it takes when nothing stops it."""
    begin(base); t = time.time(); r = run(op, *args); t = time.time() - t
    return t, r

def broken(op, args, delay, how, base="base", say=None):
    """`op` until `delay`, then the power goes (`cut`) or only the program dies (`kill`)."""
    begin(base)
    p = subprocess.Popen([lab.BIN, op, *args], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=ENV)
    try: p.wait(delay)
    except subprocess.TimeoutExpired: pass
    ended = p.returncode is not None
    if how == "cut": cut(p)
    else: p.kill(); p.wait()
    return ended

def check_list(files, names):
    listed = {n: h for n, h, _ in names}
    # A line without a file is allowed: it is looked for in vain and dropped.
    odd = [f for f in files if listed.get(f) != files[f]]
    assert not odd, f"in the folder, but not on its list: {odd[:3]}"

def moves(n):
    random.seed(int(os.environ.get("SEED", "1")))
    orig = before()
    M = {p: h for p, h in orig.items() if p.startswith("immich/") or os.path.basename(p).startswith("M")}
    S = {p: h for p, h in orig.items() if p not in M}
    photos = f"{LAB}/photos.list"
    T, r = full("move", args=(photos,)); print("whole move %.1fs" % T, r.stdout.strip()[:300])
    end_ok(M, S, "whole"); detach_all()
    seen = {"cut": 0, "kill": 0, "orphans": 0, "not begun": 0}
    for i in range(n):
        how = "cut" if i % 3 else "kill"
        lab.Photos.slow = random.choice([0, 0, .01])
        d = random.uniform(.8, T + .3)
        done = broken("move", (photos,), d, how); seen[how] += 1
        a = archive(); f, names, lists, _ = look()
        print("  now", len(a), "in the archive,", len(f), "in the folder,", len(names), "lines", lists, flush=True)
        for p, h in M.items():
            assert a.get(p) == h or h in f.values(), f"LOST {p} ({how} after {d:.2f}s)"
        for p, h in S.items(): assert a.get(p) == h, f"CHANGED {p}"
        for p in a: assert p in orig, f"new in the archive: {p}"
        check_list(f, names)
        if "move.plan" not in lists: seen["not begun"] += 1; run("move", photos)
        for k in range(4):
            r = run("go-on", check=False)
            if "nothing waits" in r.stdout: break
            print("  ", r.stdout.strip()[:200], flush=True)
            assert r.returncode == 0, r.stderr + r.stdout
        seen["orphans"] += end_ok(M, S, f"{how} after {d:.2f}s")
        detach_all()
        print(i, how, "%.2f" % d, "ended" if done else "", lists, flush=True)
    print("moves:", seen, "ALL GOOD")

def end_ok(M, S, what):
    a = archive(); f, names, lists, rest = look()
    have = list(f.values())
    for p, h in M.items():
        assert h in have, f"LOST at the end {p} ({what})"
        assert p not in a or p.startswith("immich/"), f"not deleted: {p} ({what})"
    for p, h in S.items(): assert a.get(p) == h, f"CHANGED {p}"
    left = [p for p in a if p not in S]
    assert all(p.startswith("immich/") for p in left)
    check_list(f, names)
    assert len(names) == len({n for n, _, _ in names}) == len(f), f"list {len(names)} files {len(f)}"
    assert len(set(have)) == len(have), "a file is there twice"
    assert not rest and not [l for l in lists if l.startswith("move.")], (lists, rest)
    idx = [n for n, _, _ in catalog(f"{lab.INDEX}/alp/files.catalog")]
    assert sorted(idx) == sorted(S), "the archive's list is not what is left"
    return len(left)

CASES = {"move": moves}

def bases(_=0):
    """Folders to begin with: one with files in it, and an archive without one."""
    begin(); run("in", f"{LAB}/src"); f, names, _, rest = look(); check_list(f, names); assert not rest
    json.dump(f, open(f"{LAB}/full.json", "w")); os.sync(); detach_all()
    os.makedirs(f"{OUT}/full", exist_ok=True); os.makedirs(f"{OUT}/none", exist_ok=True)
    for i in ("pool", "index"): copy(f"{OUT}/run/{i}.img", f"{OUT}/full/{i}.img")
    begin(); run("delete"); assert not os.path.exists(f"{FILES}/.alp-secret"); os.sync(); detach_all()
    for i in ("pool", "index"): copy(f"{OUT}/run/{i}.img", f"{OUT}/none/{i}.img")
    print("folder with", len(f), "files")

def rounds(n, op, args, base, T, low=.0):
    random.seed(int(os.environ.get("SEED", "1")))
    for i in range(n):
        how = "cut" if i % 3 else "kill"
        # Every other one near the end, where names change.
        d = random.uniform(max(low, T * .8) if i % 2 else low, T + .2)
        done = broken(op, args, d, how, base)
        print(i, how, "%.2f" % d, "ended" if done else "", flush=True)
        yield how, done
        detach_all()

def imports(n):
    src = set(tree(f"{LAB}/src").values())
    T, r = full("in", args=(f"{LAB}/src",)); print("whole import %.1fs" % T); detach_all()
    arch = before()
    for how, done in rounds(n, "in", (f"{LAB}/src",), "base", T, .8):
        run("list-cut"); f, names, _, _ = look()
        assert set(f.values()) <= src, "a torn file under a photo's name"
        off = [x for x in f if x not in {p for p, _, _ in names}]
        assert not off, f"on no list: {off[:3]}"
        r = run("in", f"{LAB}/src"); f, names, lists, rest = look()
        assert set(f.values()) == src, "not all is in"
        check_list(f, names); assert len(f) == len(set(f.values())) == len(names), (len(f), len(names))
        assert not rest and archive() == arch
        print("  ", len(off), "were not on the list yet", r.stdout.strip()[-60:])
    print("imports ALL GOOD")

def passwords(n):
    want = json.load(open(f"{LAB}/full.json"))
    T, _ = full("password", base="full"); print("whole change %.1fs" % T)
    assert look(new=True)[0] == want
    assert run("open", check=False).returncode, "the old password still opens it"
    detach_all(); seen = {"old": 0, "new": 0}
    for how, done in rounds(n, "password", (), "full", T):
        a, b = run("open", check=False), run("open", new=True, check=False)
        assert (a.returncode == 0) != (b.returncode == 0), f"old {a.stderr} new {b.stderr}"
        new = b.returncode == 0; seen["new" if new else "old"] += 1
        assert not done or new
        assert look(new=new)[0] == want
        d = f"{FILES}/.alp-secret"
        assert sorted(os.listdir(d)) == ["data", "password.conf", "password.spare"], os.listdir(d)
        assert digest(f"{d}/password.conf") == digest(f"{d}/password.spare"), "the spare has another password"
    print("passwords ALL GOOD", seen)

def deletes(n):
    want = json.load(open(f"{LAB}/full.json")); arch = None
    begin("full"); arch = archive(); detach_all()
    T, _ = full("delete", base="full"); print("whole delete %.1fs" % T); detach_all(); seen = {"there": 0, "gone": 0}
    for how, done in rounds(n, "delete", (), "full", T):
        there = os.path.exists(f"{FILES}/.alp-secret"); seen["there" if there else "gone"] += 1
        if there: assert look()[0] == want, "half deleted"; run("delete")
        for _ in range(20):
            if not [x for x in os.listdir(FILES) if x.startswith(".alp-secret")]: break
            run("tidy")
        assert not [x for x in os.listdir(FILES) if x.startswith(".alp-secret")], os.listdir(FILES)
        assert archive() == arch
        run("make"); assert look()[0] == {}
    print("deletes ALL GOOD", seen)

def makes(n):
    T, _ = full("make", base="none"); print("whole making %.1fs" % T); detach_all(); seen = {"there": 0, "none": 0}
    for how, done in rounds(n, "make", (), "none", T):
        there = os.path.exists(f"{FILES}/.alp-secret"); seen["there" if there else "none"] += 1
        assert there or not done
        if not there: run("tidy"); run("make")
        run("in", f"{LAB}/src/home"); assert len(look()[0]) == 60
        assert not [x for x in os.listdir(FILES) if x.startswith(".alp-secret.")]
    print("makes ALL GOOD", seen)

def exports(n):
    want = json.load(open(f"{LAB}/full.json")); have = set(want.values())
    m = f"{LAB}/disk"
    def disk(img):
        os.makedirs(m, exist_ok=True); return sh("losetup", "-f", "--show", img).stdout.strip()
    def on(): d = disk(f"{OUT}/run/disk.img"); sh("mount", d, m); return d
    def off(d): sh("umount", m); sh("losetup", "-d", d, check=False)
    p = f"{OUT}/base/disk.img"; open(p, "w").truncate(6 << 30); sh("mkfs.ext4", "-q", "-F", p)
    copy(p, f"{OUT}/run/disk.img"); d = on()
    T, r = full("out", base="full", args=(m,)); print("whole export %.1fs" % T, r.stdout.strip()); off(d); detach_all()
    random.seed(int(os.environ.get("SEED", "1")))
    for i in range(n):
        how = "cut" if i % 3 else "kill"; copy(p, f"{OUT}/run/disk.img"); d = on()
        t = random.uniform(.8, T + .2); begin("full")
        q = subprocess.Popen([lab.BIN, "out", m], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=ENV)
        try: q.wait(t)
        except subprocess.TimeoutExpired: pass
        if how == "cut":
            if q.poll() is None: os.kill(q.pid, 19)
            copy(f"{OUT}/run/disk.img", f"{OUT}/run/disk.cut"); cut(q)
            off(d); os.replace(f"{OUT}/run/disk.cut", f"{OUT}/run/disk.img"); d = on()
        else: q.kill(); q.wait()
        def got(): return {a: h for a, h in tree(m, skip=("lost+found",)).items() if ".part" not in a and "alp-part" not in a.lower()}
        g = got(); bad = [a for a, h in g.items() if h not in have]
        assert not bad, f"torn: {bad[:3]}"
        run("out", m); g = tree(m, skip=("lost+found",))
        assert set(g.values()) == have and len(g) == len(want), (len(g), len(want))
        assert look()[0] == want
        off(d); detach_all(); print(i, how, "%.2f" % t, flush=True)
    print("exports ALL GOOD")

CASES.update(bases=bases, imports=imports, passwords=passwords, deletes=deletes, makes=makes, exports=exports)

def chosen_of(orig):
    M = {p: h for p, h in orig.items() if p.startswith("immich/") or os.path.basename(p).startswith("M")}
    return M, {p: h for p, h in orig.items() if p not in M}

def nothing_lost(M, S, orig, what):
    a = archive(); f, names, lists, _ = look()
    for p, h in M.items(): assert a.get(p) == h or h in f.values(), f"LOST {p} ({what})"
    for p, h in S.items(): assert a.get(p) == h, f"CHANGED {p} ({what})"
    assert set(a) <= set(orig); check_list(f, names); return lists

def to_the_end(M, S, lists, photos, what):
    if "move.plan" not in lists: run("move", photos)
    for k in range(4):
        r = run("go-on", check=False)
        if "nothing waits" in r.stdout: break
        assert r.returncode == 0, r.stderr + r.stdout
    end_ok(M, S, what)

def start(op, *args):
    return subprocess.Popen([lab.BIN, op, *args], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=ENV)

def fulls(n):
    """The disk gets full: first as ALP-OS sees it coming, then all at once by somebody else."""
    orig = before(); M, S = chosen_of(orig); photos = f"{LAB}/photos.list"
    random.seed(int(os.environ.get("SEED", "1")))
    for i in range(n):
        begin(); v = os.statvfs(FILES); room = v.f_bavail * v.f_frsize; fill = f"{FILES}/filler"
        p = None
        if i % 3 == 0:
            keep = (2 << 30) + (512 << 20) + random.randrange(5, 60) * 1_000_000
            sh("fallocate", "-l", str(room - keep), fill); p = start("move", photos); out, err = p.communicate()
            assert p.returncode and "move_full" in out + err, (p.returncode, out, err)
        else:
            p = start("move", photos); time.sleep(random.uniform(1.0, 9))
            v = os.statvfs(FILES); left = v.f_bavail * v.f_frsize
            with open(fill, "wb") as f:
                try: os.posix_fallocate(f.fileno(), 0, left - random.choice([0, 200_000, 3_000_000]))
                except OSError: pass
            out, err = p.communicate()
        os.unlink(fill); sh("sync", "-f", FILES)
        what = f"full {i}: {(err or out).strip()[-90:]}"; print(what, flush=True)
        to_the_end(M, S, nothing_lost(M, S, orig, what), photos, what); detach_all()
    print("fulls ALL GOOD")

def pulls(n):
    """The disk is pulled out: from one moment on every read and write fails (ext4 only)."""
    import fcntl, struct
    orig = before(); M, S = chosen_of(orig); photos = f"{LAB}/photos.list"
    random.seed(int(os.environ.get("SEED", "1")))
    for i in range(n):
        begin(); p = start("move", photos); t = random.uniform(.8, 9); time.sleep(t)
        d = os.open(FILES, os.O_RDONLY); fcntl.ioctl(d, 0x8004587D, struct.pack("I", 2)); os.close(d)
        out, err = p.communicate(timeout=200)
        what = f"pulled after {t:.1f}s: exit {p.returncode} {out.strip()[-160:]} {err.strip()[-160:]}"; print(what, flush=True)
        detach_all(); attach(f"{OUT}/run/pool.img", FILES); attach(f"{OUT}/run/index.img", INDEX)
        to_the_end(M, S, nothing_lost(M, S, orig, what), photos, what); detach_all()
    print("pulls ALL GOOD")

def twice(_=0):
    begin(); r = run("twice"); print(r.stdout)
    assert "move_busy" in r.stdout and "secret.busy" in r.stdout; detach_all(); print("twice ALL GOOD")

CASES.update(fulls=fulls, pulls=pulls, twice=twice)

def leaks(_=0):
    """After a move and an import into it: what is left outside of the folder, in files and in old blocks."""
    orig = before(); M, S = chosen_of(orig); photos = f"{LAB}/photos.list"
    begin(); r = run("move", photos); r2 = run("in", f"{LAB}/src/home"); logs = r.stderr + r2.stderr
    ids = [l.split(" ")[0] for l in open(photos)]
    words = {"name": [b"M_00", b"Mxxxxx", "MΓοζρε".encode(), b"M%d7", b"M_big"], "sum": [h.encode() for h in list(M.values())[:200]],
             "photo id": [i.encode() for i in ids], "password": [PW.encode()]}
    for top in (INDEX, FILES, "/run/alp"):
        for d, ds, fs in os.walk(top):
            ds[:] = [x for x in ds if x not in (".alp-secret",)]
            for f in fs:
                p = os.path.join(d, f); b = open(p, "rb").read() if os.path.isfile(p) else b""
                for k, ws in words.items():
                    n = sum(1 for w in ws if w in b or w in p.encode())
                    if n: print(f"left: {k} ({n}) in {p}")
    for k, ws in words.items():
        assert not any(w.decode("utf-8") in logs for w in ws), f"{k} in the log"
    os.sync(); detach_all()
    for img in ("index", "pool"):
        b = open(f"{OUT}/run/{img}.img", "rb"); hits = {k: 0 for k in words}; keep = b""
        while c := b.read(64 << 20):
            if c.count(0) == len(c): continue
            for k, ws in words.items(): hits[k] += sum((keep + c).count(w) for w in ws[:20])
            keep = c[-300:]
        print("old blocks of", img, hits)
    print("log:", logs.strip()[:400]); print("leaks done")

CASES["leaks"] = leaks
