#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""tests/vm/check-uki.py reads every initrd that mkosi can write: a zstd frame
that ends with a zero just before the zero padding, one that has the zstd
magic inside its data, and plain archives between compressed ones (this
image's own: it stopped two builds)."""
import importlib.util
import pathlib
import random
import subprocess
import sys

sys.dont_write_bytecode = True
path = pathlib.Path(__file__).resolve().parent.parent / "vm" / "check-uki.py"
spec = importlib.util.spec_from_file_location("check_uki", path)
uki = importlib.util.module_from_spec(spec)
spec.loader.exec_module(uki)


def cpio(name, body):
    """One file in a newc cpio archive."""
    out = b""
    for n, b in ((name, body), ("TRAILER!!!", b"")):
        n = n.encode() + b"\0"
        fields = [1, 0o100644, 0, 0, 1, 0, len(b), 0, 0, 0, 0, len(n), 0]
        out += b"070701" + b"".join(b"%08X" % f for f in fields) + n
        out += b"\0" * (-len(out) % 4) + b
        out += b"\0" * (-len(out) % 4)
    return out


def zstd(body, *args):
    return subprocess.run(["zstd", "-cq", *args], input=body, capture_output=True, check=True).stdout


def padded(b):
    return b + b"\0" * (-len(b) % 4)


rnd = random.Random(1)
for _ in range(20000):
    first = zstd(cpio("one", rnd.randbytes(rnd.randrange(200, 210)) + uki.ZSTD + b"x" * 50))
    if first[-1] == 0 and len(first) % 4:
        break
else:
    sys.exit("FAIL: no frame that ends with a zero was made")
second = zstd(cpio("two", b"y" * 300000), "--no-check")
initrd = padded(cpio("raw", b"u")) + padded(first) + b"\0" * 512
initrd += cpio("own", b"o") + cpio("own2", b"") + second
assert uki.initrd_names(initrd) == ["raw", "one", "own", "own2", "two"]
for broken in (initrd[:-1], initrd + b"junk"):
    try:
        uki.initrd_names(broken)
    except SystemExit as e:
        assert str(e).startswith("FAIL: initrd: "), e
    else:
        sys.exit("FAIL: a broken initrd was taken for a whole one")
print("ok: check-uki.py reads every kind of initrd")
