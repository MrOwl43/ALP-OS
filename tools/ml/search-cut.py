#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Where a search has to end (ADR 0084). The photo service returns every
photo, the nearest first; this prints how far each photo is from each search,
for photos in one folder per topic, so that the cut can be chosen and checked.

Standard library only. Usage: search-cut.py <photos> <model name> [server]
One line per kind of sentence and search: the distance times 1000 of every photo, in the
order of the first line.
"""
import json
import pathlib
import sys
import urllib.request

photos, model = pathlib.Path(sys.argv[1]), sys.argv[2]
server = sys.argv[3] if len(sys.argv) > 3 else "http://127.0.0.1:3003"
SEARCHES = """dog|cat|car|beach|mountains|flowers|food|snow|people|night|document|boat|airplane|wedding|baby|guitar
red car|my dog on the beach|a receipt|birthday cake|passport|sunset|elephant|horse|bicycle|swimming pool|child|train
screenshot|football|kitchen|tree|sea|woman|man smiling|city at night|pizza|xqzt""".replace("\n", "|").split("|")
SENTENCES = ["{}", "a photo of {}", "This is a photo of {}."]


def ask(kind, extra):
    b = b""
    entries = json.dumps({"clip": {kind: {"modelName": model}}}).encode()
    for name, data in [("entries", entries), extra]:
        b += b'--B\r\nContent-Disposition: form-data; name="' + name.encode() + b'"\r\n\r\n' + data + b"\r\n"
    r = urllib.request.Request(server + "/predict", b + b"--B--\r\n", {"Content-Type": "multipart/form-data; boundary=B"})
    v = json.loads(json.load(urllib.request.urlopen(r, timeout=300))["clip"])
    n = sum(x * x for x in v) ** 0.5
    return [x / n for x in v]


files = sorted(photos.glob("*/*.jpg"))
seen = [ask("visual", ("image", f.read_bytes())) for f in files]
print("photos", " ".join(f"{f.parent.name}-{f.stem}" for f in files))
for k, s in enumerate(SENTENCES):
    for q in SEARCHES:
        t = ask("textual", ("text", s.format(q).encode()))
        print(f"cut {k} {q}:", " ".join(str(round(1000 - 1000 * sum(a * b for a, b in zip(t, p)))) for p in seen))
