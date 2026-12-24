// SPDX-License-Identifier: AGPL-3.0-or-later
//! The Export page (demo 0.28 `export`): which files (a folder of the Files
//! page, a device, a kind, words), which disk, how far the copy is.
//!
//! Pure model, no GTK. alpd finds and copies (`files/export/…`).

use serde_json::{Value, json};

use crate::files_view::FileType;
use crate::i18n::Texts;
use crate::import_view::count;
use crate::set::{self, Media};

/// What the person chose.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Choice {
    /// A folder of the Files page; empty: all files.
    pub path: Vec<String>,
    pub device: Option<String>,
    pub kind: Option<FileType>,
    pub search: String,
    /// The disk to copy to.
    pub media: Option<String>,
}

impl Choice {
    pub fn ask(&self) -> Value {
        json!({
            "path": self.path, "device": self.device, "kind": self.kind.map(FileType::word),
            "search": self.search.trim(), "media": self.media,
        })
    }
}

/// Where the export is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stage {
    Choose,
    Copying {
        name: String,
        files: u64,
        all: u64,
        seconds_left: Option<u64>,
    },
    Done {
        files: u64,
        /// What there is to say besides, in words.
        notes: Vec<String>,
        /// Every file is on the disk.
        whole: bool,
    },
    Stopped {
        key: String,
        why: String,
        files: u64,
    },
}

pub fn stage(state: &Value, t: &Texts) -> Stage {
    let e = &state["export"];
    let n = |k: &str| e[k].as_u64().unwrap_or(0);
    let copied = n("files").saturating_sub(n("same") + n("failed") + n("large"));
    match e["phase"].as_str() {
        Some("running") => Stage::Copying {
            name: e["label"]
                .as_str()
                .filter(|l| !l.is_empty())
                .map_or_else(|| t.t("import3.disk"), str::to_string),
            files: n("files"),
            all: n("all_files"),
            seconds_left: e["seconds_left"].as_u64(),
        },
        Some("done") => Stage::Done {
            files: copied,
            notes: ["same", "failed", "large"]
                .iter()
                .filter(|k| n(k) > 0)
                .map(|k| count(t, &format!("export3.{k}"), n(k)))
                .collect(),
            whole: n("failed") + n("large") == 0,
        },
        Some("stopped") => Stage::Stopped {
            key: e["error"]["key"].as_str().unwrap_or_default().into(),
            why: e["error"]["message"].as_str().unwrap_or_default().into(),
            files: copied,
        },
        _ => Stage::Choose,
    }
}

/// The disks an export can write to.
pub fn disks(state: &Value) -> Vec<Media> {
    set::media(state)
        .into_iter()
        .filter(|m| {
            m.refused.is_none() && matches!(m.fs_type.as_deref(), Some("vfat" | "exfat" | "ntfs"))
        })
        .collect()
}

/// Every text key of the page (checked against en.json).
pub const KEYS: &[&str] = &[
    "export3.title",
    "export3.sub",
    "export3.from",
    "export3.from.all",
    "export3.device",
    "export3.device.any",
    "export3.kind",
    "export3.search",
    "export3.search.sub",
    "export3.finding",
    "export3.reading",
    "export3.reading.found",
    "export3.found",
    "export3.found.one",
    "export3.found.none",
    "export3.to",
    "export3.to.none",
    "export3.open",
    "export3.go",
    "export3.copying",
    "export3.leave",
    "export3.done",
    "export3.done.one",
    "export3.done.none",
    "export3.done.sub",
    "export3.same",
    "export3.same.one",
    "export3.failed",
    "export3.failed.one",
    "export3.large",
    "export3.large.one",
    "export3.stopped",
    "export3.again",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stages_and_texts() {
        let t = Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap();
        for k in KEYS {
            assert!(t.get(k).is_some(), "{k}");
        }
        assert_eq!(stage(&json!({}), &t), Stage::Choose);
        assert_eq!(
            stage(&json!({"export": {"phase": "none"}}), &t),
            Stage::Choose
        );
        let e = |phase: &str| {
            json!({"export": {"phase": phase, "label": "", "files": 10, "all_files": 12,
                "same": 2, "failed": 1, "large": 0,
                "error": {"key": "export.full", "message": "The disk needs 3 GB."}}})
        };
        assert_eq!(
            stage(&e("running"), &t),
            Stage::Copying {
                name: "Disk without a name".into(),
                files: 10,
                all: 12,
                seconds_left: None
            }
        );
        assert_eq!(
            stage(&e("done"), &t),
            Stage::Done {
                files: 7,
                notes: vec![
                    "2 files were on the disk already.".into(),
                    "1 file was not copied, because it could not be read or its copy was not right. Export again to try it once more.".into()
                ],
                whole: false
            }
        );
        assert!(matches!(
            stage(&e("stopped"), &t),
            Stage::Stopped { files: 7, .. }
        ));
    }

    #[test]
    fn only_disks_that_can_be_written() {
        let s = json!({"media": [
            {"id": "a", "fs_type": "exfat"}, {"id": "b", "fs_type": "hfsplus"},
            {"id": "c", "fs_type": "vfat", "refused": "no"}, {"id": "d", "fs_type": "ntfs"}]});
        let ids: Vec<_> = disks(&s).into_iter().map(|m| m.id).collect();
        assert_eq!(ids, ["a", "d"]);
        let c = Choice {
            kind: Some(FileType::Photo),
            search: " dog ".into(),
            media: Some("a".into()),
            ..Choice::default()
        };
        assert_eq!(
            c.ask(),
            json!({"path": [], "device": null, "kind": "photo", "search": "dog", "media": "a"})
        );
    }
}
