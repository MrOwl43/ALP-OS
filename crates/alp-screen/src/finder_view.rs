// SPDX-License-Identifier: AGPL-3.0-or-later
//! The finder (demo 0.70; ADR 0110): one page for the files of the archive,
//! its recycle bin and the Secret folder, and for what Import and Export
//! choose from. Pure model, no GTK: where the person is, how the files show,
//! what alpd is asked for and every word about it.
//!
//! Names of files, folders and devices are the archive's own and may come
//! from any disk or phone: the page shows them as plain text only.

use std::ops::Range;

use serde_json::{Map, Value, json};

use crate::files_view::{FileType, kind_key, long_day};
use crate::i18n::Texts;

pub mod info;
pub mod menus;
pub mod pick;
pub mod room;
pub mod rows;
pub mod side;

/// The places every archive has.
pub const ALL: &str = "all";
pub const FAVOURITES: &str = "favourites";
pub const ARCHIVE: &str = "archive";
pub const BIN: &str = "bin";
/// Photos that suit a background, as smart search finds them.
pub const BEST: &str = "best";

/// Deleted files stay this many days, and from here on their age is red.
pub const BIN_DAYS: u64 = 120;
const SOON: u64 = 14;

/// What the finder is used for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Source {
    Files,
    /// The open Secret folder.
    Secret,
    /// A disk to copy from.
    Import,
    /// The archive, to copy to a disk.
    Export,
    /// The open Secret folder, to copy to a disk.
    SecretOut,
    /// The archive, to choose photos and folders of photos.
    Photo,
}

impl Source {
    /// Files are ticked onto a list that stays while the person looks
    /// elsewhere.
    pub fn cart(self) -> bool {
        matches!(self, Self::Import | Self::Export | Self::SecretOut)
    }

    /// What is ticked stays while the person looks elsewhere.
    pub fn keeps(self) -> bool {
        self.cart() || self == Self::Photo
    }

    /// It shows files of the Secret folder.
    pub fn secret(self) -> bool {
        matches!(self, Self::Secret | Self::SecretOut)
    }

    /// The archive's own places are in the side menu.
    pub fn archive(self) -> bool {
        matches!(self, Self::Files | Self::Export | Self::Photo)
    }

    /// "14 files", and where only photos show "14 photos".
    pub fn count(self, t: &Texts, n: u64) -> String {
        match self {
            Self::Photo => many(t, "files3.n.photos", n),
            _ => files(t, n),
        }
    }

    /// Where alpd answers: what the page shows, how much is chosen, and the
    /// numbers of the files between two clicks.
    pub fn list(self) -> &'static str {
        match self {
            Self::Secret | Self::SecretOut => "live/secret/list",
            Self::Import => "live/media/import/list",
            _ => "live/files/list",
        }
    }

    pub fn chosen(self) -> &'static str {
        match self {
            Self::Secret | Self::SecretOut => "live/secret/chosen",
            Self::Import => "live/media/import/chosen",
            _ => "live/files/chosen",
        }
    }

    pub fn ids(self) -> &'static str {
        match self {
            Self::Secret | Self::SecretOut => "live/secret/ids",
            Self::Import => "live/media/import/ids",
            _ => "live/files/ids",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Gallery,
    Folders,
}

/// How folders show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Icons,
    List,
    Columns,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    Date,
    Name,
    Kind,
    Size,
}

impl Order {
    pub const ALL: [Order; 4] = [Self::Date, Self::Name, Self::Kind, Self::Size];

    pub fn word(self) -> &'static str {
        match self {
            Self::Date => "date",
            Self::Name => "name",
            Self::Kind => "kind",
            Self::Size => "size",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Date => "files3.sort.date",
            Self::Name => "files3.sort.name",
            Self::Kind => "files3.sort.kind",
            Self::Size => "files3.sort.size",
        }
    }

    /// The words of one direction: newest, largest and Z first, or the other
    /// way round.
    pub fn way(self, down: bool) -> &'static str {
        match (self, down) {
            (Self::Date, true) => "files3.sort.new",
            (Self::Date, false) => "files3.sort.old",
            (Self::Size, true) => "files3.sort.large",
            (Self::Size, false) => "files3.sort.small",
            (_, true) => "files3.sort.za",
            (_, false) => "files3.sort.az",
        }
    }

    /// Which direction an order starts with.
    pub fn down(self) -> bool {
        matches!(self, Self::Date | Self::Size)
    }
}

/// The filters beside the search; each is a word alpd offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    Kind,
    Device,
    Year,
    Format,
    Tag,
}

impl Filter {
    pub const ALL: [Filter; 5] = [
        Self::Kind,
        Self::Device,
        Self::Year,
        Self::Format,
        Self::Tag,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Kind => "files3.f.type",
            Self::Device => "files3.f.device",
            Self::Year => "files3.f.year",
            Self::Format => "files3.f.format",
            Self::Tag => "files3.f.tag",
        }
    }

    fn word(self) -> &'static str {
        match self {
            Self::Kind => "kind",
            Self::Device => "device",
            Self::Year => "year",
            Self::Format => "format",
            Self::Tag => "tag",
        }
    }

    /// The words of one choice.
    pub fn say(self, t: &Texts, word: &str) -> String {
        match self {
            Self::Kind => t.t(FileType::from_word(word).label_key()),
            Self::Format => word.to_uppercase(),
            _ => word.to_string(),
        }
    }
}

/// Where the person was, for Back and Forward.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spot {
    pub place: String,
    pub path: Vec<String>,
    pub view: View,
    pub search: String,
}

/// The slider for the size of the pictures.
pub const SMALLEST: i32 = 90;
pub const LARGEST: i32 = 260;

#[derive(Debug, Clone, PartialEq)]
pub struct State {
    pub source: Source,
    /// A word of alpd's places; in Import the disk.
    pub place: String,
    /// The open folder below the place.
    pub path: Vec<String>,
    pub view: View,
    pub look: Look,
    pub order: Order,
    pub down: bool,
    pub search: String,
    /// Search everything, not only the open folder.
    pub everywhere: bool,
    pub smart: bool,
    pub filters: [Option<String>; 5],
    /// Only wide pictures, or only tall ones, among the best backgrounds.
    pub wide: Option<bool>,
    pub size: i32,
    pub behind: Vec<Spot>,
    pub ahead: Vec<Spot>,
    /// The folder the columns go down to, from `path` on.
    pub deep: Option<Vec<String>>,
}

impl State {
    pub fn new(source: Source) -> Self {
        State {
            source,
            place: ALL.into(),
            path: Vec::new(),
            view: View::Folders,
            look: Look::Icons,
            order: Order::Date,
            down: true,
            search: String::new(),
            everywhere: false,
            smart: true,
            filters: Default::default(),
            wide: None,
            size: 150,
            behind: Vec::new(),
            ahead: Vec::new(),
            deep: None,
        }
    }

    pub fn in_bin(&self) -> bool {
        self.place == BIN && self.source == Source::Files
    }

    pub fn searching(&self) -> bool {
        !self.search.trim().is_empty()
    }

    pub fn filtered(&self) -> bool {
        self.filters.iter().any(Option::is_some)
    }

    /// The columns show a tree, and a search has none.
    pub fn columns(&self) -> bool {
        self.view == View::Folders && self.look == Look::Columns && !self.searching()
    }

    fn spot(&self) -> Spot {
        Spot {
            place: self.place.clone(),
            path: self.path.clone(),
            view: self.view,
            search: self.search.clone(),
        }
    }

    fn stand(&mut self, s: Spot) {
        (self.place, self.path, self.view, self.search) = (s.place, s.path, s.view, s.search);
        self.deep = None;
    }

    /// A new place; Back returns here.
    fn leave(&mut self) {
        /// More than anyone goes back.
        const KEPT: usize = 200;
        self.behind.push(self.spot());
        if self.behind.len() > KEPT {
            self.behind.remove(0);
        }
        self.ahead.clear();
        self.deep = None;
    }

    /// A place of the side menu: all of it, without the old search and
    /// filters.
    pub fn visit(&mut self, place: &str) {
        self.leave();
        self.place = place.into();
        self.path.clear();
        self.search.clear();
        self.everywhere = false;
        self.filters = Default::default();
        self.wide = None;
        if place == BEST {
            self.view = View::Gallery;
        }
        if self.source == Source::Photo {
            // Folders stand under all photos and under a device; what a star
            // or a tag brings together stands side by side.
            self.view = if place == ALL || self.device().is_some() {
                View::Folders
            } else {
                View::Gallery
            };
        }
    }

    /// Is the page at this entry of the side menu? In the chooser a device is
    /// a folder like any other, and what was found is nowhere.
    pub fn stands_at(&self, place: &str) -> bool {
        if self.source != Source::Photo {
            return self.place == place;
        }
        let here = match (self.place.as_str(), self.path.first()) {
            (ALL, Some(d)) => format!("device:{d}"),
            (p, _) => p.to_string(),
        };
        here == place && !self.searching()
    }

    /// The chooser: what is above the open folder. Nothing is above all
    /// photos, a tag or what was found.
    pub fn above(&self) -> Option<Step> {
        match self.path.len() {
            _ if self.searching() => None,
            0 => self.device().map(|_| Step::Everything),
            n => Some(Step::Up(n - 1)),
        }
    }

    pub fn open(&mut self, path: Vec<String>) {
        self.leave();
        self.path = path;
        self.search.clear();
    }

    /// The folder above, or where the person came from.
    pub fn up(&mut self) -> bool {
        if self.path.is_empty() {
            return self.back();
        }
        let mut p = self.path.clone();
        p.pop();
        self.open(p);
        true
    }

    pub fn back(&mut self) -> bool {
        let Some(s) = self.behind.pop() else {
            return false;
        };
        self.ahead.push(self.spot());
        self.stand(s);
        true
    }

    pub fn forward(&mut self) -> bool {
        let Some(s) = self.ahead.pop() else {
            return false;
        };
        self.behind.push(self.spot());
        self.stand(s);
        true
    }

    /// A press on the head of a column of the list: this order, and the other
    /// way round when it is on already.
    pub fn order_by(&mut self, o: Order) {
        self.down = if self.order == o {
            !self.down
        } else {
            o.down()
        };
        self.order = o;
    }

    pub fn set_order(&mut self, o: Order) {
        if self.order != o {
            (self.order, self.down) = (o, o.down());
        }
    }

    pub fn filter(&self, f: Filter) -> Option<&str> {
        self.filters[f as usize].as_deref()
    }

    pub fn set_filter(&mut self, f: Filter, word: Option<String>) {
        self.filters[f as usize] = word;
    }

    /// The place, the folder and what narrows them: what a choice of "all of
    /// this" means.
    fn what(&self, path: &[String]) -> Map<String, Value> {
        let mut m = Map::new();
        if self.source != Source::Import {
            m.insert("place".into(), self.place.as_str().into());
        }
        if !path.is_empty() {
            m.insert("path".into(), json!(path));
        }
        if self.searching() {
            m.insert("search".into(), self.search.trim().into());
            if self.everywhere {
                m.insert("everywhere".into(), true.into());
            }
            if self.smart && self.source != Source::Import {
                m.insert("smart".into(), true.into());
            }
        }
        for f in Filter::ALL {
            if let Some(w) = self.filter(f) {
                m.insert(f.word().into(), w.into());
            }
        }
        if let Some(wide) = self.wide {
            m.insert("way".into(), if wide { "wide" } else { "tall" }.into());
        }
        if self.source == Source::Photo {
            m.insert(Filter::Kind.word().into(), FileType::Photo.word().into());
        }
        m
    }

    /// Everything the page shows, folders with all that is in them.
    pub fn group(&self) -> Value {
        let mut m = self.what(&self.path);
        if self.view == View::Gallery {
            m.insert("pictures".into(), true.into());
        }
        Value::Object(m)
    }

    /// Everything in the folder `path` that the filters leave.
    pub fn folder(&self, path: &[String]) -> Value {
        Value::Object(self.what(path))
    }

    /// The pictures of one day (`2026-12-10`), month (`2026-12`), or without
    /// a day (empty).
    pub fn days(&self, day: &str) -> Value {
        let mut m = self.what(&self.path);
        m.insert("pictures".into(), true.into());
        let (key, word) = match day.len() {
            0 => ("day", "none"),
            7 => ("month", day),
            _ => ("day", day),
        };
        m.insert(key.into(), word.into());
        Value::Object(m)
    }

    /// The question for the folder `path` (the open one, or a column's).
    pub fn ask(&self, path: &[String]) -> Value {
        let mut m = self.what(path);
        m.insert(
            "view".into(),
            match self.view {
                View::Gallery => "gallery",
                View::Folders => "folders",
            }
            .into(),
        );
        m.insert("sort".into(), self.order.word().into());
        // Newest and largest first, Z to A.
        m.insert("back".into(), self.down.into());
        Value::Object(m)
    }

    /// Can the open folder take a new folder and files that are pasted? The
    /// other places only show some of the files.
    pub fn takes(&self) -> bool {
        self.source == Source::Files
            && !self.searching()
            && (self.place == ALL || self.device().is_some())
    }

    /// The name of the place, and in a device's the name of all devices.
    pub fn place_words(&self, t: &Texts, disk: Option<&str>) -> String {
        if self.source == Source::Import {
            return disk.map_or_else(|| t.t("import3.title"), str::to_string);
        }
        if self.source.secret() {
            return t.t("files3.secret");
        }
        match self.place.split_once(':') {
            None => t.t(match self.place.as_str() {
                FAVOURITES => "files3.favourites",
                ARCHIVE => "files3.archive",
                BIN => "files3.bin",
                BEST => "files3.best",
                _ if self.source == Source::Photo => "files3.choose.all",
                _ => "files3.all",
            }),
            Some(("kind", k)) => t.t(FileType::from_word(k).label_key()),
            Some(("tag", x)) if self.source == Source::Photo => x.into(),
            Some(("tag", x)) => t.fill("files3.tag.place", &[("tag", x)]),
            Some(_) if self.source == Source::Photo => t.t("files3.choose.all"),
            Some(_) => t.t("files3.from_devices"),
        }
    }

    /// The way to the open folder; the last one is where the person is.
    pub fn crumbs(&self, t: &Texts, disk: Option<&str>) -> Vec<Crumb> {
        if self.source == Source::Photo && self.searching() {
            return vec![Crumb {
                words: t.t("files3.choose.found"),
                to: Step::Up(0),
            }];
        }
        let device = self.device();
        let mut v = vec![Crumb {
            words: self.place_words(t, disk),
            to: if device.is_some() {
                Step::Everything
            } else {
                Step::Up(0)
            },
        }];
        v.extend(device.map(|d| Crumb {
            words: d.into(),
            to: Step::Up(0),
        }));
        v.extend(self.path.iter().enumerate().map(|(n, p)| Crumb {
            words: p.clone(),
            to: Step::Up(n + 1),
        }));
        v
    }

    /// The device the side menu opened.
    pub fn device(&self) -> Option<&str> {
        (self.source != Source::Import)
            .then(|| self.place.strip_prefix("device:"))
            .flatten()
    }

    /// The name of what is open, over the numbers about it.
    pub fn here(&self, t: &Texts, disk: Option<&str>) -> String {
        self.path
            .last()
            .cloned()
            .or_else(|| self.device().map(str::to_string))
            .unwrap_or_else(|| self.place_words(t, disk))
    }

    /// Where the page was scrolled to belongs to this.
    pub fn whereabouts(&self) -> String {
        json!([
            self.place,
            self.path,
            self.view as u8,
            self.look as u8,
            self.search
        ])
        .to_string()
    }
}

/// `1 photo chosen`, `12 photos chosen`.
pub fn count_photos(t: &Texts, key: &str, n: u64) -> String {
    t.fill(key, &[("what", &many(t, "files3.n.photos", n))])
}

/// One word of the way, and where a press leads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Crumb {
    pub words: String,
    pub to: Step,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// All files of the archive.
    Everything,
    /// The first `n` folders of the open path.
    Up(usize),
}

/// A file as the page shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct File {
    /// Its number for alpd: 16 hex digits.
    pub id: String,
    pub name: String,
    pub kind: FileType,
    pub bytes: u64,
    /// `2026-12-10`, or empty.
    pub day: String,
    pub device: String,
    pub folder: Vec<String>,
    pub tags: Vec<String>,
    pub favourite: bool,
    pub archived: bool,
    /// In the recycle bin.
    pub days_left: Option<u64>,
    /// It was pasted into this folder; its own is another one.
    pub copy: bool,
    /// For a picture of it.
    pub key: Value,
    /// The photo whose small picture shows it, when that is another.
    pub small: Option<String>,
    /// The folder a phone's app would put it in.
    pub usual: String,
    /// It was chosen when alpd was asked.
    pub on: bool,
}

fn word(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or_default().to_string()
}

fn words(v: &Value) -> Vec<String> {
    (v.as_array().into_iter().flatten())
        .filter_map(|x| x.as_str().map(str::to_string))
        .collect()
}

impl File {
    /// `None`: its place on the list is empty by now.
    pub fn read(v: &Value) -> Option<File> {
        let id = word(v, "id");
        (!id.is_empty()).then(|| File {
            id,
            name: word(v, "name"),
            kind: FileType::from_word(v["kind"].as_str().unwrap_or_default()),
            bytes: v["size_bytes"].as_u64().unwrap_or(0),
            day: word(v, "day"),
            device: word(v, "device"),
            folder: words(&v["folder"]),
            tags: words(&v["tags"]),
            favourite: v["favourite"] == true,
            archived: v["archived"] == true,
            days_left: v["days_left"].as_u64(),
            copy: v["copy"] == true,
            key: v["key"].clone(),
            small: v["small"].as_str().map(str::to_string),
            usual: word(v, "usual"),
            on: v["on"] == true,
        })
    }

    pub fn picture(&self) -> bool {
        matches!(self.kind, FileType::Photo | FileType::Video)
    }

    /// "JPEG image", "Video", "PDF document".
    pub fn kind_key(&self) -> &'static str {
        kind_key(self.kind, &self.name)
    }

    /// Where it stands on its page, as one line.
    pub fn place(&self) -> String {
        let mut w = self.folder.clone();
        w.push(self.name.clone());
        w.join("/")
    }

    /// The key of its small picture.
    pub fn small_key(&self) -> Value {
        match &self.small {
            Some(id) => json!({"gallery": id}),
            None => self.key.clone(),
        }
    }

    /// The photo service has it, so it can stand under another phone.
    pub fn movable(&self) -> bool {
        self.key["gallery"].is_string() || self.small.is_some()
    }
}

/// A folder as the page shows it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Folder {
    pub name: String,
    pub files: u64,
    pub bytes: u64,
    /// Of its newest file.
    pub day: String,
    /// The person made it.
    pub own: bool,
}

/// How many files, and how much.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Total {
    pub files: u64,
    pub bytes: u64,
    /// By [`FileType::ALL`].
    pub kinds: [u64; 4],
}

impl Total {
    pub fn read(v: &Value) -> Self {
        Total {
            files: v["files"].as_u64().unwrap_or(0),
            bytes: v["bytes"].as_u64().unwrap_or(0),
            kinds: FileType::ALL.map(|k| v["kinds"][k.word()].as_u64().unwrap_or(0)),
        }
    }

    /// "42 files · 742 MB".
    pub fn words(&self, t: &Texts) -> String {
        format!("{} · {}", files(t, self.files), size(self.bytes))
    }
}

/// Everything alpd says at once about a list; its files come in pages.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct List {
    pub number: u64,
    pub folders: Vec<Folder>,
    pub all_folders: usize,
    /// Files in the pages, after the folders.
    pub shown: usize,
    /// Everything below the open folder.
    pub total: Total,
    /// The days of the gallery with their pictures.
    pub days: Vec<(String, usize)>,
    /// The width of each picture to its height.
    pub shapes: Vec<f32>,
    /// What the filters offer, by [`Filter::ALL`].
    pub offers: [Vec<String>; 5],
    /// Smart search is on in the gallery.
    pub smart: bool,
    /// The list still grows: photos so far.
    pub reading: Option<u64>,
}

impl List {
    /// The days of the group that begins with the day at `start`, the places
    /// of their pictures, and its word for alpd: one day, or its whole month.
    /// Pictures without a day are a group of their own.
    pub fn days_of(
        &self,
        start: usize,
        month: bool,
    ) -> Option<(Range<usize>, Range<usize>, String)> {
        let (day, _) = self.days.get(start)?;
        let whole = month && !day.is_empty();
        let word = match whole {
            true => day.get(..7)?,
            false => day,
        };
        let more = |d: &(String, usize)| whole && d.0.starts_with(word);
        let end = start
            + 1
            + self.days[start + 1..]
                .iter()
                .take_while(|d| more(d))
                .count();
        let pictures = |r: Range<usize>| -> usize { self.days[r].iter().map(|d| d.1).sum() };
        let from = pictures(0..start);
        Some((
            start..end,
            from..from + pictures(start..end),
            word.to_string(),
        ))
    }
}

/// The width to the height a letter of `shapes` stands for
/// (`alp_live::filelist::shape`: 94 even steps from 0.35 to 3.5).
fn ratio(letter: u8) -> f32 {
    0.35 * 10f32.powf(f32::from(letter.saturating_sub(b'!').min(93)) / 93.0)
}

pub fn folders(v: &Value) -> Vec<Folder> {
    (v.as_array().into_iter().flatten())
        .map(|f| Folder {
            name: word(f, "name"),
            files: f["files"].as_u64().unwrap_or(0),
            bytes: f["bytes"].as_u64().unwrap_or(0),
            day: word(f, "day"),
            own: f["own"] == true,
        })
        .collect()
}

pub fn page(v: &Value) -> Vec<Option<File>> {
    (v.as_array().into_iter().flatten())
        .map(File::read)
        .collect()
}

impl List {
    pub fn read(v: &Value) -> Self {
        let n = |v: &Value| usize::try_from(v.as_u64().unwrap_or(0)).unwrap_or(0);
        let m = &v["menus"];
        let years = (m["years"].as_array().into_iter().flatten())
            .filter_map(|y| y.as_u64().map(|y| y.to_string()))
            .collect();
        List {
            number: v["list"].as_u64().unwrap_or(0),
            folders: folders(&v["folders"]),
            all_folders: n(&v["all_folders"]),
            shown: n(&v["shown"]),
            total: Total::read(&v["total"]),
            days: (v["days"].as_array().into_iter().flatten())
                .map(|d| (d[0].as_str().unwrap_or_default().to_string(), n(&d[1])))
                .collect(),
            shapes: (v["shapes"].as_str().unwrap_or_default().bytes())
                .map(ratio)
                .collect(),
            offers: [
                words(&m["kinds"]),
                words(&m["devices"]),
                years,
                words(&m["formats"]),
                words(&m["tags"]),
            ],
            smart: v["smart"] == true,
            reading: v["reading"].as_u64(),
        }
    }

    /// Nothing to show here.
    pub fn empty(&self) -> bool {
        self.all_folders == 0 && self.shown == 0
    }
}

/// "0.3 MB" is "300 KB", and from 100 on the tenth is left out: "742 MB",
/// "10.5 MB", "1.2 GB".
pub fn size(bytes: u64) -> String {
    let mb = bytes as f64 / 1e6;
    let tenth = |n: f64| {
        let w = format!("{n:.1}");
        w.strip_suffix(".0").map_or(w.clone(), str::to_string)
    };
    if bytes == 0 {
        "0 KB".into()
    } else if mb < 1.0 {
        format!("{} KB", ((mb * 1000.0).round() as u64).clamp(1, 999))
    } else if mb < 99.95 {
        format!("{} MB", tenth(mb))
    } else if mb < 999.5 {
        format!("{mb:.0} MB")
    } else if mb < 999_950.0 {
        format!("{:.1} GB", mb / 1000.0)
    } else {
        format!("{:.1} TB", mb / 1e6)
    }
}

/// "1,234".
pub fn number(n: u64) -> String {
    let d = n.to_string();
    let mut out = String::with_capacity(d.len() + d.len() / 3);
    for (i, c) in d.chars().enumerate() {
        if i > 0 && (d.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// "1 file", "1,234 files".
pub fn files(t: &Texts, n: u64) -> String {
    many(t, "files3.n.files", n)
}

/// The words of `key` for `n`, and of `key.one` for exactly one.
pub fn many(t: &Texts, key: &str, n: u64) -> String {
    if n == 1 {
        t.t(&format!("{key}.one"))
    } else {
        t.fill(key, &[("n", &number(n))])
    }
}

/// "10 December 2026", or "No date".
pub fn day(t: &Texts, d: &str) -> String {
    if d.is_empty() {
        t.t("files3.nodate")
    } else {
        long_day(t, d)
    }
}

/// "December 2026" over the days of a month, "10 December" over one day.
pub fn month(t: &Texts, d: &str) -> String {
    match d.get(..7).and_then(|m| m.split_once('-')) {
        Some((y, m)) => t.fill(
            "files3.month",
            &[
                (
                    "month",
                    &t.t(&format!("files3.month.{}", m.trim_start_matches('0'))),
                ),
                ("y", y),
            ],
        ),
        None => t.t("files3.nodate"),
    }
}

pub fn short_day(t: &Texts, d: &str) -> String {
    let whole = day(t, d);
    match whole.rsplit_once(' ') {
        Some((first, y)) if d.len() == 10 && y.len() == 4 => first.to_string(),
        _ => whole,
    }
}

/// How long ago a file was deleted, and whether it goes soon.
pub fn deleted(t: &Texts, days_left: u64) -> (String, bool) {
    let ago = BIN_DAYS.saturating_sub(days_left);
    let words = match ago {
        0 => t.t("files3.today"),
        1 => t.t("files3.yesterday"),
        n => t.fill("files3.ago", &[("n", &n.to_string())]),
    };
    (words, days_left <= SOON)
}

/// What an empty page says: a picture's name, the words, and a second line.
pub fn nothing(s: &State, smart: bool, disks: bool) -> (&'static str, &'static str, &'static str) {
    if s.source == Source::Photo {
        return ("", "files3.choose.none", "");
    }
    if s.searching() || s.filtered() {
        let more = if s.searching() && smart && s.smart && s.source != Source::Import {
            "files3.nothing.word"
        } else {
            "files3.nothing.fewer"
        };
        return ("search", "files3.nothing", more);
    }
    match (s.source, s.place.as_str()) {
        (Source::Import, _) if disks => ("all", "import3.empty", ""),
        (Source::Import, _) => ("usb", "import3.connect", ""),
        (_, FAVOURITES) => ("star", "files3.fav.none", "files3.fav.none.sub"),
        (_, BEST) => ("wallpaper", "files3.best.none", ""),
        (_, BIN) => ("bin", "files3.bin.none", ""),
        (_, ARCHIVE) => ("archive", "files3.archive.none", "files3.archive.none.sub"),
        _ => ("all", "files3.none", ""),
    }
}

/// What the page says while alpd is at the change `path`.
pub fn working(path: &str) -> &'static str {
    match path.trim_start_matches("live/files/") {
        "trash" => "files3.working.trash",
        "restore" => "files3.working.restore",
        "delete" => "files3.working.delete",
        "tag" => "files3.working.tag",
        "place" => "files3.working.move",
        "paste" => "files3.working.paste",
        "chosen" => "files3.working.count",
        _ => "files3.working",
    }
}

/// Every text key of the finder (checked against en.json).
pub const KEYS: &[&str] = &[
    "files3.ago",
    "files3.all",
    "files3.archive",
    "files3.archive.none",
    "files3.archive.none.sub",
    "files3.best",
    "files3.best.both",
    "files3.best.help",
    "files3.best.none",
    "files3.best.tall",
    "files3.best.wait",
    "files3.best.wide",
    "files3.bin",
    "files3.bin.none",
    "files3.choose",
    "files3.choose.all",
    "files3.choose.chosen",
    "files3.choose.clear",
    "files3.choose.found",
    "files3.choose.how",
    "files3.choose.loading",
    "files3.choose.none",
    "files3.choose.title",
    "files3.choose.up",
    "files3.choose.use",
    "files3.choose.use.none",
    "files3.f.device",
    "files3.f.format",
    "files3.f.tag",
    "files3.f.type",
    "files3.f.year",
    "files3.fav.none",
    "files3.fav.none.sub",
    "files3.favourites",
    "files3.from_devices",
    "files3.month",
    "files3.n.files",
    "files3.n.files.one",
    "files3.nodate",
    "files3.none",
    "files3.nothing",
    "files3.nothing.fewer",
    "files3.nothing.word",
    "files3.secret",
    "files3.sort.az",
    "files3.sort.date",
    "files3.sort.kind",
    "files3.sort.large",
    "files3.sort.name",
    "files3.sort.new",
    "files3.sort.old",
    "files3.sort.size",
    "files3.sort.small",
    "files3.sort.za",
    "files3.tag.place",
    "files3.today",
    "files3.working",
    "files3.working.count",
    "files3.working.delete",
    "files3.working.move",
    "files3.working.paste",
    "files3.working.restore",
    "files3.working.tag",
    "files3.working.trash",
    "files3.yesterday",
    "import3.connect",
    "import3.empty",
    "import3.title",
];

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn texts() -> Texts {
        Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap()
    }

    fn at(path: &[&str]) -> Vec<String> {
        path.iter().map(|p| p.to_string()).collect()
    }

    #[test]
    fn every_text_is_there() {
        let t = texts();
        let keys = KEYS
            .iter()
            .chain(info::KEYS)
            .chain(menus::KEYS)
            .chain(side::KEYS)
            .chain(pick::KEYS);
        for k in keys {
            assert!(t.get(k).is_some(), "{k}");
        }
    }

    #[test]
    fn back_and_forward_go_where_the_person_was() {
        let mut s = State::new(Source::Files);
        s.open(at(&["Pixel"]));
        s.open(at(&["Pixel", "2026"]));
        s.search = "dog".into();
        s.visit("tag:Family");
        assert!(s.path.is_empty() && s.search.is_empty());
        assert!(s.back());
        assert_eq!((s.path.len(), s.search.as_str()), (2, "dog"));
        assert!(s.back() && s.forward());
        assert_eq!(s.path, at(&["Pixel", "2026"]));
        // Somewhere new: nothing is ahead any more.
        s.visit(ALL);
        assert!(!s.forward());
        s.behind.clear();
        assert!(!s.up());
        s.open(at(&["Laptop"]));
        assert!(s.up() && s.path.is_empty());
        for n in 0..1000 {
            s.open(at(&[&n.to_string()]));
        }
        assert!(s.behind.len() <= 200);
    }

    #[test]
    fn what_alpd_is_asked() {
        let mut s = State::new(Source::Files);
        s.path = at(&["Pixel", "2026"]);
        assert_eq!(
            s.ask(&s.path.clone()),
            json!({"place": "all", "path": ["Pixel", "2026"], "view": "folders", "sort": "date", "back": true})
        );
        s.order_by(Order::Date);
        s.view = View::Gallery;
        s.search = " dog ".into();
        s.everywhere = true;
        s.set_filter(Filter::Year, Some("2026".into()));
        let q = s.ask(&[]);
        assert_eq!((&q["search"], &q["smart"]), (&json!("dog"), &json!(true)));
        assert_eq!((&q["back"], &q["year"]), (&json!(false), &json!("2026")));
        assert!(q.get("path").is_none());
        // All of this: with the search and the filters, and only pictures
        // where only they show.
        let g = s.group();
        assert_eq!((&g["pictures"], &g["year"]), (&json!(true), &json!("2026")));
        assert_eq!(s.days("")["day"], "none");
        assert_eq!(s.days("2026-12")["month"], "2026-12");
        assert_eq!(s.days("2026-12-10")["day"], "2026-12-10");
        let mut i = State::new(Source::Import);
        i.place = "sdb1".into();
        i.search = "x".into();
        let q = i.ask(&[]);
        assert!(q.get("place").is_none() && q.get("smart").is_none());
    }

    #[test]
    fn the_best_backgrounds_are_pictures_of_one_shape_or_both() {
        let mut s = State::new(Source::Files);
        s.visit(BEST);
        assert_eq!(
            (s.view, s.ask(&[])["place"].clone()),
            (View::Gallery, json!("best"))
        );
        assert!(s.ask(&[]).get("way").is_none());
        s.wide = Some(true);
        assert_eq!(
            (&s.ask(&[])["way"], &s.group()["way"]),
            (&json!("wide"), &json!("wide"))
        );
        s.wide = Some(false);
        assert_eq!(s.days("")["way"], "tall");
        // Elsewhere every shape shows again.
        s.visit(ALL);
        assert!(s.ask(&[]).get("way").is_none());
    }

    #[test]
    fn an_order_starts_its_usual_way_and_turns_round() {
        let mut s = State::new(Source::Files);
        s.order_by(Order::Name);
        assert!(!s.down);
        assert_eq!(s.order.way(s.down), "files3.sort.az");
        s.order_by(Order::Name);
        assert!(s.down);
        assert_eq!(s.ask(&[])["back"], true);
        s.set_order(Order::Size);
        assert!(s.down);
        assert_eq!(s.ask(&[])["back"], true);
        s.order_by(Order::Size);
        assert_eq!(s.ask(&[])["back"], false);
    }

    #[test]
    fn the_way_to_a_folder() {
        let t = texts();
        let mut s = State::new(Source::Files);
        s.place = "device:Pixel".into();
        s.path = at(&["2026"]);
        let w: Vec<_> = s.crumbs(&t, None).into_iter().map(|c| c.words).collect();
        assert_eq!(w, ["Files from devices", "Pixel", "2026"]);
        assert_eq!(s.crumbs(&t, None)[0].to, Step::Everything);
        assert_eq!(s.crumbs(&t, None)[1].to, Step::Up(0));
        assert_eq!(s.here(&t, None), "2026");
        s.path.clear();
        assert_eq!(s.here(&t, None), "Pixel");
        s.place = "tag:Family".into();
        assert_eq!(s.here(&t, None), "Tag: Family");
        let i = State::new(Source::Import);
        assert_eq!(i.crumbs(&t, Some("WD Elements"))[0].words, "WD Elements");
    }

    #[test]
    fn what_alpd_answers() {
        let v = json!({"list": 7, "from": 0, "shown": 450, "folders": [{"name": "Pixel", "files": 3, "bytes": 9, "day": "2026-12-01"}],
            "all_folders": 1, "files": [null, {"id": "00000000000000ff", "name": "a.jpg", "kind": "photo", "on": true, "small": "x", "key": {"at": ["a"]}}],
            "total": {"files": 453, "bytes": 742_000_000, "kinds": {"photo": 450}},
            "days": [["2026-12-01", 2], [null, 1]], "shapes": "!\\~",
            "menus": {"kinds": ["photo"], "years": [2026, 2025]}, "smart": true, "reading": null});
        let l = List::read(&v);
        assert_eq!((l.number, l.shown, l.all_folders), (7, 450, 1));
        assert_eq!(l.days, [("2026-12-01".to_string(), 2), (String::new(), 1)]);
        assert_eq!(l.offers[Filter::Year as usize], ["2026", "2025"]);
        assert!((l.shapes[0] - 0.35).abs() < 0.001 && (l.shapes[2] - 3.5).abs() < 0.01);
        assert!((l.shapes[1] - 1.5).abs() < 0.03, "{}", l.shapes[1]);
        assert_eq!(l.total.words(&texts()), "453 files · 742 MB");
        let p = page(&v["files"]);
        assert!(p[0].is_none());
        let f = p[1].as_ref().unwrap();
        assert!(f.on && f.movable());
        assert_eq!(f.small_key(), json!({"gallery": "x"}));
        assert!(List::read(&Value::Null).empty());
    }

    #[test]
    fn numbers_and_days_in_words() {
        let t = texts();
        assert_eq!(files(&t, 1), "1 file");
        assert_eq!(files(&t, 1_234_567), "1,234,567 files");
        assert_eq!(number(999), "999");
        for (b, w) in [
            (0, "0 KB"),
            (12, "1 KB"),
            (300_000, "300 KB"),
            (999_999, "999 KB"),
            (4_000_000, "4 MB"),
            (10_540_000, "10.5 MB"),
            (99_960_000, "100 MB"),
            (742_300_000, "742 MB"),
            (999_700_000, "1.0 GB"),
            (612_000_000_000, "612.0 GB"),
            (4_000_000_000_000, "4.0 TB"),
        ] {
            assert_eq!(size(b), w);
        }
        assert_eq!(month(&t, "2026-02-09"), "February 2026");
        assert_eq!(short_day(&t, "2026-02-09"), "9 February");
        assert_eq!(short_day(&t, ""), "No date");
        assert_eq!(day(&t, "2026-12-10"), "10 December 2026");
        assert_eq!(deleted(&t, 120), ("Today".into(), false));
        assert_eq!(deleted(&t, 119), ("Yesterday".into(), false));
        assert_eq!(deleted(&t, 14), ("106 days ago".into(), true));
    }

    #[test]
    fn an_empty_page_says_why() {
        let mut s = State::new(Source::Files);
        assert_eq!(nothing(&s, true, true).1, "files3.none");
        s.search = "x".into();
        assert_eq!(nothing(&s, true, true).2, "files3.nothing.word");
        assert_eq!(nothing(&s, false, true).2, "files3.nothing.fewer");
        s.visit(BIN);
        assert!(s.in_bin());
        assert_eq!(nothing(&s, true, true).1, "files3.bin.none");
        s.visit(BEST);
        assert_eq!(nothing(&s, true, true).1, "files3.best.none");
        let i = State::new(Source::Import);
        assert_eq!(nothing(&i, true, false).1, "import3.connect");
    }

    #[test]
    fn a_day_or_its_month_is_chosen_as_one() {
        let day = |d: &str, n| (d.to_string(), n);
        let l = List {
            days: vec![
                day("2026-12-12", 3),
                day("2026-12-10", 2),
                day("2026-11-30", 4),
                day("", 5),
            ],
            ..List::default()
        };
        let of = |n, month| l.days_of(n, month).unwrap();
        assert_eq!(of(0, true), (0..2, 0..5, "2026-12".into()));
        assert_eq!(of(1, false), (1..2, 3..5, "2026-12-10".into()));
        assert_eq!(of(2, true), (2..3, 5..9, "2026-11".into()));
        assert_eq!(of(3, true), (3..4, 9..14, String::new()));
        assert_eq!(l.days_of(4, false), None);
    }

    #[test]
    fn the_chooser_goes_up_as_far_as_all_photos() {
        let t = &texts();
        let mut s = State::new(Source::Photo);
        let way =
            |s: &State| -> Vec<String> { s.crumbs(t, None).into_iter().map(|c| c.words).collect() };
        assert_eq!(s.above(), None);
        assert_eq!(way(&s), ["All photos"]);
        s.visit("device:Pixel 8");
        s.open(vec!["2026".into(), "12".into()]);
        assert_eq!(way(&s), ["All photos", "Pixel 8", "2026", "12"]);
        assert_eq!(s.above(), Some(Step::Up(1)));
        s.path.clear();
        assert_eq!(s.above(), Some(Step::Everything));
        // Favourites and tags have no folders.
        s.visit("tag:Family");
        assert_eq!((s.view, s.above()), (View::Gallery, None));
        assert_eq!(way(&s), ["Family"]);
        assert!(s.stands_at("tag:Family"));
        s.visit(ALL);
        assert_eq!(s.view, View::Folders);
        assert!(s.stands_at(ALL));
        s.path = vec!["Pixel 8".into()];
        assert!(s.stands_at("device:Pixel 8") && !s.stands_at(ALL));
        s.search = "beach".into();
        assert_eq!(way(&s), ["Search results"]);
        assert!(!s.stands_at("device:Pixel 8"));
        assert_eq!(s.above(), None);
        assert_eq!(nothing(&s, true, false).1, "files3.choose.none");
    }
}
