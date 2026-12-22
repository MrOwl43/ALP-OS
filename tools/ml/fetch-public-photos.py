#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Download freely licensed photos from Wikimedia Commons, one folder per
topic in topics.txt, for search-check.py (ADR 0056). Never uses the family's
own photos. Keeps public domain, CC0, CC BY and CC BY-SA files (the photos
stay on the test machine; sources.jsonl records each file's licence and
page). Resumes: files already listed in sources.jsonl are skipped.

Standard library only. Usage:
    fetch-public-photos.py <out-dir> [--per-topic N] [--topics topics.txt]
Exit 1 if any topic got fewer than half of N photos.
"""
import argparse
import json
import pathlib
import time
import urllib.error
import urllib.parse
import urllib.request

API = "https://commons.wikimedia.org/w/api.php"
UA = "alp-ml-search-check/1 (ALP-OS smart search test; https://github.com/MrOwl43/ALP-OS)"
FREE = ("public domain", "pd", "cc0", "cc by", "cc-by")


def get(url, tries=6):
    for i in range(tries):
        try:
            req = urllib.request.Request(url, headers={"User-Agent": UA})
            with urllib.request.urlopen(req, timeout=60) as r:
                return r.read()
        except urllib.error.HTTPError as e:
            if e.code not in (429, 500, 502, 503, 504) or i == tries - 1:
                raise
            time.sleep(int(e.headers.get("Retry-After") or 10 * (i + 1)))
        except (urllib.error.URLError, TimeoutError):
            if i == tries - 1:
                raise
            time.sleep(10 * (i + 1))
    raise RuntimeError("unreachable")


def api(params):
    q = urllib.parse.urlencode({**params, "format": "json", "formatversion": "2"})
    return json.loads(get(f"{API}?{q}"))


def files(category):
    cont = {}
    while True:
        data = api({
            "action": "query", "generator": "categorymembers", "gcmtitle": f"Category:{category}",
            "gcmtype": "file", "gcmlimit": "100", "prop": "imageinfo",
            "iiprop": "url|extmetadata|mime", "iiurlwidth": "1440", **cont,
        })
        for page in data.get("query", {}).get("pages", []):
            info = (page.get("imageinfo") or [{}])[0]
            if info.get("mime") != "image/jpeg":
                continue
            lic = info.get("extmetadata", {}).get("LicenseShortName", {}).get("value", "").lower()
            if lic.startswith(FREE):
                yield page["title"], info.get("thumburl") or info["url"], lic, info.get("descriptionurl", "")
        if "continue" not in data:
            return
        cont = {k: v for k, v in data["continue"].items() if k != "continue"}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("out")
    ap.add_argument("--per-topic", type=int, default=12)
    ap.add_argument("--topics", default=str(pathlib.Path(__file__).with_name("topics.txt")))
    a = ap.parse_args()
    out = pathlib.Path(a.out)
    out.mkdir(parents=True, exist_ok=True)
    log = out / "sources.jsonl"
    seen = set()
    if log.exists():
        seen = {json.loads(l)["title"] for l in log.read_text().splitlines() if l.strip()}
    short = []
    for line in pathlib.Path(a.topics).read_text(encoding="utf-8").splitlines():
        if not line.strip() or line.startswith("#"):
            continue
        folder, _en, _he, *cats = line.split()
        d = out / folder
        d.mkdir(exist_ok=True)
        n = len(list(d.glob("*.jpg")))
        for cat in cats:
            if n >= a.per_topic:
                break
            try:
                for title, url, lic, page in files(cat):
                    if n >= a.per_topic:
                        break
                    if title in seen:
                        continue
                    name = f"{n:03d}.jpg"
                    (d / name).write_bytes(get(url))
                    with log.open("a", encoding="utf-8") as f:
                        f.write(json.dumps({"title": title, "topic": folder, "file": name,
                                            "licence": lic, "page": page}) + "\n")
                    seen.add(title)
                    n += 1
                    time.sleep(1)
            except Exception as e:  # one bad category must not stop the rest
                print(f"{folder}: {cat}: {e}")
        print(f"{folder}: {n} photos")
        if n < a.per_topic / 2:
            short.append(folder)
    if short:
        print("TOO FEW PHOTOS:", " ".join(short))
        raise SystemExit(1)


if __name__ == "__main__":
    main()
