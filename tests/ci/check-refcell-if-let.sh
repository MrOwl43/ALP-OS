#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Finds RefCell borrows that are held through the block of an if let, a while
# let or a match: a borrow_mut() inside the block, however deep, ends the app.
# Looks in every folder of the screen's code and at statements over several
# lines. A borrow inside a closure, or in a plain condition beside the let, is
# over before the block begins.
# Usage: tests/ci/check-refcell-if-let.sh [folder]
set -euo pipefail
cd "$(dirname "$0")/../.."
exec python3 -I - "${1:-crates/alp-screen/src}" <<'EOF'
import pathlib
import re
import sys

ALLOW = pathlib.Path("tests/ci/refcell-if-let.allow")
HEAD = re.compile(r"\b(?:(if|while)(?=\s+(?:let\b|[^{;]*?&&\s*let\b))|match\b)")
BORROW = re.compile(r"\.\s*borrow(?:_mut)?\(\)")
OPEN, CLOSE = "([", ")]"


def head(s, at):
    """What stands between the word at `at` and its block."""
    depth = 0
    for n in range(at, len(s)):
        c = s[n]
        if c in OPEN:
            depth += 1
        elif c in CLOSE:
            depth -= 1
        elif depth == 0 and c in "{;":
            return s[at:n] if c == "{" else ""
        if depth < 0:
            return ""
    return ""


def no_closures(s):
    """Without what stands in closures: `f(|x| ...)` is `f()`."""
    out, n = [], 0
    while n < len(s):
        m = re.compile(r"(?<=[(,])(\s*(?:move\s*)?\|[^|]*\|)").match(s, n)
        if not m:
            out.append(s[n])
            n += 1
            continue
        depth, n = 0, m.end()
        while n < len(s) and not (depth == 0 and s[n] in ")],"):
            depth += (s[n] in "([{") - (s[n] in ")]}")
            n += 1
    return "".join(out)


def parts(s):
    """The conditions of an if, at every && that is not in brackets."""
    depth, last, out = 0, 0, []
    for n, c in enumerate(s):
        depth += (c in OPEN) - (c in CLOSE)
        if depth == 0 and s.startswith("&&", n):
            out.append(s[last:n])
            last = n + 2
    return out + [s[last:]]


def held(word, s):
    s = no_closures(s)
    if word:
        s = " ".join(p for p in parts(s) if re.match(r"\s*let\b", p))
    return BORROW.search(s)


def hits(root):
    for p in sorted(pathlib.Path(root).rglob("*.rs")):
        text = p.read_text(encoding="utf-8")
        code = re.sub(r"//[^\n]*", lambda m: " " * len(m.group()), text)
        for m in HEAD.finditer(code):
            s = head(code, m.end())
            if not held(m.group(1), s):
                continue
            a = text.rfind("\n", 0, m.start()) + 1
            line = text[a : text.find("\n", a)]
            whole = text[m.start() : m.end()] + s
            if "\n" in whole:
                line = " ".join(whole.split())
            yield p, text.count("\n", 0, m.start()) + 1, line


allowed = {
    x for x in ALLOW.read_text(encoding="utf-8").splitlines() if x and x[0] != "#"
}
bad = [h for h in hits(sys.argv[1]) if f"{h[0]}:{h[2]}" not in allowed]
for p, n, line in bad:
    print(f"FAIL: {p}:{n}: borrow held through the block: {line.strip()}", file=sys.stderr)
if bad:
    print(
        "  take the value out first: let v = x.borrow().clone(); if let Some(f) = v { ... }",
        file=sys.stderr,
    )
    sys.exit(1)
print("ok: refcell if-let")
EOF
