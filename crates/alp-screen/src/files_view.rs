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

use crate::i18n::Texts;
use crate::import_view::size;

/// The virtual top folder that lists files by device, then by day.
pub const DEVICES: &str = "Files from devices";
/// The device alpd gives photos nobody knows the phone of (demo 0.42).
pub const OTHER_FILES: &str = "Other files";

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

/// Icons, a list, or columns side by side (demo 0.35, as a Mac's Finder).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Layout {
    #[default]
    Icons,
    List,
    Columns,
}

/// The sort menu: name, date and size both ways (owner, 2026-12-25), and
/// kind. Folders always come first, by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sort {
    #[default]
    Name,
    NameBack,
    Date,
    DateBack,
    Size,
    SizeBack,
    Kind,
}

impl Sort {
    pub const ALL: [Sort; 7] = [
        Sort::Name,
        Sort::NameBack,
        Sort::Date,
        Sort::DateBack,
        Sort::Size,
        Sort::SizeBack,
        Sort::Kind,
    ];

    /// Its line in the open menu.
    pub fn line_key(self) -> &'static str {
        match self {
            Sort::Name => "files3.sort.name.up",
            Sort::NameBack => "files3.sort.name.down",
            Sort::Date => "files3.sort.date.new",
            Sort::DateBack => "files3.sort.date.old",
            Sort::Size => "files3.sort.size.large",
            Sort::SizeBack => "files3.sort.size.small",
            Sort::Kind => "files3.sort.kind.line",
        }
    }

    pub fn label_key(self) -> &'static str {
        match self {
            Sort::Name | Sort::NameBack => "files3.sort.name",
            Sort::Date | Sort::DateBack => "files3.sort.date",
            Sort::Kind => "files3.sort.kind",
            Sort::Size | Sort::SizeBack => "files3.sort.size",
        }
    }

    fn word(self) -> &'static str {
        match self {
            Sort::Name => "name",
            Sort::NameBack => "name-back",
            Sort::Date => "date",
            Sort::DateBack => "date-back",
            Sort::Kind => "kind",
            Sort::Size => "size",
            Sort::SizeBack => "size-back",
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
    /// The files found, in one list, not the folders.
    pub fn flat(&self) -> bool {
        !self.search.trim().is_empty() || self.format.is_some() || self.device.is_some()
    }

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
        // It has no folders: it is one list already.
        if name == OTHER_FILES {
            return self.open(&folder);
        }
        let all = self.device.as_deref() == Some(name);
        let shown = self.path == folder && self.search.trim().is_empty();
        if !all && shown {
            self.open(&[]);
            self.device = Some(name.to_string());
        } else {
            self.open(&folder);
        }
    }

    /// The device whose files are on the page, below Files from devices.
    pub fn on_device(&self) -> Option<&str> {
        match &self.path[..] {
            [top, d, ..] if top == DEVICES => Some(d),
            [] => self.device.as_deref(),
            _ => None,
        }
    }

    /// Where the photos nobody knows the phone of wait.
    pub fn other_files(&self) -> bool {
        self.on_device() == Some(OTHER_FILES)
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
    /// Its folder on the page (`Photos`, device, year, month, day).
    pub folder: Vec<String>,
    /// What alpd wants back to show it; null: it cannot be shown.
    pub key: Value,
    /// Its number in a choice of files.
    pub id: String,
    /// What the person tagged it with.
    pub tags: Vec<String>,
    /// The folder its name asks for ("Screenshots", "WhatsApp", "Other").
    pub usual: String,
}

impl FileItem {
    /// A photo of the gallery can stand under another phone or have a tag; a
    /// file on a disk stands where it is.
    pub fn sortable(&self) -> bool {
        self.key["gallery"].is_string() && !self.id.is_empty()
    }

    /// "JPEG image", "Video", "PDF document" (the demo's `kindLabel`), else
    /// the word for its kind.
    pub fn kind_key(&self) -> &'static str {
        let ext = self
            .name
            .rsplit_once('.')
            .map(|(_, x)| x.to_ascii_lowercase())
            .unwrap_or_default();
        match (self.kind, ext.as_str()) {
            (_, "jpg" | "jpeg" | "jpe" | "jfif") => "files3.kind.jpeg",
            (_, "png") => "files3.kind.png",
            (_, "heic" | "heif" | "hif") => "files3.kind.heic",
            (_, "pdf") => "files3.kind.pdf",
            (_, "xlsx" | "xls" | "ods" | "csv" | "numbers") => "files3.kind.sheet",
            (_, "mp3" | "wav" | "m4a" | "flac" | "ogg" | "aac") => "files3.kind.audio",
            (_, "zip" | "7z" | "rar" | "tar" | "gz") => "files3.kind.archive",
            (k, _) => k.one_key(),
        }
    }

    /// Where it is in the archive, as the page shows it.
    pub fn place(&self) -> String {
        self.folder
            .iter()
            .chain(std::iter::once(&self.name))
            .cloned()
            .collect::<Vec<_>>()
            .join("/")
    }
}

/// What the pages so far said.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Shown {
    pub folders: Vec<String>,
    /// How many files each of `folders` holds.
    pub folder_files: Vec<u64>,
    pub files: Vec<FileItem>,
    /// All files here, also those of the next pages.
    pub all: u64,
    pub more: bool,
    /// Where the next page starts.
    pub next: u64,
    pub formats: Vec<String>,
    pub devices: Vec<String>,
    /// The kind of each device: `phone`, `camera`, `action`, `computer`.
    pub device_kinds: Vec<String>,
    /// How many files each device has.
    pub device_files: Vec<u64>,
    /// Where photos can be moved to.
    pub phones: Vec<String>,
    /// The tags in use, the most used first.
    pub tags: Vec<String>,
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
            folder_files: v["folders"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|f| f["files"].as_u64().unwrap_or(0))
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
                    folder: words(&f["folder"]),
                    key: f["key"].clone(),
                    id: text(&f["id"]),
                    tags: words(&f["tags"]),
                    usual: text(&f["usual"]),
                })
                .collect(),
            all: v["all"].as_u64().unwrap_or(0),
            more: v["more"] == true,
            next: v["next"].as_u64().unwrap_or(0),
            formats: words(&v["formats"]),
            devices: words(&v["devices"]),
            device_kinds: words(&v["device_kinds"]),
            device_files: v["device_files"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|n| n.as_u64().unwrap_or(0))
                .collect(),
            phones: words(&v["phones"]),
            tags: words(&v["tags"]),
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

    /// This is `old`'s first page, read again while the list grows: the
    /// rows read after it stay when nothing before them changed.
    pub fn keep_more_of(&mut self, old: &Shown) {
        let n = self.files.len();
        if old.files.len() > n
            && n > 0
            && old.folders == self.folders
            && old.files[..n] == self.files[..]
        {
            self.files.extend(old.files[n..].iter().cloned());
            self.next = old.next;
            self.more = old.more || self.all > self.files.len() as u64;
        }
    }

    pub fn empty(&self) -> bool {
        self.folders.is_empty() && self.files.is_empty()
    }

    /// The kind of the device `name` (`None`: not known).
    pub fn device_kind(&self, name: &str) -> Option<&str> {
        let n = self.devices.iter().position(|d| d == name)?;
        self.device_kinds.get(n).map(String::as_str)
    }

    /// How many files the device `name` has.
    pub fn device_count(&self, name: &str) -> Option<u64> {
        let n = self.devices.iter().position(|d| d == name)?;
        self.device_files.get(n).copied()
    }

    pub fn folder_count(&self, name: &str) -> Option<u64> {
        let n = self.folders.iter().position(|d| d == name)?;
        self.folder_files.get(n).copied()
    }

    /// Photos can be chosen here to be moved to a phone or tagged: a phone's
    /// page and Other files.
    pub fn sorts(&self, q: &Query) -> bool {
        q.on_device()
            .is_some_and(|d| d == OTHER_FILES || self.device_kind(d) == Some("phone"))
    }
}

/// The photos chosen to be moved or tagged.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Marks {
    /// "Select all": every file the page finds, also those not shown yet.
    /// `items` are then the ones taken out again.
    every: Option<Value>,
    items: std::collections::BTreeMap<String, FileItem>,
}

impl Marks {
    pub fn has(&self, id: &str) -> bool {
        self.every.is_some() != self.items.contains_key(id)
    }

    /// Chosen now not, not chosen now is. False: no more can be taken in one
    /// go (alpd's limit).
    pub fn flip(&mut self, f: &FileItem) -> bool {
        if self.items.remove(&f.id).is_some() {
            return true;
        }
        if self.items.len() >= MOST_MARKS {
            return false;
        }
        self.items.insert(f.id.clone(), f.clone());
        true
    }

    /// All that `q` finds.
    pub fn all(q: &Query) -> Self {
        Self {
            every: Some(q.ask(0)),
            items: Default::default(),
        }
    }

    /// How many, of the `all` files the page finds.
    pub fn count(&self, all: u64) -> u64 {
        let n = self.items.len() as u64;
        if self.every.is_some() {
            all.saturating_sub(n)
        } else {
            n
        }
    }

    /// Only photos are chosen (else they are called files). Of "Select all"
    /// this is told by the files the page has.
    pub fn photos(&self, shown: &Shown) -> bool {
        let photo = |f: &FileItem| f.kind == FileType::Photo;
        if self.every.is_some() {
            !shown.more && shown.files.iter().filter(|f| self.has(&f.id)).all(photo)
        } else {
            self.items.values().all(photo)
        }
    }

    /// The folder they all ask for by their names; empty: not the same.
    pub fn usual(&self, shown: &Shown) -> String {
        let one = |mut l: std::collections::BTreeSet<&str>| {
            let first = l.pop_first().unwrap_or_default();
            if l.is_empty() { first } else { "" }.to_string()
        };
        if self.every.is_none() {
            one(self.items.values().map(|f| f.usual.as_str()).collect())
        } else if shown.more {
            String::new()
        } else {
            let on = shown.files.iter().filter(|f| self.has(&f.id));
            one(on.map(|f| f.usual.as_str()).collect())
        }
    }

    /// The choice as alpd reads it.
    pub fn picked(&self) -> Value {
        let ids: Vec<&String> = self.items.keys().collect();
        match &self.every {
            None => json!({ "files": ids }),
            Some(q) => json!({"groups": [q],
                "except": ids.iter().map(|i| json!([i, 1])).collect::<Vec<_>>()}),
        }
    }
}

/// So many files one by one in a choice (alpd's `pick::MOST`).
const MOST_MARKS: usize = 3000;
/// Letters in a folder of one's own, and in a tag.
pub const FOLDER_MOST: i32 = 40;
pub const TAG_MOST: i32 = 30;
/// The folders to move to; alpd names them the same.
pub const MOVE_FOLDERS: [&str; 3] = ["Screenshots", "WhatsApp", "Other"];

/// "3 photos", "1 file".
pub fn how_many(t: &Texts, n: u64, photos: bool) -> String {
    let key = if photos {
        "files3.n.photos"
    } else {
        "files3.n.files"
    };
    crate::import_view::count(t, key, n)
}

/// The tags to choose from: the suggested ones, then those in use.
pub fn tag_choices(t: &Texts, used: &[String]) -> Vec<String> {
    let mut v: Vec<String> = ["family", "work", "holiday", "receipts"]
        .iter()
        .map(|k| t.t(&format!("files3.tag.{k}")))
        .collect();
    for u in used {
        if v.len() < 12 && !v.contains(u) {
            v.push(u.clone());
        }
    }
    v
}

/// One file in the recycle bin (`gallery/trash/list`, demo 0.38).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BinItem {
    pub id: String,
    pub name: String,
    pub kind: FileType,
    pub size_bytes: u64,
    /// Empty: the file names none.
    pub device: String,
    pub days_left: u64,
}

impl BinItem {
    /// alpd's list; lines without an id are left out.
    pub fn read(v: &Value) -> Vec<Self> {
        let text = |x: &Value, k: &str| x[k].as_str().unwrap_or_default().to_string();
        v["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| {
                let id = text(x, "id");
                (!id.is_empty()).then(|| Self {
                    id,
                    name: text(x, "name"),
                    kind: if x["kind"] == "video" {
                        FileType::Video
                    } else {
                        FileType::Photo
                    },
                    size_bytes: x["size_bytes"].as_u64().unwrap_or(0),
                    device: text(x, "device"),
                    days_left: x["days_left"].as_u64().unwrap_or(0),
                })
            })
            .collect()
    }
}

/// What the photo service read of a file (`files/info`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Facts {
    pub size: Option<(u64, u64)>,
    pub seconds: Option<f64>,
    /// "Pixel 8 · f/1.7 · 1/320 s · ISO 50".
    pub camera: Option<String>,
    /// "Dor, Israel".
    pub place: Option<String>,
}

impl Facts {
    pub fn read(v: &Value) -> Facts {
        let text = |k: &str| {
            v[k].as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        let size = v["width"].as_u64().zip(v["height"].as_u64());
        let mut cam: Vec<String> = text("camera").into_iter().collect();
        if let Some(f) = v["f_number"].as_f64().filter(|f| *f > 0.0) {
            cam.push(format!("f/{}", (f * 10.0).round() / 10.0));
        }
        if let Some(e) = text("exposure") {
            cam.push(format!("{e} s"));
        }
        if let Some(i) = v["iso"].as_u64() {
            cam.push(format!("ISO {i}"));
        }
        let near = text("city").or_else(|| text("state"));
        let place: Vec<String> = near.into_iter().chain(text("country")).collect();
        Facts {
            size,
            seconds: v["seconds"].as_f64().filter(|s| *s > 0.0),
            camera: (!cam.is_empty()).then(|| cam.join(" · ")),
            place: (!place.is_empty()).then(|| place.join(", ")),
        }
    }
}

/// The information about a file (demo 0.35 `details`): Details and Device
/// as rows of a name and its words, the place, and where it is.
#[derive(Debug, Clone, PartialEq)]
pub struct Info {
    pub details: Vec<(String, String)>,
    pub device: Vec<(String, String)>,
    pub place: Option<String>,
    pub path: String,
}

/// "1:35".
pub fn duration(seconds: f64) -> String {
    let s = seconds.round() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// "10 December 2026" from `2026-12-10` (anything else as it is).
pub fn long_day(t: &Texts, day: &str) -> String {
    let p: Vec<&str> = day.split('-').collect();
    match (p.as_slice(), p.get(1).and_then(|m| m.parse::<u32>().ok())) {
        ([y, _, d], Some(m @ 1..=12)) => t.fill(
            "files3.day",
            &[
                ("d", d.trim_start_matches('0')),
                ("month", &t.t(&format!("files3.month.{m}"))),
                ("y", y),
            ],
        ),
        _ => day.to_string(),
    }
}

impl Info {
    /// `kind`: the kind of the file's device (`Shown::device_kind`).
    pub fn of(t: &Texts, f: &FileItem, facts: &Facts, kind: Option<&str>) -> Info {
        let mut details = vec![(t.t("files3.info.kind"), t.t(f.kind_key()))];
        if f.size_bytes > 0 {
            details.push((t.t("files3.info.size"), size(f.size_bytes)));
        }
        if let Some((w, h)) = facts.size {
            let mut words = format!("{w} × {h}");
            let mp = (w * h + 500_000) / 1_000_000;
            if f.kind == FileType::Photo && mp > 0 {
                words.push_str(&format!(" · {mp} MP"));
            }
            details.push((t.t("files3.info.dimensions"), words));
        }
        if let Some(s) = facts.seconds.filter(|_| f.kind == FileType::Video) {
            details.push((t.t("files3.info.duration"), duration(s)));
        }
        if !f.day.is_empty() {
            details.push((t.t("files3.info.date"), long_day(t, &f.day)));
        }
        let mut device = Vec::new();
        if !f.device.is_empty() {
            device.push((t.t("files3.info.device"), f.device.clone()));
            let other = matches!(f.device.as_str(), OTHER_FILES | "Other cameras");
            let k = kind.map(|k| match k {
                "phone" if other => "files3.type.phone.other",
                "camera" if other => "files3.type.camera.other",
                "phone" => "files3.type.phone",
                "camera" => "files3.type.camera",
                "action" => "files3.type.action",
                _ => "files3.type.computer",
            });
            if let Some(k) = k {
                device.push((t.t("files3.info.type"), t.t(k)));
            }
        }
        if let Some(c) = &facts.camera {
            device.push((t.t("files3.info.camera"), c.clone()));
        }
        Info {
            details,
            device,
            place: facts.place.clone(),
            path: f.place(),
        }
    }
}

/// One entry of the side list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// A text key (Favorites) or the device's own name.
    pub label: String,
    pub label_is_key: bool,
    /// A device's kind (`phone`, `camera`, `action`, `computer`).
    pub kind: Option<String>,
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

/// `devices` in alpd's order with their kinds (`kinds` may be shorter).
pub fn side(devices: &[String], kinds: &[String], q: &Query) -> Side {
    let place = |label: &str, label_is_key, path: &[&str]| {
        let path: Vec<String> = path.iter().map(|p| p.to_string()).collect();
        Place {
            label: label.into(),
            label_is_key,
            kind: None,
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
            .enumerate()
            .map(|(n, d)| Place {
                kind: kinds.get(n).cloned(),
                ..place(d, false, &[DEVICES, d])
            })
            .collect(),
    }
}

/// What the person took out of the side list with "Edit list" (demo
/// 0.37): Favorites by their folder (`fav:Photos`) and devices by name
/// (`dev:Laptop`). Everything stays under All files. Kept by the screen
/// itself, next to its other choices.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hidden(pub std::collections::BTreeSet<String>);

impl Hidden {
    /// The side list's key of a place, `None` for those always shown (All
    /// files).
    pub fn key(p: &Place) -> Option<String> {
        match p.path.as_slice() {
            [] => None,
            [top] => Some(format!("fav:{top}")),
            [_, d] => Some(format!("dev:{d}")),
            _ => None,
        }
    }

    pub fn has(&self, p: &Place) -> bool {
        Self::key(p).is_some_and(|k| self.0.contains(&k))
    }

    /// Hidden now shown, shown now hidden.
    pub fn flip(&mut self, p: &Place) {
        if let Some(k) = Self::key(p)
            && !self.0.remove(&k)
        {
            self.0.insert(k);
        }
    }

    pub fn parse(text: &str) -> Hidden {
        let v: Value = serde_json::from_str(text).unwrap_or(Value::Null);
        Hidden(
            v["hidden"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| x.as_str())
                .filter(|x| x.len() <= 300)
                .take(500)
                .map(str::to_string)
                .collect(),
        )
    }

    pub fn to_text(&self) -> String {
        json!({ "hidden": self.0 }).to_string()
    }

    /// The file next to `prefs` (`set::prefs_path`).
    pub fn path(prefs: &std::path::Path) -> std::path::PathBuf {
        prefs.with_file_name("files-menu.json")
    }

    pub fn load(path: &std::path::Path) -> Hidden {
        std::fs::read_to_string(path)
            .ok()
            .filter(|t| t.len() <= 64 * 1024)
            .map(|t| Self::parse(&t))
            .unwrap_or_default()
    }

    /// Best effort: a screen that cannot write keeps it until it restarts.
    pub fn save(&self, path: &std::path::Path) -> std::io::Result<()> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(path, self.to_text())
    }
}

/// How large the pictures stand in Icons, five steps (owner, 2026-12-25):
/// width and height of a tile. Kept by the screen itself, next to its other
/// choices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TileSize(u8);

impl Default for TileSize {
    fn default() -> Self {
        TileSize(2)
    }
}

impl TileSize {
    pub const MOST: u8 = 4;

    pub fn new(step: u8) -> Self {
        TileSize(step.min(Self::MOST))
    }

    pub fn step(self) -> u8 {
        self.0
    }

    /// `choosing`: the words above and the bar below the photos take room,
    /// so the usual size is a little smaller (demo 0.42).
    pub fn tile(self, choosing: bool) -> (i32, i32) {
        match self.0 {
            0 => (112, 75),
            1 => (140, 93),
            2 if choosing => (150, 92),
            2 => (168, 112),
            3 => (224, 149),
            _ => (300, 200),
        }
    }

    pub fn path(prefs: &std::path::Path) -> std::path::PathBuf {
        prefs.with_file_name("files-size")
    }

    pub fn load(path: &std::path::Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|t| t.trim().parse().ok())
            .map_or_else(Self::default, Self::new)
    }

    /// Best effort, as [`Hidden::save`].
    pub fn save(self, path: &std::path::Path) -> std::io::Result<()> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(path, self.0.to_string())
    }
}

/// Where an arrow key goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    Left,
    Right,
    Up,
    Down,
    First,
    Last,
}

/// The row a key goes to from row `at` of `n`; `None`: it stays. `cols`:
/// so many stand beside each other (Icons), 0: they stand in a list, where
/// left and right lead nowhere. With nothing chosen, the first one.
pub fn step(n: u32, cols: u32, at: Option<u32>, way: Way) -> Option<u32> {
    let last = n.checked_sub(1)?;
    let Some(at) = at.map(|a| a.min(last)) else {
        return Some(if way == Way::Last { last } else { 0 });
    };
    let by = cols.max(1);
    let to = match way {
        Way::Left if cols > 0 => at.checked_sub(1)?,
        Way::Right if cols > 0 => at + 1,
        Way::Left | Way::Right => return None,
        Way::Up => at.checked_sub(by)?,
        // Below is a row that is not full: its last one.
        Way::Down if at + by > last && at / by < last / by => last,
        Way::Down => at + by,
        Way::First => 0,
        Way::Last => last,
    };
    (to <= last && to != at).then_some(to)
}

/// The words for the folder `name` inside `path`: a day inside its year and
/// month is only the day (owner 2026-12-25: "31" in 2026 > 10). On the disk
/// it keeps its whole date, which tells what it is wherever it is copied.
pub fn folder_words<'a>(path: &[String], name: &'a str) -> &'a str {
    match path {
        [.., y, m] if y.len() == 4 && m.len() == 2 => name
            .strip_prefix(y.as_str())
            .and_then(|r| r.strip_prefix('-'))
            .and_then(|r| r.strip_prefix(m.as_str()))
            .and_then(|r| r.strip_prefix('-'))
            .filter(|d| d.len() == 2 && d.bytes().all(|b| b.is_ascii_digit()))
            .unwrap_or(name),
        _ => name,
    }
}

/// The crumbs above the rows: each open folder with the path it opens
/// ("Files" itself is the first, with none).
pub fn crumbs(q: &Query) -> Vec<(String, Vec<String>)> {
    (0..q.path.len())
        .map(|i| {
            let words = folder_words(&q.path[..i], &q.path[i]);
            (words.to_string(), q.path[..=i].to_vec())
        })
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
    "files3.cut",
    "files3.n.photos",
    "files3.n.photos.one",
    "files3.n.files",
    "files3.n.files.one",
    "files3.sort.selected",
    "files3.sort.pick",
    "files3.sort.all",
    "files3.sort.clear",
    "files3.sort.tag",
    "files3.sort.move",
    "files3.sort.undo",
    "files3.sort.undone",
    "files3.sort.close",
    "files3.sort.mark",
    "files3.sort.most",
    "files3.other.info.title",
    "files3.other.info.title.one",
    "files3.other.info",
    "files3.other.none",
    "files3.move.title",
    "files3.move.sub",
    "files3.move.folder",
    "files3.move.own",
    "files3.move.go",
    "files3.move.done",
    "files3.move.nophone",
    "files3.tag.title",
    "files3.tag.sub",
    "files3.tag.own",
    "files3.tag.go",
    "files3.tag.done",
    "files3.tag.family",
    "files3.tag.work",
    "files3.tag.holiday",
    "files3.tag.receipts",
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
    "files3.sort.name.up",
    "files3.sort.name.down",
    "files3.sort.date.new",
    "files3.sort.date.old",
    "files3.sort.size.large",
    "files3.sort.size.small",
    "files3.sort.kind.line",
    "files3.size",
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
    "files3.columns",
    "files3.view",
    "files3.pane",
    "files3.text.hide",
    "files3.text.show",
    "files3.text.tip",
    "files3.play",
    "files3.pane.pick",
    "files3.info",
    "files3.info.tip",
    "files3.info.title",
    "files3.info.details",
    "files3.info.device",
    "files3.info.location",
    "files3.info.archive",
    "files3.info.noplace",
    "files3.ql.hint.video",
    "files3.smart.help",
    "files3.smart.spoken",
    "files3.novideo",
    "files3.info.show",
    "files3.info.hide",
    "files3.info.close",
    "files3.full",
    "files3.edit",
    "files3.edit.done",
    "files3.edit.tip",
    "files3.edit.note",
    "files3.bin",
    "files3.bin.sub",
    "files3.bin.empty",
    "files3.bin.none",
    "files3.bin.none.sub",
    "files3.bin.status",
    "files3.bin.status.one",
    "files3.bin.status.of",
    "files3.bin.left",
    "files3.bin.left.one",
    "files3.bin.restore",
    "files3.bin.restored",
    "files3.bin.phone",
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Texts;

    fn names(p: &[&str]) -> Vec<String> {
        p.iter().map(|p| p.to_string()).collect()
    }

    #[test]
    fn a_growing_list_keeps_the_rows_more_brought() {
        let page = |ids: &[&str], all: u64, next: u64, more: bool| {
            let files: Vec<Value> = ids.iter().map(|i| json!({"id": i, "name": i})).collect();
            Shown::read(&json!({"files": files, "all": all, "next": next, "more": more}))
        };
        let old = page(&["a", "b", "c", "d"], 4, 4, false);
        let mut same = page(&["a", "b"], 9, 2, true);
        same.keep_more_of(&old);
        assert_eq!(same.files.len(), 4);
        assert_eq!((same.all, same.next, same.more), (9, 4, true));
        // Something new came in between: read anew.
        let mut new = page(&["a", "x"], 9, 2, true);
        new.keep_more_of(&old);
        assert_eq!((new.files.len(), new.next), (2, 2));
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
        let s = side(&names(&["Pixel", "Canon"]), &names(&["phone"]), &q);
        assert_eq!(
            (s.devices[0].kind.as_deref(), s.devices[1].kind.as_deref()),
            (Some("phone"), None)
        );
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
    fn the_arrows_go_by_rows() {
        use Way::*;
        let go = |at, w| step(14, 6, Some(at), w);
        assert_eq!(go(0, Right), Some(1));
        assert_eq!(go(1, Left), Some(0));
        assert_eq!(go(1, Down), Some(7));
        assert_eq!(go(7, Up), Some(1));
        assert_eq!(go(3, Up), None, "the first row stays");
        assert_eq!(go(7, Down), Some(13));
        assert_eq!(go(10, Down), Some(13), "the row below is shorter");
        assert_eq!(go(13, Down), None);
        assert_eq!(go(13, Right), None);
        assert_eq!(go(4, Last), Some(13));
        assert_eq!(step(14, 6, None, Down), Some(0));
        assert_eq!(step(0, 6, None, Down), None);
        assert_eq!(step(5, 0, Some(2), Down), Some(3));
        assert_eq!(step(5, 0, Some(2), Right), None);
    }

    #[test]
    fn a_day_inside_its_month_is_only_the_day() {
        let at = |p: &[&str]| p.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let month = at(&["Files from devices", "HERO9 Black", "2026", "10"]);
        assert_eq!(folder_words(&month, "2026-10-31"), "31");
        assert_eq!(folder_words(&month, "2026-11-01"), "2026-11-01");
        assert_eq!(folder_words(&month, "2026-10-31 trip"), "2026-10-31 trip");
        assert_eq!(folder_words(&at(&["2026"]), "2026-10-31"), "2026-10-31");
        assert_eq!(folder_words(&[], "10"), "10");
        let mut path = month;
        path.push("2026-10-31".into());
        let q = Query {
            path: path.clone(),
            ..Default::default()
        };
        assert_eq!(crumbs(&q).last(), Some(&("31".to_string(), path)));
    }

    #[test]
    fn side_list_and_crumbs() {
        let mut q = Query::default();
        let on = |q: &Query| -> Vec<String> {
            let s = side(&names(&["Pixel"]), &[], q);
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

    fn item(name: &str, kind: FileType) -> FileItem {
        FileItem {
            name: name.into(),
            kind,
            size_bytes: 4_200_000,
            day: "2026-12-10".into(),
            device: "Bill's Pixel".into(),
            folder: names(&["Photos", "Bill's Pixel", "2026", "12"]),
            key: json!({"gallery": "x"}),
            id: name.into(),
            tags: Vec::new(),
            usual: "Other".into(),
        }
    }

    #[test]
    fn photos_are_chosen_to_be_moved_or_tagged() {
        let shot = |n: &str| FileItem {
            usual: "Screenshots".into(),
            ..item(n, FileType::Photo)
        };
        let (a, b, c) = (shot("a"), shot("b"), item("c", FileType::Video));
        let mut page = Shown {
            files: vec![a.clone(), b.clone(), c.clone()],
            all: 3,
            ..Shown::default()
        };
        let mut m = Marks::default();
        assert!(m.flip(&a) && m.flip(&b) && m.has("a") && !m.has("c"));
        assert_eq!((m.count(3), m.photos(&page)), (2, true));
        assert_eq!(m.usual(&page), "Screenshots");
        assert_eq!(m.picked(), json!({"files": ["a", "b"]}));
        m.flip(&c);
        assert_eq!((m.usual(&page).as_str(), m.photos(&page)), ("", false));
        m.flip(&a);
        assert!(!m.has("a"));

        // All of them, also those not on the page yet, less one.
        let mut q = Query::default();
        q.toggle_device(OTHER_FILES);
        let mut m = Marks::all(&q);
        assert!(m.has("c") && m.flip(&c) && !m.has("c"));
        assert_eq!((m.count(3), m.photos(&page)), (2, true));
        assert_eq!(m.usual(&page), "Screenshots");
        assert_eq!(
            m.picked(),
            json!({"groups": [q.ask(0)], "except": [["c", 1]]})
        );
        page.more = true;
        assert_eq!((m.usual(&page).as_str(), m.photos(&page)), ("", false));

        // Not a file of a disk, and not too many.
        let disk = FileItem {
            key: json!({"at": ["x"]}),
            ..a.clone()
        };
        assert!(a.sortable() && !disk.sortable());
        let mut m = Marks::default();
        for n in 0..MOST_MARKS {
            assert!(m.flip(&shot(&n.to_string())));
        }
        assert!(!m.flip(&a) && !m.has("a"));
    }

    #[test]
    fn the_size_of_the_pictures_is_kept() {
        let d = std::env::temp_dir().join(format!("alp-files-size-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let p = TileSize::path(&d.join("screen.json"));
        assert_eq!(TileSize::load(&p), TileSize::default());
        assert_eq!(TileSize::default().tile(false), (168, 112));
        TileSize::new(4).save(&p).unwrap();
        assert_eq!(TileSize::load(&p).step(), 4);
        for bad in ["", "x", "-1", "900"] {
            std::fs::write(&p, bad).unwrap();
            assert_eq!(TileSize::load(&p), TileSize::default(), "{bad}");
        }
        std::fs::write(&p, "9").unwrap();
        assert_eq!(TileSize::load(&p).step(), TileSize::MOST);
        let wide: Vec<i32> = (0..=4).map(|n| TileSize::new(n).tile(false).0).collect();
        assert!(wide.windows(2).all(|w| w[0] < w[1]));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn only_a_phones_page_and_other_files_sort() {
        let page = Shown {
            devices: names(&["Pixel", "EOS", OTHER_FILES]),
            device_kinds: names(&["phone", "camera", "phone"]),
            device_files: vec![4, 5, 6],
            ..Shown::default()
        };
        let at = |p: &[&str]| Query {
            path: names(p),
            ..Query::default()
        };
        assert!(page.sorts(&at(&[DEVICES, "Pixel", "2026"])));
        assert!(!page.sorts(&at(&[DEVICES, "EOS"])));
        assert!(!page.sorts(&at(&[DEVICES])) && !page.sorts(&at(&["Photos", "Pixel"])));
        // Emptied: it still stands there while it is open.
        assert!(Shown::default().sorts(&at(&[DEVICES, OTHER_FILES])));
        assert!(at(&[DEVICES, OTHER_FILES]).other_files());
        assert_eq!(page.device_count("EOS"), Some(5));
        // Other files has no folders to switch from.
        let mut q = Query::default();
        q.toggle_device(OTHER_FILES);
        q.toggle_device(OTHER_FILES);
        assert_eq!((q.device.is_none(), q.other_files()), (true, true));
        q.toggle_device("Pixel");
        q.toggle_device("Pixel");
        assert!(page.sorts(&q));
    }

    #[test]
    fn tags_in_use_come_after_the_suggested_ones() {
        let t = Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap();
        assert_eq!(
            tag_choices(&t, &names(&["Work", "Garden"])),
            ["Family", "Work", "Holiday", "Receipts", "Garden"]
        );
        assert_eq!(how_many(&t, 1, true), "1 photo");
        assert_eq!(how_many(&t, 5, false), "5 files");
    }

    #[test]
    fn the_recycle_bin_list_is_read() {
        let v = json!({"items": [
            {"id": "a", "name": "VID.mp4", "kind": "video", "size_bytes": 9,
             "device": "Pixel 9", "days_left": 151},
            {"name": "no id"},
            {"id": "b", "name": "IMG.jpg", "kind": "photo", "device": ""}
        ]});
        let l = BinItem::read(&v);
        assert_eq!(l.len(), 2);
        assert_eq!(
            (l[0].kind, l[0].days_left, l[0].size_bytes),
            (FileType::Video, 151, 9)
        );
        assert_eq!((l[1].kind, l[1].device.as_str()), (FileType::Photo, ""));
        assert!(BinItem::read(&json!({})).is_empty());
    }

    #[test]
    fn the_side_list_can_be_edited() {
        let s = side(&names(&["Laptop", "Pixel"]), &[], &Query::default());
        let mut h = Hidden::default();
        assert_eq!(Hidden::key(&s.favorites[0]), None);
        h.flip(&s.favorites[1]);
        h.flip(&s.devices[0]);
        assert!(h.has(&s.favorites[1]) && h.has(&s.devices[0]) && !h.has(&s.devices[1]));
        let again = Hidden::parse(&h.to_text());
        assert_eq!(again, h);
        assert_eq!(
            again.0.iter().cloned().collect::<Vec<_>>(),
            ["dev:Laptop", "fav:Photos"]
        );
        h.flip(&s.devices[0]);
        assert!(!h.has(&s.devices[0]));
        assert_eq!(Hidden::parse("nonsense"), Hidden::default());
        let dir = std::env::temp_dir().join(format!("alp-hidden-{}", std::process::id()));
        let file = Hidden::path(&dir.join("prefs.json"));
        h.save(&file).unwrap();
        assert_eq!(Hidden::load(&file), h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_information_panel() {
        let t = Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap();
        let facts = Facts::read(&json!({"width": 4032, "height": 3024, "camera": "Pixel 8",
            "f_number": 1.7, "exposure": "1/320", "iso": 50, "city": "Dor",
            "country": "Israel", "seconds": null}));
        let i = Info::of(
            &t,
            &item("IMG_2041.JPG", FileType::Photo),
            &facts,
            Some("phone"),
        );
        let rows = |v: &[(String, String)]| {
            v.iter()
                .map(|(a, b)| format!("{a}: {b}"))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            rows(&i.details),
            [
                "Kind: JPEG image",
                "Size: 4.2 MB",
                "Dimensions: 4032 × 3024 · 12 MP",
                "Date: 10 December 2026"
            ]
        );
        assert_eq!(
            rows(&i.device),
            [
                "Device: Bill's Pixel",
                "Type: Phone",
                "Camera: Pixel 8 · f/1.7 · 1/320 s · ISO 50"
            ]
        );
        assert_eq!(i.place.as_deref(), Some("Dor, Israel"));
        assert_eq!(i.path, "Photos/Bill's Pixel/2026/12/IMG_2041.JPG");
        let mut v = item("GOPR0231.mp4", FileType::Video);
        v.device = OTHER_FILES.into();
        let i = Info::of(
            &t,
            &v,
            &Facts::read(&json!({"seconds": 95.4, "width": 3840, "height": 2160})),
            Some("phone"),
        );
        assert!(rows(&i.details).contains(&"Duration: 1:35".to_string()));
        assert!(rows(&i.details).contains(&"Dimensions: 3840 × 2160".to_string()));
        assert_eq!(
            rows(&i.device)[1],
            "Type: Phone (model not stored in the file)"
        );
        assert_eq!(i.place, None);
        assert_eq!(long_day(&t, "2026-08-02"), "2 August 2026");
        assert_eq!(long_day(&t, "No date"), "No date");
        assert_eq!(
            item("a.pdf", FileType::Document).kind_key(),
            "files3.kind.pdf"
        );
        assert_eq!(
            item("a.cr3", FileType::Photo).kind_key(),
            "files3.kind.photo"
        );
        assert_eq!(Facts::read(&json!({})), Facts::default());
    }

    #[test]
    fn every_text_exists() {
        let t = Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap();
        for k in KEYS {
            assert!(t.get(k).is_some(), "{k}");
        }
        for m in 1..=12 {
            assert!(t.get(&format!("files3.month.{m}")).is_some());
        }
        for k in [
            "jpeg", "png", "heic", "pdf", "sheet", "audio", "archive", "photo", "video",
        ] {
            assert!(t.get(&format!("files3.kind.{k}")).is_some(), "{k}");
        }
        for k in [
            "phone",
            "phone.other",
            "camera",
            "camera.other",
            "action",
            "computer",
        ] {
            assert!(t.get(&format!("files3.type.{k}")).is_some(), "{k}");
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
