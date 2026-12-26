#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Where a search has to end (ADR 0084). The photo service returns every
photo, the nearest first; this prints how well each photo fits each search,
for photos in one folder per topic, so that the cut (`Spec::fits`) can be
chosen, and fails when a search finds much less than measured then, in either
script (T-GALLERY-01).

Standard library only. Usage: search-cut.py <photos> <model name> [server]
One line per search: how well every photo fits, in the order of the first
line. 100 and more is an answer.
"""
import collections
import json
import pathlib
import sys
import urllib.request

photos, model = pathlib.Path(sys.argv[1]), sys.argv[2]
server = sys.argv[3] if len(sys.argv) > 3 else "http://127.0.0.1:3003"
# A folder of photos, the search for it, and the same in the right-to-left script
# the search knows (crates/alp-ml/src/search.rs).
TOPICS = [
    ("dog", "dog", "\u05db\u05dc\u05d1"),
    ("cat", "cat", "\u05d7\u05ea\u05d5\u05dc"),
    ("car", "car", "\u05de\u05db\u05d5\u05e0\u05d9\u05ea"),
    ("beach", "beach", "\u05d7\u05d5\u05e3"),
    ("mountain", "mountains", "\u05d4\u05e8\u05d9\u05dd"),
    ("flower", "flowers", "\u05e4\u05e8\u05d7\u05d9\u05dd"),
    ("food", "food", "\u05d0\u05d5\u05db\u05dc"),
    ("snow", "snow", "\u05e9\u05dc\u05d2"),
    ("people", "people", "\u05d0\u05e0\u05e9\u05d9\u05dd"),
    ("night", "night", "\u05dc\u05d9\u05dc\u05d4"),
    ("document", "document", "\u05de\u05e1\u05de\u05da"),
    ("boat", "boat", "\u05e1\u05d9\u05e8\u05d4"),
    ("airplane", "airplane", "\u05de\u05d8\u05d5\u05e1"),
    ("wedding", "wedding", "\u05d7\u05ea\u05d5\u05e0\u05d4"),
    ("baby", "baby", "\u05ea\u05d9\u05e0\u05d5\u05e7"),
    ("guitar", "guitar", "\u05d2\u05d9\u05d8\u05e8\u05d4"),
]
# Nothing of these is in the photos: the search must end at once.
NOWHERE = ["elephant", "\u05e4\u05d9\u05dc"]


def ask(kind, extra):
    b = b""
    entries = json.dumps({"clip": {kind: {"modelName": model}}}).encode()
    for name, data in [("entries", entries), extra]:
        b += b'--B\r\nContent-Disposition: form-data; name="' + name.encode() + b'"\r\n\r\n' + data + b"\r\n"
    r = urllib.request.Request(server + "/predict", b + b"--B--\r\n", {"Content-Type": "multipart/form-data; boundary=B"})
    v = json.loads(json.load(urllib.request.urlopen(r, timeout=300))["clip"])
    return v


files = sorted(photos.glob("*/*.jpg"))
seen = [ask("visual", ("image", f.read_bytes())) for f in files]
print("photos", " ".join(f"{f.parent.name}-{f.stem}" for f in files))
topic = [f.parent.name for f in files]
failed = []


def fits(q):
    t = ask("textual", ("text", q.encode()))
    got = [sum(a * b for a, b in zip(t, p)) for p in seen]
    print(f"cut {q}:", " ".join(str(round(100 * v)) for v in got))
    return got


def language(name, column, least):
    """The first ten that are right, and whether the same photo comes for everything."""
    first, right, shown, answers = collections.Counter(), 0, 0, 0
    for row in TOPICS:
        got = fits(row[column])
        ten = sorted(range(len(got)), key=lambda i: -got[i])[:10]
        first.update(ten)
        right += sum(topic[i] == row[0] for i in ten)
        shown += sum(v >= 1 for v in got)
        answers += sum(v >= 1 and t == row[0] for v, t in zip(got, topic))
    share = 100 * right / (10 * len(TOPICS))
    same = first.most_common(1)[0][1]
    print(f"{name}: {share:.0f} % of the first ten are right, one photo is in {same} of {len(TOPICS)} searches, "
          f"{answers} right photos of {shown} shown, of {len(files)}")
    if share < least:
        failed.append(f"{name}: {share:.0f} % right, at least {least}")
    if same > MOST:
        failed.append(f"{name}: one photo is in the first ten of {same} searches, at most {MOST}")


# A photo of a wedding in the snow is right for more than one.
MOST = 5
language("left to right", 1, 72)
language("right to left", 2, 65)
for q in NOWHERE:
    found = sum(v >= 1 for v in fits(q))
    if found > 4:
        failed.append(f"{q}: {found} photos, and there is none")
if failed:
    sys.exit("search-cut: " + "; ".join(failed))
