// SPDX-License-Identifier: AGPL-3.0-or-later
//! The ALP-OS Password page's checks (demo 0.28 `password`, local-model task
//! L5): "At least 8 characters" and "Both match" tick as the person types,
//! Continue opens only when both are ticked, and a plain strength word
//! (weak, fair, strong) answers the page's "Choose a strong password".
//!
//! Pure functions over the two typed fields. Nothing here keeps, copies or
//! prints a password: the result holds only booleans and the strength, and
//! its `Debug` shows nothing typed. The strength is a hint for people, not
//! a security measure: alpd's own checks decide what is accepted.

/// Fewest characters (Unicode characters, not bytes) for a password.
pub const MIN_CHARS: usize = 8;

/// How strong the password looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Strength {
    Weak,
    Fair,
    Strong,
}

impl Strength {
    pub fn label_key(self) -> &'static str {
        match self {
            Strength::Weak => "pw3.weak",
            Strength::Fair => "pw3.fair",
            Strength::Strong => "pw3.strong",
        }
    }
}

/// The page's ticks and strength for what is typed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Check {
    /// "At least 8 characters".
    pub long_enough: bool,
    /// "Both match" (and the first field is not empty).
    pub both_match: bool,
    /// `None` while nothing is typed.
    pub strength: Option<Strength>,
}

impl Check {
    /// Continue may be pressed.
    pub fn ok(&self) -> bool {
        self.long_enough && self.both_match
    }

    /// Why Continue cannot be pressed yet: the first thing still missing.
    pub fn why_key(&self) -> Option<&'static str> {
        if !self.long_enough {
            Some("pw.why")
        } else if !self.both_match {
            Some("pw.why.same")
        } else {
            None
        }
    }
}

/// Very common passwords that look long enough (lower case). A short list
/// on purpose: it catches the obvious ones without shipping a dictionary.
const COMMON: &[&str] = &[
    "password",
    "password1",
    "password123",
    "12345678",
    "123456789",
    "1234567890",
    "qwertyuiop",
    "qwerty123",
    "iloveyou",
    "11111111",
    "00000000",
    "abcdefgh",
    "abc12345",
    "letmein1",
    "welcome1",
    "alparchive",
    "alp-os",
];

/// How strong `pw` looks: weak when short, very common, one repeated
/// character, or a plain run like "abcdefgh"; strong from 16 characters,
/// or from 12 with three kinds of character (lower case, upper case,
/// digits, others); fair otherwise.
pub fn strength(pw: &str) -> Strength {
    let chars: Vec<char> = pw.chars().collect();
    let n = chars.len();
    if n < MIN_CHARS {
        return Strength::Weak;
    }
    let lower = pw.to_lowercase();
    if COMMON.contains(&lower.as_str()) || chars.iter().all(|c| *c == chars[0]) {
        return Strength::Weak;
    }
    // A run going up or down by one ("abcdefgh", "98765432").
    let step = |d: i64| chars.windows(2).all(|w| w[1] as i64 - w[0] as i64 == d);
    if step(1) || step(-1) {
        return Strength::Weak;
    }
    let kinds = [
        chars.iter().any(|c| c.is_lowercase()),
        chars.iter().any(|c| c.is_uppercase()),
        chars.iter().any(|c| c.is_numeric()),
        chars.iter().any(|c| !c.is_alphanumeric()),
    ]
    .iter()
    .filter(|k| **k)
    .count();
    if n >= 16 || (n >= 12 && kinds >= 3) {
        Strength::Strong
    } else {
        Strength::Fair
    }
}

/// The checks for the two fields as typed.
pub fn check(first: &str, again: &str) -> Check {
    Check {
        long_enough: first.chars().count() >= MIN_CHARS,
        both_match: !first.is_empty() && first == again,
        strength: (!first.is_empty()).then(|| strength(first)),
    }
}

/// Every text key this module names (checked against en.json).
pub const KEYS: &[&str] = &[
    "pw3.min",
    "pw3.match",
    "pw3.weak",
    "pw3.fair",
    "pw3.strong",
    "pw3.hint",
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Texts;

    #[test]
    fn the_hint_names_what_is_still_missing() {
        assert_eq!(check("", "").why_key(), Some("pw.why"));
        assert_eq!(check("short", "short").why_key(), Some("pw.why"));
        assert_eq!(check("long enough", "").why_key(), Some("pw.why.same"));
        assert_eq!(check("long enough", "other").why_key(), Some("pw.why.same"));
        assert_eq!(check("long enough", "long enough").why_key(), None);
    }

    #[test]
    fn ticks_and_continue() {
        let c = check("", "");
        assert!(!c.long_enough && !c.both_match && !c.ok());
        assert_eq!(c.strength, None);
        let c = check("short", "short");
        assert!(!c.long_enough && c.both_match && !c.ok());
        let c = check("river-lantern-9", "river-lantern-8");
        assert!(c.long_enough && !c.both_match && !c.ok());
        assert!(check("river-lantern-9", "river-lantern-9").ok());
    }

    #[test]
    fn characters_not_bytes() {
        // Eight letters of a right-to-left script are 16 bytes, but eight characters.
        assert!(check("ΒνζξΒνζξ", "ΒνζξΒνζξ").long_enough);
        assert!(!check("Βνζξ", "Βνζξ").long_enough);
    }

    #[test]
    fn strength_table() {
        for (pw, want) in [
            ("abc", Strength::Weak),
            ("password", Strength::Weak),
            ("PassWord", Strength::Weak),
            ("aaaaaaaaaaaa", Strength::Weak),
            ("abcdefghij", Strength::Weak),
            ("987654321", Strength::Weak),
            ("maple river", Strength::Fair),
            ("Maple-river7", Strength::Strong),
            ("maple river lantern", Strength::Strong),
            ("31415926535897932", Strength::Strong),
        ] {
            assert_eq!(strength(pw), want, "{pw}");
        }
    }

    #[test]
    fn the_result_never_holds_the_password() {
        let c = check("secret-words-here", "secret-words-here");
        let shown = format!("{c:?}");
        assert!(!shown.contains("secret"), "{shown}");
    }

    #[test]
    fn every_key_exists_in_the_english_texts() {
        let t = Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap();
        for k in KEYS {
            assert!(t.get(k).is_some(), "missing text {k}");
        }
    }
}
