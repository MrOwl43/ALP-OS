#!/usr/bin/env -S python3 -I
# SPDX-License-Identifier: AGPL-3.0-or-later
"""mkosi postinst script: the root comes from the disk that started (ADR 0088).

Puts the udev rule and its program into the image and, as a small initrd of
its own, into the start file: the root is looked for there. The entries that
start the kernel by themselves copy that initrd (image/older-macs).
"""
import importlib.util
import os
import sys

SRC = os.environ.get("SRCDIR") or os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
FILES = {
    "usr/lib/udev/rules.d/61-alp-own-root.rules": 0o644,
    "usr/lib/alp/alp-own-root": 0o755,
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
    files = {}
    for path in FILES:
        with open(os.path.join(SRC, "own-root", os.path.basename(path)), "rb") as f:
            files[path] = f.read()
    for need in ("usr/bin/bash", "usr/bin/udevadm", "usr/lib/udev/rules.d/60-persistent-storage.rules"):
        if not os.path.isfile(os.path.join(root, need)):
            bootload.fail(f"{need} is not in the image")
    bootload.put(root, files, FILES)
    initrds = os.path.join(artifacts, "io.mkosi.initrd")
    os.makedirs(initrds, exist_ok=True)
    with open(os.path.join(initrds, "60-alp-own-root.cpio"), "wb") as f:
        f.write(bootload.cpio(files, FILES))
    print("own root: the rule is in the image and in the start file")


if __name__ == "__main__":
    main()
