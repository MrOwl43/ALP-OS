// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the Files page shows (demo 0.28 `files`): the archive's files as
//! folders by kind, device, year, month and day, sorted, filtered and searched.
//!
//! The folders are a view, not the disk's own (ADR 0051 keeps those): a
//! photo is found under Photos, under Imported when it was imported, and
//! under Files from devices. Two lists feed it, both read from the disk as
//! a stream: what was imported (`import::Catalog`) and the gallery's own
//! photos and videos (`gallerylist`). In memory are only the rows of the
//! page asked for, so a million files cost no more than a thousand.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::gallerylist::List;
use crate::import::{Catalog, word};
use crate::layout::{self, Day};
use crate::pick::short;
use crate::whose::{OTHER_FILES, Whose};

pub const DEVICES: &str = "Files from devices";
/// Other files of a device nobody named (a drop into the Inbox).
pub const OTHER_DEVICES: &str = "Other devices";
/// The folder of files without a day.
const NO_DATE: &str = "No date";
/// Rows of one page, and how far down a person can go.
pub const PAGE: usize = 200;
pub const DEEPEST: usize = 20_000;
/// Formats and devices named at most.
const MOST_NAMES: usize = 200;
/// Folders in the picker's menu at most.
const MOST_DIRS: usize = 300;

/// The page's four kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Document,
    Other,
    Photo,
    Video,
}

impl Kind {
    pub const ALL: [Kind; 4] = [Kind::Photo, Kind::Video, Kind::Document, Kind::Other];

    pub fn of(name: &str) -> Kind {
        match layout::Kind::of(name) {
            layout::Kind::Photo => return Kind::Photo,
            layout::Kind::Video => return Kind::Video,
            _ => {}
        }
        match extension(name).as_str() {
            "pdf" | "doc" | "docx" | "odt" | "rtf" | "txt" | "md" | "xls" | "xlsx" | "ods"
            | "csv" | "ppt" | "pptx" | "odp" | "pages" | "numbers" | "key" | "epub" => {
                Kind::Document
            }
            _ => Kind::Other,
        }
    }

    /// Its folder.
    pub fn folder(self) -> &'static str {
        match self {
            Kind::Photo => "Photos",
            Kind::Video => "Videos",
            Kind::Document => "Documents",
            Kind::Other => "Other",
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Kind::Photo => "photo",
            Kind::Video => "video",
            Kind::Document => "document",
            Kind::Other => "other",
        }
    }

    pub fn from_word(w: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.word() == w)
    }
}

/// The lower-case letters after the last dot (`""` for none).
pub fn extension(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, ext))
            if !stem.is_empty()
                && (1..=10).contains(&ext.len())
                && ext.bytes().all(|b| b.is_ascii_alphanumeric()) =>
        {
            ext.to_ascii_lowercase()
        }
        _ => String::new(),
    }
}

/// The folders of a day, here and on a disk an export writes: `2026`, `12`,
/// `2026-12-10`. The day stands with its whole date, as in the archive's own
/// day folders (ADR 0051), so it can be read by itself.
pub fn dated(d: Day) -> Vec<String> {
    vec![d.year_folder(), format!("{:02}", d.month()), d.day_folder()]
}

/// Where a file is.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Key {
    /// In the archive's own folders.
    Archive(PathBuf),
    /// In the photo service, by its id.
    Gallery(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    pub key: Key,
    pub name: String,
    pub kind: Kind,
    pub size: u64,
    pub day: Option<Day>,
    pub device: String,
    /// The folder below the device where the photo names no device itself, or
    /// where the person put it (`whose`); empty: right in it.
    pub from: String,
    /// What the person tagged it with.
    pub tags: Vec<String>,
    /// In the photo service's store (`gallerylist::Asset`), and the moving
    /// half of a live photo.
    pub store: Option<PathBuf>,
    pub live: Option<String>,
}

/// What kind of device a file came from, for the side list's groups and
/// icons (demo 0.35): phones, cameras, action cameras, computers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DeviceKind {
    Phone,
    Camera,
    Action,
    Computer,
}

impl DeviceKind {
    pub fn word(self) -> &'static str {
        match self {
            DeviceKind::Phone => "phone",
            DeviceKind::Camera => "camera",
            DeviceKind::Action => "action",
            DeviceKind::Computer => "computer",
        }
    }
}

/// An action camera has an identity of its own (demo 0.35: GoPro).
fn action_camera(name: &str) -> bool {
    let l = name.to_lowercase();
    ["gopro", "insta360", "osmo action", "dji action"]
        .iter()
        .any(|w| l.contains(w))
}

/// The devices in the side list's order: by kind, the named ones first
/// and the "Other" groups last, then by name.
fn device_order(devices: BTreeMap<String, DeviceKind>) -> Vec<(String, DeviceKind)> {
    let mut v: Vec<(String, DeviceKind)> = devices.into_iter().collect();
    let other = |n: &str| [OTHER_FILES, OTHER_DEVICES].contains(&n);
    v.sort_by_key(|(n, k)| (other(n), *k, n.to_lowercase()));
    v
}

impl File {
    /// The kind of its device: from the archive's top folder, the gallery's
    /// from a phone.
    pub fn device_kind(&self) -> DeviceKind {
        if action_camera(&self.device) {
            return DeviceKind::Action;
        }
        match &self.key {
            Key::Gallery(_) => DeviceKind::Phone,
            // The person moved it, and that is always to a phone.
            Key::Archive(_) if !self.from.is_empty() => DeviceKind::Phone,
            Key::Archive(at) => match at.iter().next().and_then(|t| t.to_str()) {
                Some(layout::PHONES) => DeviceKind::Phone,
                Some(layout::CAMERAS) => DeviceKind::Camera,
                _ => DeviceKind::Computer,
            },
        }
    }

    /// Its number in the picker ([`crate::pick`]).
    pub fn id(&self) -> u64 {
        match &self.key {
            Key::Archive(at) => short(&format!("a {}", word(at))),
            Key::Gallery(id) => short(&format!("g {id}")),
        }
    }

    /// Its folder on the page, from its kind down.
    pub fn folder(&self) -> Vec<String> {
        let mut at = vec![self.kind.folder().to_string()];
        at.extend(self.under(self.kind.folder()).unwrap_or_default());
        at
    }

    /// Its folder below the page's folder `top`, or `None` when it is not
    /// in there.
    fn under(&self, top: &str) -> Option<Vec<String>> {
        let there = match top {
            DEVICES => true,
            layout::IMPORTED => matches!(self.key, Key::Archive(_)),
            top => self.kind.folder() == top,
        };
        there.then(|| {
            let mut at = vec![self.device.clone()];
            // What waits for the person stands together, not by date.
            if self.device == OTHER_FILES {
                return at;
            }
            if !self.from.is_empty() {
                at.push(self.from.clone());
            }
            at.extend(self.day.map_or_else(|| vec![NO_DATE.into()], dated));
            at
        })
    }

    /// Its folders below the page's open folder `path`; `None`: not in it.
    fn below(&self, path: &[String]) -> Option<Vec<String>> {
        let Some((top, open)) = path.split_first() else {
            return Some(Vec::new());
        };
        let mut at = self.under(top)?;
        (at.len() >= open.len() && at[..open.len()] == *open).then(|| at.split_off(open.len()))
    }

    /// A photo of the gallery that names no phone itself.
    pub fn placed(&self) -> bool {
        self.device == OTHER_FILES || !self.from.is_empty()
    }

    /// Every word is in its name, kind, device, folder, tags or day.
    fn matches(&self, words: &[String]) -> bool {
        if words.is_empty() {
            return true;
        }
        let hay = format!(
            "{} {} {} {} {} {}",
            self.name,
            self.kind.word(),
            self.device,
            self.from,
            self.tags.join(" "),
            self.day.map_or(String::new(), Day::day_folder)
        )
        .to_lowercase();
        words.iter().all(|w| hay.contains(w.as_str()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sort {
    #[default]
    Name,
    /// Z to A.
    NameBack,
    /// Newest first.
    Date,
    /// Oldest first.
    DateBack,
    Kind,
    /// Largest first.
    Size,
    /// Smallest first.
    SizeBack,
}

impl Sort {
    pub fn from_word(w: &str) -> Option<Self> {
        Some(match w {
            "name" => Self::Name,
            "name-back" => Self::NameBack,
            "date" => Self::Date,
            "date-back" => Self::DateBack,
            "kind" => Self::Kind,
            "size" => Self::Size,
            "size-back" => Self::SizeBack,
            _ => return None,
        })
    }

    /// Each file with its name in lower case.
    fn order(self, (a_name, a): &(String, File), (b_name, b): &(String, File)) -> Ordering {
        let name = || a_name.cmp(b_name).then_with(|| a.key.cmp(&b.key));
        match self {
            Self::Name => name(),
            Self::NameBack => name().reverse(),
            Self::Date => b.day.cmp(&a.day).then_with(name),
            // Without a day: last, both ways.
            Self::DateBack => (a.day.is_none().cmp(&b.day.is_none()))
                .then_with(|| a.day.cmp(&b.day))
                .then_with(name),
            Self::Kind => a.kind.cmp(&b.kind).then_with(name),
            Self::Size => b.size.cmp(&a.size).then_with(name),
            Self::SizeBack => a.size.cmp(&b.size).then_with(name),
        }
    }
}

/// What the page asks for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ask {
    /// The open folder; empty: all files.
    pub path: Vec<String>,
    pub search: String,
    pub kind: Option<Kind>,
    pub format: Option<String>,
    /// Only this phone, camera or computer (Export).
    pub device: Option<String>,
    pub sort: Sort,
    pub offset: usize,
    /// Every file in the folder and below, without folders (the picker).
    pub flat: bool,
    /// Photos and videos only (the picker's Gallery).
    pub pictures: bool,
    /// Also name the folders there are ([`Page::dirs`]).
    pub dirs: bool,
}

impl Ask {
    /// Files are listed without folders: a search, or all of one format.
    fn flat(&self) -> bool {
        self.flat
            || !self.search.trim().is_empty()
            || self.format.is_some()
            || self.device.is_some()
    }

    fn words(&self) -> Vec<String> {
        self.search
            .to_lowercase()
            .split_whitespace()
            .map(str::to_string)
            .collect()
    }

    /// Is the file wanted, whatever its folder?
    fn wants(&self, f: &File, words: &[String]) -> bool {
        self.of_kind(f) && f.matches(words)
    }

    /// The quick part of [`Self::wants`], without the words.
    fn of_kind(&self, f: &File) -> bool {
        self.kind.is_none_or(|k| k == f.kind)
            && (!self.pictures || matches!(f.kind, Kind::Photo | Kind::Video))
            && self
                .format
                .as_ref()
                .is_none_or(|x| extension(&f.name) == *x)
            && self.device.as_ref().is_none_or(|d| *d == f.device)
    }
}

/// An [`Ask`] kept to look at many files (a group of the picker).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filter {
    ask: Ask,
    words: Vec<String>,
}

impl Filter {
    pub fn new(ask: Ask) -> Self {
        Self {
            words: ask.words(),
            ask,
        }
    }

    pub fn finds(&self, f: &File) -> bool {
        self.ask.wants(f, &self.words) && f.below(&self.ask.path).is_some()
    }
}

/// The folders of the picker's menu: by kind, device, year and month (a
/// whole month at once: days would make the menu long), with fewer levels
/// when that would be too many.
const MENU_DEPTH: usize = 4;
struct Dirs {
    depth: usize,
    list: BTreeSet<Vec<String>>,
}

impl Dirs {
    fn add(&mut self, f: &File) {
        let mut at = f.folder();
        at.truncate(self.depth);
        self.list.insert(at);
        while self.list.len() > MOST_DIRS && self.depth > 1 {
            self.depth -= 1;
            self.list = std::mem::take(&mut self.list)
                .into_iter()
                .map(|mut d| {
                    d.truncate(self.depth);
                    d
                })
                .collect();
        }
    }
}

/// One page of the answer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Page {
    /// The folders here and how many files each holds.
    pub folders: Vec<(String, u64)>,
    pub files: Vec<File>,
    /// All files here (not only this page's), and their size.
    pub all: u64,
    pub bytes: u64,
    pub more: bool,
    /// For the menus: every format and device of the archive.
    pub formats: Vec<String>,
    pub devices: Vec<String>,
    /// The kind of each of `devices`, in the same order.
    pub device_kinds: Vec<DeviceKind>,
    /// Folders of the picker's menu, when asked for.
    pub dirs: Vec<Vec<String>>,
    /// How many files of the archive each of `devices` has.
    pub device_files: Vec<u64>,
}

/// Gives every file to what it is called with. An error: the list was not
/// read to its end, so there are more files than it gave.
pub type Each<'a> = &'a mut dyn FnMut(&mut dyn FnMut(File)) -> std::io::Result<()>;

/// What the person is told when that happens.
pub fn unread(e: std::io::Error) -> crate::fail::Fail {
    eprintln!("alpd: files: the list of the archive's files was not read to its end: {e}");
    crate::fail::Fail::new(
        "internal",
        "The list of your files could not be read. Please try again.",
    )
}

/// Every file on a catalog, one after the other.
pub fn cataloged(catalog: &Path, say: &mut dyn FnMut(File)) -> std::io::Result<()> {
    Catalog::each(catalog, &mut |size, day, at| {
        let Some(name) = at.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            return;
        };
        let device = match at.iter().nth(1).map(|d| d.to_string_lossy()) {
            Some(d) if layout::no_camera(&d) => OTHER_FILES.into(),
            Some(d) if d != layout::UNKNOWN_DEVICE => d.into_owned(),
            _ => OTHER_DEVICES.into(),
        };
        say(File {
            kind: Kind::of(&name),
            key: Key::Archive(at),
            name,
            size,
            day: day.filter(|d| *d != layout::NO_DAY),
            device,
            from: String::new(),
            tags: Vec::new(),
            store: None,
            live: None,
        });
    })
}

/// Every file of the archive, one after the other.
pub fn each(
    catalog: &Path,
    gallery: &List,
    whose: &Whose,
    say: &mut dyn FnMut(File),
) -> std::io::Result<()> {
    cataloged(catalog, &mut |mut f| {
        if let Key::Archive(at) = &f.key {
            let place = whose.imported(at, f.device);
            (f.device, f.from, f.tags) = (place.device, place.from, place.tags);
        }
        say(f);
    })?;
    gallery.each(&mut |a| {
        // Imported files are in the catalog already.
        if a.at.is_none() {
            let place = whose.place(&a);
            say(File {
                kind: Kind::of(&a.name),
                key: Key::Gallery(a.id),
                name: a.name,
                size: a.size,
                day: a.day,
                device: place.device,
                from: place.from,
                tags: place.tags,
                store: a.store,
                live: a.live,
            });
        }
    })
}

/// Answers `ask` from the files `each` gives.
pub fn page(ask: &Ask, each: Each) -> std::io::Result<Page> {
    let words = ask.words();
    let flat = ask.flat();
    let offset = ask.offset.min(DEEPEST);
    let keep = offset + PAGE;
    let mut p = Page::default();
    let mut folders: BTreeMap<String, u64> = BTreeMap::new();
    let mut formats = BTreeSet::new();
    let mut devices = BTreeMap::new();
    let mut counts: BTreeMap<String, u64> = BTreeMap::new();
    // With its name in lower case, made once.
    let mut best: Vec<(String, File)> = Vec::new();
    let mut dirs = Dirs {
        depth: MENU_DEPTH,
        list: BTreeSet::new(),
    };
    each(&mut |f: File| {
        if ask.dirs
            && ask.device.as_ref().is_none_or(|d| *d == f.device)
            && (!ask.pictures || matches!(f.kind, Kind::Photo | Kind::Video))
            && ask.kind.is_none_or(|k| k == f.kind)
        {
            dirs.add(&f);
        }
        if let Some(n) = counts.get_mut(&f.device) {
            *n += 1;
        } else if counts.len() < MOST_NAMES {
            counts.insert(f.device.clone(), 1);
        }
        if formats.len() < MOST_NAMES {
            let x = extension(&f.name);
            if !x.is_empty() && !formats.contains(&x) {
                formats.insert(x);
            }
        }
        if devices.len() < MOST_NAMES && !devices.contains_key(&f.device) {
            devices.insert(f.device.clone(), f.device_kind());
        }
        if !ask.of_kind(&f) {
            return;
        }
        // Where it is below the open folder.
        let rest = match f.below(&ask.path) {
            None => return,
            Some(_) if ask.path.is_empty() => None,
            Some(rest) => Some(rest.first().cloned()),
        };
        if !f.matches(&words) {
            return;
        }
        if !flat {
            match rest {
                None => {
                    // The top: its kind, and Imported beside.
                    *folders.entry(f.kind.folder().into()).or_default() += 1;
                    if matches!(f.key, Key::Archive(_)) {
                        *folders.entry(layout::IMPORTED.into()).or_default() += 1;
                    }
                    return;
                }
                Some(Some(next)) => {
                    *folders.entry(next).or_default() += 1;
                    return;
                }
                Some(None) => {}
            }
        }
        p.all += 1;
        p.bytes = p.bytes.saturating_add(f.size);
        best.push((f.name.to_lowercase(), f));
        // Only the rows of this page and those before it stay.
        if best.len() >= keep * 2 + 1000 {
            best.sort_by(|a, b| ask.sort.order(a, b));
            best.truncate(keep);
        }
    })?;
    best.sort_by(|a, b| ask.sort.order(a, b));
    p.files = best
        .into_iter()
        .skip(offset)
        .take(PAGE)
        .map(|(_, f)| f)
        .collect();
    p.more = p.all > (offset + p.files.len()) as u64 && offset + PAGE < DEEPEST;
    p.folders = folders.into_iter().collect();
    p.folders.sort_by_key(|(n, _)| n.to_lowercase());
    p.formats = formats.into_iter().collect();
    (p.devices, p.device_kinds) = device_order(devices).into_iter().unzip();
    p.device_files = p
        .devices
        .iter()
        .map(|d| counts.get(d).copied().unwrap_or(0))
        .collect();
    p.dirs = dirs.list.into_iter().collect();
    Ok(p)
}

/// Every file that `ask` finds in its folder and below, one after the other
/// and in no order (Export).
pub fn found(ask: &Ask, each: Each, say: &mut dyn FnMut(File)) -> std::io::Result<()> {
    let words = ask.words();
    each(&mut |f| {
        if ask.wants(&f, &words) && f.below(&ask.path).is_some() {
            say(f);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_of(files: Vec<File>, say: &mut dyn FnMut(File)) -> std::io::Result<()> {
        files.into_iter().for_each(say);
        Ok(())
    }

    fn f(name: &str, imported: bool, size: u64, day: &str, device: &str) -> File {
        File {
            key: if imported {
                Key::Archive(Path::new("Cameras").join(name))
            } else {
                Key::Gallery(name.into())
            },
            kind: Kind::of(name),
            name: name.into(),
            size,
            day: Day::parse(day),
            device: device.into(),
            from: String::new(),
            tags: Vec::new(),
            store: None,
            live: None,
        }
    }

    fn files() -> Vec<File> {
        vec![
            f("IMG_2.jpg", false, 4, "2026-12-10", "Pixel"),
            f("img_1.jpg", false, 5, "2026-12-11", "Pixel"),
            f("VID.mp4", false, 100, "2026-11-01", "Pixel"),
            f("R6.CR3", true, 30, "2026-12-10", "Canon EOS"),
            f("Letter.pdf", true, 1, "2025-01-02", "WD Elements"),
            f("old.jpg", false, 2, "", OTHER_FILES),
        ]
    }

    fn ask(path: &str) -> Ask {
        Ask {
            path: path
                .split('/')
                .filter(|p| !p.is_empty())
                .map(str::to_string)
                .collect(),
            ..Ask::default()
        }
    }

    fn get(a: &Ask) -> (Vec<String>, Vec<String>) {
        let p = page(a, &mut |say| all_of(files(), say)).unwrap();
        (
            p.folders.iter().map(|(n, c)| format!("{n} {c}")).collect(),
            p.files.into_iter().map(|f| f.name).collect(),
        )
    }

    #[test]
    fn folders_as_in_the_demo() {
        let none: Vec<String> = vec![];
        assert_eq!(
            get(&ask("")).0,
            ["Documents 1", "Imported 2", "Photos 4", "Videos 1"]
        );
        assert_eq!(
            get(&ask("Photos")).0,
            ["Canon EOS 1", "Other files 1", "Pixel 2"]
        );
        assert_eq!(get(&ask("Photos/Pixel")).0, ["2026 2"]);
        assert_eq!(get(&ask("Photos/Pixel/2026")).0, ["12 2"]);
        assert_eq!(
            get(&ask("Photos/Pixel/2026/12")).0,
            ["2026-12-10 1", "2026-12-11 1"]
        );
        assert_eq!(
            get(&ask("Photos/Pixel/2026/12/2026-12-11")),
            (none.clone(), vec!["img_1.jpg".into()])
        );
        assert_eq!(get(&ask("Photos/Other files")).1, ["old.jpg"]);
        assert_eq!(
            get(&ask("Imported/Canon EOS/2026/12/2026-12-10")).1,
            ["R6.CR3"]
        );
        assert_eq!(get(&ask("Files from devices/Pixel")).0, ["2026 3"]);
        assert_eq!(
            get(&ask("Files from devices/Pixel/2026")).0,
            ["11 1", "12 2"]
        );
        assert_eq!(
            get(&ask("Files from devices/Pixel/2026/11/2026-11-01")).1,
            ["VID.mp4"]
        );
        assert_eq!(get(&ask("Secrets")), (none.clone(), none));
    }

    #[test]
    fn devices_by_kind_and_no_unknown_one() {
        let mut all = files();
        all.push(f("GOPR0231.mp4", true, 9, "2026-08-02", "GoPro HERO12"));
        all.push(f("DSCF0042.jpg", true, 9, "2026-03-09", OTHER_FILES));
        let p = page(&ask(""), &mut |say| all_of(all.clone(), say)).unwrap();
        let kinds: Vec<&str> = p.device_kinds.iter().map(|k| k.word()).collect();
        assert_eq!(
            p.devices,
            [
                "Pixel",
                "Canon EOS",
                "WD Elements",
                "GoPro HERO12",
                "Other files"
            ]
        );
        // The test's imported files are all under Cameras.
        assert_eq!(kinds, ["phone", "camera", "camera", "action", "phone"]);
        let of = |d: &str| all.iter().filter(|f| f.device == d).count() as u64;
        let counts: Vec<u64> = p.devices.iter().map(|d| of(d)).collect();
        assert_eq!(p.device_files, counts);
    }

    #[test]
    fn search_filters_and_sorts() {
        let a = |f: &dyn Fn(&mut Ask)| {
            let mut a = ask("");
            f(&mut a);
            get(&a).1
        };
        assert_eq!(a(&|a| a.search = "PIXEL 2026-12".into()).len(), 2);
        assert_eq!(a(&|a| a.search = "photo canon".into()), ["R6.CR3"]);
        assert_eq!(a(&|a| a.format = Some("pdf".into())), ["Letter.pdf"]);
        assert_eq!(
            a(&|a| {
                a.device = Some("Pixel".into());
                a.sort = Sort::Size;
            }),
            ["VID.mp4", "img_1.jpg", "IMG_2.jpg"]
        );
        assert_eq!(
            a(&|a| {
                a.search = "jpg".into();
                a.sort = Sort::Date;
            }),
            ["img_1.jpg", "IMG_2.jpg", "old.jpg"]
        );
        // The other way round; alpd knows every word of the screen's menu.
        let back = |word: &str| {
            a(&|a| {
                a.search = "jpg".into();
                a.sort = Sort::from_word(word).unwrap();
            })
        };
        // The one without a day stays last.
        assert_eq!(back("date-back"), ["IMG_2.jpg", "img_1.jpg", "old.jpg"]);
        for (one, other) in [("name", "name-back"), ("size", "size-back")] {
            let (one, mut other) = (back(one), back(other));
            other.reverse();
            assert_eq!(one[0], other[0]);
        }
        // A search looks below the open folder only.
        let mut below = ask("Imported");
        below.search = "e".into();
        assert_eq!(get(&below).1.len(), 2);
    }

    #[test]
    fn a_whole_month_at_once() {
        // A search or a format shows the files of every day below the open
        // folder, without the day folders; so does the picker.
        let month = |f: &dyn Fn(&mut Ask)| {
            let mut a = ask("Photos/Pixel/2026/12");
            f(&mut a);
            get(&a)
        };
        let both = (vec![], vec!["img_1.jpg".to_string(), "IMG_2.jpg".into()]);
        assert_eq!(month(&|a| a.format = Some("jpg".into())), both);
        assert_eq!(month(&|a| a.search = "photo".into()), both);
        assert_eq!(month(&|a| a.flat = true), both);
        // The type alone keeps the folders, as in the demo.
        assert_eq!(month(&|a| a.kind = Some(Kind::Photo)).0.len(), 2);
    }

    #[test]
    fn an_export_takes_a_folder_with_all_below() {
        let got = |a: &Ask| {
            let mut n = Vec::new();
            found(a, &mut |say| all_of(files(), say), &mut |f| n.push(f.name)).unwrap();
            n.len()
        };
        assert_eq!(got(&ask("")), 6);
        assert_eq!(got(&ask("Photos/Pixel")), 2);
        let mut a = ask("Photos");
        a.device = Some("Canon EOS".into());
        assert_eq!(got(&a), 1);
    }

    #[test]
    fn long_folders_come_in_pages() {
        let many = |say: &mut dyn FnMut(File)| {
            for n in (0..5000).rev() {
                say(f(&format!("{n:04}.jpg"), false, 1, "2026-12-01", "P"));
            }
            Ok(())
        };
        let mut a = ask("Photos/P/2026/12/2026-12-01");
        let p = page(&a, &mut |s| many(s)).unwrap();
        assert_eq!(
            (p.all, p.bytes, p.files.len(), p.more),
            (5000, 5000, PAGE, true)
        );
        assert_eq!(p.files[0].name, "0000.jpg");
        a.offset = 4900;
        let p = page(&a, &mut |s| many(s)).unwrap();
        assert_eq!((p.files.len(), p.more), (100, false));
        assert_eq!(p.files[0].name, "4900.jpg");
    }

    #[test]
    fn extensions() {
        for (n, x) in [
            ("a.JPG", "jpg"),
            (".hidden", ""),
            ("a.", ""),
            ("a.tar.gz", "gz"),
            ("Mr. Long name", ""),
        ] {
            assert_eq!(extension(n), x, "{n}");
        }
    }

    #[test]
    fn the_picker_sees_files_without_folders() {
        let p = |f: &dyn Fn(&mut Ask)| {
            let mut a = ask("");
            a.flat = true;
            f(&mut a);
            page(&a, &mut |say| all_of(files(), say)).unwrap()
        };
        let all = p(&|a| a.dirs = true);
        assert_eq!((all.all, all.files.len(), all.folders.len()), (6, 6, 0));
        assert!(
            all.dirs
                .contains(&["Photos", "Pixel", "2026", "12"].map(String::from).to_vec())
        );
        let g = p(&|a| {
            a.pictures = true;
            a.dirs = true;
            a.device = Some("Pixel".into());
        });
        assert_eq!((g.all, g.dirs.len()), (3, 2));
        let g = p(&|a| {
            a.kind = Some(Kind::Video);
            a.dirs = true;
        });
        assert_eq!((g.all, g.dirs.len()), (1, 1));
        assert_eq!(
            p(&|a| a.path = vec!["Photos".into(), "Pixel".into()]).all,
            2
        );
        // The numbers of different files differ, also with one name.
        let ids: BTreeSet<u64> = files().iter().map(File::id).collect();
        assert_eq!(ids.len(), 6);
        let filter = Filter::new(Ask {
            pictures: true,
            path: vec!["Photos".into()],
            ..Ask::default()
        });
        assert_eq!(files().iter().filter(|f| filter.finds(f)).count(), 4);
    }

    #[test]
    fn a_long_menu_of_folders_loses_its_months_first() {
        let mut d = Dirs {
            depth: MENU_DEPTH,
            list: BTreeSet::new(),
        };
        for y in 1990..2026 {
            for m in 1..13 {
                d.add(&f("a.jpg", false, 1, &format!("{y}-{m:02}-01"), "Pixel"));
            }
        }
        assert_eq!((d.depth, d.list.len()), (3, 36));
    }
}
