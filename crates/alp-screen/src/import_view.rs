// SPDX-License-Identifier: AGPL-3.0-or-later
//! The Import page (demo 0.28 `import`): what is plugged in, the folders of
//! the card with their ticks, how far the copy is and where the files went.
//!
//! Pure model, no GTK: it reads alpd's `state.media` and `state.import`
//! and what the person ticked. Names come from a disk anyone could have
//! written, so the screen shows them as plain text only.

use std::collections::BTreeSet;

use serde_json::Value;

use crate::i18n::Texts;
use crate::set::{self, Media};

/// A folder of the card that can be left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    /// Its number for alpd.
    pub n: usize,
    /// `DCIM / 100CANON`.
    pub name: String,
    /// `120 photos, 44 videos`.
    pub what: String,
    pub files: u64,
    pub bytes: u64,
}

/// Where the import is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stage {
    /// Nothing is plugged in.
    Nothing,
    /// A disk has to be chosen (more than one, or not looked at yet).
    Choose,
    Looking {
        files: u64,
    },
    /// The folders to tick; `known` files were imported from it before.
    Found {
        folders: Vec<Folder>,
        known: u64,
        /// Files on it that are no photos or videos.
        left: u64,
    },
    Copying {
        files: u64,
        all: u64,
        seconds_left: Option<u64>,
    },
    Done {
        files: u64,
        same: u64,
        failed: u64,
        /// The folder on the Files page, when all went into one.
        folder: Option<Vec<String>>,
        folders: u64,
        left: u64,
    },
    /// Ended early; alpd's words say why. `files` are in the archive.
    Stopped {
        key: String,
        why: String,
        files: u64,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImportView {
    /// Which look at the disk this shows; said back with every choice.
    pub look: Option<u64>,
    pub stage: Stage,
    /// The disks that can be read, the one in use first.
    pub disks: Vec<Media>,
    /// The disk the import works with.
    pub using: Option<String>,
    /// What is on it: `324 files · 5.1 GB`.
    pub sum: Option<(u64, u64)>,
    /// It goes into the Secret folder.
    pub secret: bool,
    /// The Secret folder is open, so it can be chosen.
    pub secret_open: bool,
}

/// What the person did on the page.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ticks {
    /// Every folder is ticked until the person takes one off.
    pub off: BTreeSet<usize>,
    pub search: String,
}

impl Ticks {
    pub fn on(&self, f: &Folder) -> bool {
        !self.off.contains(&f.n)
    }

    pub fn all(&mut self) {
        self.off.clear();
    }

    pub fn none(&mut self, folders: &[Folder]) {
        self.off = folders.iter().map(|f| f.n).collect();
    }

    /// The folders the search words leave to see.
    pub fn seen<'a>(&self, folders: &'a [Folder]) -> Vec<&'a Folder> {
        let q = self.search.trim().to_lowercase();
        folders
            .iter()
            .filter(|f| q.is_empty() || f.name.to_lowercase().contains(&q))
            .collect()
    }

    /// The numbers for alpd, and how many files that is.
    pub fn picked(&self, folders: &[Folder]) -> (Vec<usize>, u64) {
        let on: Vec<&Folder> = folders.iter().filter(|f| self.on(f)).collect();
        (
            on.iter().map(|f| f.n).collect(),
            on.iter().map(|f| f.files).sum(),
        )
    }
}

/// "1 file" or "{n} files": the key with `.one` for exactly one.
pub fn count(t: &Texts, key: &str, n: u64) -> String {
    if n == 1 {
        t.t(&format!("{key}.one"))
    } else {
        t.fill(key, &[("n", &n.to_string())])
    }
}

/// "2.4 GB": a card's folders are small enough for the tenth to matter.
pub fn size(b: u64) -> String {
    if (1_000_000_000..1_000_000_000_000).contains(&b) {
        let gb = format!("{:.1}", b as f64 / 1e9);
        format!("{} GB", gb.strip_suffix(".0").unwrap_or(&gb))
    } else {
        set::file_size(b)
    }
}

fn what(t: &Texts, photos: u64, videos: u64) -> String {
    let mut v = Vec::new();
    if photos > 0 {
        v.push(count(t, "import3.photos", photos));
    }
    if videos > 0 {
        v.push(count(t, "import3.videos", videos));
    }
    if v.is_empty() {
        v.push(t.t("import3.settings"));
    }
    v.join(", ")
}

fn words(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

pub fn import_view(state: &Value, t: &Texts) -> ImportView {
    let i = &state["import"];
    let n = |v: &Value| v.as_u64().unwrap_or(0);
    let using = i["media"].as_str().map(str::to_string);
    let mut disks: Vec<Media> = set::media(state)
        .into_iter()
        .filter(|m| m.refused.is_none())
        .collect();
    disks.sort_by_key(|m| Some(&m.id) != using.as_ref());
    let here = disks.iter().any(|m| Some(&m.id) == using.as_ref());
    let mut sum = None;
    let stage = match i["phase"].as_str().unwrap_or("none") {
        "looking" => Stage::Looking {
            files: n(&i["found"]["photos"]) + n(&i["found"]["videos"]) + n(&i["found"]["beside"]),
        },
        "running" => Stage::Copying {
            files: n(&i["files"]),
            all: n(&i["all_files"]),
            seconds_left: i["seconds_left"].as_u64(),
        },
        "found" if here => {
            let folders: Vec<Folder> = i["folders"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
                .map(|(k, f)| {
                    let (p, v, b) = (n(&f["photos"]), n(&f["videos"]), n(&f["beside"]));
                    let name = words(&f["name"]).join(" / ");
                    Folder {
                        n: k,
                        name: if f["others"] == true {
                            t.t("import3.others")
                        } else if name.is_empty() {
                            t.t("import3.root")
                        } else {
                            name
                        },
                        what: what(t, p, v),
                        files: p + v + b,
                        bytes: n(&f["bytes"]),
                    }
                })
                .collect();
            sum = Some((
                folders.iter().map(|f| f.files).sum(),
                folders.iter().map(|f| f.bytes).sum(),
            ));
            Stage::Found {
                folders,
                known: n(&i["found"]["known"]),
                left: n(&i["found"]["left"]),
            }
        }
        "done" => {
            let first = words(&i["into"]["first"]);
            let folders = n(&i["into"]["count"]);
            Stage::Done {
                files: n(&i["files"]).saturating_sub(n(&i["same"]) + n(&i["failed"])),
                same: n(&i["same"]),
                failed: n(&i["failed"]),
                folder: (folders == 1 && !first.is_empty()).then_some(first),
                folders,
                left: n(&i["found"]["left"]),
            }
        }
        "stopped" => Stage::Stopped {
            key: i["error"]["key"].as_str().unwrap_or_default().into(),
            why: i["error"]["message"].as_str().unwrap_or_default().into(),
            files: n(&i["files"]).saturating_sub(n(&i["same"]) + n(&i["failed"])),
        },
        _ if disks.is_empty() => Stage::Nothing,
        _ => Stage::Choose,
    };
    ImportView {
        look: i["look"].as_u64(),
        stage,
        disks,
        using,
        sum,
        secret: i["secret"] == true,
        secret_open: state["secret"]["phase"] == "open",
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

/// Every text key of the page (checked against en.json).
pub const KEYS: &[&str] = &[
    "import3.title",
    "import3.sub",
    "import3.nothing",
    "import3.nothing.sub",
    "import3.disk",
    "import3.choose",
    "import3.files",
    "import3.files.one",
    "import3.photos",
    "import3.photos.one",
    "import3.videos",
    "import3.videos.one",
    "import3.settings",
    "import3.root",
    "import3.others",
    "import3.copied",
    "import3.copied.sub",
    "import3.search",
    "import3.all",
    "import3.none",
    "import3.nomatch",
    "import3.known",
    "import3.known.one",
    "import3.left_out",
    "import3.left_out.one",
    "import3.nonew",
    "import3.sorts",
    "import3.sorts.sub",
    "import3.looking",
    "import3.copying",
    "import3.of",
    "import3.left.minute",
    "import3.left.minutes",
    "import3.left.hours",
    "import3.leave",
    "import3.stop",
    "import3.stopping",
    "import3.done",
    "import3.done.one",
    "import3.done.none",
    "import3.into",
    "import3.into.many",
    "import3.same",
    "import3.same.one",
    "import3.failed",
    "import3.failed.one",
    "import3.open",
    "import3.stopped",
    "import3.again",
    "import3.back",
    "import3.go",
    "import3.go.one",
    "import3.more",
    "import3.ready",
];

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn texts() -> Texts {
        Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap()
    }

    fn card(phase: &str) -> Value {
        json!({
            "media": [
                {"id": "b", "label": "WD", "fs_type": "exfat", "size_bytes": 1},
                {"id": "x", "refused": "This is your backup disk."},
                {"id": "a", "label": "EOS", "fs_type": "vfat", "size_bytes": 2}],
            "import": {"phase": phase, "media": "a", "label": "EOS",
                "found": {"photos": 268, "videos": 44, "beside": 0, "known": 3},
                "folders": [
                    {"name": ["DCIM", "100CANON"], "photos": 148, "videos": 0, "beside": 2, "bytes": 24},
                    {"name": [], "photos": 1, "videos": 1, "bytes": 5},
                    {"name": [], "others": true, "photos": 0, "videos": 0, "beside": 1, "bytes": 1}],
                "files": 10, "all_files": 20, "same": 1, "failed": 2, "seconds_left": 100,
                "into": {"first": ["Imported", "Canon EOS", "2026", "12"], "count": 1},
                "error": {"key": "import.unplugged", "message": "The disk was unplugged."}}})
    }

    #[test]
    fn the_folders_of_a_card_with_their_ticks() {
        let t = texts();
        let v = import_view(&card("found"), &t);
        assert_eq!(v.disks.len(), 2, "a refused disk is not offered");
        assert_eq!(v.disks[0].id, "a", "the one in use first");
        assert_eq!(v.sum, Some((153, 30)));
        let Stage::Found { folders, known, .. } = v.stage else {
            panic!()
        };
        assert_eq!(known, 3);
        let seen: Vec<_> = folders
            .iter()
            .map(|f| (f.name.as_str(), f.what.as_str(), f.files))
            .collect();
        assert_eq!(
            seen,
            [
                ("DCIM / 100CANON", "148 photos", 150),
                ("Not in a folder", "1 photo, 1 video", 2),
                ("Other folders", "settings files", 1)
            ]
        );
        let mut ticks = Ticks::default();
        assert_eq!(ticks.picked(&folders), (vec![0, 1, 2], 153));
        ticks.off.insert(0);
        assert_eq!(ticks.picked(&folders), (vec![1, 2], 3));
        ticks.search = " canon ".into();
        assert_eq!(ticks.seen(&folders).len(), 1);
        ticks.none(&folders);
        assert_eq!(ticks.picked(&folders), (vec![], 0));
        ticks.all();
        assert_eq!(ticks.picked(&folders).1, 153);
    }

    #[test]
    fn each_stage() {
        let t = texts();
        let stage = |p: &str| import_view(&card(p), &t).stage;
        assert_eq!(stage("none"), Stage::Choose);
        assert_eq!(stage("looking"), Stage::Looking { files: 312 });
        assert_eq!(
            stage("running"),
            Stage::Copying {
                files: 10,
                all: 20,
                seconds_left: Some(100)
            }
        );
        assert_eq!(
            stage("done"),
            Stage::Done {
                files: 7,
                same: 1,
                failed: 2,
                folder: Some(
                    ["Imported", "Canon EOS", "2026", "12"]
                        .map(String::from)
                        .into()
                ),
                folders: 1,
                left: 0
            }
        );
        assert!(matches!(stage("stopped"), Stage::Stopped { files: 7, .. }));
        // The card was taken out before the copy began.
        let mut s = card("found");
        s["media"] = json!([]);
        assert_eq!(import_view(&s, &t).stage, Stage::Nothing);
        // Signed out: alpd gives no import and no disks.
        assert_eq!(
            import_view(&json!({"import": null}), &t).stage,
            Stage::Nothing
        );
    }

    #[test]
    fn time_left_and_texts() {
        assert_eq!(size(2_400_000_000), "2.4 GB");
        assert_eq!(size(5_000_000_000), "5 GB");
        assert_eq!(size(2_000_000_000_000), "2 TB");
        let t = texts();
        assert_eq!(left(&t, None), None);
        assert_eq!(left(&t, Some(10)).unwrap(), "Less than 2 minutes left");
        assert_eq!(left(&t, Some(601)).unwrap(), "About 11 minutes left");
        assert_eq!(left(&t, Some(7201)).unwrap(), "About 3 hours left");
        for k in KEYS {
            assert!(t.get(k).is_some(), "{k}");
        }
    }
}
