// SPDX-License-Identifier: AGPL-3.0-or-later
//! Errors the user sees: a stable key (docs/plans/live-alpha-api.md) and a
//! plain sentence, and a catalog code (errors/catalog.toml) where one exists.

use std::collections::HashMap;
use std::fmt;
use std::sync::OnceLock;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fail {
    /// Stable machine key, e.g. `wifi.password_refused`.
    pub key: &'static str,
    /// Plain sentence ready to show.
    pub message: String,
    /// 1-based position of the wrong item (chain words, disks), if any.
    pub index: Option<usize>,
    /// Seconds to wait before trying again (attempt limits).
    pub retry_after: Option<u64>,
    /// Catalog code (`errors/catalog.toml`), e.g. `ALP-STO-100`.
    pub code: Option<&'static str>,
}

impl Fail {
    pub fn new(key: &'static str, message: impl Into<String>) -> Self {
        Self {
            key,
            message: message.into(),
            index: None,
            retry_after: None,
            code: None,
        }
    }

    /// The same error, of the item at this place (from 1) in what was sent.
    pub fn at(mut self, place: usize) -> Self {
        self.index = Some(place);
        self
    }

    /// The same error with its catalog code.
    pub fn with_code(mut self, code: &'static str) -> Self {
        self.code = Some(code);
        self
    }
}

/// The four levels of the (i) icon (ADR 0023), least to most serious.
pub const LEVELS: [&str; 4] = ["note", "action", "now", "critical"];

/// The level of each catalog code, read once from the catalog compiled in.
fn catalog_levels() -> &'static HashMap<String, &'static str> {
    static MAP: OnceLock<HashMap<String, &'static str>> = OnceLock::new();
    MAP.get_or_init(|| {
        let t: toml::Table = include_str!("../../../errors/catalog.toml")
            .parse()
            .unwrap_or_default();
        t.iter()
            .filter_map(|(code, v)| {
                let sev = v.get("severity")?.as_str()?;
                let lvl = LEVELS.iter().find(|l| **l == sev)?;
                Some((code.clone(), *lvl))
            })
            .collect()
    })
}

/// A code as the catalog has it, and its title (None: not in the catalog).
pub fn catalog_title(code: &str) -> Option<(&'static str, &'static str)> {
    static MAP: OnceLock<HashMap<String, String>> = OnceLock::new();
    let (c, t) = MAP
        .get_or_init(|| {
            let t: toml::Table = include_str!("../../../errors/catalog.toml")
                .parse()
                .unwrap_or_default();
            t.iter()
                .filter_map(|(c, v)| Some((c.clone(), v.get("title")?.as_str()?.to_string())))
                .collect()
        })
        .get_key_value(code)?;
    Some((c, t))
}

/// What the screen says for a code of the installer: its title as one
/// sentence. What to do and the code itself stand behind the "?" (the
/// screen's `inst.*.more` texts); the detail is for the log only.
pub fn says(code: &str) -> String {
    let title = catalog_title(code).map_or("The installation stopped", |(_, t)| t);
    format!("{title}.")
}

/// The level of a catalog code (None: not in the catalog).
pub fn code_level(code: &str) -> Option<&'static str> {
    catalog_levels().get(code).copied()
}

impl Fail {
    /// How serious this error is for the (i) icon: the catalog code's level,
    /// else a level by key (an answer to what the person just typed is only
    /// a note), else `action`.
    pub fn level(&self) -> &'static str {
        if let Some(l) = self.code.and_then(code_level) {
            return l;
        }
        match self.key {
            "password.wrong"
            | "password.wait"
            | "request.json"
            | "console.locked"
            | "format.confirm_stale"
            | "archive.busy"
            | "chain.wait"
            | "recovery.wrong" => "note",
            "space.full" => "now",
            "archive.critical" => "critical",
            _ => "action",
        }
    }
}

impl fmt::Display for Fail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Fail {}

/// The lines a program writes, to its end. Bytes that are not text become
/// `\u{FFFD}`: a reader that stopped at them would close the pipe, and the
/// program (an install writing disks) would die at its next message. Of a
/// line without end only the first [`LONGEST_LINE`] are kept; the rest is
/// read all the same.
pub fn program_lines(out: impl std::io::Read) -> impl Iterator<Item = String> {
    let mut out = std::io::BufReader::new(out);
    std::iter::from_fn(move || {
        one_line(&mut out).unwrap_or_else(|e| {
            eprintln!("alpd: the messages of a program could not be read to their end: {e}");
            None
        })
    })
}

const LONGEST_LINE: usize = 64 << 10;

fn one_line(from: &mut impl std::io::BufRead) -> std::io::Result<Option<String>> {
    let mut l = Vec::new();
    let mut any = false;
    loop {
        let b = match from.fill_buf() {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if b.is_empty() {
            break;
        }
        any = true;
        let end = b.iter().position(|c| *c == b'\n');
        let part = &b[..end.unwrap_or(b.len())];
        l.extend_from_slice(&part[..part.len().min(LONGEST_LINE - l.len())]);
        let used = part.len() + usize::from(end.is_some());
        from.consume(used);
        if end.is_some() {
            break;
        }
    }
    let l = l.strip_suffix(b"\r").unwrap_or(&l);
    Ok(any.then(|| String::from_utf8_lossy(l).into_owned()))
}

/// Text from devices or the air (Wi-Fi names, disk models, labels) made
/// safe for the screen (review S12): control characters (C0, C1), bidi
/// overrides and zero-width characters become `?`; at most `max` chars.
pub fn display_safe(s: &str, max: usize) -> String {
    s.chars()
        .map(|c| {
            let invisible = matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}');
            if c.is_control() || invisible { '?' } else { c }
        })
        .take(max)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_that_is_not_text_does_not_end_the_reading() {
        let out = b"one\r\ndisk \xff\xfe\nRESULT ok";
        let l: Vec<String> = program_lines(&out[..]).collect();
        assert_eq!(l, ["one", "disk \u{fffd}\u{fffd}", "RESULT ok"]);
    }

    #[test]
    fn display_safe_removes_tricks() {
        assert_eq!(
            super::display_safe("Home\x1b[2J\u{202E}x", 40),
            "Home?[2J?x"
        );
        assert_eq!(super::display_safe("abcdef", 3), "abc");
        // Every end of every replaced range, a newline and a tab.
        assert_eq!(
            super::display_safe(
                "\u{200B}\u{200F}\u{202A}\u{202E}\u{2066}\u{2069}\u{FEFF}\n\t",
                20
            ),
            "?????????"
        );
        // Just outside the ranges, and letters beyond ASCII, stay.
        let kept = "\u{200A}\u{2010}\u{2029}\u{202F}\u{2065}\u{206A}\u{e9}\u{df}";
        assert_eq!(super::display_safe(kept, 20), kept);
        // The limit counts characters, not bytes.
        assert_eq!(super::display_safe("\u{e9}\u{df}\u{e9}", 2), "\u{e9}\u{df}");
    }

    #[test]
    fn levels_come_from_the_catalog_then_the_key() {
        assert_eq!(code_level("ALP-STO-111"), Some("critical"));
        assert_eq!(code_level("ALP-STO-124"), Some("action"));
        assert_eq!(code_level("not-a-code"), None);
        // Every catalog entry has a known level.
        assert!(catalog_levels().len() > 60);
        let f = Fail::new("archive.refused", "x").with_code("ALP-STO-101");
        assert_eq!(f.level(), "action");
        assert_eq!(Fail::new("password.wrong", "x").level(), "note");
        assert_eq!(Fail::new("space.full", "x").level(), "now");
        assert_eq!(Fail::new("archive.critical", "x").level(), "critical");
        assert_eq!(Fail::new("whatever", "x").level(), "action");
    }

    #[test]
    fn sweep_fail_untested() {
        // 1. Fail::new sets defaults.
        let f = Fail::new("example.key", "An error occurred");
        assert_eq!(f.key, "example.key");
        assert_eq!(f.message, "An error occurred");
        assert!(f.index.is_none());
        assert!(f.retry_after.is_none());
        assert!(f.code.is_none());

        // 2. with_code sets the catalog code.
        let f2 = f.clone().with_code("ALP-STO-100");
        assert_eq!(f2.code, Some("ALP-STO-100"));
        assert_eq!(f2.key, f.key);
        assert_eq!(f2.message, f.message);

        // 3. code_level returns None for a non‑existent code.
        assert!(code_level("NONEXISTENT-CODE").is_none());

        // 4. Fail::level falls back to key logic when code is missing.
        let f_note = Fail::new("password.wrong", "Wrong password");
        assert_eq!(f_note.level(), "note");
        let f_now = Fail::new("space.full", "No space left");
        assert_eq!(f_now.level(), "now");
        let f_crit = Fail::new("archive.critical", "Critical failure");
        assert_eq!(f_crit.level(), "critical");

        // 5. Unknown key defaults to action.
        let f_action = Fail::new("unknown.key", "msg");
        assert_eq!(f_action.level(), "action");

        // 6. Display implements fmt::Display correctly.
        let f_disp = Fail::new("display.key", "Show this message");
        assert_eq!(format!("{}", f_disp), "Show this message");

        // 7. display_safe normal string unchanged.
        let normal = "Hello, world!";
        assert_eq!(display_safe(normal, 100), normal);

        // 8. display_safe replaces control characters with '?'.
        let with_control = "A\x01B";
        assert_eq!(display_safe(with_control, 10), "A?B");

        // 9. display_safe replaces invisible characters with '?'.
        let invisible = "C\u{200B}D";
        assert_eq!(display_safe(invisible, 10), "C?D");

        // 10. display_safe truncates to max length.
        let long = "ABCDEFGHIJKLMNOPQRSTUVWXYZ";
        assert_eq!(display_safe(long, 10), "ABCDEFGHIJ");

        // 11. display_safe with max 0 returns an empty string.
        assert_eq!(display_safe("Anything", 0), "");
    }
}
