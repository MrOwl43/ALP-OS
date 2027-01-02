// SPDX-License-Identifier: AGPL-3.0-or-later
//! Static check: every text key the screen's source asks for exists in the
//! English texts, so no page can show a raw key like `set.something`.

use std::collections::BTreeSet;
use std::path::Path;

/// Keys written as plain string literals in a call to `.t("..")`,
/// `.fill("..", ..)` or `.err`-free helpers that take a key.
fn literal_keys(src: &str) -> Vec<String> {
    let mut out = Vec::new();
    for pat in [".t(\"", ".fill(\"", "text_key(\"", "tr(\""] {
        let mut rest = src;
        while let Some(i) = rest.find(pat) {
            rest = &rest[i + pat.len()..];
            if let Some(end) = rest.find('"') {
                let k = &rest[..end];
                // A literal key looks like words and dots.
                if !k.is_empty()
                    && k.contains('.')
                    && k.chars().all(|c| {
                        c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '_'
                    })
                {
                    out.push(k.to_string());
                }
            }
        }
    }
    out
}

/// Every file below `dir`, the pages' own folders too.
fn sources(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut all = Vec::new();
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            all.extend(sources(&p));
        } else {
            all.push(p);
        }
    }
    all
}

#[test]
fn every_key_used_by_the_screen_exists_in_the_english_texts() {
    let en: serde_json::Value = serde_json::from_str(include_str!("../../../ui/live/i18n/en.json"))
        .expect("en.json parses");
    let have: BTreeSet<&str> = en.as_object().unwrap().keys().map(String::as_str).collect();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut missing = BTreeSet::new();
    for p in sources(&dir) {
        if p.extension().is_some_and(|x| x == "rs") {
            let src = std::fs::read_to_string(&p).unwrap();
            // Tests inside a file may use made-up keys on purpose.
            let src = src.split("#[cfg(test)]").next().unwrap_or("");
            for k in literal_keys(src) {
                if !have.contains(k.as_str()) {
                    missing.insert(format!(
                        "{} ({})",
                        k,
                        p.file_name().unwrap().to_string_lossy()
                    ));
                }
            }
        }
    }
    assert!(
        missing.is_empty(),
        "keys missing from en.json: {missing:#?}"
    );
}

/// Keys built from a list ("cat.phones", "set.lockshow.network") are
/// checked by listing the names the pages use.
#[test]
fn keys_built_in_loops_exist() {
    let en: serde_json::Value = serde_json::from_str(include_str!("../../../ui/live/i18n/en.json"))
        .expect("en.json parses");
    let have = |k: &str| en.get(k).is_some_and(|v| v.is_string());
    let mut missing = Vec::new();
    for c in [
        "phones", "password", "disk", "chain", "network", "display", "time", "power", "about",
        "advanced",
    ] {
        let k = format!("cat.{c}");
        if !have(&k) {
            missing.push(k);
        }
    }
    for c in ["phones", "network", "space", "backup"] {
        for k in [format!("set.lockshow.{c}"), format!("set.lockshow.{c}.d")] {
            if !have(&k) {
                missing.push(k);
            }
        }
    }
    assert!(missing.is_empty(), "keys missing from en.json: {missing:?}");
}

/// Any string literal that looks like a text key of a family the texts
/// file knows ("home.kept.note", "fmt.working") must exist too: this
/// catches keys returned by helper functions and kept in tables.
#[test]
fn key_shaped_literals_exist() {
    let en: serde_json::Value = serde_json::from_str(include_str!("../../../ui/live/i18n/en.json"))
        .expect("en.json parses");
    let keys: BTreeSet<&str> = en.as_object().unwrap().keys().map(String::as_str).collect();
    let families: BTreeSet<&str> = keys.iter().filter_map(|k| k.split('.').next()).collect();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut missing = BTreeSet::new();
    for p in sources(&dir) {
        if !p.extension().is_some_and(|x| x == "rs") {
            continue;
        }
        let src = std::fs::read_to_string(&p).unwrap();
        let src = src.split("#[cfg(test)]").next().unwrap_or("");
        for line in src.lines() {
            let line = line.trim_start();
            if line.starts_with("//") {
                continue;
            }
            for (i, part) in line.split('"').enumerate() {
                // Odd parts are inside quotes.
                if i % 2 == 0 || part.is_empty() {
                    continue;
                }
                let shaped = part.contains('.')
                    && !part.starts_with('.')
                    && !part.ends_with('.')
                    && part.chars().all(|c| {
                        c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '_'
                    });
                let fam = part.split('.').next().unwrap_or("");
                // Names that alpd sends (errors, job ids) are not texts.
                const ALPD_NAMES: [&str; 24] = [
                    "clock.far",
                    "chain.recovery_code",
                    "disk.add",
                    "disk.check",
                    "disk.format",
                    "recovery.commit_gone",
                    "recovery.expired",
                    "recovery.wrong",
                    "reset.failed",
                    "disk.prepare",
                    "install.busy",
                    "install.prepared",
                    "install.save",
                    "install.start",
                    "install.partition",
                    "install.copy",
                    "install.seed",
                    "install.close",
                    // Event kinds and keys that msgkind sorts into colours.
                    "disk.erase",
                    "disk.wipe",
                    "pair.request",
                    "recovery.replace",
                    "secret.move_stopped",
                    "restore.one_missing",
                ];
                if ALPD_NAMES.contains(&part) {
                    continue;
                }
                if shaped && families.contains(fam) && !keys.contains(part) {
                    // A prefix used with a suffix added later is fine.
                    if keys.iter().any(|k| k.starts_with(part)) {
                        continue;
                    }
                    missing.insert(format!(
                        "{} ({})",
                        part,
                        p.file_name().unwrap().to_string_lossy()
                    ));
                }
            }
        }
    }
    assert!(
        missing.is_empty(),
        "key-like text missing from en.json: {missing:#?}"
    );
}

#[test]
fn no_text_key_is_written_twice_in_the_english_texts() {
    // A JSON object with a key twice parses, and the last one wins: an
    // earlier text then silently shows the wrong words (0.2.89: the Home
    // banner showed "Setup is not finished").
    let src = include_str!("../../../ui/live/i18n/en.json");
    let mut seen = BTreeSet::new();
    let mut twice = BTreeSet::new();
    for line in src.lines() {
        let l = line.trim_start();
        if let Some(rest) = l.strip_prefix('"')
            && let Some(end) = rest.find("\":")
            && !seen.insert(rest[..end].to_string())
        {
            twice.insert(rest[..end].to_string());
        }
    }
    assert!(twice.is_empty(), "keys written twice in en.json: {twice:?}");
}
