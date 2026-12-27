// SPDX-License-Identifier: AGPL-3.0-or-later
//! Choosing single files (demo 0.28 `picker24`): the Finder and Gallery of
//! Export, and "Open in Finder" of Import.
//!
//! Pure model, no GTK. The archive can hold a million files, so the screen
//! only knows the pages it was shown. A choice is a list of single files,
//! and *groups*: everything the filters find ("Select all shown"), without
//! what was taken out again. alpd knows which files those are.

use std::collections::{BTreeMap, HashSet};

use serde_json::{Value, json};

use crate::files_view::FileType;
use crate::i18n::Texts;
use crate::import_view::count;

/// Single files in one choice (alpd takes no more).
pub const MOST: usize = 3000;
/// Up to so many files "Select all shown" adds one by one, as the demo.
const ONE_BY_ONE: usize = 200;

/// Where the files are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Export, every kind of file.
    Finder,
    /// Export, photos and videos.
    Gallery,
    /// A card or disk plugged in.
    Import,
    /// One photo for the background of Home.
    Photo,
}

/// One file of a page.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub id: String,
    pub name: String,
    /// `Photos › Pixel 8 › 2026 › 12`.
    pub folder: String,
    pub kind: FileType,
    pub bytes: u64,
    pub day: String,
    /// The last group (its place) that finds it.
    pub group: Option<usize>,
    /// What alpd wants back for a small picture; null: there is none.
    pub small: Value,
    /// What alpd calls the file itself.
    pub key: Value,
}

/// Everything a filter finds.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub ask: Value,
    pub files: u64,
    /// The filter in words; empty: all files.
    pub words: String,
}

/// The filters above the grid.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filters {
    pub device: Option<String>,
    /// A folder of the archive (its names), or of a card (one number).
    pub folder: Option<Folder>,
    pub format: Option<String>,
    pub search: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    pub words: String,
    pub path: Vec<String>,
    /// Import: its place in `state.import.folders`.
    pub n: Option<usize>,
}

impl Filters {
    /// The question for alpd.
    pub fn ask(&self, mode: Mode) -> Value {
        let search = self.search.trim();
        match mode {
            Mode::Import => json!({
                "folder": self.folder.as_ref().and_then(|f| f.n),
                "format": self.format, "search": search,
            }),
            _ => json!({
                "path": self.folder.as_ref().map(|f| f.path.clone()).unwrap_or_default(),
                "device": self.device, "format": self.format, "search": search,
                "kind": (mode == Mode::Photo).then_some("photo"),
                "pictures": mode == Mode::Gallery, "flat": true, "sort": "date",
            }),
        }
    }

    /// The filters in words, for the list of what is chosen.
    pub fn words(&self) -> String {
        let search = self.search.trim();
        [
            self.device.clone(),
            self.folder.as_ref().map(|f| f.words.clone()),
            self.format.as_ref().map(|f| f.to_uppercase()),
            (!search.is_empty()).then(|| format!("\u{201c}{search}\u{201d}")),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
    }
}

/// The path of the question for a page.
pub fn list_path(mode: Mode) -> &'static str {
    match mode {
        Mode::Import => "live/media/import/list",
        _ => "live/files/list",
    }
}

/// The path of the question for how many files a choice is.
pub fn sum_path(mode: Mode) -> &'static str {
    match mode {
        Mode::Import => "live/media/import/sum",
        _ => "live/files/export/find",
    }
}

fn names(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str().map(str::to_string))
        .collect()
}

/// One page of alpd's answer.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Page {
    pub items: Vec<Item>,
    pub all: u64,
    pub more: bool,
    pub next: u64,
    pub formats: Vec<String>,
    pub devices: Vec<String>,
    pub dirs: Vec<Vec<String>>,
}

impl Page {
    pub fn read(v: &Value) -> Page {
        let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
        Page {
            items: v["files"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|f| Item {
                    id: text(&f["id"]),
                    name: text(&f["name"]),
                    folder: names(&f["folder"]).join(" › "),
                    kind: FileType::from_word(f["kind"].as_str().unwrap_or("")),
                    bytes: f["size_bytes"].as_u64().unwrap_or(0),
                    day: text(&f["day"]),
                    group: f["group"].as_u64().and_then(|n| usize::try_from(n).ok()),
                    small: if f["small"].is_object() {
                        f["small"].clone()
                    } else if f["path"].is_array() {
                        json!({"path": f["path"]})
                    } else {
                        f["key"].clone()
                    },
                    key: f["key"].clone(),
                })
                .filter(|i| !i.id.is_empty())
                .collect(),
            all: v["all"].as_u64().unwrap_or(0),
            more: v["more"] == true,
            next: v["next"].as_u64().unwrap_or(0),
            formats: names(&v["formats"]),
            devices: names(&v["devices"]),
            dirs: v["dirs"]
                .as_array()
                .into_iter()
                .flatten()
                .map(names)
                .collect(),
        }
    }
}

/// Too many single files; "Select all shown" has no such limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Full;

/// What is chosen so far.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Chosen {
    /// In the order they were chosen.
    pub files: Vec<Item>,
    pub groups: Vec<Group>,
    /// Taken out of the first so many groups.
    except: BTreeMap<String, usize>,
    ids: HashSet<String>,
}

impl Chosen {
    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.groups.is_empty()
    }

    pub fn has(&self, i: &Item) -> bool {
        self.ids.contains(&i.id) || self.grouped(i)
    }

    fn grouped(&self, i: &Item) -> bool {
        i.group
            .is_some_and(|g| g >= self.except.get(&i.id).copied().unwrap_or(0))
    }

    /// Room for one more beside `n` of its kind (single files, or files
    /// taken out of a group).
    fn room(n: usize) -> Result<(), Full> {
        (n < MOST).then_some(()).ok_or(Full)
    }

    pub fn put(&mut self, i: &Item) -> Result<(), Full> {
        if self.has(i) {
            return Ok(());
        }
        if i.group.is_some() {
            self.except.remove(&i.id);
        } else {
            Self::room(self.files.len())?;
            self.ids.insert(i.id.clone());
            self.files.push(i.clone());
        }
        Ok(())
    }

    pub fn take(&mut self, i: &Item) -> Result<(), Full> {
        if self.grouped(i) {
            Self::room(self.except.len())?;
            self.except.insert(i.id.clone(), self.groups.len());
        }
        self.remove(&i.id);
        Ok(())
    }

    /// The × beside a single file.
    pub fn remove(&mut self, id: &str) {
        if self.ids.remove(id) {
            self.files.retain(|f| f.id != id);
        }
    }

    /// Only this one (a background is one photo).
    pub fn only(&mut self, i: &Item) {
        *self = Chosen::default();
        // Never full: it is empty. And no group is left that holds it.
        let one = Item {
            group: None,
            ..i.clone()
        };
        let _ = self.put(&one);
    }

    pub fn toggle(&mut self, i: &Item) -> Result<(), Full> {
        if self.has(i) {
            self.take(i)
        } else {
            self.put(i)
        }
    }

    /// "Select all shown": the files `shown` are the first of `all` that
    /// `filters` find. A few are added one by one; many as one group.
    pub fn all(&mut self, shown: &mut [Item], all: u64, filters: &Filters, mode: Mode) {
        if all <= ONE_BY_ONE as u64
            && shown.len() as u64 == all
            && self.files.len() + shown.len() <= MOST
        {
            for i in shown.iter() {
                // Cannot be full: counted above.
                let _ = self.put(i);
            }
            return;
        }
        let ask = filters.ask(mode);
        let n = match self.groups.iter().position(|g| g.ask == ask) {
            Some(n) => n,
            None => {
                self.groups.push(Group {
                    ask,
                    files: all,
                    words: filters.words(),
                });
                self.groups.len() - 1
            }
        };
        self.groups[n].files = all;
        // All of them again, also those taken out before.
        for i in shown.iter_mut() {
            i.group = i.group.max(Some(n));
            self.remove(&i.id);
        }
        // As the newest group, also when it is that already: what was taken
        // out of it, seen or not, is only out of those before it.
        let g = self.groups.remove(n);
        self.groups.push(g);
        self.moved(n);
        let last = self.groups.len() - 1;
        for i in shown.iter_mut() {
            i.group = Some(last);
        }
    }

    /// The group at `n` is gone: what was taken out of those before it.
    fn moved(&mut self, n: usize) {
        for k in self.except.values_mut() {
            if *k > n {
                *k -= 1;
            }
        }
        self.except.retain(|_, k| *k > 0);
    }

    /// The × beside a group. The page has to be asked for again: only alpd
    /// knows which other group finds a file.
    pub fn remove_group(&mut self, n: usize) {
        if n < self.groups.len() {
            self.groups.remove(n);
            self.moved(n);
        }
    }

    pub fn clear(&mut self, shown: &mut [Item]) {
        *self = Chosen::default();
        for i in shown {
            i.group = None;
        }
    }

    /// The groups, for the question of a page.
    pub fn group_asks(&self) -> Value {
        self.groups.iter().map(|g| g.ask.clone()).collect()
    }

    /// The choice for alpd.
    pub fn picked(&self) -> Value {
        json!({
            "files": self.files.iter().map(|f| &f.id).collect::<Vec<_>>(),
            "groups": self.group_asks(),
            "except": self.except.iter().map(|(id, n)| json!([id, n])).collect::<Vec<_>>(),
        })
    }

    /// How many files and how much, when alpd need not be asked.
    pub fn sum(&self) -> Option<(u64, u64)> {
        self.groups.is_empty().then(|| {
            (
                self.files.len() as u64,
                self.files.iter().map(|f| f.bytes).sum(),
            )
        })
    }
}

/// "Import 3 files", "Export 1 file".
pub fn go_words(t: &Texts, mode: Mode, n: u64) -> String {
    let key = match mode {
        Mode::Photo => return t.t("picker.photo.use"),
        Mode::Import => "import3.go",
        _ => "picker.export",
    };
    count(t, key, n)
}

/// Rows of the picker's menu for a card: its folders as Import names them.
pub fn card_folders(folders: &[crate::import_view::Folder]) -> Vec<Folder> {
    folders
        .iter()
        .map(|f| Folder {
            words: f.name.clone(),
            path: Vec::new(),
            n: Some(f.n),
        })
        .collect()
}

/// The same for the archive.
pub fn archive_folders(dirs: &[Vec<String>], t: &Texts) -> Vec<Folder> {
    dirs.iter()
        .map(|d| {
            let mut words = d.clone();
            if let Some(w) = words.first_mut()
                && let Some(k) = crate::files_view::folder_key(&Default::default(), w)
            {
                *w = t.t(k);
            }
            Folder {
                words: words.join(" › "),
                path: d.clone(),
                n: None,
            }
        })
        .collect()
}

/// The folders and those they are in, so all photos or one phone's can be
/// chosen too.
pub fn with_parents(dirs: &[Vec<String>]) -> Vec<Vec<String>> {
    dirs.iter()
        .flat_map(|d| (1..=d.len()).map(|n| d[..n].to_vec()))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// Every text key of the picker (checked against en.json).
pub const KEYS: &[&str] = &[
    "picker.finder",
    "picker.photo",
    "picker.photo.use",
    "picker.gallery",
    "picker.archive",
    "picker.devices",
    "picker.device",
    "picker.folders",
    "picker.folder",
    "picker.search",
    "picker.all",
    "picker.selected",
    "picker.clear",
    "picker.hint",
    "picker.none",
    "picker.group",
    "picker.group.any",
    "picker.remove",
    "picker.full",
    "picker.deep",
    "picker.export",
    "picker.export.one",
    "picker.cancel",
    "picker.open",
];

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, group: Option<usize>) -> Item {
        Item {
            id: id.into(),
            name: format!("{id}.jpg"),
            folder: "Photos".into(),
            kind: FileType::Photo,
            bytes: 2,
            day: "2026-12-10".into(),
            group,
            small: Value::Null,
            key: Value::Null,
        }
    }

    #[test]
    fn texts_are_there() {
        let t = Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap();
        for k in KEYS {
            assert!(t.get(k).is_some(), "{k}");
        }
        assert_eq!(go_words(&t, Mode::Import, 1), "Import 1 file");
        assert_eq!(go_words(&t, Mode::Gallery, 3), "Export 3 files");
    }

    #[test]
    fn single_files_as_in_the_demo() {
        let mut c = Chosen::default();
        let mut shown = [item("a", None), item("b", None)];
        c.toggle(&shown[1]).unwrap();
        assert!(c.has(&shown[1]) && !c.has(&shown[0]));
        c.all(&mut shown, 2, &Filters::default(), Mode::Finder);
        // Added after what was there, each once.
        assert_eq!(c.picked()["files"], json!(["b", "a"]));
        assert_eq!(c.sum(), Some((2, 4)));
        c.toggle(&shown[1]).unwrap();
        assert_eq!(c.sum(), Some((1, 2)));
        c.clear(&mut shown);
        assert!(c.is_empty());
    }

    /// Files taken out of a group come back with "Select all shown", also the
    /// ones on pages that are not loaded (they were left out of the export
    /// without a word).
    #[test]
    fn select_all_again_brings_back_what_was_taken_out() {
        let mut c = Chosen::default();
        let mut shown = [item("a", None), item("b", None)];
        let f = Filters::default();
        c.all(&mut shown, 90_000, &f, Mode::Gallery);
        c.toggle(&shown[1]).unwrap();
        // The second time only the first file is on a loaded page.
        c.all(&mut shown[..1], 90_000, &f, Mode::Gallery);
        assert_eq!(c.picked()["except"], json!([]));
        c.all(&mut shown, 90_000, &f, Mode::Gallery);
        assert!(shown.iter().all(|i| c.has(i)));
        // Out of an older group it stays out.
        let dogs = Filters {
            search: "dog".into(),
            ..Filters::default()
        };
        c.all(&mut shown[..1], 300, &dogs, Mode::Gallery);
        shown[1].group = Some(1);
        c.toggle(&shown[1]).unwrap();
        c.all(&mut shown[..1], 300, &dogs, Mode::Gallery);
        assert_eq!(c.picked()["except"], json!([["b", 1]]));
    }

    #[test]
    fn many_files_are_one_group() {
        let mut c = Chosen::default();
        let mut shown = [item("a", None), item("b", None)];
        c.toggle(&shown[0]).unwrap();
        let f = Filters {
            format: Some("jpg".into()),
            search: " dog ".into(),
            ..Filters::default()
        };
        c.all(&mut shown, 90_000, &f, Mode::Gallery);
        assert_eq!((c.files.len(), c.groups.len(), c.sum()), (0, 1, None));
        assert_eq!(c.groups[0].words, "JPG · \u{201c}dog\u{201d}");
        assert!(shown.iter().all(|i| c.has(i)));
        // Taken out, and back.
        c.toggle(&shown[1]).unwrap();
        assert!(!c.has(&shown[1]));
        assert_eq!(c.picked()["except"], json!([["b", 1]]));
        c.toggle(&shown[1]).unwrap();
        assert!(c.has(&shown[1]) && c.picked()["except"] == json!([]));
        // Out again; another group has it; without that group it is out.
        c.toggle(&shown[1]).unwrap();
        c.all(&mut shown, 80_000, &Filters::default(), Mode::Gallery);
        assert!(c.has(&shown[1]));
        c.remove_group(1);
        shown[1].group = Some(0);
        assert!(!c.has(&shown[1]));
        c.remove_group(0);
        assert!(c.is_empty() && c.picked()["except"] == json!([]));
    }

    #[test]
    fn the_same_group_twice_is_one_and_whole_again() {
        let mut c = Chosen::default();
        let mut shown = [item("a", None)];
        let jpg = Filters {
            format: Some("jpg".into()),
            ..Filters::default()
        };
        c.all(&mut shown, 500, &jpg, Mode::Import);
        c.all(&mut shown, 900, &Filters::default(), Mode::Import);
        c.toggle(&shown[0]).unwrap();
        assert!(!c.has(&shown[0]));
        c.all(&mut shown, 500, &jpg, Mode::Import);
        assert_eq!(c.groups.len(), 2);
        assert!(c.has(&shown[0]));
        assert_eq!(c.groups[1].words, "JPG");
    }

    #[test]
    fn one_by_one_has_an_end() {
        let mut c = Chosen::default();
        for n in 0..MOST {
            c.put(&item(&n.to_string(), None)).unwrap();
        }
        assert_eq!(c.put(&item("x", None)), Err(Full));
        // Taking away and groups still work.
        c.toggle(&item("5", None)).unwrap();
        assert_eq!(c.sum(), Some((MOST as u64 - 1, 2 * (MOST as u64 - 1))));
    }

    #[test]
    fn a_page_as_alpd_says_it() {
        let p = Page::read(&json!({"files": [
            {"id": "00ff", "name": "IMG_1.jpg", "kind": "photo", "size_bytes": 5, "day": "2026-12-10",
             "folder": ["DCIM", "100CANON"], "group": 1, "path": ["DCIM", "100CANON", "IMG_1.jpg"]},
            {"id": "01ff", "name": "b.pdf", "kind": "document", "key": {"at": ["Other files", "b.pdf"]}},
            {"id": "02ff", "name": "c.jpg", "kind": "photo", "key": {"at": ["x"]}, "small": {"gallery": "g"}},
            {"name": "no number"}],
            "all": 900, "more": true, "next": 200, "dirs": [["Photos", "Pixel"]]}));
        assert_eq!(p.items.len(), 3);
        assert_eq!(p.items[0].folder, "DCIM › 100CANON");
        assert_eq!(p.items[0].small["path"][1], "100CANON");
        assert_eq!(p.items[1].small["at"][1], "b.pdf");
        assert_eq!(p.items[2].small, json!({"gallery": "g"}));
        assert_eq!((p.all, p.more, p.next), (900, true, 200));
    }

    #[test]
    fn a_folder_brings_those_it_is_in() {
        let d = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(
            with_parents(&[
                d(&["Photos", "Pixel", "2025"]),
                d(&["Photos", "Pixel", "2026"])
            ]),
            [
                d(&["Photos"]),
                d(&["Photos", "Pixel"]),
                d(&["Photos", "Pixel", "2025"]),
                d(&["Photos", "Pixel", "2026"])
            ]
        );
    }
}
