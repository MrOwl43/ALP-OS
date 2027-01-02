// SPDX-License-Identifier: AGPL-3.0-or-later
//! The screen's texts: the same `key -> text` files as the web console
//! (`ui/live/i18n/<lang>.json`), so wording and translations stay in one
//! place. `{name}` placeholders are filled by [`Texts::fill`].

use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;

/// Where the image installs the console's texts.
pub const DIR: &str = "/usr/share/alp/ui/live/i18n";

#[derive(Default)]
pub struct Texts {
    map: HashMap<String, String>,
}

impl Texts {
    /// Parses one language file. Non-text values are ignored.
    pub fn from_json(text: &str) -> Result<Self, String> {
        let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        let obj = v.as_object().ok_or("the texts file is not an object")?;
        Ok(Texts {
            map: obj
                .iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                .collect(),
        })
    }

    /// The language's file from `dir`, falling back to English.
    pub fn load(dir: &Path, lang: &str) -> Self {
        let read = |l: &str| {
            let path = dir.join(format!("{l}.json"));
            std::fs::read_to_string(&path)
                .map_err(|e| e.to_string())
                .and_then(|t| Self::from_json(&t))
                .inspect_err(|e| eprintln!("alp-screen: the texts {}: {e}", path.display()))
                .ok()
        };
        let mut texts = read("en").unwrap_or_default();
        if lang != "en"
            && let Some(other) = read(lang)
        {
            texts.map.extend(other.map);
        }
        texts
    }

    /// The text for `key`; the key itself when it is missing, so a gap is
    /// visible in testing rather than an empty label.
    pub fn t(&self, key: &str) -> String {
        self.map
            .get(key)
            .cloned()
            .unwrap_or_else(|| key.to_string())
    }

    /// The text for `key` when it exists.
    pub fn get(&self, key: &str) -> Option<String> {
        self.map.get(key).cloned()
    }

    /// The key of a text shown on the screen, also of one that was filled
    /// in: the one with the most words of its own. `None`: not one of ours.
    pub fn key_of(&self, shown: &str) -> Option<&str> {
        let fits = |t: &str| -> Option<usize> {
            let mut own = 0;
            let mut rest = shown;
            let mut parts = t.split('{').enumerate().peekable();
            while let Some((n, p)) = parts.next() {
                let words = if n == 0 { p } else { p.split_once('}')?.1 };
                own += words.chars().filter(|c| c.is_alphabetic()).count();
                let last = parts.peek().is_none();
                rest = match (n, last) {
                    (0, true) => return (rest == words).then_some(own),
                    (0, false) => rest.strip_prefix(words)?,
                    (_, true) => return rest.ends_with(words).then_some(own),
                    _ if words.is_empty() => rest,
                    _ => rest.split_once(words)?.1,
                };
            }
            None
        };
        self.map
            .iter()
            .filter_map(|(k, t)| fits(t).filter(|own| *own >= 6).map(|own| (own, k)))
            // Among equal texts always the same one.
            .max_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(a.1)))
            .map(|(_, k)| k.as_str())
    }

    /// What stands behind the "?" of the words `shown`: the `<key>.more`
    /// text of every text that has one and is among them, also when it was
    /// filled in or stands with others (owner, 2026-12-29: the first
    /// sentence on the screen, the rest for those who ask).
    pub fn more_in(&self, shown: &str) -> Option<String> {
        let mut found: Vec<(usize, &str)> = Vec::new();
        for (key, more) in &self.map {
            let Some(text) = key.strip_suffix(".more").and_then(|k| self.map.get(k)) else {
                continue;
            };
            if let Some(at) = place(shown, text)
                && !found.iter().any(|(_, m)| m == more)
            {
                found.push((at, more));
            }
        }
        found.sort();
        let all: Vec<&str> = found.into_iter().map(|(_, m)| m).collect();
        (!all.is_empty()).then(|| all.join(" "))
    }

    /// The text for `key`, else the text of `fallback`, so a value alpd
    /// adds later never shows up as a raw key.
    pub fn t_or(&self, key: &str, fallback: &str) -> String {
        self.get(key).unwrap_or_else(|| self.t(fallback))
    }

    /// Plain words for an alpd error: the catalog's `err.<key>` text, else
    /// alpd's own sentence, else a text filed under the key itself, else the
    /// general one. Never a raw key.
    pub fn err(&self, key: &str, message: &str) -> String {
        let full = format!("err.{key}");
        if let Some(t) = self.map.get(&full) {
            return t.clone();
        }
        if !message.is_empty() {
            return message.to_string();
        }
        match self.map.get(key) {
            Some(t) => t.clone(),
            None => self.t("err.generic"),
        }
    }

    /// The text with `{name}` placeholders replaced.
    pub fn fill(&self, key: &str, values: &[(&str, &str)]) -> String {
        let text = self.t(key);
        let mut out = String::with_capacity(text.len() + 32);
        let mut rest = text.as_str();
        // Once from start to end: a value with `{n}` in it stays as it is.
        while let Some(at) = rest.find('{') {
            out += &rest[..at];
            rest = &rest[at..];
            let known = rest.find('}').and_then(|end| {
                let (_, v) = values.iter().find(|(k, _)| *k == &rest[1..end])?;
                Some((end, *v))
            });
            match known {
                Some((end, v)) => {
                    out += v;
                    rest = &rest[end + 1..];
                }
                None => {
                    out.push('{');
                    rest = &rest[1..];
                }
            }
        }
        out + rest
    }
}

/// Where `text` begins in `shown`, whatever its `{name}`s were filled with.
fn place(shown: &str, text: &str) -> Option<usize> {
    let mut parts = text.split('{').enumerate();
    let (_, first) = parts.next()?;
    let start = shown.find(first)?;
    let mut rest = &shown[start + first.len()..];
    for (_, p) in parts {
        let words = p.split_once('}')?.1;
        rest = &rest[rest.find(words)? + words.len()..];
    }
    Some(start)
}

/// Languages written right to left (the layout mirrors for them).
pub fn is_rtl(lang: &str) -> bool {
    let base = lang
        .split(['-', '_'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    matches!(
        base.as_str(),
        "ar" | "he" | "fa" | "ur" | "ps" | "yi" | "dv" | "ckb" | "sd" | "ug"
    )
}

/// Words from outside (a disk's name, a file's name) inside markup.
pub(crate) fn escaped(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rest_of_a_text_is_found() {
        let t = Texts::from_json(
            r#"{"a": "Look at the disk.", "a.more": "It is safe.",
                "b": "One copy, on {first}.", "b.more": "Add a second disk.",
                "c": "Nothing more here."}"#,
        )
        .unwrap();
        assert_eq!(t.more_in("Look at the disk."), Some("It is safe.".into()));
        assert_eq!(
            t.more_in("One copy, on SanDisk. Look at the disk."),
            Some("Add a second disk. It is safe.".into())
        );
        assert_eq!(t.more_in("Nothing more here."), None);
        assert_eq!(t.more_in("One copy, on"), None);
        assert_eq!(t.more_in(""), None);
    }

    #[test]
    fn a_shown_text_is_found_again() {
        let t = Texts::from_json(
            r#"{"a": "Connected to {name}", "b": "Connected to {name} again", "c": "{n}",
                "d": "The disk is full", "e": "The disk is full", "f": "{a} is on {b} now"}"#,
        )
        .unwrap();
        assert_eq!(t.key_of("Connected to Home"), Some("a"));
        assert_eq!(t.key_of("Connected to Home again"), Some("b"));
        assert_eq!(t.key_of("The disk is full"), Some("d"));
        assert_eq!(t.key_of("Photo is on SanDisk now"), Some("f"));
        for no in ["hunter2", "", "The disk is full.", "Connected"] {
            assert_eq!(t.key_of(no), None, "{no}");
        }
    }

    #[test]
    fn right_to_left_languages() {
        for l in ["ar", "fa", "ar-EG", "AR_eg", "ckb"] {
            assert!(is_rtl(l), "{l}");
        }
        for l in ["en", "de", "", "arn", "en-US"] {
            assert!(!is_rtl(l), "{l}");
        }
    }

    #[test]
    fn reads_the_console_texts() {
        let t = Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap();
        assert_eq!(t.t("lock.msg.ok"), "All good");
        assert_eq!(t.t("lock.signin"), "Sign in");
        assert_eq!(t.t("no.such.key"), "no.such.key");
    }

    #[test]
    fn errors_never_show_a_raw_key() {
        let t = Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap();
        assert_eq!(t.err("password.wrong", ""), t.t("err.password.wrong"));
        assert_eq!(t.err("no.such", "Own words."), "Own words.");
        assert_eq!(t.err("no.such", ""), t.t("err.generic"));
        assert_ne!(t.err("api.unreachable", ""), "api.unreachable");
    }

    #[test]
    fn wrong_password_never_says_the_two_passwords_differ() {
        let t = Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap();
        assert_eq!(t.t("pw.wrong"), "Wrong password, try again.");
        assert_eq!(t.err("password.wrong", ""), "Wrong password, try again.");
        assert_ne!(t.err("password.wrong", ""), t.t("pw.mismatch"));
        assert!(t.t("pw.mismatch").contains("not the same"));
    }

    #[test]
    fn fills_placeholders() {
        let t = Texts::from_json(r#"{"a": "Wait {n} seconds", "x": 1}"#).unwrap();
        assert_eq!(t.fill("a", &[("n", "30")]), "Wait 30 seconds");
        assert_eq!(t.t("x"), "x");
    }

    #[test]
    fn i18n_fill_and_fallback_edges() {
        let json = r#"
        {
            "hello": "Hello {name}",
            "greeting": "Hi {name} {name}!",
            "leftovers": "Missing {foo}",
            "braces": "Hello {",
            "err.generic": "oops",
            "test.key": "exists",
            "err.test": "error for test"
        }
        "#;
        let texts = Texts::from_json(json).expect("JSON should parse");

        // missing placeholder stays unchanged
        let missing = texts.fill("leftovers", &[]);
        assert_eq!(
            missing, "Missing {foo}",
            "missing placeholder should remain"
        );

        // placeholder used twice gets replaced twice
        let twice = texts.fill("greeting", &[("name", "John")]);
        assert_eq!(twice, "Hi John John!", "placeholder used twice");

        // an unclosed brace remains untouched
        let braces = texts.fill("braces", &[]);
        assert_eq!(braces, "Hello {", "unclosed brace remains");

        // placeholder inside replacement value is not re‑replaced
        let complex = texts.fill("hello", &[("name", "John {extra}")]);
        assert_eq!(
            complex, "Hello John {extra}",
            "placeholder in replacement not replaced"
        );

        // A value that looks like another placeholder stays as it is.
        let two = texts.fill("hello", &[("name", "{b}"), ("b", "x")]);
        assert_eq!(two, "Hello {b}");

        // t() returns the key when it does not exist
        let t_missing = texts.t("missing");
        assert_eq!(t_missing, "missing", "t unknown key returns key");

        // err() prefers the err.<key> entry
        let err_exists = texts.err("test", "msg");
        assert_eq!(err_exists, "error for test", "err key takes precedence");

        // err() falls back to the provided message if err.<key> is missing
        let err_msg = texts.err("notfound", "my message");
        assert_eq!(err_msg, "my message", "err uses message when provided");

        // err() falls back to the key text if err.<key> and message are missing
        let err_key_exists = texts.err("test.key", "");
        assert_eq!(err_key_exists, "exists", "err fallback to key text");

        // err() falls back to err.generic if err.<key>, message and key are missing
        let err_generic = texts.err("notfound", "");
        assert_eq!(err_generic, "oops", "err fallback to err.generic");
    }
}
