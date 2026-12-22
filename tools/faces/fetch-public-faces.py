#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Download public-domain photos of the people in people.txt from Wikimedia
Commons, one folder per person, for `alp-faces eval` (ADR 0052). Never uses
the family's own photos. Only files whose Commons licence is public domain or
CC0 are kept; a JSON line per file records where it came from.

Each person has one or more Commons categories. Photos are often filed in
sub-categories ("Joe Biden in March 2010"), so sub-categories are followed
too, two levels deep, but only those named after the person and not shared
with others ("... with ...", "... and ...", families, meetings), so another
person's face does not end up in the wrong folder.
Sub-categories of work by the person ("Photographs by ...") are skipped:
they hold photos the person took, not photos of them.

Ends with a summary. Exit status: 2 when any person got no photos, 1 when
fewer than --min-people people got at least --min-photos photos, else 0.
Running it again keeps what was already downloaded and adds to it.

Standard library only. Usage:
    fetch-public-faces.py <out-dir> [--per-person N] [--people people.txt]
        [--min-photos 10] [--min-people 8]
"""
import argparse
import json
import pathlib
import sys
import time
import urllib.error
import urllib.parse
import urllib.request

API = "https://commons.wikimedia.org/w/api.php"
UA = "alp-faces-eval/2 (ALP-OS face model test; https://github.com/MrOwl43/ALP-OS)"
# Commons LicenseShortName values that are free of any condition.
FREE = ("public domain", "pd", "cc0", "cc-zero", "cc zero")
# Sub-categories with these words show other people too, or no photo.
SHARED = ("_with_", "_and_", "family", "families", "meeting", "visit", "group", "wedding",
          "signature", "logo", "caricature", "cartoon", "statue", "mural", "painting",
          "drawing", "impersonat", "lookalike", "wax")
# A standard thumbnail width on Commons (cached, fewer throttled requests).
WIDTH = 1280
MAX_CATEGORIES = 60


def log(msg):
    print(msg, file=sys.stderr, flush=True)


def get(url, binary=False):
    """GET with retries on throttling (429) and server errors, honouring
    Retry-After. Raises after the last try."""
    delay = 5
    for attempt in range(6):
        req = urllib.request.Request(url, headers={"User-Agent": UA})
        try:
            with urllib.request.urlopen(req, timeout=120) as r:
                data = r.read()
                return data if binary else json.loads(data)
        except urllib.error.HTTPError as e:
            if e.code not in (429, 500, 502, 503, 504) or attempt == 5:
                raise
            try:
                wait = int(e.headers.get("Retry-After") or delay)
            except ValueError:
                wait = delay
            log(f"  server said {e.code}, waiting {wait} s")
            time.sleep(wait)
            delay = min(delay * 2, 120)
        except urllib.error.URLError:
            if attempt == 5:
                raise
            time.sleep(delay)
            delay = min(delay * 2, 120)
    raise RuntimeError("unreachable")


def api(params, tries=5):
    q = urllib.parse.urlencode({**params, "format": "json", "formatversion": "2", "maxlag": "5"})
    data = get(f"{API}?{q}")
    if "error" in data:
        if data["error"].get("code") == "maxlag" and tries > 0:
            time.sleep(10)
            return api(params, tries - 1)
        raise RuntimeError(f"Commons: {data['error'].get('info', data['error'])}")
    return data


def members(category):
    """(files, sub-categories) directly in a category, all pages."""
    files, subs, cont = [], [], {}
    while True:
        data = api({"action": "query", "list": "categorymembers",
                    "cmtitle": f"Category:{category}", "cmtype": "file|subcat",
                    "cmlimit": "500", **cont})
        for m in data.get("query", {}).get("categorymembers", []):
            if m["ns"] == 6:
                files.append(m["title"])
            elif m["ns"] == 14:
                subs.append(m["title"].split(":", 1)[1].replace(" ", "_"))
        if "continue" not in data:
            return files, subs
        cont = {"cmcontinue": data["continue"]["cmcontinue"]}


def own(sub, name):
    s, n = sub.lower(), name.lower()
    # "Photographs by <name>" holds photos the person took, not photos of them.
    return n in s and f"by_{n}" not in s and not any(w in s for w in SHARED)


def candidates(name, categories, want):
    """File titles of the person: the categories in the order given, then
    their own sub-categories, breadth first, until `want` titles."""
    titles, seen_cats = [], set()
    queue = [(c, 0) for c in categories]
    while queue and len(titles) < want and len(seen_cats) < MAX_CATEGORIES:
        cat, depth = queue.pop(0)
        if cat in seen_cats:
            continue
        seen_cats.add(cat)
        try:
            files, subs = members(cat)
        except Exception as e:  # a missing category is not fatal by itself
            log(f"  category {cat}: {e}")
            continue
        for f in files:
            if f not in titles:
                titles.append(f)
        if depth < 2:
            queue.extend((s, depth + 1) for s in subs if own(s, name))
    return titles, len(seen_cats)


def free_jpegs(titles):
    """(title, url, licence, page) of the free JPEG photos among `titles`,
    and how many were left out for which reason."""
    out = []
    why = {"not a JPEG": 0, "not public domain or CC0": 0, "too small": 0}
    for i in range(0, len(titles), 50):
        data = api({"action": "query", "titles": "|".join(titles[i:i + 50]),
                    "prop": "imageinfo", "iiprop": "url|extmetadata|mime|size",
                    "iiurlwidth": str(WIDTH)})
        for page in data.get("query", {}).get("pages", []):
            info = (page.get("imageinfo") or [{}])[0]
            if info.get("mime") != "image/jpeg":
                why["not a JPEG"] += 1
                continue
            meta = info.get("extmetadata", {})
            lic = meta.get("LicenseShortName", {}).get("value", "").strip().lower()
            if not lic.startswith(FREE):
                why["not public domain or CC0"] += 1
                continue
            if min(info.get("width", 0), info.get("height", 0)) < 400:
                why["too small"] += 1
                continue
            out.append((page["title"], info.get("thumburl") or info["url"], lic,
                        info.get("descriptionurl", "")))
    # Keep the category order (the API returns pages sorted by title).
    order = {t: n for n, t in enumerate(titles)}
    out.sort(key=lambda x: order.get(x[0], 0))
    return out, why


def fetch_person(out, folder, name, categories, per_person):
    d = out / folder
    d.mkdir(parents=True, exist_ok=True)
    src = d / "sources.jsonl"
    done = set()
    if src.exists():
        done = {json.loads(l)["title"] for l in src.read_text().splitlines() if l.strip()}
    n = len(done)
    if n >= per_person:
        return n
    titles, cats = candidates(name, categories, per_person * 4)
    found, why = free_jpegs(titles)
    log(f"  {len(titles)} files in {cats} categories; {len(found)} free JPEG photos"
        + "".join(f"; {v} {k}" for k, v in why.items() if v))
    with open(src, "a") as rec:
        for title, url, lic, page in found:
            if n >= per_person:
                break
            if title in done:
                continue
            file = f"{n:03d}.jpg"
            try:
                (d / file).write_bytes(get(url, binary=True))
            except Exception as e:
                log(f"  {title}: {e}")
                continue
            rec.write(json.dumps({"file": file, "title": title, "licence": lic, "page": page}) + "\n")
            n += 1
            time.sleep(1)  # be polite to Commons
    return n


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("out")
    ap.add_argument("--per-person", type=int, default=25)
    ap.add_argument("--people", default=str(pathlib.Path(__file__).with_name("people.txt")))
    ap.add_argument("--min-photos", type=int, default=10)
    ap.add_argument("--min-people", type=int, default=8)
    a = ap.parse_args()
    out = pathlib.Path(a.out)
    got = {}
    for line in pathlib.Path(a.people).read_text().splitlines():
        if not line.strip() or line.startswith("#"):
            continue
        folder, name, *categories = line.split()
        log(f"{folder}:")
        try:
            got[folder] = fetch_person(out, folder, name, categories or [name], a.per_person)
        except Exception as e:
            log(f"  failed: {e}")
            got[folder] = 0
        print(f"{folder}: {got[folder]} photos", flush=True)

    empty = [f for f, n in got.items() if n == 0]
    enough = [f for f, n in got.items() if n >= a.min_photos]
    print(f"\n{len(enough)} of {len(got)} people have at least {a.min_photos} photos.")
    if empty:
        print("NO PHOTOS for: " + ", ".join(empty) + " (the lines above say why)", file=sys.stderr)
        sys.exit(2)
    if len(enough) < a.min_people:
        print(f"TOO FEW: need {a.min_people} people with {a.min_photos} photos or more",
              file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    main()
