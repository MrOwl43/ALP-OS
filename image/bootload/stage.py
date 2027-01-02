#!/usr/bin/env -S python3 -I
# SPDX-License-Identifier: AGPL-3.0-or-later
"""mkosi postinst script: the loading screen (Plymouth, ADR 0075).

Puts the ALP-OS theme into the image and, as a second small initrd, into the
start file, so that the picture is there before the system disk is open. The
steps in the details name systemd units; the build stops when one of them is
not in the image, because its line would then never get its "OK".

  stage.py            in mkosi (BUILDROOT, ARTIFACTDIR, SRCDIR)
  stage.py <folder>   only the theme, into a folder (tests)
"""
import os
import re
import shutil
import sys

SRC = os.environ.get("SRCDIR") or os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
HERE = os.path.join(SRC, "bootload")
THEME = "usr/share/plymouth/themes/alp"
CONF = "etc/plymouth/plymouthd.conf"
WAIT = "usr/lib/systemd/system/plymouth-start.service.d/50-alp.conf"
SIZES = ("1", "1.5", "2", "3")
ART = ("logo118", "logo110", "title", "track", "fill", "closed", "open", "glyphs", "glyphs-ok",
       # A start that failed (ADR 0090): two titles, three tries, what to do.
       "logo150", "failed", "failed3", "try1", "try2", "try3", "help")

# (unit, words). The first two run in the initrd; systemd makes them from
# the kernel command line.
MADE = ("systemd-veritysetup@root.service", "sysroot.mount")
STEPS = (
    (MADE[0], "Checking the system files"),
    (MADE[1], "Found the disk ALP-OS runs from"),
    ("systemd-timesyncd.service", "Starting the time sync"),
    ("systemd-networkd.service", "Starting the network"),
    ("alp-live-report.service", "Looking at connected disks"),
    ("alpd.service", "Starting alpd (ALP-OS core)"),
    ("alp-screen.service", "Starting the screen"),
)


def fail(msg):
    sys.exit(f"loading screen: {msg}")


def script():
    with open(os.path.join(SRC, "extra/usr/lib/alp/release"), encoding="utf-8") as f:
        version = f.read().split()[-1]
    if not re.fullmatch(r"[0-9]+(\.[0-9]+)+", version):
        fail(f"'{version}' is not a version")
    with open(os.path.join(HERE, "alp.script"), encoding="utf-8") as f:
        text = f.read()
    chars = re.search(r'^CHARS = "(.*)";$', text, re.M).group(1)
    wide = int(re.search(r"^WIDE = (\d+);", text, re.M).group(1))
    lines = [f'VERSION = "{version}";', f"STEPS = {len(STEPS)};"]
    for i, (unit, words) in enumerate(STEPS, 1):
        if len(words) + 2 > wide or not set(words) <= set(chars):
            fail(f"'{words}' is too long or has a character without a picture")
        lines.append(f'step[{i}].unit = "{unit}"; step[{i}].text = "{words}"; step[{i}].done = 0;')
    if text.count("#@STEPS@") != 1:
        fail("alp.script has no place for the steps")
    return text.replace("#@STEPS@", "\n".join(lines))


def theme():
    """{path in the image: bytes}"""
    out = {f"{THEME}/alp.script": script().encode()}
    for name, to in (("alp.plymouth", f"{THEME}/alp.plymouth"), ("plymouthd.conf", CONF), ("plymouth-start.conf", WAIT)):
        with open(os.path.join(HERE, name), "rb") as f:
            out[to] = f.read()
    for size in SIZES:
        for name in ART:
            path = os.path.join(HERE, "art", size, f"{name}.png")
            if not os.path.isfile(path):
                fail(f"picture missing: {path}")
            with open(path, "rb") as f:
                out[f"{THEME}/{size}/{name}.png"] = f.read()
    return out


def cpio(files, modes={}):
    """The files and their folders as a "newc" archive, owned by root, with
    the build's fixed time."""
    when = int(os.environ.get("SOURCE_DATE_EPOCH", "0"))
    folders = set()
    for path in files:
        while "/" in path:
            path = path.rsplit("/", 1)[0]
            folders.add(path)
    entries = [(p, 0o040755, b"") for p in sorted(folders)]
    entries += [(p, 0o100000 | modes.get(p, 0o644), files[p]) for p in sorted(files)]
    entries.append(("TRAILER!!!", 0, b""))
    out = bytearray()
    for i, (name, mode, data) in enumerate(entries, 1):
        name = name.encode() + b"\0"
        head = (i, mode, 0, 0, 1, when if mode else 0, len(data), 0, 0, 0, 0, len(name), 0)
        out += b"070701" + b"".join(b"%08X" % n for n in head) + name
        out += b"\0" * (-len(out) % 4) + data
        out += b"\0" * (-len(out) % 4)
    return bytes(out)


def put(root, files, modes={}):
    for path, data in files.items():
        to = os.path.join(root, path)
        os.makedirs(os.path.dirname(to), exist_ok=True)
        with open(to, "wb") as f:
            f.write(data)
        os.chmod(to, modes.get(path, 0o644))


def main():
    files = theme()
    if len(sys.argv) > 1 and os.path.isdir(sys.argv[1]):
        put(sys.argv[1], files)
        return
    root = os.environ.get("BUILDROOT") or fail("BUILDROOT is not set")
    artifacts = os.environ.get("ARTIFACTDIR") or fail("ARTIFACTDIR is not set")
    units = [os.path.join(root, d) for d in ("etc/systemd/system", "usr/lib/systemd/system")]
    for unit, _ in STEPS:
        if unit not in MADE and not any(os.path.isfile(os.path.join(d, unit)) for d in units):
            fail(f"{unit} is not in the image")
    if not shutil.which("plymouthd", path=os.path.join(root, "usr/sbin")):
        fail("plymouthd is not in the image")
    put(root, files)
    initrds = os.path.join(artifacts, "io.mkosi.initrd")
    os.makedirs(initrds, exist_ok=True)
    with open(os.path.join(initrds, "50-alp-loading-screen.cpio"), "wb") as f:
        f.write(cpio(files))
    print(f"loading screen: theme with {len(STEPS)} steps in the image and the start file")


if __name__ == "__main__":
    main()
