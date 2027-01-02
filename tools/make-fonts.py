#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Makes assets/fonts/*.ttf again from the upstream files (ADR 0102).

Run by hand, never by the build: needs fontTools 4.69.1. Give the folder that
holds the two upstream files, named as in SOURCES, from the repository
github.com/google/fonts, folders ofl/inter and ofl/fraunces.
"""

import hashlib
import pathlib
import sys

from fontTools.ttLib import TTFont
from fontTools.varLib import instancer

OUT = pathlib.Path(__file__).resolve().parent.parent / "assets" / "fonts"
# Upstream file, its SHA-256, the axes set to one value (weight stays).
SOURCES = {
    "Inter.ttf": (
        "Inter[opsz,wght].ttf",
        "29160a80ff49ddcab2c97711247e08b1fab27a484a329ce8b813d820dc559031",
        {"opsz": 14},
    ),
    "Fraunces.ttf": (
        "Fraunces[SOFT,WONK,opsz,wght].ttf",
        "177ff6c0f14e5550a3c624247cd1189611d4eb65d000b14944c63d967958abbb",
        {"opsz": 14, "SOFT": 0, "WONK": 0},
    ),
}


def sha256(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    for name, (source, want, axes) in SOURCES.items():
        path = pathlib.Path(sys.argv[1]) / source
        if sha256(path) != want:
            sys.exit(f"{source}: not the expected file")
        font = TTFont(path, recalcTimestamp=False)
        instancer.instantiateVariableFont(font, axes, inplace=True)
        font.save(OUT / name)
        print(name, sha256(OUT / name))


if __name__ == "__main__":
    main()
