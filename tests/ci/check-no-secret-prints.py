#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""No code that prints a secret (ADR 0062). Reads the Rust sources (without
their tests) and fails on:
  1. a print, panic or format macro that is given a value named like a secret
     (`eprintln!("{pw}")`, `format!("{}", token.as_str())`);
  2. `#[derive(Debug)]` on a type with a plain text field named like one
     (write the Debug by hand, or hold it in `Zeroizing`);
  3. a program started with one in its arguments or environment, also through
     a helper of ours (`run("x", &["--pass", pw])`): every user of the computer
     can read those, and the journal keeps them with each line the program
     logs. Secrets go to a program's input;
  4. a whole request's or answer's body in a print, `.expect(pw)`, and a secret
     written to standard error or straight to a file.
It goes by names, so it finds the slip, not a secret under another name; the
running tests (T-NOLOG-01, T-NOLOG-02) search the logs themselves.
What a format macro may build from a secret (a line for a program's input, a
request's header) stands in no-secret-prints.allow, one reviewed line each:
`<file>: <the text, white space joined>`; so does a type whose `token` only
confirms a question. A print or an argument is never allowed.

Usage: check-no-secret-prints.py [repo-root] | --self-test
"""
import pathlib
import re
import sys

NAME = (r"(?:[a-z0-9]+_)*(?:password|passwd|passphrase|pass|pw|secret|secrets|words|phrase|psk|token|cookie|"
        r"bearer|authorization|api_key|qr_text|unlock_key|pool_key|pwd|pin|passcode|seed|hunter)")
KEYS = r"password|passphrase|secret|token|words|recovery_key|key"
# Ends in the secret itself: not `pw.len()`, `words_check`, `token_path()`.
VALUE = re.compile(
    rf"(?<![\w\"])(?:\w+\s*\.\s*)*{NAME}(?:\s*\.\s*(?:as_str|as_ref|as_deref|to_string|clone|trim|join|as_bytes|"
    rf"unwrap_or_default|unwrap|borrow|expose|to_owned|lines|iter)\s*\([^()]*\))*\s*(?:\[[^\]]*\]\s*)?(?=[,)}}\]?]|:(?!:)|$)")
PRINTS = "eprintln|println|eprint|print|dbg|panic|unreachable|todo|assert|assert_eq|assert_ne|log|info|warn|error|debug|trace"
MACRO = re.compile(rf"\b({PRINTS}|format|write|writeln|format_args)!\s*([(\[{{])")
CALL = re.compile(r"\.\s*(args?|envs?)\s*(\()")
# Our own helpers: a list that begins with a text, and holds a secret.
LIST = re.compile(r"&\s*(\[)\s*\"")
OUT = re.compile(r"\.\s*(expect)\s*(\()|\b(stderr\(\)(?:\.lock\(\))?\s*\.\s*write_all|fs::write)\s*(\()")
CLOSE = {"(": ")", "[": "]", "{": "}"}


def spans(src):
    """(code, comment-free) text: comments blanked, strings kept."""
    out, i, n = [], 0, len(src)
    while i < n:
        if src.startswith("//", i):
            j = src.find("\n", i)
            j = n if j < 0 else j
            out.append(" " * (j - i))
            i = j
        elif m := re.compile(r'b?r(#*)"').match(src, i) if (i == 0 or not src[i - 1].isalnum()) else None:
            j = src.find('"' + m[1], m.end())
            j = n if j < 0 else j + 1 + len(m[1])
            out.append(src[i:j])
            i = j
        elif src[i] == '"':
            j = i + 1
            while j < n and src[j] != '"':
                j += 2 if src[j] == "\\" else 1
            out.append(src[i:j + 1])
            i = j + 1
        else:
            out.append(src[i])
            i += 1
    return "".join(out)


def body(src, at):
    """The text between the bracket at `at` and its partner."""
    want, i, n = [CLOSE[src[at]]], at + 1, len(src)
    while i < n:
        c = src[i]
        if c == '"':
            i += 1
            while i < n and src[i] != '"':
                i += 2 if src[i] == "\\" else 1
        elif c == "'" and (m := re.compile(r"'(\\.[^']*|[^\\'])'").match(src, i)):
            i = m.end() - 1
        elif c in CLOSE:
            want.append(CLOSE[c])
        elif c == want[-1]:
            want.pop()
            if not want:
                return src[at + 1:i]
        i += 1
    return src[at + 1:]


STRING = re.compile(r'"(?:\\.|[^"\\])*"', re.S)


# What `hide` takes out is no longer in the text (alp-crypto, hide.rs), and
# `log_word` gives a fixed word: whether the secret folder is meant.
HIDE = re.compile(r"\b(?:hide|hide_bytes|log_word)\((?![^()]*,\s*(?:b\"\"|&\[\])\s*\))(?:[^()]|\((?:[^()]|\([^()]*\))*\))*\)")


def secret_in(text):
    """A value named like a secret: written in the code, or in a string's braces."""
    text = HIDE.sub("hidden", text)
    for s in STRING.findall(text):
        for name in re.findall(r"(?<!\{)\{([a-z_0-9]+)[}:]", s.replace("{{", "")):
            if re.fullmatch(NAME, name):
                return name
    m = VALUE.search(STRING.sub('""', text) + ")") or re.search(rf'\[\s*"(?:{KEYS})"\s*\]', text)
    return m[0].strip() if m else None


def whole(text):
    """A body as a whole: nobody looked at what it holds."""
    m = re.search(r"\b\w+\.body\b(?!\s*\.\s*(?:len|is_empty)\b)", text)
    return m[0] if m else None


def without_tests(src):
    # A test module, and test functions outside of one, go.
    while m := re.search(r"#\[cfg\(test\)\]\s*(?:pub\s+)?(?:mod\s+\w+|impl[^{;]*|fn\s+[^{;]*)\s*(\{)", src):
        b = body(src, m.start(1))
        gone = src[m.start():m.start(1) + len(b) + 2]
        src = src.replace(gone, re.sub(r"[^\n]", " ", gone), 1)
    return src


def check(src):
    """(line, kind, what) of everything found."""
    src = without_tests(spans(src))
    line = lambda at: src.count("\n", 0, at) + 1
    for m in MACRO.finditer(src):
        b = body(src, m.start(2))
        if s := secret_in(b):
            text = " ".join(f"{m[1]}!({b})".split())
            yield line(m.start()), "format" if m[1] in ("format", "format_args") else "print", s, text
        elif m[1] not in ("format", "format_args", "write", "writeln") and (s := whole(b)):
            yield line(m.start()), "print", s, " ".join(f"{m[1]}!({b})".split())
    for m in CALL.finditer(src):
        b = body(src, m.start(2))
        # What a format macro inside builds is looked at above, and again here.
        if s := secret_in(b):
            yield line(m.start()), "argument", s, " ".join(f".{m[1]}({b})".split())
    for m in LIST.finditer(src):
        b = body(src, m.start(1))
        if s := secret_in(b):
            yield line(m.start()), "argument", s, " ".join(f"&[{b}]".split())
    for m in OUT.finditer(src):
        name, at = (m[1], m.start(2)) if m[1] else (m[3], m.start(4))
        if s := secret_in(body(src, at)):
            yield line(m.start()), "file" if name == "fs::write" else "print", s, " ".join(f"{name}({body(src, at)})".split())
    for m in re.finditer(r"#\[derive\([^\]]*\bDebug\b[^\]]*\)\]\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?"
                         r"(?:struct|enum)\s+(\w+)[^;{(]*(\{)", src):
        b = body(src, m.start(2))
        for f in re.finditer(rf"\b({NAME})\s*:\s*([^,\n]*)", b):
            if re.search(r"\b(String|str|u8)\b", f[2]) and "Zeroizing" not in f[2]:
                yield line(m.start()), "derive(Debug)", f"{m[1]}.{f[1]}", f"derive(Debug) {m[1]}.{f[1]}"


def self_test():
    bad = {
        'fn a(pw: &str) { eprintln!("x {pw}"); }': "print",
        'fn a() { eprintln!("x {}", s.password); }': "print",
        'fn a() { println!(\n "{}: {}", a(b, ")"), token.as_str()\n); }': "print",
        'fn a() { panic!("{:?}", new_password); }': "print",
        'fn a() { Fail::new("k", format!("Word {n}: {}", words[i])) }': "format",
        'fn a() { format!("{words:?}") }': "format",
        'fn a() { c.args(["--passphrase", pw]); }': "argument",
        'fn a() { c.arg(&password).arg("x"); }': "argument",
        'fn a() { c.env("PW", secret); }': "argument",
        'fn a() { run("iwctl", &["--passphrase", pw]); }': "argument",
        'fn a() { eprintln!("{}", v["password"]); }': "print",
        'fn a() { eprintln!("{:?}", String::from_utf8_lossy(&req.body)); }': "print",
        'fn a() { x.expect(passphrase); }': "print",
        'fn a() { assert!(ok, "{pw}"); }': "print",
        'fn a() { io::stderr().write_all(pw.as_bytes()); }': "print",
        'fn a() { fs::write(path, pw); }': "file",
        'fn a() { eprintln!("{}", hide(pw, b"")); }': "print",
        "#[derive(Debug, Clone)]\npub struct A {\n  /// x\n  pub password: Option<String>,\n}": "derive(Debug)",
    }
    good = [
        'fn a() { eprintln!("the password was changed"); }',
        'fn a() { format!("--keyfile-size={}", pw.len()); }',
        'fn a() { eprintln!("{{pw}} {n} words", n = words.len()); }',
        'fn a() { eprintln!("alp: {}", token_path().display()); }',
        '// eprintln!("{pw}")\nfn a() {}',
        '#[cfg(test)]\nmod tests { fn a() { println!("{pw}"); } }',
        "#[derive(Debug)]\nstruct A { password: Zeroizing<String>, words_key: String }",
        'fn a() { c.args(["mkpasswd", "--stdin"]); run("mkpasswd", &["--stdin"], pw); }',
        'fn a() { eprintln!("{} bytes", r.body.len()); x.expect("a password"); }',
        'fn a() { eprintln!("{}export: {n}", secret::log_word(secret.as_ref())); }',
        'fn a() { eprintln!("{}", hide(said.trim(), secret.as_bytes())); }',
    ]
    ok = True
    for s, kind in bad.items():
        got = [k for _, k, _, _ in check(s)]
        if kind not in got:
            ok = False
            print(f"self-test: missed ({got}): {s}", file=sys.stderr)
    for s in good:
        if got := list(check(s)):
            ok = False
            print(f"self-test: wrongly found {got}: {s}", file=sys.stderr)
    print("self-test ok" if ok else "self-test FAILED")
    return 0 if ok else 1


def main():
    if sys.argv[1:] == ["--self-test"]:
        return self_test()
    here = pathlib.Path(__file__).resolve().parent
    root = pathlib.Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else here.parent.parent
    allow = [a for a in (here / "no-secret-prints.allow").read_text().splitlines() if a and not a.startswith("#")]
    used, bad, files = set(), 0, 0
    for f in sorted([*root.glob("crates/*/src/**/*.rs"), *root.glob("tunnel/*/src/**/*.rs")]):
        if f.name.endswith("_tests.rs"):
            continue
        files += 1
        for at, kind, name, text in check(f.read_text()):
            key = f"{f.relative_to(root)}: {text}"
            if kind in ("format", "derive(Debug)", "file") and key in allow:
                used.add(key)
                continue
            # On the screen "words" are mostly a sentence; typed recovery words
            # are `Zeroizing` there, which cannot be formatted at all.
            if kind in ("format", "derive(Debug)") and name.split(".")[-1] == "words" and "alp-screen" in key:
                continue
            bad += 1
            print(f"FAIL: {f.relative_to(root)}:{at}: {kind} of `{name}`: {text[:200]}", file=sys.stderr)
    for a in allow:
        if a not in used:
            print(f"note: no-secret-prints.allow: not in the code any more: {a}")
    if files < 100:
        bad += 1
        print(f"FAIL: only {files} files read", file=sys.stderr)
    print(f"{files} files, {len(used)} reviewed lines, {bad} problems")
    return 1 if bad else 0


sys.exit(main())
