#!/usr/bin/env -S python3 -I
# SPDX-License-Identifier: AGPL-3.0-or-later
"""mkosi postinst script: a start that fails early starts again (ADR 0090).

Where systemd would open an emergency shell, which nobody can use here (the
root account is locked), alp-early-start says so and restarts the computer.
It goes into the image and, as a small initrd of its own, into the start
file; the entry for older Macs copies that initrd (image/older-macs). Only
the start file also gets the watch for a start that hangs.
"""
import importlib.util
import os
import sys

SRC = os.environ.get("SRCDIR") or os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
UNITS = "usr/lib/systemd/system"
PROGRAM = "usr/lib/alp/alp-early-start"
BOTH = {PROGRAM: "alp-early-start", f"{UNITS}/emergency.service.d/50-alp.conf": "emergency.conf"}
START_FILE = {
    f"{UNITS}/alp-early-watch.service": "alp-early-watch.service",
    f"{UNITS}/sysinit.target.d/50-alp-early-watch.conf": "sysinit.conf",
    "usr/lib/modules-load.d/alp-early-start.conf": "modules-load.conf",
}


def main():
    if len(sys.argv) > 1 and sys.argv[1] == "build":
        return
    # mkosi's initrd archive is written by the loading screen's script.
    spec = importlib.util.spec_from_file_location("bootload", os.path.join(SRC, "bootload", "stage.py"))
    bootload = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(bootload)
    root = os.environ.get("BUILDROOT") or bootload.fail("BUILDROOT is not set")
    artifacts = os.environ.get("ARTIFACTDIR") or bootload.fail("ARTIFACTDIR is not set")

    def read(names):
        out = {}
        for path, name in names.items():
            with open(os.path.join(SRC, "early-start", name), "rb") as f:
                out[path] = f.read()
        return out

    # What it replaces and what it needs; without them it would do nothing.
    for need in ("usr/bin/bash", "usr/bin/mount", "usr/bin/systemctl", "usr/bin/chattr",
                 f"{UNITS}/emergency.service", f"{UNITS}/alp-early-started.service"):
        if not os.path.isfile(os.path.join(root, need)):
            bootload.fail(f"{need} is not in the image (alp-early-start)")
    modes = {PROGRAM: 0o755}
    both = read(BOTH)
    bootload.put(root, both, modes)
    initrds = os.path.join(artifacts, "io.mkosi.initrd")
    os.makedirs(initrds, exist_ok=True)
    with open(os.path.join(initrds, "70-alp-early-start.cpio"), "wb") as f:
        f.write(bootload.cpio({**both, **read(START_FILE)}, modes))
    print("early start: the restart is in the image and in the start file")


if __name__ == "__main__":
    main()
