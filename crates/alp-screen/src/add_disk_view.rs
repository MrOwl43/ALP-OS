// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Backup Disk > "Add a hard disk" (ADR 0058) and, when a disk is
//! broken or missing, "Replace a hard disk" (ADR 0068): what the pages
//! show, from alpd's `archive/disk/add` answers and `state.archive.adding`.
//! Pure; `add_disk.rs` draws it.

use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::delete_wizard::{Loss, Wizard};
use crate::disk_cards::{self, Cards, Page};
use crate::i18n::Texts;
use crate::model::{home::size, install};

/// Why no hard disk can be added, or `None`: the row offers it. An older
/// alpd says nothing about it, and nothing is offered.
pub fn offered(w: &Value) -> bool {
    let a = &w["archive"];
    a["state"] == "open"
        && a.get("add_disk_refused").is_some_and(Value::is_null)
        // While one is being put in, the card about it has the buttons.
        && a["adding"].is_null()
}

/// The broken disk a new one takes the place of, by name (`state.archive`,
/// `GET` and `check` say it the same way).
pub fn replaces(v: &Value) -> Option<String> {
    v["replaces"].as_str().map(str::to_string)
}

/// "Go on with one hard disk": what it means, and what alpd wants to hear
/// with the password. `None`: no disk is lost.
pub fn alone(t: &Texts, w: &Value) -> Option<(String, Value)> {
    let a = &w["archive"];
    if let Some((new, lost)) = loses(w) {
        let said = [
            t.fill("alone.lose.q", &[("old", new)]),
            t.fill("alone.q", &[("old", new)]),
        ];
        return Some((
            said.join("\n\n"),
            json!({ "lost": lost, "accept_loss": true }),
        ));
    }
    let lost = a["replaces_part"].as_str()?;
    let said = t.fill("alone.q", &[("old", &replaces(a)?)]);
    Some((said, json!({ "lost": lost })))
}

/// The new disk is gone, and going on without it loses the newest photos:
/// its name and its partition.
fn loses(w: &Value) -> Option<(&str, &str)> {
    let a = &w["archive"]["adding"];
    Some((a["disk"].as_str()?, a["lose"].as_str()?))
}

/// Why a broken disk cannot be replaced, and what to do: these have no other
/// place to be said, as the button is not there.
pub fn refusal_note(t: &Texts, w: &Value) -> Option<String> {
    if let Some((new, _)) = loses(w) {
        return Some(t.fill("alone.lose.d", &[("disk", new)]));
    }
    let why = w["archive"]["add_disk_refused"].as_str()?;
    matches!(why, "connected_again" | "older_copy" | "copy_unknown")
        .then(|| t.err(&format!("disk_add.{why}"), ""))
}

/// The warning about a smaller new disk; `None` for the same size or larger,
/// or one so little smaller that both sizes read the same.
pub fn smaller(t: &Texts, now: u64, after: u64, used: u64) -> Option<String> {
    (after > 0 && after < now && size(after) != size(now)).then(|| {
        t.fill(
            "add.know.smaller",
            &[
                ("after", &size(after)),
                ("now", &size(now)),
                ("used", &size(used)),
            ],
        )
    })
}

/// What becomes of the old disk, one line each. `words`: it opens with
/// recovery words too (else nothing is said about words).
fn old_disk(t: &Texts, old: &str, words: bool) -> [String; 2] {
    let opens = if words {
        "replace.old.words"
    } else {
        "replace.old"
    };
    [
        t.fill("replace.keep", &[("old", old)]),
        t.fill(opens, &[("old", old)]),
    ]
}

/// How the page about the job ends.
#[derive(Debug, Clone, PartialEq)]
pub struct JobEnd {
    pub title: &'static str,
    /// `None`: alpd's own sentence.
    pub line: Option<&'static str>,
    pub again: bool,
}

pub fn job_end(replacing: bool, ok: bool, error: &str) -> JobEnd {
    let (title, line, again) = match (ok, error, replacing) {
        (true, _, false) => ("add.job.done", Some("add.job.done.d"), false),
        (true, _, true) => ("replace.job.done", Some("replace.job.done.d"), false),
        // Nothing to try again: the next start goes on by itself.
        (false, "disk_add.joins_later", _) => ("replace.job.restart", None, false),
        (false, _, false) => ("add.job.failed", None, true),
        (false, _, true) => ("replace.job.failed", None, true),
    };
    JobEnd { title, line, again }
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
    pub replaces: Option<String>,
    room: u64,
    used: u64,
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
            replaces: replaces(v),
            room: v["room_bytes"].as_u64().unwrap_or(0),
            used: v["used_bytes"].as_u64().unwrap_or(0),
            disks: v["disks"].as_array().cloned().unwrap_or_default(),
        }
    }

    pub fn cards(&self) -> Cards {
        let list = install::disks(&json!({ "disks": self.disks }));
        disk_cards::cards(&list, Page::SecondDisk)
    }

    /// The warning under the card of the disk `name`.
    pub fn smaller(&self, t: &Texts, name: &str) -> Option<String> {
        let d = self.disks.iter().find(|d| d["name"] == name)?;
        let after = d["room_after_bytes"].as_u64()?;
        smaller(t, self.room, after, self.used)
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
            os_erase: disk_cards::deletes_system(action),
            replaces: self.replaces.clone(),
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
    /// The same, and the pages named the system (alpd's `os_erase`).
    os_erase: bool,
    /// The broken disk the cards named.
    pub replaces: Option<String>,
}

/// `archive/disk/add/check`: what comes of it, and the token for the start.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Checked {
    confirm: String,
    /// alpd found something on the disk.
    erases: bool,
    /// The system whose marks alpd's warnings name. It then takes the disk
    /// only with `os_erase`, also one with files only (NTFS, Linux).
    os: Option<&'static str>,
    room: u64,
    room_after: u64,
    used: u64,
    pub replaces: Option<String>,
}

impl Checked {
    pub fn read(v: &Value) -> Checked {
        let n = |k: &str| v[k].as_u64().unwrap_or(0);
        let warns = |w: &str| {
            v["warnings"]
                .as_array()
                .is_some_and(|a| a.iter().any(|x| x == w))
        };
        Checked {
            os: if warns("windows") || warns("bitlocker") {
                Some("Windows or a Mac")
            } else {
                warns("system").then_some("Linux or another system")
            },
            confirm: v["confirm"].as_str().unwrap_or_default().into(),
            erases: v["erases"] == true,
            room: n("room_bytes"),
            room_after: n("room_after_bytes"),
            used: n("used_bytes"),
            replaces: replaces(v),
        }
    }

    /// What the person should know before the start, one line each. `words`:
    /// the archive has recovery words.
    pub fn lines(&self, t: &Texts, pick: &Pick, first: &str, words: bool) -> Vec<String> {
        let mut v = Vec::new();
        if let Some(old) = &self.replaces {
            v.push(t.fill(
                "replace.new",
                &[("disk", &pick.title), ("size", &pick.size)],
            ));
            if pick.erase {
                v.push(t.fill("replace.know.erase", &[("disk", &pick.title)]));
            }
            v.push(t.t("replace.closed"));
            v.push(t.t("add.know.time"));
            v.extend(old_disk(t, old, words));
        } else {
            if pick.erase {
                v.push(t.fill("add.know.erase", &[("disk", &pick.title)]));
            }
            v.push(t.t("add.know.time"));
            v.push(t.fill("add.know.first", &[("disk", first)]));
        }
        v
    }

    /// The second warning about a smaller disk, before the password.
    pub fn smaller(&self, t: &Texts) -> Option<String> {
        smaller(t, self.room, self.room_after, self.used)
    }
}

impl Pick {
    /// The delete pages it still has to go through: alpd found something on
    /// a disk shown as empty, or a system the pages did not name.
    pub fn wizard(&self, c: &Checked) -> Option<Wizard> {
        let os = c.os.filter(|_| !self.os_erase);
        if os.is_none() && (self.erase || !c.erases) {
            return None;
        }
        let all = json!({"do": "delete", "loss": "unknown",
                         "confirm": ["popup", "stop", "last_chance"]});
        let mut w = Wizard::from_offer(&all, &self.title)?;
        if let Some(os) = os {
            w.loss = Loss::FromSystem(os);
        }
        Some(w)
    }

    /// The same disk after LAST CHANCE of [`Pick::wizard`] was confirmed.
    pub fn erased(&self, c: &Checked) -> Pick {
        Pick {
            erase: true,
            os_erase: self.os_erase || c.os.is_some(),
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
    /// A replacement: what to do with the old disk. Empty otherwise.
    pub keep: String,
    /// The new disk is away or fails: another one can be chosen.
    pub choose: bool,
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
    let old = a["replaces"].as_str();
    let (title, line, level) = match (state, why) {
        ("copying" | "starting", _) => ("add.run.title", "add.run.copying", ""),
        ("paused", Some("work")) => ("add.run.title", "add.run.work", ""),
        ("paused", _) => ("add.run.title", "add.run.busy", ""),
        ("reopening", _) => ("add.run.title", "add.run.reopening", ""),
        ("checking", Some("held")) => ("add.run.checking.t", "add.run.held", ""),
        ("checking", _) => ("add.run.checking.t", "add.run.checking", ""),
        ("closed", _) => ("add.run.title", "add.run.closed", ""),
        ("away", _) => ("add.run.away.t", "add.run.away", "warn"),
        ("repairing", Some("away")) => ("add.run.behind_away.t", "add.run.behind_away", "bad"),
        ("repairing", Some("failed")) => {
            ("add.run.behind_failed.t", "add.run.behind_failed", "bad")
        }
        ("repairing", _) => ("add.run.repairing.t", "add.run.repairing", "warn"),
        ("alone", Some("closed")) => ("alone.run.t", "alone.run.closed", ""),
        ("alone", Some("no_room")) => ("alone.run.t", "alone.run.no_room", "warn"),
        ("alone", Some("damaged")) => ("alone.run.t", "alone.run.damaged", "bad"),
        ("alone", Some("new_disk" | "other")) => ("alone.run.t", "alone.run.other", "warn"),
        ("alone", _) => ("alone.run.t", "alone.run", ""),
        ("leaving", Some("no_room")) => ("add.run.leaving.t", "add.run.no_room", "warn"),
        ("leaving", Some("damaged")) => ("add.run.leaving.t", "add.run.damaged", "bad"),
        ("leaving", Some("new_disk" | "other")) => ("add.run.leaving.t", "add.run.other", "warn"),
        ("leaving", _) => ("add.run.leaving.t", "add.run.leaving", ""),
        (_, Some("no_room")) => ("add.run.stopped.t", "add.run.no_room", "warn"),
        (_, Some("damaged")) if old.is_some() => {
            ("add.run.stopped.t", "replace.run.damaged", "bad")
        }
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
    let words = w["archive"]["encrypted"] == true && w["archive"]["recovery"] == "set";
    // Checking: everything is copied already.
    let keep = old
        .filter(|_| state != "checking")
        .map(|o| old_disk(t, o, words).join(" "))
        .unwrap_or_default();
    Some(Progress {
        keep,
        choose: old.is_some() && !w["archive"]["replaces"].is_null(),
        title: say(title),
        line: say(line),
        detail: detail.join(" · "),
        percent: percent.filter(|_| known),
        level,
        can_leave: a["can_leave"] == true,
        can_retry: state == "trouble"
            || (matches!(state, "leaving" | "alone") && !level.is_empty())
            || (state == "repairing" && why == Some("failed")),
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
               "room_after_bytes": if size == "2 TB" { 2_000_000_000_000_u64 } else { 4_000_000_000_000 },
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

    /// The person hears that one copy is left and that the old disk cannot
    /// come back; alpd hears which disk was meant.
    #[test]
    fn going_on_with_one_disk_says_what_it_means() {
        let w = json!({"archive": {"replaces": "Old disk", "replaces_part": "u-1"}});
        let (said, body) = alone(&texts(), &w).unwrap();
        assert_eq!(body, json!({"lost": "u-1"}));
        for part in ["only one copy", "Old disk cannot come back", "is deleted"] {
            assert!(said.contains(part), "{part}: {said}");
        }
        assert!(
            !said.contains("safe") && !said.contains("cannot be undone"),
            "{said}"
        );
        for no in [
            json!({"replaces": null, "replaces_part": null}),
            json!({"replaces": "x"}),
        ] {
            assert!(alone(&texts(), &json!({ "archive": no })).is_none());
        }
    }

    #[test]
    fn going_on_without_the_newest_photos_is_said_first() {
        let t = texts();
        let w = json!({"archive": {
            "add_disk_refused": "older_copy", "replaces": null, "replaces_part": null,
            "adding": {"state": "repairing", "why": "away", "disk": "New disk", "lose": "u-2"},
        }});
        let (said, body) = alone(&t, &w).unwrap();
        assert_eq!(body, json!({"lost": "u-2", "accept_loss": true}));
        assert!(said.starts_with("The newest photos"), "{said}");
        for part in [
            "This cannot be undone",
            "only one copy",
            "New disk cannot come back",
        ] {
            assert!(said.contains(part), "{part}: {said}");
        }
        assert!(refusal_note(&t, &w).unwrap().contains("are lost"));
        // An older alpd, or the disk is back.
        for lose in [json!({}), json!({"disk": "New disk", "lose": null})] {
            assert!(alone(&t, &json!({"archive": {"adding": lose}})).is_none());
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
        assert!(p.erased(&found).wizard(&found).is_none());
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

    /// alpd refuses a disk with the marks of a system without `os_erase`,
    /// also when the card said only "files" (review 2026-12-30).
    #[test]
    fn a_disk_with_files_from_windows_or_linux_names_the_system() {
        let l = Look::read(&sample());
        let full = &l.cards().disks[1];
        assert_eq!(full.buttons[0].action["loss"], "files");
        let z = || Zeroizing::new(String::new());
        for (warning, system) in [
            ("windows", "Windows"),
            ("bitlocker", "Windows"),
            ("system", "Linux"),
        ] {
            let c = Checked::read(&json!({"erases": true, "warnings": [warning]}));
            let p = l.picked(&full.disk, &full.buttons[0].action).unwrap();
            assert_eq!(p.start_body(&c, &z(), &z(), &z())["os_erase"], false);
            let (_, said) = p.wizard(&c).unwrap().popup();
            assert!(
                said.contains(system) && said.contains("WD Elements"),
                "{said}"
            );
            let p = p.erased(&c);
            assert!(p.wizard(&c).is_none(), "asked once");
            assert_eq!(p.start_body(&c, &z(), &z(), &z())["os_erase"], true);
        }
        // Files only (exFAT): nothing more is asked.
        let c = Checked::read(&json!({"erases": true, "warnings": []}));
        let p = l.picked(&full.disk, &full.buttons[0].action).unwrap();
        assert!(p.wizard(&c).is_none());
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
                .lines(&t, &pick(i), "WD Red", true)
        };
        assert_eq!(c(0, 4_000_000_000_000).len(), 2);
        assert!(c(1, 4_000_000_000_000)[0].contains("WD Elements is deleted"));
        assert!(c(1, 4_000_000_000_000)[0].contains("WD Elements is deleted"));
    }

    /// Owner 2026-12-23: a smaller disk is warned of twice, with the numbers;
    /// the same size or a larger one not at all. Adding and replacing alike.
    #[test]
    fn a_smaller_disk_is_warned_of_twice() {
        let t = texts();
        let mut v = sample();
        v["used_bytes"] = json!(1_300_000_000_000_u64);
        for replaces in [Value::Null, json!("Old disk")] {
            v["replaces"] = replaces.clone();
            let look = Look::read(&v);
            let card = look.smaller(&t, "sdc").unwrap();
            assert_eq!(
                card,
                "This hard disk is smaller. Your ALP-Archive will have room for 2 TB instead of 4 TB. 1.3 TB is already used."
            );
            assert_eq!(look.smaller(&t, "sdb"), None);
            let confirm = Checked::read(&json!({"replaces": replaces,
                "room_bytes": 4_000_000_000_000_u64, "room_after_bytes": 2_000_000_000_000_u64,
                "used_bytes": 1_300_000_000_000_u64}));
            assert_eq!(confirm.smaller(&t), Some(card));
        }
        for after in [0, 3_999_999_000_000, 4_000_000_000_000, 8_000_000_000_000] {
            assert_eq!(smaller(&t, 4_000_000_000_000, after, 1), None, "{after}");
        }
    }

    #[test]
    fn a_replacement_says_what_becomes_of_the_old_disk() {
        let t = texts();
        let look = Look::read(&sample());
        let c = &look.cards().disks[0];
        let pick = look.picked(&c.disk, &c.buttons[0].action).unwrap();
        let k = Checked::read(&json!({"replaces": "Old disk"}));
        for words in [true, false] {
            let l = k.lines(&t, &pick, "Broken", words).join("\n");
            for part in [
                "keep Old disk",
                "format it before you give it away",
                "does not use it any more",
                "up to about a minute",
            ] {
                assert!(l.contains(part), "{part}: {l}");
            }
            assert_eq!(l.contains("recovery words"), words, "{l}");
            assert!(!l.contains("replace.") && !l.contains('{'), "{l}");
        }
        // A second disk says none of it.
        let l = Checked::default()
            .lines(&t, &pick, "WD Red", true)
            .join("\n");
        assert!(!l.contains("Old disk") && !l.contains("closed"), "{l}");
    }

    #[test]
    fn while_replacing_there_is_no_way_back_and_another_disk_when_it_fails() {
        let t = texts();
        let w = |state: &str, why: Value, again: Value| {
            json!({"archive": {"encrypted": true, "recovery": "set", "replaces": again,
                "adding": {"state": state, "why": why, "disk": "New", "first": "Good",
                    "replaces": "Old", "can_leave": false}}})
        };
        let p = progress(&t, &w("copying", Value::Null, Value::Null)).unwrap();
        assert!(!p.can_leave && !p.choose);
        assert!(p.keep.contains("keep Old until then") && p.keep.contains("recovery words"));
        let p = progress(&t, &w("away", Value::Null, json!("Old"))).unwrap();
        assert!(p.choose && !p.can_leave);
        let p = progress(&t, &w("trouble", json!("damaged"), Value::Null)).unwrap();
        assert!(p.line.contains("Everything else was copied"), "{}", p.line);
        let p = progress(&t, &w("checking", Value::Null, Value::Null)).unwrap();
        assert_eq!(p.keep, "");
        // A second disk: no old one, and never "choose another".
        let p = progress(
            &t,
            &json!({"archive": {"replaces": null,
                "adding": {"state": "away", "disk": "New", "first": "Good", "can_leave": true}}}),
        )
        .unwrap();
        assert!(!p.choose && p.can_leave && p.keep.is_empty());
        // The row to start is not there next to the card.
        let mut s = w("away", Value::Null, json!("Old"));
        s["archive"]["state"] = json!("open");
        s["archive"]["add_disk_refused"] = Value::Null;
        assert!(!offered(&s));
    }

    #[test]
    fn each_refusal_and_end_says_what_to_do() {
        let t = texts();
        let w = |why: &str| json!({"archive": {"add_disk_refused": why}});
        for (why, todo) in [
            ("connected_again", "Restart"),
            ("older_copy", "Connect it again"),
            ("copy_unknown", "Connect it again"),
        ] {
            let n = refusal_note(&t, &w(why)).unwrap();
            assert!(n.contains(todo), "{why}: {n}");
        }
        for why in ["two_disks", "not_open", "adding", "folder", "look_only"] {
            assert_eq!(refusal_note(&t, &w(why)), None, "{why}");
        }
        assert_eq!(
            job_end(true, false, "disk_add.joins_later"),
            JobEnd {
                title: "replace.job.restart",
                line: None,
                again: false
            }
        );
        for replacing in [false, true] {
            for ok in [false, true] {
                let e = job_end(replacing, ok, "disk_add.failed");
                assert_eq!(e.again, !ok);
                assert!(!t.t(e.title).contains('.'), "{}", e.title);
                assert!(
                    e.line.is_none_or(|l| !t.t(l).starts_with(l)),
                    "{l:?}",
                    l = e.line
                );
            }
        }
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
            ("repairing", None),
            ("repairing", Some("away")),
            ("repairing", Some("failed")),
            ("trouble", Some("new_disk")),
            ("trouble", Some("no_room")),
            ("trouble", Some("damaged")),
            ("trouble", Some("other")),
            ("leaving", None),
            ("leaving", Some("busy")),
            ("leaving", Some("no_room")),
            ("alone", None),
            ("alone", Some("busy")),
            ("alone", Some("closed")),
            ("alone", Some("no_room")),
            ("alone", Some("damaged")),
            ("alone", Some("other")),
            ("checking", None),
            ("checking", Some("held")),
            ("something new", None),
        ];
        for (state, why) in states {
            let w = json!({"archive": {"adding": {"state": state, "why": why, "disk": "New disk",
                "first": "Old disk", "percent": 41, "bytes_done": 41_000_000_000_u64,
                "bytes_total": 100_000_000_000_u64, "seconds_left": 7200, "can_leave": true}}});
            let p = progress(&t, &w).unwrap();
            assert!(p.title.contains(' '), "{state}: {}", p.title);
            assert!(
                p.line.contains(' ') && !p.line.contains('{'),
                "{state}: {}",
                p.line
            );
            // One copy, and no other disk to speak of.
            if state == "alone" {
                assert!(!p.line.contains("safe") && !p.line.contains("New disk"));
                assert!(p.line.contains("one copy") || p.line.contains("no second copy"));
            }
            if state != "checking" {
                assert!(
                    p.line.contains("Old disk") || p.line.contains("one full copy"),
                    "{state}: {}",
                    p.line
                );
                assert_eq!(p.percent, Some(41));
                assert!(p.detail.contains("41 GB of 100 GB"), "{}", p.detail);
            }
            // Then the first disk alone is not a full copy.
            if state == "repairing" {
                assert!(p.line.contains("only on New disk"), "{}", p.line);
                assert!(!p.line.contains("safe") && !p.line.contains("full copy"));
            }
            assert_eq!(
                p.can_retry,
                state == "trouble"
                    || matches!(why, Some("no_room" | "failed"))
                    || (state == "alone" && matches!(why, Some("damaged" | "other"))),
                "{state}"
            );
        }
        assert_eq!(progress(&t, &json!({"archive": {"adding": null}})), None);
        assert_eq!(progress(&t, &json!({})), None);
    }
}
