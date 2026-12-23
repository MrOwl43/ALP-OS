// SPDX-License-Identifier: AGPL-3.0-or-later
//! The 0.3 Files page (plan 0.3 S16, demo 0.28 `files`): a Finder-like
//! view of the archive's own files. A side list (Favorites: All files,
//! Photos, Videos, Documents, Other; Files from devices; Private: Secret
//! folder), a tool row (Icons or List, sort, type, format, search; Import
//! and Export) and folder crumbs.
//!
//! Pure model, no GTK. alpd does the sorting and searching over the whole
//! archive (`files/list`) and answers in pages; this module keeps what the
//! person chose and what the pages said.
//!
//! Names come from disks anyone could have written: the screen shows them
//! as plain text only (as Advanced > Files does today).

use serde_json::{Value, json};

/// The virtual top folder that lists files by device, then by day.
pub const DEVICES: &str = "Files from devices";

/// What kind of file (the demo's type filter and the Favorites).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileType {
    Photo,
    Video,
    Document,
    Other,
}

impl FileType {
    pub const ALL: [FileType; 4] = [
        FileType::Photo,
        FileType::Video,
        FileType::Document,
        FileType::Other,
    ];

    /// alpd's word for it.
    pub fn word(self) -> &'static str {
        match self {
            FileType::Photo => "photo",
            FileType::Video => "video",
            FileType::Document => "document",
            FileType::Other => "other",
        }
    }

    pub fn from_word(w: &str) -> FileType {
        FileType::ALL
            .into_iter()
            .find(|k| k.word() == w)
            .unwrap_or(FileType::Other)
    }

    /// The Favorites folder of this kind (also the type filter's word).
    pub fn label_key(self) -> &'static str {
        match self {
            FileType::Photo => "files3.photos",
            FileType::Video => "files3.videos",
            FileType::Document => "files3.documents",
            FileType::Other => "files3.other",
        }
    }

    /// One file of it, for the list's column.
    pub fn one_key(self) -> &'static str {
        match self {
            FileType::Photo => "files3.kind.photo",
            FileType::Video => "files3.kind.video",
            FileType::Document => "files3.kind.document",
            FileType::Other => "files3.kind.other",
        }
    }

    /// The icon colour the demo gives each kind (`COL` in demo 0.28).
    pub fn tone(self) -> &'static str {
        match self {
            FileType::Photo => "blue",
            FileType::Video => "teal",
            FileType::Document => "blue",
            FileType::Other => "violet",
        }
    }

    /// Its folder, as alpd names it.
    pub fn folder(self) -> &'static str {
        match self {
            FileType::Photo => "Photos",
            FileType::Video => "Videos",
            FileType::Document => "Documents",
            FileType::Other => "Other",
        }
    }
}

/// Icons or a list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Layout {
    #[default]
    Icons,
    List,
}

/// The sort menu: name (A to Z), date (newest first), kind, size (largest
/// first). Folders always come first, by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sort {
    #[default]
    Name,
    Date,
    Kind,
    Size,
}

impl Sort {
    pub const ALL: [Sort; 4] = [Sort::Name, Sort::Date, Sort::Kind, Sort::Size];

    pub fn label_key(self) -> &'static str {
        match self {
            Sort::Name => "files3.sort.name",
            Sort::Date => "files3.sort.date",
            Sort::Kind => "files3.sort.kind",
            Sort::Size => "files3.sort.size",
        }
    }

    fn word(self) -> &'static str {
        match self {
            Sort::Name => "name",
            Sort::Date => "date",
            Sort::Kind => "kind",
            Sort::Size => "size",
        }
    }
}

/// What the person has chosen on the page.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Query {
    /// The open folder, part by part (empty: All files).
    pub path: Vec<String>,
    /// The search words (empty: no search).
    pub search: String,
    /// The type filter (`None`: all types).
    pub kind: Option<FileType>,
    /// The format filter, an extension (`None`: all formats).
    pub format: Option<String>,
    pub sort: Sort,
    /// Every file of this device, without its folders (the device's sign
    /// in the side list pressed again; `None`: folders as they are).
    pub device: Option<String>,
}

impl Query {
    /// Open a folder from the side list, the crumbs or Import. The search
    /// and the filters are cleared, as in the demo.
    pub fn open(&mut self, path: &[String]) {
        self.path = path.to_vec();
        self.search.clear();
        self.kind = None;
        self.format = None;
        self.device = None;
    }

    /// A device in the side list pressed: its folder; pressed again, all
    /// its files in one list; again, its folder (owner 2026-12-23).
    pub fn toggle_device(&mut self, name: &str) {
        let folder = [DEVICES.to_string(), name.to_string()];
        let all = self.device.as_deref() == Some(name);
        let shown = self.path == folder && self.search.trim().is_empty();
        if !all && shown {
            self.open(&[]);
            self.device = Some(name.to_string());
        } else {
            self.open(&folder);
        }
    }

    /// Open a folder shown in the current one.
    pub fn enter(&mut self, name: &str) {
        self.path.push(name.to_string());
        self.search.clear();
        self.device = None;
    }

    /// The question for alpd, from row `offset` on.
    pub fn ask(&self, offset: u64) -> Value {
        json!({
            "path": self.path, "search": self.search.trim(),
            "kind": self.kind.map(FileType::word), "format": self.format,
            "sort": self.sort.word(), "offset": offset, "device": self.device,
        })
    }
}

/// One file as alpd lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct FileItem {
    pub name: String,
    pub kind: FileType,
    pub size_bytes: u64,
    /// `YYYY-MM-DD` (empty if unknown).
    pub day: String,
    pub device: String,
    /// What alpd wants back to show it; null: it cannot be shown.
    pub key: Value,
}

/// What the pages so far said.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Shown {
    pub folders: Vec<String>,
    pub files: Vec<FileItem>,
    /// All files here, also those of the next pages.
    pub all: u64,
    pub more: bool,
    /// Where the next page starts.
    pub next: u64,
    pub formats: Vec<String>,
    pub devices: Vec<String>,
    /// The gallery is read for the first time: so many photos so far.
    pub reading: Option<u64>,
}

fn words(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str().map(str::to_string))
        .collect()
}

impl Shown {
    pub fn read(v: &Value) -> Shown {
        let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
        Shown {
            folders: v["folders"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|f| text(&f["name"]))
                .collect(),
            files: v["files"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|f| FileItem {
                    name: text(&f["name"]),
                    kind: FileType::from_word(f["kind"].as_str().unwrap_or("")),
                    size_bytes: f["size_bytes"].as_u64().unwrap_or(0),
                    day: text(&f["day"]),
                    device: text(&f["device"]),
                    key: f["key"].clone(),
                })
                .collect(),
            all: v["all"].as_u64().unwrap_or(0),
            more: v["more"] == true,
            next: v["next"].as_u64().unwrap_or(0),
            formats: words(&v["formats"]),
            devices: words(&v["devices"]),
            reading: v["reading"].as_u64(),
        }
    }

    /// The next page under this one.
    pub fn add(&mut self, page: Shown) {
        self.files.extend(page.files);
        self.all = page.all;
        self.more = page.more;
        self.next = page.next;
        self.reading = page.reading;
    }

    pub fn empty(&self) -> bool {
        self.folders.is_empty() && self.files.is_empty()
    }
}

/// One entry of the side list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// A text key (Favorites) or the device's own name.
    pub label: String,
    pub label_is_key: bool,
    /// The folder it opens (empty: All files).
    pub path: Vec<String>,
    /// Highlighted: it is the open folder.
    pub on: bool,
}

/// The side list: Favorites, then the devices; below them Private holds
/// the Secret folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Side {
    pub favorites: Vec<Place>,
    pub devices: Vec<Place>,
}

pub fn side(devices: &[String], q: &Query) -> Side {
    let place = |label: &str, label_is_key, path: &[&str]| {
        let path: Vec<String> = path.iter().map(|p| p.to_string()).collect();
        Place {
            label: label.into(),
            label_is_key,
            on: (q.path == path
                && q.device.is_none()
                && (!path.is_empty() || q.search.trim().is_empty()))
                || (path.len() == 2 && q.device.as_deref() == path.get(1).map(String::as_str)),
            path,
        }
    };
    let mut favorites = vec![place("files3.all", true, &[])];
    favorites.extend(
        FileType::ALL
            .iter()
            .map(|k| place(k.label_key(), true, &[k.folder()])),
    );
    Side {
        favorites,
        devices: devices
            .iter()
            .map(|d| place(d, false, &[DEVICES, d]))
            .collect(),
    }
}

/// The crumbs above the rows: each open folder with the path it opens
/// ("Files" itself is the first, with none).
pub fn crumbs(q: &Query) -> Vec<(String, Vec<String>)> {
    (0..q.path.len())
        .map(|i| (q.path[i].clone(), q.path[..=i].to_vec()))
        .collect()
}

/// The words for a folder: the page's own ones translated, others as they
/// are.
pub fn folder_key(q: &Query, name: &str) -> Option<&'static str> {
    if !q.path.is_empty() {
        return None;
    }
    match name {
        "Imported" => Some("files3.imported"),
        n => FileType::ALL
            .iter()
            .find(|k| k.folder() == n)
            .map(|k| k.label_key()),
    }
}

/// The small mark on the folder `name` inside `path` (the demo's
/// `folder25`): what device it is from, else what kind of files it holds.
/// A folder of a day takes the mark of the folder it is in.
pub fn folder_mark(path: &[String], name: &str) -> &'static str {
    let around = || std::iter::once(name).chain(path.iter().rev().map(String::as_str));
    let device = |n: &str| {
        let l = n.to_lowercase();
        // By the start of a word: "Videos" is no EOS.
        let any = |w: &[&str]| {
            l.split(|c: char| !c.is_alphanumeric())
                .any(|x| w.iter().any(|w| x.starts_with(w)))
        };
        if any(&["iphone", "pixel", "galaxy", "phone", "samsung", "xiaomi"]) {
            Some("phone")
        } else if any(&[
            "eos", "canon", "nikon", "sony", "camera", "lumix", "gopro", "fuji",
        ]) {
            Some("camera")
        } else if any(&["laptop", "macbook", "thinkpad"]) {
            Some("laptop")
        } else {
            None
        }
    };
    let kind = |n: &str| match FileType::ALL.iter().find(|k| k.folder() == n) {
        Some(FileType::Photo) => Some("pics"),
        Some(FileType::Video) => Some("film"),
        Some(FileType::Document) => Some("doc"),
        Some(FileType::Other) => Some("tag"),
        None if n == "Imported" => Some("imp"),
        None if n == "Music" => Some("vol"),
        None => None,
    };
    around()
        .find_map(device)
        .or_else(|| around().find_map(kind))
        .unwrap_or("doc")
}

/// Every text key this module and its page name (checked against en.json).
pub const KEYS: &[&str] = &[
    "files3.title",
    "files3.all",
    "files3.photos",
    "files3.videos",
    "files3.documents",
    "files3.other",
    "files3.kind.photo",
    "files3.kind.video",
    "files3.kind.document",
    "files3.kind.other",
    "files3.kind.folder",
    "files3.imported",
    "files3.favorites",
    "files3.from_devices",
    "files3.private",
    "files3.secret",
    "files3.icons",
    "files3.list",
    "files3.sort",
    "files3.sort.name",
    "files3.sort.date",
    "files3.sort.kind",
    "files3.sort.size",
    "files3.types",
    "files3.types.all",
    "files3.formats",
    "files3.formats.all",
    "files3.search",
    "files3.import",
    "files3.export",
    "files3.nothing",
    "files3.none",
    "files3.note",
    "files3.search.crumb",
    "files3.reading",
    "files3.more",
    "files3.noview",
    "files3.done",
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Texts;

    fn names(p: &[&str]) -> Vec<String> {
        p.iter().map(|p| p.to_string()).collect()
    }

    #[test]
    fn what_alpd_is_asked() {
        let mut q = Query::default();
        q.open(&names(&["Photos"]));
        q.enter("Pixel");
        q.kind = Some(FileType::Video);
        q.format = Some("mp4".into());
        q.search = " dog ".into();
        q.sort = Sort::Size;
        assert_eq!(
            q.ask(200),
            json!({"path": ["Photos", "Pixel"], "search": "dog", "kind": "video",
                "format": "mp4", "sort": "size", "offset": 200, "device": null})
        );
        // Entering a folder ends a search; opening one from the side list
        // ends the filters too, but never the sorting.
        q.enter("2026");
        assert_eq!((q.search.as_str(), q.kind), ("", Some(FileType::Video)));
        q.open(&[]);
        assert_eq!(
            q,
            Query {
                sort: Sort::Size,
                ..Query::default()
            }
        );
    }

    #[test]
    fn pages_go_under_each_other() {
        let page = |name: &str, next: u64, more: bool| {
            json!({"folders": [{"name": "2026", "files": 3}], "files": [{"name": name,
                "kind": "photo", "size_bytes": 5, "day": null, "device": "Pixel",
                "key": {"gallery": "x"}}], "all": 2, "more": more, "next": next,
                "formats": ["jpg"], "devices": ["Pixel"], "reading": 40})
        };
        let mut s = Shown::read(&page("a.jpg", 1, true));
        assert_eq!((s.reading, s.next, s.more), (Some(40), 1, true));
        assert_eq!(s.files[0].day, "");
        s.add(Shown::read(&page("b.jpg", 2, false)));
        assert_eq!((s.files.len(), s.folders.len(), s.more), (2, 1, false));
        assert!(Shown::read(&json!({})).empty());
    }

    #[test]
    fn a_device_pressed_again_shows_all_its_files() {
        let mut q = Query::default();
        q.toggle_device("Pixel");
        assert_eq!(
            (q.path.clone(), q.device.clone()),
            (names(&[DEVICES, "Pixel"]), None)
        );
        q.toggle_device("Pixel");
        assert_eq!(
            (q.path.clone(), q.device.as_deref()),
            (Vec::new(), Some("Pixel"))
        );
        assert_eq!(q.ask(0)["device"], "Pixel");
        let s = side(&names(&["Pixel", "Canon"]), &q);
        assert!(s.devices[0].on && !s.devices[1].on && !s.favorites[0].on);
        q.toggle_device("Canon");
        assert_eq!(
            (q.path.clone(), q.device.clone()),
            (names(&[DEVICES, "Canon"]), None)
        );
        q.toggle_device("Canon");
        q.toggle_device("Canon");
        assert_eq!(
            (q.path.clone(), q.device.clone()),
            (names(&[DEVICES, "Canon"]), None)
        );
        q.enter("2026-12-20");
        assert!(q.device.is_none());
    }

    #[test]
    fn side_list_and_crumbs() {
        let mut q = Query::default();
        let on = |q: &Query| -> Vec<String> {
            let s = side(&names(&["Pixel"]), q);
            s.favorites
                .into_iter()
                .chain(s.devices)
                .filter(|p| p.on)
                .map(|p| p.label)
                .collect()
        };
        assert_eq!(on(&q), ["files3.all"]);
        q.search = "dog".into();
        assert!(on(&q).is_empty());
        q.open(&names(&["Photos"]));
        assert_eq!(on(&q), ["files3.photos"]);
        q.open(&names(&[DEVICES, "Pixel"]));
        assert_eq!(on(&q), ["Pixel"]);
        assert_eq!(
            crumbs(&q),
            [
                (DEVICES.to_string(), names(&[DEVICES])),
                ("Pixel".to_string(), names(&[DEVICES, "Pixel"]))
            ]
        );
        assert_eq!(folder_key(&q, "Photos"), None);
        q.open(&[]);
        assert_eq!(folder_key(&q, "Photos"), Some("files3.photos"));
    }

    #[test]
    fn every_text_exists() {
        let t = Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap();
        for k in KEYS {
            assert!(t.get(k).is_some(), "{k}");
        }
    }

    #[test]
    fn a_folder_carries_the_mark_of_what_it_holds() {
        let p = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(folder_mark(&[], "Photos"), "pics");
        assert_eq!(folder_mark(&[], "Videos"), "film");
        assert_eq!(folder_mark(&[], "Imported"), "imp");
        assert_eq!(folder_mark(&p(&["Photos"]), "Bill's Pixel"), "phone");
        assert_eq!(folder_mark(&p(&["Imported"]), "EOS_DIGITAL"), "camera");
        // A day takes the mark of what it is in.
        assert_eq!(
            folder_mark(&p(&["Photos", "Bill's Pixel"]), "2026-12-01"),
            "phone"
        );
        assert_eq!(folder_mark(&p(&["Videos"]), "2026-12-01"), "film");
        assert_eq!(folder_mark(&[], "Taxes"), "doc");
    }
}
