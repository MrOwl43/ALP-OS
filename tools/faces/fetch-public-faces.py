#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Download public-domain photos of the people in people.txt from Wikimedia
Commons, one folder per person, for `alp-faces eval` (ADR 0052). Never uses
the family's own photos. Only files whose Commons licence is public domain or
CC0 are kept; a JSON line per file records where it came from.

Standard library only. Usage:
    fetch-public-faces.py <out-dir> [--per-person N] [--people people.txt]
"""
import argparse
import json
import pathlib
import time
import urllib.parse
import urllib.request

API = "https://commons.wikimedia.org/w/api.php"
UA = "alp-faces-eval/1 (ALP-OS face model test; https://github.com/MrOwl43/ALP-OS)"
FREE = ("public domain", "pd", "cc0")


def api(params):
    q = urllib.parse.urlencode({**params, "format": "json", "formatversion": "2"})
    req = urllib.request.Request(f"{API}?{q}", headers={"User-Agent": UA})
    with urllib.request.urlopen(req, timeout=60) as r:
        return json.load(r)


def files(category, limit):
    data = api({
        "action": "query", "generator": "categorymembers", "gcmtitle": f"Category:{category}",
        "gcmtype": "file", "gcmlimit": str(min(limit * 3, 200)), "prop": "imageinfo",
        "iiprop": "url|extmetadata|mime", "iiurlwidth": "1440",
    })
    for page in data.get("query", {}).get("pages", []):
        info = (page.get("imageinfo") or [{}])[0]
        if info.get("mime") != "image/jpeg":
            continue
        meta = info.get("extmetadata", {})
        lic = meta.get("LicenseShortName", {}).get("value", "").lower()
        if not lic.startswith(FREE):
            continue
        yield page["title"], info.get("thumburl") or info["url"], lic, info.get("descriptionurl", "")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("out")
    ap.add_argument("--per-person", type=int, default=25)
    ap.add_argument("--people", default=str(pathlib.Path(__file__).with_name("people.txt")))
    a = ap.parse_args()
    out = pathlib.Path(a.out)
    for line in pathlib.Path(a.people).read_text().splitlines():
        if not line.strip() or line.startswith("#"):
            continue
        folder, category = line.split()
        d = out / folder
        d.mkdir(parents=True, exist_ok=True)
        n = 0
        try:
            found = list(files(category, a.per_person))
        except Exception as e:  # network or missing category: skip the person
            print(f"skip {folder}: {e}")
            continue
        with open(d / "sources.jsonl", "a") as log:
            for title, url, lic, page in found:
                if n >= a.per_person:
                    break
                name = f"{n:03d}.jpg"
                req = urllib.request.Request(url, headers={"User-Agent": UA})
                with urllib.request.urlopen(req, timeout=120) as r:
                    (d / name).write_bytes(r.read())
                log.write(json.dumps({"file": name, "title": title, "licence": lic, "page": page}) + "\n")
                n += 1
                time.sleep(0.5)  # be polite to Commons
        print(f"{folder}: {n} photos")


if __name__ == "__main__":
    main()
