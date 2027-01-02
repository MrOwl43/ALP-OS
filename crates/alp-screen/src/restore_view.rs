// SPDX-License-Identifier: AGPL-3.0-or-later
//! The restore pages of an encrypted old archive (ADR 0041 option B, demo
//! 0.28 screens `rpw`, `existing`, `restoring`, `restored`, `restorefail`):
//! open it with the ALP-OS Password or the 12 recovery words, watch it
//! being opened, then done or failed.
//!
//! Demo order (owner 2026-12-22): the secret is checked first, read-only,
//! with `archive/test-old` ([`test_body`]); opened with the words, "Do you
//! remember your ALP-OS Password?" follows at once (No: a new one is a
//! must). Only then is this computer set up with that password and the
//! archive opened for real (`archive/reopen-pool`, [`body`]); a new
//! password goes to the disks only once the archive is open.
//!
//! Pure: nothing here keeps or prints a password or a word. [`body`] builds
//! the request; the caller wipes it after sending.

use serde_json::{Value, json};

use crate::disk_cards::StickPick;

/// How the archive is opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    /// The ALP-OS Password from before (its key slot on every disk).
    Password,
    /// The 12 recovery words (15 on older papers).
    Words,
}

/// The three steps the restoring page shows (demo `restoring`).
pub const MILESTONES: [&str; 3] = ["restore.ms.open", "restore.ms.keys", "restore.ms.files"];

/// The milestone (0 to 2) for the `archive.reopen` job's message (the
/// lines `alp-live` `pool::reopen_with` says). Unknown lines stay on the
/// first one.
pub fn milestone(message: &str) -> usize {
    let m = message.to_ascii_lowercase();
    if m.starts_with("opening your archive") {
        2
    } else if m.starts_with("giving your disks") {
        1
    } else {
        0
    }
}

/// Why the archive did not open, from the job's error key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// The words did not open it; nothing changed. Stay on the words.
    WrongWords,
    /// The password did not open it; nothing changed. Offer the words.
    WrongPassword,
    /// Made before 0.3 (no password key slot yet): only the words open it.
    NoPasswordSlot,
    /// Anything else (a disk stopped answering, …): the failed page, with
    /// alpd's message.
    Stopped(String),
}

pub fn failure(key: &str, message: &str) -> Failure {
    match key {
        "recovery.wrong" => Failure::WrongWords,
        "restore.password_wrong" | "password.wrong" => Failure::WrongPassword,
        "restore.no_password_slot" => Failure::NoPasswordSlot,
        _ => Failure::Stopped(message.to_string()),
    }
}

impl Failure {
    /// Stays on the restore page (a typo can be fixed); otherwise the
    /// failed page shows.
    pub fn stays(&self) -> bool {
        !matches!(self, Failure::Stopped(_))
    }

    /// The tab to show for it.
    pub fn tab(&self, current: Tab) -> Tab {
        match self {
            Failure::WrongPassword | Failure::NoPasswordSlot | Failure::WrongWords => Tab::Words,
            Failure::Stopped(_) => current,
        }
    }
}

/// The `archive/reopen-pool` body. With the words, `password` (this
/// system's ALP-OS Password, when the screen still holds it) goes along:
/// once the words opened the archive, alpd moves the disks' password slots
/// to it, so a forgotten old password stops opening the archive.
pub fn body(tab: Tab, words: &str, passphrase: &str, password: Option<&str>) -> Value {
    match tab {
        Tab::Password => json!({"password": password.unwrap_or("")}),
        Tab::Words => {
            let mut b = json!({"words": words});
            if !passphrase.is_empty() {
                b["passphrase"] = json!(passphrase);
            }
            if let Some(p) = password.filter(|p| !p.is_empty()) {
                b["password"] = json!(p);
            }
            b
        }
    }
}

/// The `archive/test-old` body: the old archive's disk and one secret,
/// never both (a read-only check before this computer has a password).
pub fn test_body(disk: &str, tab: Tab, words: &str, passphrase: &str, password: &str) -> Value {
    let mut b = match tab {
        Tab::Password => body(Tab::Password, "", "", Some(password)),
        Tab::Words => body(Tab::Words, words, passphrase, None),
    };
    b["disk"] = json!(disk);
    b
}

/// The restore's `password/setup` got no answer; what the next state read
/// means (review of 967a375, item 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lost {
    /// Still asked for the password: it was not saved. Type it again.
    Retype,
    /// alpd moved on: it was saved. Apply the picked card.
    Apply,
    /// Signed out (the answer carried the session, so it is gone too):
    /// keep the pick and wait for the sign-in, then apply.
    Wait,
}

pub fn lost_answer(step: Option<&crate::model::setup::Step>) -> Lost {
    use crate::model::setup::Step;
    match step {
        Some(Step::Password) => Lost::Retype,
        Some(_) => Lost::Apply,
        None => Lost::Wait,
    }
}

/// alpd's answer when a disk of the old archive is not connected.
pub const ONE_MISSING: &str = "restore.one_missing";

/// Did `archive/test-old` say the secret opens the archive?
pub fn opens(answer: &Value) -> bool {
    answer.get("opens").and_then(Value::as_bool) == Some(true)
}

/// The disks `archive/test-old` found for the archive, and how many of its
/// disks it could not open or find.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OldDisks {
    pub disks: Vec<String>,
    pub missing: u64,
}

pub fn old_disks(answer: &Value) -> OldDisks {
    let names = answer["disks"].as_array().into_iter().flatten();
    OldDisks {
        disks: names
            .filter_map(|n| n.as_str().map(str::to_string))
            .collect(),
        missing: answer["missing"].as_u64().unwrap_or(0),
    }
}

/// What follows once an old archive was picked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum First {
    /// Its password or recovery words. They also tell which disks belong
    /// to it, so they are asked for even when this computer has its
    /// password already.
    Secret,
    /// A password for this computer.
    Password,
    /// Nothing more is asked.
    Open,
}

pub const fn first(encrypted: bool, saved: bool) -> First {
    match (encrypted, saved) {
        (true, _) => First::Secret,
        (false, false) => First::Password,
        (false, true) => First::Open,
    }
}

/// The picked archive once its secret was right (`archive/test-old`).
#[derive(Clone, PartialEq)]
pub enum Whole {
    /// A disk of it is not connected, and nobody said that it is lost.
    Missing,
    /// The disks are not the ones of the cards any more.
    Changed,
    /// With every disk of it. The installer has to plan them together.
    All(Box<StickPick>),
}

pub fn whole(p: StickPick, answer: &Value, without_lost: bool) -> Whole {
    let old = old_disks(answer);
    if old.missing > 0 && !without_lost {
        return Whole::Missing;
    }
    let names = match old.disks.is_empty() {
        true => vec![p.disk.which.name.clone()],
        false => old.disks,
    };
    match p.with_old(&names) {
        Some(p) => Whole::All(Box::new(StickPick { without_lost, ..p })),
        None => Whole::Changed,
    }
}

/// The restored page's password line (demo `restored`). Opened with the
/// password, or with the words and "Yes, I remember it" (`kept_old`), it
/// is the one from before. Otherwise the password chosen in this setup is
/// the one: it signs in to this computer, and alpd moves the disks'
/// password slots to it. Review S2: never name a password that no longer
/// signs in.
///
/// `without_lost`: nothing was written to the disk, so it keeps its own.
pub fn password_line(by: Tab, kept_old: bool, without_lost: bool) -> &'static str {
    match by {
        Tab::Words if !kept_old && without_lost => "restored.pw.without",
        Tab::Words if !kept_old => "restored.pw.new",
        _ => "restored.pw.old",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::install::{Erasable, Which};

    #[test]
    fn an_encrypted_archive_always_asks_for_its_secret() {
        // R07-1: without it only the picked disk would be opened.
        assert_eq!(first(true, true), First::Secret);
        assert_eq!(first(true, false), First::Secret);
        assert_eq!(first(false, false), First::Password);
        assert_eq!(first(false, true), First::Open);
    }

    #[test]
    fn the_whole_archive_is_planned_again() {
        let p = StickPick {
            reopen: true,
            disk: Erasable {
                which: Which {
                    name: "sdd".into(),
                    ..Which::default()
                },
                contents: Vec::new(),
            },
            delete_os: Vec::new(),
            destroy: Vec::new(),
            internal: false,
            encrypted: true,
            other_old: vec!["sdf".into()],
            rest: Vec::new(),
            without_lost: false,
            token: "one disk".into(),
        };
        let both = json!({"opens": true, "disks": ["sdf", "sdd"], "missing": 0});
        let Whole::All(w) = whole(p.clone(), &both, false) else {
            panic!("both are there");
        };
        assert_eq!(w.old_names(), ["sdd", "sdf"]);
        assert!(w.token.is_empty() && !w.without_lost);
        // No list of disks: the picked one alone.
        let Whole::All(w) = whole(p.clone(), &json!({"opens": true}), false) else {
            panic!("it is there");
        };
        assert_eq!(w.old_names(), ["sdd"]);
        assert!(w.token.is_empty());
        let one = json!({"opens": true, "disks": ["sdd"], "missing": 1});
        assert!(whole(p.clone(), &one, false) == Whole::Missing);
        let Whole::All(w) = whole(p.clone(), &one, true) else {
            panic!("the other one is lost");
        };
        assert!(w.without_lost);
        let strange = json!({"opens": true, "disks": ["sdd", "sdz"]});
        assert!(whole(p, &strange, false) == Whole::Changed);
    }

    #[test]
    fn milestones_follow_the_jobs_lines() {
        for (line, n) in [
            ("Checking your disks…", 0),
            ("Checking your recovery words…", 0),
            ("Checking your password…", 0),
            ("Giving your disks this computer's key…", 1),
            ("Opening your archive…", 2),
            ("", 0),
            ("something new", 0),
        ] {
            assert_eq!(milestone(line), n, "{line}");
        }
    }

    #[test]
    fn wrong_secrets_stay_and_offer_the_words() {
        assert_eq!(failure("recovery.wrong", "x"), Failure::WrongWords);
        assert_eq!(
            failure("restore.password_wrong", "x"),
            Failure::WrongPassword
        );
        assert_eq!(
            failure("restore.no_password_slot", "x"),
            Failure::NoPasswordSlot
        );
        for f in [
            Failure::WrongWords,
            Failure::WrongPassword,
            Failure::NoPasswordSlot,
        ] {
            assert!(f.stays());
            assert_eq!(f.tab(Tab::Password), Tab::Words);
        }
        let f = failure("archive.failed", "disk gone");
        assert_eq!(f, Failure::Stopped("disk gone".into()));
        assert!(!f.stays());
        assert_eq!(f.tab(Tab::Password), Tab::Password);
    }

    #[test]
    fn the_body_sends_one_secret_and_the_new_password_only_with_words() {
        let b = body(Tab::Password, "a b", "pp", Some("old pw"));
        assert_eq!(b, json!({"password": "old pw"}));
        let b = body(Tab::Words, "a b", "", Some("new pw"));
        assert_eq!(b, json!({"words": "a b", "password": "new pw"}));
        let b = body(Tab::Words, "a b", "pp", None);
        assert_eq!(b, json!({"words": "a b", "passphrase": "pp"}));
        let b = body(Tab::Words, "a b", "", Some(""));
        assert_eq!(b, json!({"words": "a b"}));
    }

    #[test]
    fn the_password_line_says_which_password_opens_it() {
        let line = password_line;
        assert_eq!(line(Tab::Words, false, false), "restored.pw.new");
        assert_eq!(line(Tab::Words, false, true), "restored.pw.without");
        assert_eq!(line(Tab::Words, true, true), "restored.pw.old");
        assert_eq!(line(Tab::Password, false, false), "restored.pw.old");
    }

    #[test]
    fn a_lost_password_answer_is_decided_by_the_state() {
        use crate::model::setup::Step;
        assert_eq!(lost_answer(Some(&Step::Password)), Lost::Retype);
        assert_eq!(lost_answer(Some(&Step::Disks)), Lost::Apply);
        assert_eq!(lost_answer(None), Lost::Wait);
    }

    #[test]
    fn the_check_sends_the_disk_and_one_secret() {
        let b = test_body("sdb", Tab::Password, "a b", "pp", "old pw");
        assert_eq!(b, json!({"disk": "sdb", "password": "old pw"}));
        let b = test_body("sdb", Tab::Words, "a b", "pp", "old pw");
        assert_eq!(
            b,
            json!({"disk": "sdb", "words": "a b", "passphrase": "pp"})
        );
        assert!(opens(&json!({"opens": true})));
        assert!(!opens(&json!({"opens": false})));
        assert!(!opens(&json!({})));
    }
}
