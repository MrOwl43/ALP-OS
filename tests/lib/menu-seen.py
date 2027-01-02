# SPDX-License-Identifier: AGPL-3.0-or-later
"""menu-seen.py <picture.ppm> <width> <height>: ends well when the picture is
the start menu on a screen of that size: a white page with the square blue
frame of the chosen tile, half way down. The loading screen after it is white
too and its bar has the same blue, but is no square (R09-A1)."""
import sys

WHITE, BLUE = b"\xff\xff\xff", b"\x00\x71\xe3"


def places(pix, colour):
    at = pix.find(colour)
    while at >= 0:
        if at % 3 == 0:
            yield at // 3
        at = pix.find(colour, at + 1)


def menu(data, size):
    kind, w, h, _, pix = data.split(None, 4)
    w, h = int(w), int(h)
    if kind != b"P6" or [w, h] != size:
        return False
    sample = [pix[i:i + 3] for i in range(0, w * h * 3, 3 * 7)]
    blue = [(p % w, p // w) for p in places(pix, BLUE)]
    if not blue or sample.count(WHITE) < 0.8 * len(sample):
        return False
    (left, right), (top, bottom) = ((min(v), max(v)) for v in zip(*blue))
    wide, high = right - left + 1, bottom - top + 1
    return wide > 100 and abs(wide - high) <= 2 and abs(top + bottom + 1 - h) <= 4


sys.exit(not menu(open(sys.argv[1], "rb").read(), [int(a) for a in sys.argv[2:4]]))
