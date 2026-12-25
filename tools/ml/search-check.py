#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Measure smart search on public photos (ADR 0056), through a running
`alp-ml serve`, the same way the photo service calls it.

For every photo in <photos>/<topic>/*.jpg it asks for the picture's numbers;
for every query in topics.txt (English and right-to-left) it asks for the text's
numbers, ranks all photos by closeness and counts how many of the top 5 are
from the right topic, once as typed and once wrapped in a caption ("a photo
of ..." or --second-caption, as `alp-ml serve` does with every short search). Prints one
line per query, the averages, and how long one photo took.

Standard library only. Usage (alp-ml must already be serving):
    search-check.py <photos> [--url http://127.0.0.1:3003] [--model ViT-B-16-SigLIP2__webli]
Exit 1 if the English average is under 0.8 (the right-to-left average is measured,
not judged).
"""
import argparse
import json
import math
import pathlib
import time
import urllib.request
import uuid


def predict(url, entries, field, data):
    b = uuid.uuid4().hex
    body = (f'--{b}\r\nContent-Disposition: form-data; name="entries"\r\n\r\n{json.dumps(entries)}\r\n'
            f'--{b}\r\nContent-Disposition: form-data; name="{field}"\r\n\r\n').encode() + data + f"\r\n--{b}--\r\n".encode()
    req = urllib.request.Request(f"{url}/predict", data=body, method="POST",
                                 headers={"Content-Type": f"multipart/form-data; boundary={b}"})
    with urllib.request.urlopen(req, timeout=300) as r:
        return json.loads(json.load(r)["clip"])


def cos(a, b):
    return sum(x * y for x, y in zip(a, b)) / (math.sqrt(sum(x * x for x in a)) * math.sqrt(sum(y * y for y in b)))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("photos")
    ap.add_argument("--url", default="http://127.0.0.1:3003")
    ap.add_argument("--model", default="ViT-B-16-SigLIP2__webli")
    ap.add_argument("--topics", default=str(pathlib.Path(__file__).with_name("topics.txt")))
    ap.add_argument("--second-caption", default="{}", help="the caption for second-language queries")
    a = ap.parse_args()
    with urllib.request.urlopen(f"{a.url}/ping", timeout=10) as r:
        assert r.read() == b"pong", "alp-ml is not answering /ping"
    queries = []
    for line in pathlib.Path(a.topics).read_text(encoding="utf-8").splitlines():
        if line.strip() and not line.startswith("#"):
            folder, en, he, *_ = line.split()
            queries.append((folder, en.replace("_", " "), he.replace("_", " ")))
    photos, took = [], []
    for folder, _, _ in queries:
        for p in sorted((pathlib.Path(a.photos) / folder).glob("*.jpg")):
            t = time.monotonic()
            v = predict(a.url, {"clip": {"visual": {"modelName": a.model}}}, "image", p.read_bytes())
            took.append(time.monotonic() - t)
            photos.append((folder, p.name, v))
    print(f"{len(photos)} photos, {sum(took[1:]) / max(1, len(took) - 1):.2f} s a photo "
          f"(the first, with loading, {took[0]:.1f} s)")
    caption = {"en": "a photo of {}", "he": a.second_caption}
    scores = {(lang, kind): [] for lang in ("en", "he") for kind in ("typed", "caption")}
    for folder, en, he in queries:
        for lang, q in (("en", en), ("he", he)):
            if q == "-":
                continue
            for kind, text in (("typed", q), ("caption", caption[lang].format(q))):
                t = predict(a.url, {"clip": {"textual": {"modelName": a.model}}}, "text", text.encode())
                top = sorted(photos, key=lambda p: -cos(t, p[2]))[:5]
                hit = sum(1 for p in top if p[0] == folder) / 5
                scores[(lang, kind)].append(hit)
                print(f"{lang} {kind:7} {q!r:14} {hit:.1f}  top: {' '.join(p[0] + '/' + p[1] for p in top)}")
    avg = {k: sum(v) / len(v) if v else 0.0 for k, v in scores.items()}
    en = avg[("en", "typed")]
    print(f"English average {en:.2f} (caption {avg[('en', 'caption')]:.2f}), "
          f"Right-to-left average {avg[('he', 'typed')]:.2f} (caption {avg[('he', 'caption')]:.2f})")
    raise SystemExit(0 if en >= 0.8 else 1)


if __name__ == "__main__":
    main()
