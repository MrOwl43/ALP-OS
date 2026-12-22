// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Backup Disk > "Add a hard disk" (ADR 0058): what the pages
//! show, from alpd's `archive/disk/add` answers and `state.archive.adding`.
//! Pure; `add_disk.rs` draws it.

use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::delete_wizard::Wizard;
use crate::disk_cards::{self, Cards, Page};
use crate::i18n::Texts;
use crate::model::{home::size, install};

/// Why no hard disk can be added, or `None`: the row offers it. An older
/// alpd says nothing about it, and nothing is offered.
pub fn offered(w: &Value) -> bool {
    let a = &w["archive"];
    a["state"] == "open" && a.get("add_disk_refused").is_some_and(Value::is_null)
}

/// `GET archive/disk/add`.
#[derive(Debug, Clone, Default)]
pub struct Look {
    /// alpd's sentence when it cannot be done now.
    pub refused: Option<String>,
    /// The 12 recovery words are asked for, and the passphrase with them.
    pub words: bool,
    pub passphrase: bool,
    pub first: String,
    pub needed: u64,
    disks: Vec<Value>,
}

impl Look {
    pub fn read(v: &Value) -> Look {
        Look {
            refused: (v["can"] != true)
                .then(|| v["why"]["message"].as_str().unwrap_or_default().to_string()),
            words: v["words"] == true,
            passphrase: v["passphrase"] == true,
            first: v["first"].as_str().unwrap_or_default().into(),
            needed: v["needed_bytes"].as_u64().unwrap_or(0),
            disks: v["disks"].as_array().cloned().unwrap_or_default(),
        }
    }

    pub fn cards(&self) -> Cards {
        let list = install::disks(&json!({ "disks": self.disks }));
        disk_cards::cards(&list, Page::SecondDisk)
    }

    /// The disk named `name` with the action of the button pressed on it.
    pub fn picked(&self, name: &str, action: &Value) -> Option<Pick> {
        let d = self.disks.iter().find(|d| d["name"] == name)?;
        let text = |k: &str| d[k].as_str().unwrap_or_default().to_string();
        let model = text("model");
        Some(Pick {
            disk_id: d["disk_id"].as_str()?.into(),
            partuuids: d["partuuids"].as_array()?.clone(),
            title: if model.is_empty() {
                text("name")
            } else {
                model
            },
            size: text("size"),
            erase: matches!(action["do"].as_str(), Some("delete" | "destroy")),
            os_erase: matches!(action["loss"].as_str(), Some("windows" | "macos")),
        })
    }
}

/// The chosen disk, exactly as it was shown.
#[derive(Debug, Clone, PartialEq)]
pub struct Pick {
    disk_id: String,
    partuuids: Vec<Value>,
    pub title: String,
    pub size: String,
    /// STOP and LAST CHANCE were confirmed for what is on it.
    erase: bool,
    os_erase: bool,
}

/// `archive/disk/add/check`: what comes of it, and the token for the start.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Checked {
    confirm: String,
    /// alpd found something on the disk.
    erases: bool,
    room: u64,
    room_after: u64,
}

impl Checked {
    pub fn read(v: &Value) -> Checked {
        let n = |k: &str| v[k].as_u64().unwrap_or(0);
        Checked {
            confirm: v["confirm"].as_str().unwrap_or_default().into(),
            erases: v["erases"] == true,
            room: n("room_bytes"),
            room_after: n("room_after_bytes"),
        }
    }

    /// What the person should know before the start, one line each.
    pub fn lines(&self, t: &Texts, pick: &Pick, first: &str) -> Vec<String> {
        let mut v = Vec::new();
        if pick.erase {
            v.push(t.fill("add.know.erase", &[("disk", &pick.title)]));
        }
        v.push(t.t("add.know.time"));
        v.push(t.fill("add.know.first", &[("disk", first)]));
        if self.room_after < self.room {
            v.push(t.fill(
                "add.know.smaller",
                &[("after", &size(self.room_after)), ("now", &size(self.room))],
            ));
        }
        v
    }
}

impl Pick {
    /// The disk was shown as empty and alpd found something on it: the
    /// delete pages it still has to go through.
    pub fn wizard(&self, c: &Checked) -> Option<Wizard> {
        if self.erase || !c.erases {
            return None;
        }
        let all = json!({"do": "delete", "loss": "unknown",
                         "confirm": ["popup", "stop", "last_chance"]});
        Wizard::from_offer(&all, &self.title)
    }

    /// The same disk after LAST CHANCE was confirmed.
    pub fn erased(&self) -> Pick {
        Pick {
            erase: true,
            ..self.clone()
        }
    }

    pub fn check_body(&self) -> Value {
        json!({"disk_id": self.disk_id, "partuuids": self.partuuids})
    }

    /// The request that erases the disk. `words`: joined by spaces; empty
    /// when they were not asked for.
    pub fn start_body(
        &self,
        c: &Checked,
        password: &Zeroizing<String>,
        words: &Zeroizing<String>,
        passphrase: &Zeroizing<String>,
    ) -> Value {
        let mut b = self.check_body();
        b["confirm"] = json!(c.confirm);
        b["password"] = json!(password.as_str());
        b["erase"] = json!(self.erase);
        b["os_erase"] = json!(self.os_erase);
        if !words.is_empty() {
            b["words"] = json!(words.as_str());
            if !passphrase.is_empty() {
                b["passphrase"] = json!(passphrase.as_str());
            }
        }
        b
    }
}

/// The part of Settings > Backup Disk about a disk that is joining.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Progress {
    pub title: String,
    /// What stands: one full copy, and what to do if something is needed.
    pub line: String,
    /// Under the bar: how far, and how long about.
    pub detail: String,
    pub percent: Option<u8>,
    /// "warn" or "bad" for the note's colour; empty: all is well.
    pub level: &'static str,
    pub can_leave: bool,
    pub can_retry: bool,
}

pub fn progress(t: &Texts, w: &Value) -> Option<Progress> {
    let a = &w["archive"]["adding"];
    let state = a["state"].as_str()?;
    let why = a["why"].as_str();
    let (disk, first) = (
        a["disk"].as_str().unwrap_or_default(),
        a["first"].as_str().unwrap_or_default(),
    );
    let vals = [("disk", disk), ("first", first)];
    let say = |k: &str| t.fill(k, &vals);
    let percent = a["percent"].as_u64().map(|p| p.min(100) as u8);
    let (title, line, level) = match (state, why) {
        ("copying" | "starting", _) => ("add.run.title", "add.run.copying", ""),
        ("paused", Some("work")) => ("add.run.title", "add.run.work", ""),
        ("paused", _) => ("add.run.title", "add.run.busy", ""),
        ("reopening", _) => ("add.run.title", "add.run.reopening", ""),
        ("checking", Some("held")) => ("add.run.checking.t", "add.run.held", ""),
        ("checking", _) => ("add.run.checking.t", "add.run.checking", ""),
        ("closed", _) => ("add.run.title", "add.run.closed", ""),
        ("away", _) => ("add.run.away.t", "add.run.away", "warn"),
        ("leaving", Some("no_room")) => ("add.run.leaving.t", "add.run.no_room", "warn"),
        ("leaving", Some("damaged")) => ("add.run.leaving.t", "add.run.damaged", "bad"),
        ("leaving", Some("new_disk" | "other")) => ("add.run.leaving.t", "add.run.other", "warn"),
        ("leaving", _) => ("add.run.leaving.t", "add.run.leaving", ""),
        (_, Some("no_room")) => ("add.run.stopped.t", "add.run.no_room", "warn"),
        (_, Some("damaged")) => ("add.run.stopped.t", "add.run.damaged", "bad"),
        (_, Some("new_disk")) => ("add.run.stopped.t", "add.run.new_disk", "warn"),
        _ => ("add.run.stopped.t", "add.run.other", "warn"),
    };
    let (done, total) = (
        a["bytes_done"].as_u64().unwrap_or(0),
        a["bytes_total"].as_u64().unwrap_or(0),
    );
    let known = total > 0 && state != "checking";
    let mut detail = Vec::new();
    if known {
        detail.push(t.fill(
            "add.run.amount",
            &[
                ("done", &size(done)),
                ("all", &size(total)),
                ("pct", &percent.unwrap_or(0).to_string()),
            ],
        ));
    }
    if let Some(l) = crate::import_view::left(t, a["seconds_left"].as_u64()) {
        detail.push(l);
    }
    Some(Progress {
        title: say(title),
        line: say(line),
        detail: detail.join(" · "),
        percent: percent.filter(|_| known),
        level,
        can_leave: a["can_leave"] == true,
        can_retry: state == "trouble" || (state == "leaving" && !level.is_empty()),
    })
}

/// For the preview and the tests: alpd's answer with the sample disks.
pub fn sample() -> Value {
    let wiz = json!(["popup", "stop", "last_chance"]);
    let d = |name: &str, model: &str, kind: &str, size: &str, offer: Value| {
        let has = offer["actions"][0]["loss"].is_string();
        json!({"name": name, "model": model, "kind": kind, "size": size, "size_bytes": 1,
               "usable": true, "roles": ["data"], "contents": if has { json!(["ntfs \"Photos\""]) } else { json!([]) },
               "internal": true,
               "disk_id": format!("{name}-7"), "partuuids": [format!("disk-{name}")],
               "offers": {"full_archive": offer}})
    };
    json!({"can": true, "why": null, "words": true, "passphrase": false,
    "needed_bytes": 320_000_000_000_u64, "used_bytes": 300_000_000_000_u64,
    "room_bytes": 4_000_000_000_000_u64, "first": "WD Red (4.0 TB)",
    "disks": [
        d("sdb", "Seagate IronWolf", "hdd", "4 TB",
          json!({"show": "pick", "group": "disks", "actions": [{"do": "use"}]})),
        d("sdc", "WD Elements", "hdd", "2 TB",
          json!({"show": "pick", "group": "disks",
                 "actions": [{"do": "delete", "loss": "files", "confirm": wiz}]})),
        d("sda", "WD Red", "hdd", "4 TB", json!({"show": "locked", "why": "this_archive"})),
        d("sdd", "Old disk", "hdd", "160 GB", json!({"show": "locked", "why": "too_small"})),
    ]})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts() -> Texts {
        Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap()
    }

    #[test]
    fn it_is_offered_only_when_alpd_says_so() {
        let w = |a: Value| json!({ "archive": a });
        assert!(offered(&w(
            json!({"state": "open", "add_disk_refused": null})
        )));
        for no in [
            json!({"state": "open"}),
            json!({"state": "open", "add_disk_refused": "two_disks"}),
            json!({"state": "missing", "add_disk_refused": null}),
        ] {
            assert!(!offered(&w(no.clone())), "{no}");
        }
    }

    #[test]
    fn the_cards_and_what_is_sent_for_them() {
        let l = Look::read(&sample());
        assert!(l.words && l.refused.is_none());
        let c = l.cards();
        assert_eq!(c.disks.len(), 2);
        assert_eq!(c.locked.len(), 2);
        let (empty, full) = (&c.disks[0], &c.disks[1]);
        assert!(!empty.buttons[0].deletes() && full.buttons[0].deletes());

        let p = l.picked(&empty.disk, &empty.buttons[0].action).unwrap();
        let k = Checked::read(&json!({"confirm": "abc"}));
        let z = |s: &str| Zeroizing::new(s.to_string());
        let b = p.start_body(&k, &z("pw"), &z(""), &z("x"));
        assert_eq!(
            (b["erase"].as_bool(), b["confirm"].as_str()),
            (Some(false), Some("abc"))
        );
        assert!(b.get("words").is_none() && b.get("passphrase").is_none());
        // Something on it after all: the red pages, and only then "erase".
        assert!(p.wizard(&k).is_none());
        let found = Checked::read(&json!({"erases": true}));
        assert!(p.wizard(&found).is_some());
        assert!(p.erased().wizard(&found).is_none());
        // Only a disk that went through the red pages says "erase".
        let p = l.picked(&full.disk, &full.buttons[0].action).unwrap();
        let b = p.start_body(&k, &z("pw"), &z("a b"), &z(""));
        assert_eq!(
            (b["erase"].as_bool(), b["os_erase"].as_bool()),
            (Some(true), Some(false))
        );
        assert_eq!(b["partuuids"], json!(["disk-sdc"]));
        assert!(l.picked("nope", &Value::Null).is_none());
    }

    #[test]
    fn a_smaller_disk_is_told_before_the_start() {
        let t = texts();
        let look = Look::read(&sample());
        let pick = |i: usize| {
            let c = &look.cards().disks[i];
            look.picked(&c.disk, &c.buttons[0].action).unwrap()
        };
        let c = |i: usize, after: u64| {
            Checked::read(&json!({"room_bytes": 4_000_000_000_000_u64, "room_after_bytes": after}))
                .lines(&t, &pick(i), "WD Red")
        };
        assert_eq!(c(0, 4_000_000_000_000).len(), 2);
        assert!(c(1, 4_000_000_000_000)[0].contains("WD Elements is deleted"));
        let l = c(0, 2_000_000_000_000);
        assert!(l[2].contains("2 TB") && l[2].contains("4 TB"), "{}", l[2]);
        assert!(l.iter().any(|s| s.contains("WD Red")));
    }

    /// Whatever happens, the page says that there is one full copy, or that
    /// the first disk has everything, until alpd says that it is done.
    #[test]
    fn every_state_has_words_and_none_promises_two_copies() {
        let t = texts();
        let states = [
            ("starting", None),
            ("copying", None),
            ("paused", Some("busy")),
            ("paused", Some("work")),
            ("reopening", None),
            ("closed", None),
            ("away", None),
            ("trouble", Some("new_disk")),
            ("trouble", Some("no_room")),
            ("trouble", Some("damaged")),
            ("trouble", Some("other")),
            ("leaving", None),
            ("leaving", Some("busy")),
            ("leaving", Some("no_room")),
            ("checking", None),
            ("checking", Some("held")),
            ("something new", None),
        ];
        for (state, why) in states {
            let w = json!({"archive": {"adding": {"state": state, "why": why, "disk": "New disk",
                "first": "Old disk", "percent": 41, "bytes_done": 41_000_000_000_u64,
                "bytes_total": 100_000_000_000_u64, "seconds_left": 7200, "can_leave": true}}});
            let p = progress(&t, &w).unwrap();
            assert!(!p.title.starts_with("add."), "{state}: {}", p.title);
            assert!(
                !p.line.starts_with("add.") && !p.line.contains('{'),
                "{state}: {}",
                p.line
            );
            if state != "checking" {
                assert!(
                    p.line.contains("Old disk") || p.line.contains("one full copy"),
                    "{state}: {}",
                    p.line
                );
                assert_eq!(p.percent, Some(41));
                assert!(p.detail.contains("41 GB of 100 GB"), "{}", p.detail);
            }
            assert_eq!(
                p.can_retry,
                state == "trouble" || why == Some("no_room"),
                "{state}"
            );
        }
        assert_eq!(progress(&t, &json!({"archive": {"adding": null}})), None);
        assert_eq!(progress(&t, &json!({})), None);
    }
}
