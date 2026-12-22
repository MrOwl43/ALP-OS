// SPDX-License-Identifier: AGPL-3.0-or-later
//! The Secret folder on this screen (ADR 0037): what alpd says about it,
//! what its forms still need, and the words for a move into it.
//!
//! Pure model, no GTK. No password and no file name is kept here.

use serde_json::Value;

use crate::i18n::Texts;
use crate::import_view::{count, left};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Phase {
    /// There is none yet.
    #[default]
    None,
    Locked,
    /// It is being made, opened or deleted.
    Working,
    Open,
    /// Nobody can look into it; a copy into it is not finished.
    Closing,
    /// It could not be closed yet; alpd keeps trying.
    StillOpen,
}

/// A move into the folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Moving {
    Running {
        files: u64,
        all: u64,
        seconds_left: Option<u64>,
    },
    Done {
        files: u64,
        failed: u64,
    },
    Stopped {
        key: String,
        why: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SecretView {
    pub phase: Phase,
    /// It has a password of its own.
    pub own: bool,
    /// The recovery words open it too.
    pub words: bool,
    pub min_password: usize,
    pub moving: Option<Moving>,
    /// Moved photos that a phone sent again.
    pub returned: u64,
    /// The archive is open, so there can be a folder.
    pub ready: bool,
    /// The archive has an ALP-OS Password, and it is encrypted.
    pub has_password: bool,
    pub encrypted: bool,
}

pub fn secret_view(state: &Value) -> SecretView {
    let s = &state["secret"];
    let m = &s["move"];
    let n = |v: &Value| v.as_u64().unwrap_or(0);
    let protection = state["lock"]["protection"].as_str();
    SecretView {
        phase: match s["phase"].as_str() {
            Some("locked") => Phase::Locked,
            Some("open") => Phase::Open,
            Some("closing") => Phase::Closing,
            Some("still_open") => Phase::StillOpen,
            Some("creating" | "opening" | "deleting") => Phase::Working,
            _ => Phase::None,
        },
        own: s["own_password"] == true,
        words: s["words"] == true,
        min_password: usize::try_from(n(&s["min_password"])).unwrap_or(0).max(12),
        moving: match m["phase"].as_str() {
            Some("running") => Some(Moving::Running {
                files: n(&m["files"]),
                all: n(&m["all_files"]),
                seconds_left: m["seconds_left"].as_u64(),
            }),
            Some("done") => Some(Moving::Done {
                files: n(&m["files"]).saturating_sub(n(&m["failed"])),
                failed: n(&m["failed"]),
            }),
            Some("stopped") => Some(Moving::Stopped {
                key: m["error"]["key"].as_str().unwrap_or_default().into(),
                why: m["error"]["message"].as_str().unwrap_or_default().into(),
            }),
            _ => None,
        },
        returned: n(&m["returned"]),
        ready: state["archive"]["state"] == "open",
        has_password: !matches!(protection, None | Some("none")),
        encrypted: state["archive"]["encrypted"] == true,
    }
}

/// The form of a new folder.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Form {
    pub own: bool,
    /// Letters typed, and whether the second time was the same.
    pub letters: usize,
    pub same: bool,
    pub words: bool,
    pub understood: bool,
}

impl SecretView {
    /// Whoever loses the password loses the folder: the person has to say
    /// that they know.
    pub fn must_understand(&self, f: &Form) -> bool {
        f.own || !self.encrypted || !f.words
    }

    /// What the form still needs, as a text key; `None`: it can be sent.
    pub fn needs(&self, f: &Form) -> Option<&'static str> {
        if f.letters == 0 {
            return Some("secret.need.password");
        }
        if f.own && f.letters < self.min_password {
            return Some("secret.need.longer");
        }
        if f.own && !f.same {
            return Some("secret.need.same");
        }
        (self.must_understand(f) && !f.understood).then_some("secret.need.understood")
    }

    /// The line about a move.
    pub fn move_line(&self, t: &Texts) -> Option<String> {
        Some(match self.moving.as_ref()? {
            Moving::Running {
                files,
                all,
                seconds_left,
            } => {
                let of = t.fill(
                    "secret.moving",
                    &[("n", &files.to_string()), ("all", &all.to_string())],
                );
                match left(t, *seconds_left) {
                    Some(l) => format!("{of} · {l}"),
                    None => of,
                }
            }
            Moving::Done { files, failed } => {
                let mut l = count(t, "secret.moved", *files);
                if *failed > 0 {
                    l = format!("{l} {}", count(t, "secret.moved.not", *failed));
                }
                l
            }
            Moving::Stopped { key, why } => t.err(key, why),
        })
    }
}

/// Every text key of the pages (checked against en.json).
pub const KEYS: &[&str] = &[
    "secret.title",
    "secret.lead",
    "secret.with",
    "secret.with.main",
    "secret.with.main.words",
    "secret.with.main.plain",
    "secret.with.own",
    "secret.with.own.sub",
    "secret.password.main",
    "secret.password.own",
    "secret.password.new",
    "secret.password.again",
    "secret.words",
    "secret.words.sub",
    "secret.know",
    "secret.know.seen",
    "secret.know.traces",
    "secret.know.kinds",
    "secret.know.root",
    "secret.understood",
    "secret.make",
    "secret.making",
    "secret.need.password",
    "secret.need.longer",
    "secret.need.same",
    "secret.need.understood",
    "secret.locked",
    "secret.locked.own",
    "secret.locked.main",
    "secret.open",
    "secret.opening",
    "secret.forgot",
    "secret.old",
    "secret.old.sub",
    "secret.old.password",
    "secret.old.words",
    "secret.old.go",
    "secret.closing",
    "secret.closing.sub",
    "secret.closing.now",
    "secret.stillopen",
    "secret.stillopen.sub",
    "secret.band",
    "secret.lock",
    "secret.import",
    "secret.empty",
    "secret.move",
    "secret.move.folder",
    "secret.move.ask",
    "secret.move.ask.folder",
    "secret.move.sub",
    "secret.move.sub.plain",
    "secret.move.go",
    "secret.moving",
    "secret.moved",
    "secret.moved.one",
    "secret.moved.not",
    "secret.moved.not.one",
    "secret.move.again",
    "secret.returned",
    "secret.returned.one",
    "secret.returned.go",
    "secret.returned.ask",
    "secret.returned.sub",
    "secret.remove",
    "secret.remove.ask",
    "secret.remove.sub",
    "secret.delete",
    "secret.delete.sub",
    "secret.delete.forgot",
    "secret.delete.lead",
    "secret.delete.type",
    "secret.delete.next",
    "secret.delete.last",
    "secret.delete.last.sub",
    "secret.delete.lose",
    "secret.delete.keep",
    "secret.delete.slide",
    "secret.deleted",
    "secret.change",
    "secret.changed",
    "secret.noview",
    "secret.settings.sub",
    "secret.notready",
    "secret.into",
    "secret.into.archive",
    "secret.into.secret",
    "secret.export.note",
    "secret.same",
    "secret.same.one",
];

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn what_alpd_says() {
        assert_eq!(secret_view(&json!({})).phase, Phase::None);
        let v = secret_view(&json!({
            "lock": {"protection": "strong"}, "archive": {"encrypted": true, "state": "open"},
            "secret": {"phase": "open", "own_password": true, "min_password": 12,
                "move": {"phase": "running", "files": 3, "all_files": 9, "returned": 2}}
        }));
        assert_eq!((v.phase, v.own, v.returned), (Phase::Open, true, 2));
        assert!(v.has_password && v.encrypted && v.ready);
        assert_eq!(
            v.moving,
            Some(Moving::Running {
                files: 3,
                all: 9,
                seconds_left: None
            })
        );
        // A screen that is not signed in is told nothing.
        assert_eq!(secret_view(&json!({"secret": null})).phase, Phase::None);
    }

    #[test]
    fn a_form_goes_only_when_it_is_whole() {
        let v = SecretView {
            encrypted: true,
            has_password: true,
            min_password: 12,
            ..SecretView::default()
        };
        let mut f = Form::default();
        assert_eq!(v.needs(&f), Some("secret.need.password"));
        f.letters = 4;
        // The ALP-OS Password has its own rules, so its length is not
        // looked at; without the words a lost one is the end.
        assert_eq!(v.needs(&f), Some("secret.need.understood"));
        f.words = true;
        assert_eq!(v.needs(&f), None);
        // In an archive without recovery words nothing helps.
        let plain = SecretView {
            encrypted: false,
            ..v.clone()
        };
        assert_eq!(plain.needs(&f), Some("secret.need.understood"));
        f.own = true;
        assert_eq!(v.needs(&f), Some("secret.need.longer"));
        f.letters = 12;
        assert_eq!(v.needs(&f), Some("secret.need.same"));
        f.same = true;
        assert_eq!(v.needs(&f), Some("secret.need.understood"));
        f.understood = true;
        assert_eq!(v.needs(&f), None);
    }
}
