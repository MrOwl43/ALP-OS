#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Write crates/alp-hw/src/nvidia-cards.txt from the README.md of NVIDIA's
open kernel modules (the tag of the driver version in image/gpu/driver.lock):
the cards that driver supports. Run again whenever the driver changes.

Usage: tools/gpu/nvidia-cards.py <README.md> <version> > crates/alp-hw/src/nvidia-cards.txt
"""
import re
import sys

rows = {}
with open(sys.argv[1], encoding="utf-8") as f:
    for line in f:
        m = re.match(r"^\|\s*(.+?)\s*\|\s*([0-9A-F]{4})((?: [0-9A-F]{4}){2})?\s*\|", line)
        if not m:
            continue
        name, device, board = m.group(1), m.group(2).lower(), m.group(3)
        name = re.sub(r"^NVIDIA ", "", re.sub(r" with Max-Q Design$", "", name))
        # A line for every board of a chip wins over one maker's board.
        if device not in rows or (rows[device][1] and not board):
            rows[device] = (name, bool(board))
if len(rows) < 100:
    sys.exit("too few cards: is this the right README.md?")
version = sys.argv[2]
print(f"# Graphics cards the NVIDIA driver {version} with open kernel modules supports (ADR 0060).")
print('# From "Compatible GPUs" in README.md of github.com/NVIDIA/open-gpu-kernel-modules, tag')
print(f"# {version} (MIT). PCI device id (vendor 10de), then the name. Made by")
print("# tools/gpu/nvidia-cards.py.")
for device in sorted(rows):
    print(device, rows[device][0])
