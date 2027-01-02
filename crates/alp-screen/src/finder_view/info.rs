// SPDX-License-Identifier: AGPL-3.0-or-later
//! The information beside the files (demo 0.70): about one file, or how much
//! an open folder or a choice holds.

use super::{BIN_DAYS, File, Source, State, Total, day, deleted, number, size};
use crate::i18n::Texts;

/// A name and what stands beside it.
pub type Facts = Vec<(String, String)>;

fn shown(t: &Texts, v: Vec<(&str, String)>) -> Facts {
    (v.into_iter())
        .filter(|(_, w)| !w.is_empty())
        .map(|(k, w)| (t.t(k), w))
        .collect()
}

/// About one file.
pub fn of_file(t: &Texts, s: &State, f: &File) -> Facts {
    let in_bin = f.days_left.filter(|_| s.in_bin());
    shown(
        t,
        vec![
            ("files3.info.kind", t.t(f.kind_key())),
            ("files3.info.size", size(f.bytes)),
            (
                "files3.deleted",
                in_bin.map_or_else(String::new, |n| deleted(t, n).0),
            ),
            (
                "files3.days_left",
                in_bin.map_or_else(String::new, |n| n.min(BIN_DAYS).to_string()),
            ),
            ("files3.info.date", day(t, &f.day)),
            (
                "files3.info.device",
                if s.source == Source::Import {
                    String::new()
                } else {
                    f.device.clone()
                },
            ),
            (
                "files3.f.folder",
                if in_bin.is_some() {
                    String::new()
                } else {
                    f.folder.join(" › ")
                },
            ),
            ("files3.tags", f.tags.join(", ")),
            (
                "files3.archive",
                if f.archived {
                    t.t("files3.archive.yes")
                } else {
                    String::new()
                },
            ),
        ],
    )
}

/// How much that is, and of what.
pub fn of_total(t: &Texts, x: &Total) -> Facts {
    let n = |n: u64| if n > 0 { number(n) } else { String::new() };
    shown(
        t,
        vec![
            ("files3.title", n(x.files)),
            ("files3.photos", n(x.kinds[0])),
            ("files3.videos", n(x.kinds[1])),
            ("files3.documents", n(x.kinds[2])),
            (
                "files3.info.size",
                if x.bytes > 0 {
                    size(x.bytes)
                } else {
                    String::new()
                },
            ),
        ],
    )
}

/// Every text key of this part (checked against en.json).
pub const KEYS: &[&str] = &[
    "files3.archive",
    "files3.archive.yes",
    "files3.days_left",
    "files3.deleted",
    "files3.documents",
    "files3.f.folder",
    "files3.info.date",
    "files3.info.device",
    "files3.info.kind",
    "files3.info.size",
    "files3.photos",
    "files3.tags",
    "files3.title",
    "files3.videos",
];

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn t() -> Texts {
        Texts::from_json(include_str!("../../../../ui/live/i18n/en.json")).unwrap()
    }

    fn file(more: serde_json::Value) -> File {
        let mut v = json!({"id": "1", "name": "a.jpg", "kind": "photo", "size_bytes": 2_000_000,
            "day": "2026-12-10", "device": "Camera", "folder": ["Camera", "2026"]});
        for (k, x) in more.as_object().unwrap() {
            v[k] = x.clone();
        }
        File::read(&v).unwrap()
    }

    fn of(f: &Facts, k: &str) -> Option<String> {
        f.iter().find(|x| x.0 == k).map(|x| x.1.clone())
    }

    #[test]
    fn a_file_says_only_what_is_known() {
        let t = &t();
        let s = State::new(Source::Files);
        let f = of_file(t, &s, &file(json!({"archived": true, "tags": ["x", "y"]})));
        assert_eq!(of(&f, "Folder").as_deref(), Some("Camera › 2026"));
        assert_eq!(of(&f, "Tags").as_deref(), Some("x, y"));
        assert_eq!(
            of(&f, "Archive").as_deref(),
            Some("Yes, not in the Gallery")
        );
        assert_eq!(of(&f, "Deleted"), None);
        let f = of_file(t, &s, &file(json!({"day": ""})));
        assert_eq!(of(&f, "Date").as_deref(), Some("No date"));
        assert_eq!(of(&f, "Tags"), None);
    }

    #[test]
    fn a_deleted_file_says_when_it_goes() {
        let t = &t();
        let mut s = State::new(Source::Files);
        s.place = super::super::BIN.into();
        let f = of_file(t, &s, &file(json!({"days_left": 117})));
        assert_eq!(of(&f, "Deleted").as_deref(), Some("3 days ago"));
        assert_eq!(of(&f, "Days left").as_deref(), Some("117"));
        assert_eq!(of(&f, "Folder"), None);
    }

    #[test]
    fn a_total_leaves_out_what_is_not_there() {
        let t = &t();
        let x = Total {
            files: 1200,
            bytes: 3_000_000,
            kinds: [1200, 0, 0, 0],
        };
        let f = of_total(t, &x);
        assert_eq!(of(&f, "Files").as_deref(), Some("1,200"));
        assert_eq!(of(&f, "Videos"), None);
        assert_eq!(of_total(t, &Total::default()), vec![]);
    }
}
