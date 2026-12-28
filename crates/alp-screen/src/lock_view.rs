// SPDX-License-Identifier: AGPL-3.0-or-later
//! The 0.3 lock screen (plan 0.3 S14, demo 0.28 `locked`): the time and
//! date, the status ("All good" or "Needs a look", as on Home), a Disks
//! tile (Good or Not connected, the free room) and a Phones tile (how many,
//! the last backup), then the password bar.
//!
//! Pure model over alpd's state answer; the clock and date come from the
//! screen. What the owner hid from the lock screen (`console.hidden`:
//! `space`, `phones`, `backup`) is left out, and the page says that
//! something is hidden (`lock3.hidden`), as Settings promises.

use serde_json::Value;

use crate::home_view::{self, Banner, Line, disk_gone, last_backup, last_backup_line};
use crate::model::home::{self, Tiles};

/// One small tile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockTile {
    pub title: Line,
    pub lines: Vec<Line>,
    /// `ok` green, `warn` amber, `phones` blue.
    pub tone: &'static str,
}

/// The lock screen's middle part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockView {
    pub status: Banner,
    /// The Disks tile, unless the free room is hidden.
    pub disks: Option<LockTile>,
    /// The Phones tile, unless phones are hidden.
    pub phones: Option<LockTile>,
    /// Something was hidden on purpose: say so under the tiles.
    pub hidden_note: bool,
}

fn line(key: &'static str) -> Line {
    Line {
        key,
        values: Vec::new(),
        words: None,
    }
}

/// Build the lock screen from alpd's state at `now` (seconds since 1970).
pub fn lock_view(w: &Value, now: u64) -> LockView {
    let tiles = Tiles::from_state(w);
    let hidden = |what: &str| tiles.hidden.iter().any(|h| h == what);
    let gone = disk_gone(w);

    let disks = (!hidden("space")).then(|| {
        let mut t = LockTile {
            title: line("home3.disks.title"),
            lines: Vec::new(),
            tone: "ok",
        };
        if gone {
            t.tone = "warn";
            t.lines.push(line("lock3.disk.gone"));
        } else {
            t.lines.push(line(if tiles.health == "ok" {
                "lock3.disk.good"
            } else {
                "lock3.disk.look"
            }));
            if tiles.health != "ok" {
                t.tone = "warn";
            }
            // A full disk is told too; not known (closed) is left out.
            let known = w["archive"]["size_bytes"].as_u64().is_some_and(|b| b > 0);
            if known || tiles.free_bytes > 0 {
                t.lines.push(Line {
                    key: "lock3.free",
                    values: vec![("size", home::size(tiles.free_bytes))],
                    words: None,
                });
            }
        }
        t
    });

    let phones = (!hidden("phones")).then(|| {
        let mut t = LockTile {
            title: line("home3.phones.title"),
            lines: Vec::new(),
            tone: "phones",
        };
        if tiles.phones == 0 {
            t.lines.push(line("home3.phones.none"));
        } else {
            t.lines.push(Line {
                key: "lock3.phones.n",
                values: vec![("n", tiles.phones.to_string())],
                words: None,
            });
            if !hidden("backup")
                && let Some(then) = last_backup(w)
            {
                t.lines.push(last_backup_line(then, now));
            }
        }
        t
    });

    LockView {
        status: home_view::banner(w, home_view::gallery_state(w)),
        hidden_note: ["space", "phones", "backup", "network"]
            .iter()
            .any(|h| hidden(h)),
        disks,
        phones,
    }
}

/// Every text key this module names (checked against en.json).
pub const KEYS: &[&str] = &[
    "lock3.disk.good",
    "lock3.disk.look",
    "lock3.disk.gone",
    "lock3.free",
    "lock3.phones.n",
    "lock3.hidden",
    "lock3.password",
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Texts;
    use serde_json::json;

    const NOW: u64 = 1_766_361_600;

    fn texts() -> Texts {
        Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap()
    }

    fn good() -> Value {
        json!({
            "setup": {"finished": true},
            "archive": {"state": "open", "health": "ok", "space": "ok", "missing_disks": [],
                        "size_bytes": 1_000_000_000_000u64, "free_bytes": 620_000_000_000u64},
            "immich": {"state": "ready", "gallery_url": "http://127.0.0.1:8412/"},
            "phone": {"phones": 1, "last_upload": "2025-12-21T22:00:00Z",
                      "devices": [{"last_seen": "2025-12-21T23:30:00Z"}]}
        })
    }

    #[test]
    fn the_demo_lock_screen() {
        let t = texts();
        let v = lock_view(&good(), NOW);
        assert!(!v.status.attention);
        let d = v.disks.unwrap();
        assert_eq!(d.lines[0].text(&t), "Good");
        assert_eq!(d.lines[1].text(&t), "620 GB free");
        let p = v.phones.unwrap();
        assert_eq!(p.lines[0].text(&t), "1 paired");
        assert_eq!(p.lines[1].text(&t), "Last backup 2 hours ago");
        assert!(!v.hidden_note);
    }

    #[test]
    fn what_the_owner_hid_stays_hidden() {
        let mut w = good();
        w["console"] = json!({"hidden": ["space", "backup"]});
        let v = lock_view(&w, NOW);
        assert!(v.disks.is_none());
        assert_eq!(v.phones.as_ref().unwrap().lines.len(), 1, "no backup time");
        assert!(v.hidden_note);
        w["console"] = json!({"hidden": ["phones"]});
        assert!(lock_view(&w, NOW).phones.is_none());
    }

    #[test]
    fn a_missing_disk_shows_on_the_lock_screen() {
        let mut w = good();
        w["archive"]["missing_disks"] = json!(["Toshiba"]);
        let v = lock_view(&w, NOW);
        assert!(v.status.attention);
        let d = v.disks.unwrap();
        assert_eq!(d.tone, "warn");
        assert_eq!(d.lines.len(), 1, "no free room for a missing disk");
    }

    #[test]
    fn odd_answers_never_panic() {
        for w in [json!(null), json!({}), json!({"console": {"hidden": 5}})] {
            let _ = lock_view(&w, NOW);
        }
    }

    #[test]
    fn every_key_exists_in_the_english_texts() {
        let t = texts();
        for k in KEYS {
            assert!(t.get(k).is_some(), "missing text {k}");
        }
    }
}
