// SPDX-License-Identifier: AGPL-3.0-or-later
//! A copy from a disk into the archive, or from the archive to a disk (demo
//! 0.70 `.cc`), as alpd's `state.import` and `state.export` tell of it: how
//! far it is, how fast, how it ended, in words. Pure model, no GTK.

use std::collections::VecDeque;
use std::time::Instant;

use serde_json::Value;

use crate::cable_view::{self, UNPLUGGED};
use crate::drive_icons::{Drive, Kind};
use crate::finder_view::{many, number, size};
use crate::i18n::Texts;
use crate::model::home;
use crate::set::{self, Media};

/// Where alpd's import or export is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    None,
    /// Import: the disk is being read; photos and videos so far.
    Looking(u64),
    /// Import: there is a list to choose from.
    Found,
    Running,
    Ended,
}

/// How it ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct End {
    /// Everything that was asked for was copied.
    pub good: bool,
    /// alpd's key and words, when it stopped early.
    pub why: Option<(String, String)>,
}

/// One copy, or a few that ran one after the other.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Copy {
    pub import: bool,
    /// Into, or out of, the Secret folder.
    pub secret: bool,
    /// The disks, by their number for alpd, and the name of the last one.
    pub media: Vec<String>,
    pub disk: String,
    /// Files that are copied and checked, and all of them.
    pub files: u64,
    pub all: u64,
    pub bytes: u64,
    pub all_bytes: u64,
    pub seconds_left: Option<u64>,
    /// The file that is copied now: its name, and its key for its picture.
    pub now: Option<(String, Value)>,
    /// There already, not readable, too large for the disk.
    pub same: u64,
    pub failed: u64,
    pub large: u64,
    /// Import: the folder in Files the first ones went into.
    pub folder: Vec<String>,
    pub end: Option<End>,
    /// A disk of it is still connected.
    pub can_eject: bool,
    /// Import: from a phone by cable.
    pub phone: bool,
}

/// The look at a disk (`state.import`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Look {
    pub number: u64,
    pub media: String,
    pub secret: bool,
    /// Photos, videos and what belongs to them that can be imported.
    pub files: u64,
    /// Imported from it before; neither photo nor video.
    pub known: u64,
    pub left: u64,
}

fn n(v: &Value) -> u64 {
    v.as_u64().unwrap_or(0)
}

pub fn phase(v: &Value) -> Phase {
    match v["phase"].as_str() {
        Some("looking") => {
            let f = &v["found"];
            Phase::Looking(n(&f["photos"]) + n(&f["videos"]))
        }
        Some("found") => Phase::Found,
        Some("running") => Phase::Running,
        Some("done" | "stopped") => Phase::Ended,
        _ => Phase::None,
    }
}

pub fn look(v: &Value) -> Look {
    let f = &v["found"];
    Look {
        number: n(&v["look"]),
        media: v["media"].as_str().unwrap_or_default().into(),
        secret: v["secret"] == true,
        files: n(&f["photos"]) + n(&f["videos"]) + n(&f["beside"]),
        known: n(&f["known"]),
        left: n(&f["left"]),
    }
}

/// The name of a disk, also when it has none.
pub fn name_of(t: &Texts, label: Option<&str>) -> String {
    label
        .filter(|l| !l.is_empty())
        .map_or_else(|| t.t("import3.disk"), str::to_string)
}

/// The picture of a disk that was plugged in.
pub fn drive(m: &Media) -> Drive {
    Drive::new(
        match m.kind.as_deref() {
            Some("card") => Kind::Card,
            Some("stick") => Kind::Stick,
            Some("ssd") => Kind::Ssd,
            _ => Kind::Hdd,
        },
        true,
    )
}

/// `Memory card · 64 GB`.
pub fn about(t: &Texts, m: &Media) -> String {
    if is_phone(m) {
        return t.t("import3.kind.phone");
    }
    let kind = t.t(match drive(m).kind {
        Kind::Card => "import3.kind.card",
        Kind::Stick => "import3.kind.stick",
        Kind::Ssd => "import3.kind.ssd",
        Kind::Hdd => "import3.kind.hdd",
    });
    match m.size_bytes.filter(|b| *b > 0) {
        Some(b) => format!("{kind} · {}", home::size(b)),
        None => kind,
    }
}

/// `612 GB free of 1 TB`, once that is known.
pub fn room(t: &Texts, m: &Media, free: Option<u64>) -> String {
    match (free, m.size_bytes) {
        (Some(f), Some(all)) => t.fill(
            "export3.free",
            &[("free", &size(f)), ("size", &home::size(all))],
        ),
        _ => about(t, m),
    }
}

/// Is it a phone by cable, among the disks?
pub fn is_phone(m: &Media) -> bool {
    m.kind.as_deref() == Some(cable_view::KIND)
}

/// The disks Import can read.
pub fn to_read(state: &Value) -> Vec<Media> {
    (set::media(state).into_iter())
        .filter(|m| m.refused.is_none())
        .collect()
}

/// The disks Export can write to.
pub fn to_write(state: &Value) -> Vec<Media> {
    (to_read(state).into_iter())
        .filter(|m| matches!(m.fs_type.as_deref(), Some("vfat" | "exfat" | "ntfs")))
        .collect()
}

impl Copy {
    /// The copy `state.import` (`import`) or `state.export` tells of;
    /// `None`: none runs and none ended.
    pub fn read(t: &Texts, state: &Value, import: bool) -> Option<Copy> {
        let v = &state[if import { "import" } else { "export" }];
        let p = phase(v);
        if !matches!(p, Phase::Running | Phase::Ended) {
            return None;
        }
        let media = v["media"].as_str().unwrap_or_default().to_string();
        let can_eject = set::media(state).iter().any(|m| m.id == media);
        let why = (v["phase"] == "stopped").then(|| {
            let e = &v["error"];
            (
                e["key"].as_str().unwrap_or_default().to_string(),
                e["message"].as_str().unwrap_or_default().to_string(),
            )
        });
        let (failed, large) = (n(&v["failed"]), n(&v["large"]));
        Some(Copy {
            import,
            secret: v["secret"] == true,
            media: vec![media],
            disk: name_of(t, v["label"].as_str()),
            files: n(&v["files"]),
            all: n(&v["all_files"]),
            bytes: n(&v["bytes"]),
            all_bytes: n(&v["all_bytes"]),
            seconds_left: v["seconds_left"].as_u64(),
            now: (v["now"]["name"].as_str())
                .map(|name| (name.to_string(), v["now"]["key"].clone())),
            same: n(&v["same"]),
            failed,
            large,
            folder: (v["into"]["first"].as_array().into_iter().flatten())
                .filter_map(|w| w.as_str().map(str::to_string))
                .collect(),
            end: (p == Phase::Ended).then(|| End {
                good: why.is_none() && failed + large == 0,
                why,
            }),
            can_eject,
            phone: v["phone"] == true,
        })
    }

    /// Together with one that ended before it (Import, disk after disk).
    pub fn after(mut self, old: &Copy) -> Copy {
        for m in &old.media {
            if !self.media.contains(m) {
                self.media.insert(0, m.clone());
            }
        }
        self.files += old.files;
        self.all += old.all;
        self.bytes += old.bytes;
        self.all_bytes += old.all_bytes;
        self.same += old.same;
        self.failed += old.failed;
        self.large += old.large;
        if self.folder.is_empty() {
            self.folder.clone_from(&old.folder);
        }
        self.can_eject |= old.can_eject;
        self.phone |= old.phone;
        if let (Some(e), Some(o)) = (&mut self.end, &old.end) {
            e.good &= o.good;
        }
        self
    }

    /// Copied now, without what was there and what could not be.
    fn copied(&self) -> u64 {
        self.files
            .saturating_sub(self.same + self.failed + self.large)
    }

    /// "Importing", "Exporting".
    pub fn title(&self) -> &'static str {
        if self.import {
            "import3.running"
        } else {
            "export3.running"
        }
    }

    /// How each copy is checked.
    pub fn help(&self) -> &'static str {
        if self.import {
            "import3.checked.how"
        } else {
            "export3.checked.how"
        }
    }

    /// Under the title: the file that is copied now, or that the list is
    /// still read. Of the Secret folder only the disk.
    pub fn sub(&self, t: &Texts) -> String {
        match &self.now {
            _ if self.all == 0 => t.t("export3.reading"),
            Some((name, _)) => name.clone(),
            None => self.disk.clone(),
        }
    }

    /// How much is done, from 0 to 1.
    pub fn part(&self) -> f64 {
        if self.all_bytes > 0 {
            (self.bytes as f64 / self.all_bytes as f64).min(1.0)
        } else {
            (self.files as f64 / self.all.max(1) as f64).min(1.0)
        }
    }

    fn of(&self, t: &Texts) -> String {
        t.fill(
            "import3.n_of",
            &[("n", &number(self.files)), ("all", &number(self.all))],
        )
    }

    /// Files, bytes, speed and what is left, each with what it is.
    pub fn numbers(&self, t: &Texts, speed: &Speed) -> [(String, String); 4] {
        let none = || "–".to_string();
        [
            (self.of(t), t.t("import3.w.files")),
            (
                size(self.bytes),
                t.fill("import3.w.of", &[("all", &size(self.all_bytes))]),
            ),
            (
                speed
                    .now()
                    .map_or_else(none, |b| t.fill("import3.speed", &[("size", &size(b))])),
                t.t("import3.w.speed"),
            ),
            (
                self.seconds_left.map_or_else(none, |s| short_time(t, s)),
                t.t("import3.w.left"),
            ),
        ]
    }

    pub fn checked(&self, t: &Texts) -> String {
        t.fill("import3.checked", &[("of", &self.of(t))])
    }

    /// A phone was pulled out in the middle: it can go on.
    pub fn phone_gone(&self) -> bool {
        let why = self.end.as_ref().and_then(|e| e.why.as_ref());
        self.phone && why.is_some_and(|(k, _)| k == UNPLUGGED)
    }

    /// How it ended, in the largest words.
    pub fn ended(&self, t: &Texts) -> String {
        if self.phone_gone() {
            return t.t("import3.phone.gone");
        }
        let why = self.end.as_ref().and_then(|e| e.why.as_ref());
        let (copied, by_hand) = (self.copied(), self.by_hand());
        match why {
            Some(_) if by_hand && self.import => many(t, "import3.stopped.n", copied),
            Some(_) if by_hand => many(t, "export3.stopped.n", copied),
            Some((key, words)) => t.err(key, words),
            None if copied == 0 && self.failed + self.large == 0 => t.t(if self.import {
                "import3.done.none"
            } else {
                "export3.done.none"
            }),
            None => many(
                t,
                if self.import {
                    "import3.done"
                } else {
                    "export3.done"
                },
                copied,
            ),
        }
    }

    /// The person stopped it.
    fn by_hand(&self) -> bool {
        let why = self.end.as_ref().and_then(|e| e.why.as_ref());
        why.is_some_and(|(k, _)| k == "import.stopped" || k == "export.stopped")
    }

    /// What there is to say besides; `false`: it is a warning.
    pub fn notes(&self, t: &Texts) -> Vec<(bool, String)> {
        if self.phone_gone() {
            let n = [("n", number(self.files)), ("all", number(self.all))];
            let n = [(n[0].0, n[0].1.as_str()), (n[1].0, n[1].1.as_str())];
            let safe = (self.all > 0).then(|| (true, t.fill("import3.phone.safe", &n)));
            let again = (true, t.t("import3.phone.again"));
            return safe.into_iter().chain([again]).collect();
        }
        let mut v = Vec::new();
        let copied = self.copied();
        let early = self.end.as_ref().is_some_and(|e| e.why.is_some());
        if copied > 0 && !early {
            v.push((true, t.t("import3.identical")));
        }
        if early && !self.by_hand() && copied > 0 {
            v.push((
                true,
                many(
                    t,
                    if self.import {
                        "import3.safe"
                    } else {
                        "export3.safe"
                    },
                    copied,
                ),
            ));
        }
        if self.same > 0 {
            let key = match (self.import, self.secret) {
                (true, true) => "secret.same",
                (true, false) => "import3.same",
                (false, _) => "export3.same",
            };
            v.push((true, many(t, key, self.same)));
        }
        if !self.import && copied + self.same > 0 {
            v.push((true, t.fill("export3.saved", &[("name", &self.disk)])));
        }
        if self.phone && !early {
            v.push((true, t.t("import3.phone.free")));
        }
        if self.failed > 0 {
            let key = if self.import {
                "import3.failed"
            } else {
                "export3.failed"
            };
            v.push((false, many(t, key, self.failed)));
        }
        if self.large > 0 {
            v.push((false, many(t, "export3.large", self.large)));
        }
        v
    }

    /// The button that leads on.
    pub fn next(&self) -> Option<&'static str> {
        match (self.import, self.copied() + self.same) {
            (false, _) => Some("files3.done"),
            (true, 0) => None,
            (true, _) => Some("import3.show"),
        }
    }

    /// "Eject Holiday disk", "Eject all".
    pub fn eject(&self, t: &Texts) -> String {
        if self.media.len() > 1 {
            t.t("import3.eject.all")
        } else {
            t.fill("import3.eject", &[("name", &self.disk)])
        }
    }
}

/// "12 s", "5 min", "2 h".
fn short_time(t: &Texts, s: u64) -> String {
    let (key, n) = match s {
        0..60 => ("import3.seconds", s.max(1)),
        60..5400 => ("import3.minutes", (s + 30) / 60),
        _ => ("import3.hours", (s + 1800) / 3600),
    };
    t.fill(key, &[("n", &number(n))])
}

/// The speed of a copy from what alpd said so far.
#[derive(Debug, Default)]
pub struct Speed {
    last: Option<(u64, Instant)>,
    /// Bytes in a second, the oldest first.
    seen: VecDeque<f64>,
}

impl Speed {
    /// Readings in the line under the numbers.
    const KEPT: usize = 44;

    pub fn note(&mut self, bytes: u64, at: Instant) {
        if let Some((b, t)) = self.last {
            let s = at.saturating_duration_since(t).as_secs_f64();
            if s < 0.2 {
                return;
            }
            // Less than before is another copy.
            if let Some(more) = bytes.checked_sub(b) {
                self.seen.push_back(more as f64 / s);
                if self.seen.len() > Self::KEPT {
                    self.seen.pop_front();
                }
            }
        }
        self.last = Some((bytes, at));
    }

    /// Of the last few readings: one file more or less must not jump.
    pub fn now(&self) -> Option<u64> {
        let last: Vec<f64> = self.seen.iter().rev().take(4).copied().collect();
        (!last.is_empty()).then(|| (last.iter().sum::<f64>() / last.len() as f64) as u64)
    }

    /// The readings as a line in a box of `w` by `h`.
    pub fn line(&self, w: f64, h: f64) -> Vec<(f64, f64)> {
        let most = self.seen.iter().copied().fold(1.0, f64::max);
        let step = w / (Self::KEPT - 1) as f64;
        (self.seen.iter().enumerate())
            .map(|(n, v)| (n as f64 * step, h - 2.0 - v / most * (h - 6.0)))
            .collect()
    }
}

/// "About 5 minutes left", from alpd's seconds; nothing in the first
/// moments, when the number would jump.
pub fn left(t: &Texts, seconds: Option<u64>) -> Option<String> {
    let s = seconds?;
    Some(match s {
        0..90 => t.t("import3.left.minute"),
        90..5400 => t.fill(
            "import3.left.minutes",
            &[("n", &s.div_ceil(60).to_string())],
        ),
        _ => t.fill(
            "import3.left.hours",
            &[("n", &s.div_ceil(3600).to_string())],
        ),
    })
}

/// Every text key of this part (checked against en.json).
pub const KEYS: &[&str] = &[
    "export3.checked.how",
    "export3.done",
    "export3.done.none",
    "export3.done.one",
    "export3.failed",
    "export3.failed.one",
    "export3.free",
    "export3.large",
    "export3.large.one",
    "export3.reading",
    "export3.running",
    "export3.safe",
    "export3.safe.one",
    "export3.same",
    "export3.same.one",
    "export3.saved",
    "export3.stopped.n",
    "export3.stopped.n.one",
    "files3.done",
    "import3.checked",
    "import3.checked.how",
    "import3.disk",
    "import3.done",
    "import3.done.none",
    "import3.done.one",
    "import3.eject",
    "import3.eject.all",
    "import3.failed",
    "import3.failed.one",
    "import3.hours",
    "import3.identical",
    "import3.kind.card",
    "import3.kind.hdd",
    "import3.kind.phone",
    "import3.kind.ssd",
    "import3.kind.stick",
    "import3.left.hours",
    "import3.left.minute",
    "import3.left.minutes",
    "import3.minutes",
    "import3.n_of",
    "import3.phone.again",
    "import3.phone.free",
    "import3.phone.gone",
    "import3.phone.safe",
    "import3.running",
    "import3.safe",
    "import3.safe.one",
    "import3.same",
    "import3.same.one",
    "import3.seconds",
    "import3.show",
    "import3.speed",
    "import3.stopped.n",
    "import3.stopped.n.one",
    "import3.w.files",
    "import3.w.left",
    "import3.w.of",
    "import3.w.speed",
];

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::json;

    use super::*;

    fn t() -> Texts {
        Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap()
    }

    fn import(v: Value) -> Value {
        json!({"media": [{"id": "m1", "label": "CARD"}], "import": v})
    }

    #[test]
    fn every_text_exists() {
        let t = t();
        for k in KEYS {
            assert!(t.get(k).is_some(), "{k}");
        }
    }

    #[test]
    fn a_running_import_says_how_far_it_is() {
        let t = &t();
        let s = import(
            json!({"phase": "running", "media": "m1", "label": "CARD", "files": 12,
            "all_files": 48, "bytes": 250_000_000, "all_bytes": 1_000_000_000, "seconds_left": 75}),
        );
        let c = Copy::read(t, &s, true).unwrap();
        assert_eq!(c.end, None);
        assert_eq!(c.part(), 0.25);
        let mut speed = Speed::default();
        let at = Instant::now();
        speed.note(0, at);
        speed.note(100_000_000, at + Duration::from_secs(1));
        let words = c.numbers(t, &speed).map(|(a, b)| format!("{a} {b}"));
        assert_eq!(
            words,
            [
                "12 of 48 files",
                "250 MB of 1.0 GB",
                "100 MB/s speed",
                "1 min left"
            ]
        );
        assert_eq!(c.checked(t), "12 of 48 checked");
        assert_eq!(c.sub(t), "CARD");
        let mut s = s;
        s["import"]["now"] = json!({"name": "a.jpg", "key": {"path": ["DCIM", "a.jpg"]}});
        assert_eq!(Copy::read(t, &s, true).unwrap().sub(t), "a.jpg");
        assert_eq!(phase(&s["export"]), Phase::None);
        assert_eq!(Copy::read(t, &s, false), None);
    }

    #[test]
    fn the_end_says_what_was_copied_and_what_was_not() {
        let t = &t();
        let s = import(
            json!({"phase": "done", "media": "m1", "label": "CARD", "files": 10,
            "all_files": 10, "same": 2, "failed": 1, "into": {"first": ["Camera", "2026"]}}),
        );
        let c = Copy::read(t, &s, true).unwrap();
        assert_eq!(c.ended(t), "7 files imported");
        assert!(c.can_eject && !c.end.as_ref().unwrap().good);
        let n = c.notes(t);
        assert_eq!(n[0].1, "Every copy was checked: identical to the original.");
        assert_eq!(n[1].1, "2 files were in your archive already.");
        assert!(!n[2].0);
        assert_eq!(c.next(), Some("import3.show"));
        assert_eq!(c.eject(t), "Eject CARD");
    }

    #[test]
    fn stopped_by_hand_or_by_a_fault() {
        let t = &t();
        let end = |key: &str| {
            let s = json!({"export": {"phase": "stopped", "media": "x", "label": "", "files": 3,
                "all_files": 9, "error": {"key": key, "message": "The disk was unplugged."}}});
            Copy::read(t, &s, false).unwrap()
        };
        let c = end("export.stopped");
        assert_eq!(c.ended(t), "Stopped. 3 files are safe on the disk.");
        assert!(!c.can_eject);
        let c = end("export.nowhere");
        assert_eq!(c.ended(t), "The disk was unplugged.");
        assert_eq!(c.notes(t)[0].1, "3 files are safe on the disk.");
        assert_eq!(c.disk, "Disk without a name");
    }

    #[test]
    fn a_phone_says_when_it_can_go_and_goes_on_when_it_went_too_soon() {
        let t = &t();
        let end = |phase: &str, key: &str| {
            let s = json!({"import": {"phase": phase, "phone": true, "media": "p", "label": "Pixel 8",
                "files": 120, "all_files": 1900, "error": {"key": key, "message": "x"}}});
            Copy::read(t, &s, true).unwrap()
        };
        let c = end("done", "");
        assert!(!c.phone_gone() && !c.can_eject);
        assert!(
            c.notes(t)
                .contains(&(true, "You can unplug the phone.".into()))
        );
        let c = end("stopped", "import.unplugged");
        assert_eq!(c.ended(t), "The phone was unplugged");
        let n: Vec<String> = c.notes(t).into_iter().map(|(_, w)| w).collect();
        assert_eq!(
            n,
            [
                "120 of 1,900 files are copied and safe.",
                "Connect it again to go on."
            ]
        );
        // Stopped by the person: nothing about the plug.
        assert!(!end("stopped", "import.stopped").phone_gone());
    }

    #[test]
    fn two_disks_are_one_import() {
        let t = &t();
        let one = |m: &str, files: u64, failed: u64| {
            let s = json!({"media": [], "import": {"phase": "done", "media": m, "label": m,
                "files": files, "all_files": files, "failed": failed}});
            Copy::read(t, &s, true).unwrap()
        };
        let c = one("b", 5, 0).after(&one("a", 3, 1));
        assert_eq!((c.files, c.failed, c.media.len()), (8, 1, 2));
        assert!(!c.end.unwrap().good);
    }

    #[test]
    fn the_speed_is_calm_and_forgets() {
        let mut s = Speed::default();
        assert_eq!(s.now(), None);
        let at = Instant::now();
        for n in 0..100u64 {
            s.note(n * 1000, at + Duration::from_secs(n));
        }
        assert_eq!(s.now(), Some(1000));
        assert_eq!(s.line(430.0, 46.0).len(), Speed::KEPT);
        // Another copy begins at nothing: no speed below it.
        s.note(0, at + Duration::from_secs(200));
        assert_eq!(s.now(), Some(1000));
    }

    #[test]
    fn a_disk_that_was_refused_is_no_choice() {
        let s = json!({"media": [
            {"id": "a", "fs_type": "exfat"},
            {"id": "b", "fs_type": "ext4"},
            {"id": "c", "fs_type": "exfat", "refused": "no"},
        ]});
        assert_eq!((to_read(&s).len(), to_write(&s).len()), (2, 1));
        let m = &set::media(&json!({"media": [{"id": "a", "kind": "card",
            "size_bytes": 64_000_000_000u64}]}))[0];
        assert_eq!(room(&t(), m, None), "Memory card · 64 GB");
        assert_eq!(room(&t(), m, Some(900_000_000)), "900 MB free of 64 GB");
    }
}
