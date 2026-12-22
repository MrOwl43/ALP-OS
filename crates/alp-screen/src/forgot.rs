// SPDX-License-Identifier: AGPL-3.0-or-later
//! "Forgot your password?" on the lock screen (UX review proposal 4): what
//! the page says, from alpd's state. Pure model, no GTK.
//!
//! The page only explains. It resets nothing, sends nothing and asks for no
//! secret, because alpd has no way to give a new password to a computer
//! that is already set up. The way that exists today is the ALP-OS USB
//! stick: "I already have an ALP-Archive", with the 12 recovery words when
//! the archive is encrypted. A reset on this computer needs a security
//! decision first: docs/plans/0.3-forgot-password.md.
//!
//! It says no more than the lock screen's state already tells (whoever
//! stands there can also take the disk), and it never says a disk is safe
//! to erase.

use serde_json::Value;

/// The way back that exists for this computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// Encrypted: the stick and the 12 recovery words.
    Words,
    /// Not encrypted: the stick alone opens the photos disk again.
    Stick,
    /// ALP-OS runs from the stick itself, or alpd has not said enough yet:
    /// no steps are promised.
    NotYet,
}

/// What the page shows, as text keys, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Forgot {
    pub way: Way,
    pub lead: &'static str,
    /// Numbered steps (none for [`Way::NotYet`]).
    pub steps: &'static [&'static str],
    /// The warning: when these steps would delete the photos.
    pub stop: &'static str,
    /// What is not brought back.
    pub after: Option<&'static str>,
}

/// Reads the state. An archive that is not certainly open and unencrypted
/// is never treated as one.
pub fn way(w: &Value) -> Way {
    if w["hardware"]["on_stick"].as_bool() != Some(false) {
        return Way::NotYet;
    }
    let archive = &w["archive"];
    match (archive["state"].as_str(), archive["encrypted"].as_bool()) {
        // Locked until the password is typed: only an encrypted index is.
        (Some("locked"), _) | (_, Some(true)) => Way::Words,
        (Some("open"), Some(false)) => Way::Stick,
        _ => Way::NotYet,
    }
}

pub fn forgot(w: &Value) -> Forgot {
    let way = way(w);
    Forgot {
        way,
        lead: match way {
            Way::Words => "forgot.lead.words",
            Way::Stick => "forgot.lead.stick",
            Way::NotYet => "forgot.lead.notyet",
        },
        steps: match way {
            Way::Words => &["forgot.s.start", "forgot.s.have", "forgot.s.words"],
            Way::Stick => &["forgot.s.start", "forgot.s.have", "forgot.s.new"],
            Way::NotYet => &[],
        },
        stop: match way {
            Way::NotYet => "forgot.stop.keep",
            _ => "forgot.stop",
        },
        after: (way != Way::NotYet).then_some("forgot.after"),
    }
}

/// Every text key this module names (checked against en.json).
pub fn keys() -> impl Iterator<Item = &'static str> {
    [
        "forgot.link",
        "forgot.title",
        "forgot.lead.words",
        "forgot.lead.stick",
        "forgot.lead.notyet",
        "forgot.s.start",
        "forgot.s.have",
        "forgot.s.words",
        "forgot.s.new",
        "forgot.stop",
        "forgot.stop.keep",
        "forgot.after",
    ]
    .into_iter()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Texts;
    use serde_json::json;

    fn st(on_stick: Value, state: &str, encrypted: Value) -> Value {
        json!({"hardware": {"on_stick": on_stick}, "archive": {"state": state, "encrypted": encrypted}})
    }

    #[test]
    fn only_an_open_unencrypted_archive_goes_without_the_words() {
        assert_eq!(way(&st(json!(false), "locked", json!(null))), Way::Words);
        assert_eq!(way(&st(json!(false), "open", json!(true))), Way::Words);
        assert_eq!(way(&st(json!(false), "open", json!(false))), Way::Stick);
        for w in [
            st(json!(false), "open", json!(null)),
            st(json!(false), "missing", json!(null)),
            st(json!(true), "open", json!(false)),
            st(json!(null), "open", json!(false)),
            json!({}),
        ] {
            assert_eq!(way(&w), Way::NotYet, "{w}");
            assert!(forgot(&w).steps.is_empty());
        }
    }

    #[test]
    fn the_words_are_asked_for_exactly_when_encrypted() {
        let words = forgot(&st(json!(false), "locked", json!(null)));
        assert!(words.steps.contains(&"forgot.s.words"));
        let stick = forgot(&st(json!(false), "open", json!(false)));
        assert!(!stick.steps.contains(&"forgot.s.words"));
        // Each says when to stop.
        assert_eq!((words.stop, stick.stop), ("forgot.stop", "forgot.stop"));
    }

    #[test]
    fn every_text_exists() {
        let t = Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap();
        for k in keys() {
            assert!(t.get(k).is_some(), "missing text {k}");
        }
    }
}
