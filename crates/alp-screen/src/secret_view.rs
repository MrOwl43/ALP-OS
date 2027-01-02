// SPDX-License-Identifier: AGPL-3.0-or-later
//! The Secret folder on this screen (ADR 0037): what alpd says about it,
//! what its forms still need, and the words for a move into it.
//!
//! Pure model, no GTK. No password and no file name is kept here.

use serde_json::Value;

use crate::copy_view::left;
use crate::finder_view::many;
use crate::i18n::Texts;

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

/// How long it is being made, opened or deleted already: the page never only
/// turns round (owner, 2026-12-27).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Taking {
    #[default]
    Seconds,
    /// Longer than it should: the disk is busy.
    Long,
    /// Nobody can expect an end any more.
    Stuck,
}

impl Taking {
    fn read(seconds: u64) -> Self {
        match seconds {
            0..15 => Taking::Seconds,
            15..600 => Taking::Long,
            _ => Taking::Stuck,
        }
    }

    /// What the page says about it, as a text key.
    pub fn words(self, making: bool) -> &'static str {
        match self {
            Taking::Seconds if making => "secret.seconds",
            Taking::Seconds => "secret.opening",
            Taking::Long if making => "secret.slow.making",
            Taking::Long => "secret.slow",
            Taking::Stuck => "secret.stuck",
        }
    }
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
        /// Neither the copy nor the original can be read.
        lost: u64,
    },
    Stopped {
        key: String,
        why: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SecretView {
    pub phase: Phase,
    /// It is being made, not opened.
    pub making: bool,
    pub taking: Taking,
    /// Why making it came to nothing, or why it is not open yet.
    pub failed: Option<String>,
    /// How far making it came, and of how many steps.
    pub part: Option<(u64, u64)>,
    /// alpd said how it is with the folder.
    pub known: bool,
    pub min_password: usize,
    pub moving: Option<Moving>,
    /// Moved photos that a phone sent again.
    pub returned: u64,
    /// The files of a deleted folder are still being deleted.
    pub clearing: bool,
    /// The archive is open, so there can be a folder.
    pub ready: bool,
    pub encrypted: bool,
    /// Its files or its key file are gone from the disk: no password helps.
    pub damaged: bool,
    /// Open to look and to copy out only; the line that says why.
    pub look_only: Option<&'static str>,
}

/// The page of a new folder says this about photos that were in the archive
/// before. In an encrypted archive only an open one gives the traces away.
pub fn traces_key(encrypted: bool) -> &'static str {
    if encrypted {
        "secret.know.traces"
    } else {
        "secret.know.traces.plain"
    }
}

/// What the page shows after `old`. An answer without the folder's part
/// (alpd could not look in time) is not "there is no folder": the form to
/// make it would come up, and typed words would go.
pub fn next_view(old: &SecretView, state: &Value) -> SecretView {
    let new = secret_view(state);
    if new.known || !new.ready {
        return new;
    }
    // Nothing of an open folder stays on the screen on a guess.
    if !old.known || old.phase == Phase::Open {
        return SecretView {
            phase: Phase::Working,
            taking: Taking::Long,
            ..new
        };
    }
    old.clone()
}

pub fn secret_view(state: &Value) -> SecretView {
    let s = &state["secret"];
    let m = &s["move"];
    let n = |v: &Value| v.as_u64().unwrap_or(0);
    SecretView {
        phase: match s["phase"].as_str() {
            Some("locked") => Phase::Locked,
            Some("open") => Phase::Open,
            Some("closing") => Phase::Closing,
            Some("still_open") => Phase::StillOpen,
            Some("creating" | "opening" | "deleting") => Phase::Working,
            _ => Phase::None,
        },
        making: s["phase"] == "creating",
        // Of closing it the page says enough.
        taking: if s["phase"] == "closing" {
            Taking::Seconds
        } else {
            Taking::read(n(&s["seconds"]))
        },
        failed: s["failed"].as_str().map(str::to_string),
        part: s["part"].as_u64().map(|p| (p, n(&s["parts"]))),
        known: !s.is_null(),
        min_password: usize::try_from(n(&s["min_password"])).unwrap_or(0).max(9),
        moving: match m["phase"].as_str() {
            Some("running") => Some(Moving::Running {
                files: n(&m["files"]),
                all: n(&m["all_files"]),
                seconds_left: m["seconds_left"].as_u64(),
            }),
            Some("done") => Some(Moving::Done {
                files: n(&m["files"]).saturating_sub(n(&m["failed"]) + n(&m["lost"])),
                failed: n(&m["failed"]),
                lost: n(&m["lost"]),
            }),
            Some("stopped") => Some(Moving::Stopped {
                key: m["error"]["key"].as_str().unwrap_or_default().into(),
                why: m["error"]["message"].as_str().unwrap_or_default().into(),
            }),
            _ => None,
        },
        returned: n(&m["returned"]),
        clearing: s["clearing"] == true,
        ready: state["archive"]["state"] == "open",
        encrypted: state["archive"]["encrypted"] == true,
        damaged: s["damaged"] == true,
        look_only: match s["look_only"].as_str() {
            Some("disk") => Some("secret.look.disk"),
            Some(_) => Some("secret.look.key"),
            None => None,
        },
    }
}

/// The form of a new folder.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Form {
    /// Letters typed, and whether the second time was the same.
    pub letters: usize,
    pub same: bool,
    /// Whoever loses the password loses the folder: the person has to say
    /// that they know.
    pub understood: bool,
}

impl SecretView {
    /// `words`, and which step of making it that is about: it is all that
    /// tells where it hangs, as no saved report may name the folder.
    pub fn with_part(&self, t: &Texts, words: &str) -> String {
        match self.part {
            Some((p, all)) => {
                let of = t.fill(
                    "secret.step",
                    &[("n", &p.to_string()), ("all", &all.to_string())],
                );
                format!("{words} {of}")
            }
            None => words.to_string(),
        }
    }

    /// What the form still needs, as a text key; `None`: it can be sent.
    pub fn needs(&self, f: &Form) -> Option<&'static str> {
        if f.letters == 0 {
            return Some("secret.need.password");
        }
        if f.letters < self.min_password {
            return Some("secret.need.longer");
        }
        if !f.same {
            return Some("secret.need.same");
        }
        (!f.understood).then_some("secret.need.understood")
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
            Moving::Done {
                files,
                failed,
                lost,
            } => {
                let mut l = many(t, "secret.moved", *files);
                if *failed > 0 {
                    l = format!("{l} {}", many(t, "secret.moved.not", *failed));
                }
                if *lost > 0 {
                    l = format!("{l} {}", many(t, "secret.moved.lost", *lost));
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
    "secret.first.sub",
    "secret.password.own",
    "secret.password.new",
    "secret.password.again",
    "secret.know",
    "secret.know.seen",
    "secret.know.traces",
    "secret.know.traces.plain",
    "secret.look.disk",
    "secret.look.key",
    "secret.damaged",
    "secret.damaged.sub",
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
    "secret.locked.sub",
    "secret.open",
    "secret.opening",
    "secret.seconds",
    "secret.slow",
    "secret.slow.making",
    "secret.stuck",
    "secret.step",
    "err.secret.made_locked",
    "secret.forgot",
    "secret.forgot.sub",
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
    "secret.move.count",
    "secret.move.with",
    "secret.move.sub.plain",
    "secret.move.go",
    "secret.moving",
    "secret.moved",
    "secret.moved.one",
    "secret.moved.not",
    "secret.moved.not.one",
    "secret.moved.lost",
    "secret.moved.lost.one",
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
    "secret.delete.btn",
    "secret.delete.last",
    "secret.delete.last.sub",
    "secret.delete.lose",
    "secret.delete.keep",
    "secret.delete.slide",
    "secret.deleted",
    "secret.clearing",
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
    fn a_long_wait_is_told() {
        let v = |phase: &str, s: u64| {
            secret_view(&serde_json::json!({"secret": {"phase": phase, "seconds": s}}))
        };
        assert_eq!(v("creating", 14).taking.words(true), "secret.seconds");
        assert_eq!(v("opening", 0).taking.words(false), "secret.opening");
        assert_eq!(v("creating", 15).taking.words(true), "secret.slow.making");
        assert_eq!(v("creating", 600).taking, Taking::Stuck);
        // A page with typed words is not drawn again for it.
        assert_eq!(v("closing", 600).taking, Taking::Seconds);
    }

    #[test]
    fn what_alpd_says() {
        assert_eq!(secret_view(&json!({})).phase, Phase::None);
        let v = secret_view(&json!({
            "archive": {"encrypted": true, "state": "open"},
            "secret": {"phase": "open", "min_password": 9,
                "move": {"phase": "running", "files": 3, "all_files": 9, "returned": 2}}
        }));
        assert_eq!((v.phase, v.returned), (Phase::Open, 2));
        assert!(v.encrypted && v.ready);
        assert_eq!(
            v.moving,
            Some(Moving::Running {
                files: 3,
                all: 9,
                seconds_left: None
            })
        );
        assert_eq!((v.look_only, v.damaged), (None, false));
        let look = |why: &str| {
            secret_view(&json!({"secret": {"phase": "open", "look_only": why}})).look_only
        };
        assert_eq!(look("disk"), Some("secret.look.disk"));
        assert_eq!(look("key"), Some("secret.look.key"));
        assert!(secret_view(&json!({"secret": {"phase": "locked", "damaged": true}})).damaged);
        // A screen that is not signed in is told nothing.
        assert_eq!(secret_view(&json!({"secret": null})).phase, Phase::None);
    }

    /// Owner report 0.3.65: the page asked to make a folder that was there.
    #[test]
    fn not_known_is_not_no_folder() {
        let ask = |phase: Value| json!({"archive": {"state": "open"}, "secret": phase});
        let gone = ask(Value::Null);
        let v = next_view(&SecretView::default(), &gone);
        assert_eq!((v.phase, v.making), (Phase::Working, false));
        for p in ["creating", "locked", "none"] {
            let old = secret_view(&ask(json!({"phase": p})));
            assert_eq!(next_view(&old, &gone), old);
        }
        // An open one never stays on the screen on a guess.
        let old = secret_view(&ask(json!({"phase": "open"})));
        assert_eq!(next_view(&old, &gone).phase, Phase::Working);
        // What alpd says counts, and without an archive there is none.
        let now = ask(json!({"phase": "none"}));
        assert_eq!(next_view(&old, &now).phase, Phase::None);
        assert_eq!(next_view(&old, &json!({})).phase, Phase::None);
    }

    #[test]
    fn a_form_goes_only_when_it_is_whole() {
        let v = SecretView {
            min_password: 9,
            ..SecretView::default()
        };
        let mut f = Form::default();
        assert_eq!(v.needs(&f), Some("secret.need.password"));
        f.letters = 8;
        assert_eq!(v.needs(&f), Some("secret.need.longer"));
        f.letters = 9;
        assert_eq!(v.needs(&f), Some("secret.need.same"));
        f.same = true;
        assert_eq!(v.needs(&f), Some("secret.need.understood"));
        f.understood = true;
        assert_eq!(v.needs(&f), None);
    }
}
