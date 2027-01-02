// SPDX-License-Identifier: AGPL-3.0-or-later
//! The files of a list as Files, Import and Export show them (demo 0.70, one
//! finder for all three): what a file is, the folder it stands in, and what
//! the finder asks for. `filefound` answers with sorted pages.
//!
//! The folders are a view, not the disk's own (ADR 0051 keeps those): device,
//! app, year, month and day. Two lists feed the archive's view, both read from the
//! disk as a stream: what was imported (`import::Catalog`) and the gallery's
//! own photos and videos (`gallerylist`).

use std::cell::OnceCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::gallerylist::List;
use crate::import::{Catalog, Entry, word};
use crate::layout::{self, Day};
use crate::marks::Marks;
use crate::pick::{Picked, short};
use crate::whose::{self, OTHER_FILES, Whose, number};

/// Other files of a device nobody named (a drop into the Inbox).
pub const OTHER_DEVICES: &str = "Other devices";
/// The folder of files without a day.
pub const NO_DATE: &str = "No date";
/// An app's folder that names no app: its files stand right in the device.
const NO_APP: &str = "Other";
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// The page's four kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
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
    /// In the folders the list is about: the archive's own, the Secret
    /// folder's, or those of a disk to import from.
    Archive(PathBuf),
    /// In the photo service, by its id.
    Gallery(String),
}

impl Key {
    /// As the screen gets it and gives it back.
    pub fn json(&self) -> serde_json::Value {
        match self {
            Key::Gallery(id) => serde_json::json!({"gallery": id}),
            Key::Archive(at) => match at.iter().map(|n| n.to_str()).collect::<Option<Vec<_>>>() {
                Some(names) => serde_json::json!({"at": names}),
                None => serde_json::Value::Null,
            },
        }
    }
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
    pub favourite: bool,
    /// In the Archive: it stays in its folder, and the Gallery does not show
    /// it.
    pub archived: bool,
    /// How wide the picture is for its height ([`shape`]).
    pub shape: u8,
    /// The photo service's id of an imported photo.
    pub asset: Option<u128>,
    /// In the photo service's store (`gallerylist::Asset`), and the moving
    /// half of a live photo.
    pub store: Option<PathBuf>,
    pub live: Option<String>,
    /// Its folders where the list has folders of its own (a disk).
    pub shelf: Option<Vec<String>>,
    /// In the recycle bin: days until it is deleted for good.
    pub days_left: Option<u16>,
    /// It was pasted into the folder `shelf` names (`marks::Spot`), by that
    /// folder's number: the same file, shown a second time.
    pub copy: Option<u16>,
}

/// Steps of [`shape`]: from a tall panorama to a wide one.
const SHAPES: f64 = 93.0;
const NARROWEST: f64 = 0.35;
const WIDEST: f64 = 3.5;
/// The shape of a picture nobody measured: 3 to 2.
pub const USUAL_SHAPE: u8 = 59;

/// How wide a picture is for its height, in 94 even steps of about 2.5 %: one
/// letter for each picture, so that the screen knows every row of a gallery
/// of a million before it asks for one of them.
pub fn shape(width: u64, height: u64) -> u8 {
    if width == 0 || height == 0 {
        return USUAL_SHAPE;
    }
    let r = (width as f64 / height as f64).clamp(NARROWEST, WIDEST);
    ((r / NARROWEST).ln() / (WIDEST / NARROWEST).ln() * SHAPES).round() as u8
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

impl File {
    /// A file that is known by its name only.
    pub fn new(key: Key, name: impl Into<String>, size: u64, day: Option<Day>) -> Self {
        let name = name.into();
        Self {
            kind: Kind::of(&name),
            key,
            name,
            size,
            day,
            device: String::new(),
            from: String::new(),
            tags: Vec::new(),
            favourite: false,
            archived: false,
            shape: USUAL_SHAPE,
            asset: None,
            store: None,
            live: None,
            shelf: None,
            days_left: None,
            copy: None,
        }
    }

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

    /// Its number in a choice ([`crate::pick`]).
    pub fn id(&self) -> u64 {
        let copy = self.copy.map_or(String::new(), |n| format!("c {n} "));
        match &self.key {
            Key::Archive(at) => short(&format!("{copy}a {}", word(at))),
            Key::Gallery(id) => short(&format!("{copy}g {id}")),
        }
    }

    /// The photo service's id, of an imported photo too.
    pub fn asset(&self) -> Option<u128> {
        match &self.key {
            Key::Gallery(id) => number(id),
            Key::Archive(_) => self.asset,
        }
    }

    /// [`Self::asset`] as the photo service writes it.
    pub fn asset_id(&self) -> Option<String> {
        self.asset().map(whose::text)
    }

    pub fn picture(&self) -> bool {
        matches!(self.kind, Kind::Photo | Kind::Video)
    }

    /// The folders it stands in: device, app, year, month and day, or those of
    /// its disk.
    pub fn folder(&self) -> Vec<String> {
        match &self.shelf {
            Some(own) => own.clone(),
            None => self.dated_folder(),
        }
    }

    /// The folders it has from its device and day, also when it was pasted
    /// into another one.
    fn dated_folder(&self) -> Vec<String> {
        let mut at = vec![self.device.clone()];
        if !self.from.is_empty() && self.from != NO_APP {
            at.push(self.from.clone());
        }
        match self.day {
            Some(d) => at.extend([
                d.year_folder(),
                format!("{:02} {}", d.month(), MONTHS[usize::from(d.month() - 1)]),
                d.day_folder(),
            ]),
            None => at.push(NO_DATE.into()),
        }
        at
    }

    /// A photo of the gallery that names no phone itself.
    pub fn placed(&self) -> bool {
        self.device == OTHER_FILES || !self.from.is_empty()
    }
}

/// The folder of a day in the archive's own folders, as the finder shows it.
pub fn shown(device: &str, year: u16, month: u8) -> Option<[String; 3]> {
    let d = Day::new(year, month, 1)?;
    Some([
        device.to_string(),
        d.year_folder(),
        format!("{month:02} {}", MONTHS[usize::from(month - 1)]),
    ])
}

/// What the finder's side menu opens.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub enum Place {
    #[default]
    All,
    Favourites,
    Archive,
    Bin,
    /// Photos that suit a screen's background ([`Ask::best`]).
    Best,
    Kind(Kind),
    Device(String),
    Tag(String),
}

impl Place {
    pub fn from_word(w: &str) -> Option<Self> {
        Some(match w.split_once(':') {
            None => match w {
                "all" => Self::All,
                "favourites" => Self::Favourites,
                "archive" => Self::Archive,
                "bin" => Self::Bin,
                "best" => Self::Best,
                _ => return None,
            },
            Some(("kind", k)) => Self::Kind(Kind::from_word(k)?),
            Some(("device", d)) => Self::Device(d.to_string()),
            Some(("tag", t)) => Self::Tag(t.to_string()),
            Some(_) => return None,
        })
    }

    fn has(&self, f: &File) -> bool {
        match self {
            // The bin is a list of its own: everything on it is in it.
            Self::All | Self::Bin => true,
            Self::Favourites => f.favourite,
            Self::Archive => f.archived,
            // Not what an app keeps (screenshots, what was sent in a chat).
            Self::Best => {
                f.kind == Kind::Photo && !f.archived && (f.from.is_empty() || f.from == NO_APP)
            }
            Self::Kind(k) => f.kind == *k,
            Self::Device(d) if f.copy.is_some() => {
                f.shelf.as_ref().and_then(|s| s.first()) == Some(d)
            }
            Self::Device(d) => f.device == *d,
            Self::Tag(t) => f.tags.contains(t),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum Sort {
    Name,
    #[default]
    Date,
    /// By the letters after the last dot.
    Kind,
    Size,
}

impl Sort {
    pub fn from_word(w: &str) -> Option<Self> {
        Some(match w {
            "name" => Self::Name,
            "date" => Self::Date,
            "kind" => Self::Kind,
            "size" => Self::Size,
            _ => return None,
        })
    }
}

/// How the finder shows what it finds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum View {
    /// The open folder: its folders, then its files. A search shows files
    /// only, from the folders below too.
    #[default]
    Folders,
    /// Every photo and video in the open folder and below.
    Gallery,
}

/// What the finder asks for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ask {
    pub place: Place,
    /// The open folder below the place; empty: all of it.
    pub path: Vec<String>,
    pub search: String,
    /// Search the whole place, not only the open folder.
    pub everywhere: bool,
    /// What smart search found for the same words, by the photo service's
    /// ids.
    pub smart: Option<Arc<HashSet<u128>>>,
    /// The photos of [`Place::Best`], by the same ids.
    pub best: Option<Arc<HashSet<u128>>>,
    /// Only pictures that are wider than high, or only the others.
    pub wide: Option<bool>,
    pub kind: Option<Kind>,
    pub device: Option<String>,
    pub year: Option<u16>,
    pub format: Option<String>,
    pub tag: Option<String>,
    /// Photos and videos only.
    pub pictures: bool,
    /// Only this day, or only files without one (a day's tick in the
    /// gallery), and only this month.
    pub day: Option<Option<Day>>,
    pub month: Option<(u16, u8)>,
    pub sort: Sort,
    /// Z to A, newest first, largest first.
    pub back: bool,
    pub view: View,
}

/// An [`Ask`] made ready to look at many files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filter {
    ask: Ask,
    words: Vec<String>,
}

impl Filter {
    pub fn new(ask: Ask) -> Self {
        Self {
            words: ask
                .search
                .to_lowercase()
                .split_whitespace()
                .map(str::to_string)
                .collect(),
            ask,
        }
    }

    pub fn searches(&self) -> bool {
        !self.words.is_empty()
    }

    /// The open folder; a search of the whole place has none.
    fn open(&self) -> &[String] {
        if self.searches() && self.ask.everywhere {
            &[]
        } else {
            &self.ask.path
        }
    }

    /// Folders of a file that the place itself stands for.
    fn skip(&self) -> usize {
        usize::from(matches!(self.ask.place, Place::Device(_)))
    }

    /// Is it in the open folder or below it, and what was searched for? What
    /// the menus of the filters are made from.
    pub fn inside(&self, f: &File) -> bool {
        self.holds(f, &OnceCell::new())
    }

    /// `folder`: [`File::folder`], made once for many filters.
    fn holds(&self, f: &File, folder: &OnceCell<Vec<String>>) -> bool {
        self.ask.place.has(f)
            && (self.ask.place != Place::Best || of(&self.ask.best, f))
            && self.matches(f)
            && (self.open().is_empty() || self.below(folder.get_or_init(|| f.folder())))
    }

    fn below(&self, folder: &[String]) -> bool {
        let (open, from) = (self.open(), self.skip());
        open.is_empty() || folder.get(from..from + open.len()) == Some(open)
    }

    /// A pasted file whose first place is [`Self::inside`] as well: it counts
    /// once, and shows a second time only as a file of its own folder.
    pub fn twice(&self, f: &File) -> bool {
        let first = |d: &String| match &self.ask.place {
            Place::Device(p) => p == d,
            _ => true,
        };
        f.copy.is_some() && first(&f.device) && self.below(&f.dated_folder())
    }

    /// The folder it is about from the archive's top on, when nothing narrows
    /// what it holds.
    pub fn whole_folder(&self) -> Option<Vec<String>> {
        let path = self.ask.path.clone();
        let plain = Ask {
            place: self.ask.place.clone(),
            path: path.clone(),
            sort: self.ask.sort,
            back: self.ask.back,
            ..Ask::default()
        };
        let whole: Vec<String> = match &self.ask.place {
            Place::All => path,
            Place::Device(d) => std::iter::once(d.clone()).chain(path).collect(),
            _ => return None,
        };
        (self.ask == plain).then_some(whole)
    }

    /// The folders of the person's own that the open one shows, also empty
    /// ones, and whether it is one of them or only leads to one; nothing when
    /// only some files are wanted.
    pub fn made<'a>(&'a self, all: &'a [Vec<String>]) -> impl Iterator<Item = (&'a String, bool)> {
        let a = &self.ask;
        let some = a.kind.is_some()
            || a.device.is_some()
            || a.year.is_some()
            || a.format.is_some()
            || a.tag.is_some()
            || a.pictures;
        let (open, from) = (self.open(), self.skip());
        let device = match &a.place {
            Place::All if !some => Some(None),
            Place::Device(d) if !some => Some(Some(d)),
            _ => None,
        };
        (all.iter()).filter_map(move |p| {
            let here = device.is_some_and(|d| d.is_none() || p.first() == d)
                && p.get(from..from + open.len()) == Some(open);
            let at = from + open.len();
            (here.then(|| p.get(at)).flatten()).map(|n| (n, p.len() == at + 1))
        })
    }

    /// The next folder on the way to a file that is [`Self::inside`]; `None`:
    /// it stands right in the open one.
    pub fn next(&self, f: &File) -> Option<String> {
        f.folder().into_iter().nth(self.skip() + self.open().len())
    }

    /// The filters beside the search.
    pub fn wants(&self, f: &File) -> bool {
        let a = &self.ask;
        a.kind.is_none_or(|k| k == f.kind)
            && a.wide.is_none_or(|w| w == (f.shape > shape(1, 1)))
            && (!a.pictures || f.picture())
            && a.device.as_ref().is_none_or(|d| *d == f.device)
            && a.year.is_none_or(|y| f.day.is_some_and(|d| d.year() == y))
            && a.day.is_none_or(|d| d == f.day)
            && a.month
                .is_none_or(|m| f.day.is_some_and(|d| (d.year(), d.month()) == m))
            && a.tag.as_ref().is_none_or(|t| f.tags.contains(t))
            && a.format.as_ref().is_none_or(|x| extension(&f.name) == *x)
    }

    pub fn finds(&self, f: &File) -> bool {
        self.wants(f) && self.inside(f)
    }

    /// Every word is in its name, or smart search found it.
    fn matches(&self, f: &File) -> bool {
        if self.words.is_empty() {
            return true;
        }
        let name = f.name.to_lowercase();
        self.words.iter().all(|w| name.contains(w.as_str())) || of(&self.ask.smart, f)
    }
}

impl Picked<Filter> {
    /// Is this file chosen?
    pub fn takes(&self, f: &File) -> bool {
        let folder = OnceCell::new();
        self.has(f.id(), |g| g.wants(f) && g.holds(f, &folder))
    }
}

/// Is it one of these photos of the photo service?
fn of(these: &Option<Arc<HashSet<u128>>>, f: &File) -> bool {
    let ids = these.as_ref().zip(f.asset());
    ids.is_some_and(|(ids, id)| ids.contains(&id))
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

/// A file of a catalog's line.
pub fn cataloged_file((size, day, at): Entry) -> Option<File> {
    let name = at.file_name()?.to_string_lossy().into_owned();
    let device = match at.iter().nth(1).map(|d| d.to_string_lossy()) {
        Some(d) if layout::no_camera(&d) => OTHER_FILES.into(),
        Some(d) if d != layout::UNKNOWN_DEVICE => d.into_owned(),
        _ => OTHER_DEVICES.into(),
    };
    Some(File {
        device,
        ..File::new(
            Key::Archive(at),
            name,
            size,
            day.filter(|d| *d != layout::NO_DAY),
        )
    })
}

/// Every file on a catalog, one after the other, and where its line begins.
pub fn cataloged_at(catalog: &Path, say: &mut dyn FnMut(u64, File)) -> std::io::Result<()> {
    Catalog::each_at(catalog, &mut |pos, size, day, at| {
        if let Some(f) = cataloged_file((size, day, at)) {
            say(pos, f);
        }
    })
}

/// Every file on a catalog, one after the other.
pub fn cataloged(catalog: &Path, say: &mut dyn FnMut(File)) -> std::io::Result<()> {
    cataloged_at(catalog, &mut |_, f| say(f))
}

/// The archive's lists, as they are read together.
pub struct Archive {
    pub catalog: PathBuf,
    pub gallery: List,
    pub whose: Arc<Whose>,
    pub marks: Arc<Marks>,
    /// Imported photos in the gallery's bin (`bin_files::binned`).
    pub binned: Arc<HashSet<PathBuf>>,
}

/// Which of the archive's lists a line is on, in the upper bits of its place.
const GALLERY: u64 = 1 << 62;
const CHANGES: u64 = 1 << 61;
/// Below them the number of the folder a pasted file stands in; a list is
/// never longer than what is left.
const COPY: u32 = 44;
const COPY_BITS: u64 = (u16::MAX as u64) << COPY;

impl Archive {
    /// An imported file with all that is known of it; `None`: it is in the
    /// recycle bin.
    fn imported(&self, mut f: File, known: &crate::gallerylist::Imported) -> Option<File> {
        let Key::Archive(at) = f.key.clone() else {
            return Some(f);
        };
        let at = at.as_path();
        if self.binned.contains(at) {
            return None;
        }
        let place = self.whose.imported(at, f.device);
        (f.device, f.from, f.tags) = (place.device, place.from, place.tags);
        if let Some(k) = known.of(at) {
            (f.favourite, f.archived, f.shape) = (k.favourite, k.archived, k.shape);
            f.asset = Some(k.id);
        }
        self.marks.on(at, &mut f).then_some(f)
    }

    fn uploaded(&self, a: crate::gallerylist::Asset) -> Option<File> {
        // Imported files are in the catalog already.
        if a.at.is_some() {
            return None;
        }
        let place = self.whose.place(&a);
        let name = self.marks.name(&a.id).unwrap_or(a.name);
        Some(File {
            device: place.device,
            from: place.from,
            tags: place.tags,
            favourite: a.favourite,
            archived: a.archived,
            shape: a.shape,
            store: a.store,
            live: a.live,
            ..File::new(Key::Gallery(a.id), name, a.size, a.day)
        })
    }

    /// The file as it stands in a folder it was pasted into.
    fn copy(f: &File, n: u16, path: &[String]) -> File {
        File {
            shelf: Some(path.to_vec()),
            copy: Some(n),
            ..f.clone()
        }
    }

    /// Every file of the archive, one after the other, and where it stands
    /// on the lists ([`Self::at`]). Right after a file it comes once more for
    /// each folder it was pasted into.
    pub fn each_at(&self, say: &mut dyn FnMut(u64, File)) -> std::io::Result<()> {
        self.each_first(&mut |pos, f| {
            let copies: Vec<(u64, File)> = (self.marks.also(&f.key))
                .map(|(n, s)| (pos | u64::from(n) << COPY, Self::copy(&f, n, &s.path)))
                .collect();
            say(pos, f);
            copies.into_iter().for_each(|(pos, f)| say(pos, f));
        })
    }

    /// Every file that is chosen in one of its places, once. It is given as
    /// it stands in its own folder.
    pub fn chosen(
        &self,
        has: &dyn Fn(&File) -> bool,
        say: &mut dyn FnMut(File),
    ) -> std::io::Result<()> {
        self.each(&mut |f| {
            let on =
                has(&f) || (self.marks.also(&f.key)).any(|(n, s)| has(&Self::copy(&f, n, &s.path)));
            if on {
                say(f);
            }
        })
    }

    fn each_first(&self, say: &mut dyn FnMut(u64, File)) -> std::io::Result<()> {
        let known = self.gallery.imported()?;
        cataloged_at(&self.catalog, &mut |pos, f| {
            if let Some(f) = self.imported(f, &known) {
                say(pos, f);
            }
        })?;
        self.gallery.each_at(&mut |pos, changed, a| {
            if let Some(f) = self.uploaded(a) {
                say(pos | GALLERY | if changed { CHANGES } else { 0 }, f);
            }
        })
    }

    /// Every file once.
    pub fn each(&self, say: &mut dyn FnMut(File)) -> std::io::Result<()> {
        self.each_first(&mut |_, f| say(f))
    }

    /// The files at these places. `None`: nothing is known of it any more.
    pub fn at(&self, places: &[u64]) -> std::io::Result<Vec<Option<File>>> {
        let known = self.gallery.imported()?;
        let of = |mine: &dyn Fn(u64) -> bool, off: u64| -> Vec<u64> {
            (places.iter().filter(|p| mine(**p)))
                .map(|p| p & !(off | COPY_BITS))
                .collect()
        };
        let mut own = Catalog::at(&self.catalog, &of(&|p| p & GALLERY == 0, 0))?.into_iter();
        let mut all = self
            .gallery
            .at(&of(&|p| p & (GALLERY | CHANGES) == GALLERY, GALLERY), false)?
            .into_iter();
        let mut new = self
            .gallery
            .at(&of(&|p| p & CHANGES != 0, GALLERY | CHANGES), true)?
            .into_iter();
        let first = places.iter().map(|p| match p {
            p if p & CHANGES != 0 => new.next()?.and_then(|a| self.uploaded(a)),
            p if p & GALLERY != 0 => all.next()?.and_then(|a| self.uploaded(a)),
            _ => own
                .next()?
                .and_then(cataloged_file)
                .and_then(|f| self.imported(f, &known)),
        });
        Ok(first
            .zip(places)
            .map(|(f, p)| match ((p & COPY_BITS) >> COPY) as u16 {
                0 => f,
                // Taken out of that folder since: its place stays empty.
                n => f.and_then(|f| {
                    let (_, s) = self.marks.also(&f.key).find(|(x, _)| *x == n)?;
                    Some(Self::copy(&f, n, &s.path))
                }),
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::marks::{Book, Mark};
    use crate::whose::Notes;
    use std::fs;

    fn id(n: u32) -> String {
        format!("00000000-0000-4000-8000-{n:012}")
    }

    #[test]
    fn the_two_lists_are_one_archive() {
        let d = std::env::temp_dir().join(format!("alp-archive-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let sum = "0".repeat(64);
        let canon = "Cameras/Canon/2026/2026-12/IMG_1.jpg";
        fs::write(
            d.join("files.catalog"),
            format!("{sum} 5 2026-12-10 {canon}\n{sum} 7 - Computers/Laptop/Old%20letter.pdf\n"),
        )
        .unwrap();
        let line = |n: u32, name: &str, at: &str, flags: &str| {
            format!("{} 9 2026-12-11 {name} Pixel {at} - - {flags} 59\n", id(n))
        };
        fs::write(
            d.join("gallery.list"),
            line(1, "IMG_1.jpg", canon, "f-")
                + &line(2, "PXL_2.jpg", "-", "--")
                + &line(3, "PXL_3.jpg", "-", "--"),
        )
        .unwrap();
        // One changed since, one came, one left.
        fs::write(
            d.join("gallery.changes"),
            line(2, "PXL_2.jpg", "-", "-a") + &line(4, "PXL_4.mp4", "-", "--") + "gone " + &id(3),
        )
        .unwrap();
        let book = Book::new(&d);
        let letter = PathBuf::from("Computers/Laptop/Old letter.pdf");
        book.mark(Mark::Favourite, std::slice::from_ref(&letter), true)
            .unwrap();
        book.rename(&Key::Archive(letter), "New letter.pdf")
            .unwrap();
        let archive = || Archive {
            catalog: d.join("files.catalog"),
            gallery: List::new(&d),
            whose: Notes::new(&d).load(),
            marks: book.load().unwrap(),
            binned: crate::bin_files::binned(&d).unwrap(),
        };
        let a = archive();
        let mut all = Vec::new();
        a.each_at(&mut |at, f| all.push((at, f))).unwrap();
        let names: Vec<&str> = all.iter().map(|(_, f)| f.name.as_str()).collect();
        assert_eq!(
            names,
            ["IMG_1.jpg", "New letter.pdf", "PXL_2.jpg", "PXL_4.mp4"]
        );
        // An imported photo has the gallery's star; a document its own.
        assert!(all[0].1.favourite && all[1].1.favourite && !all[2].1.favourite);
        assert_eq!(all[0].1.asset_id(), Some(id(1)));
        assert_eq!(
            all[0].1.folder(),
            ["Canon", "2026", "12 December", "2026-12-10"]
        );
        assert!(all[2].1.archived);
        // Each is read again at its place, in any order.
        let back: Vec<u64> = all.iter().rev().map(|(at, _)| *at).collect();
        let again = a.at(&back).unwrap();
        let want: Vec<Option<File>> = all.iter().rev().map(|(_, f)| Some(f.clone())).collect();
        assert_eq!(again, want);
        // Pasted into a folder: the same file once more, right after it.
        let mine = vec!["New folder".to_string()];
        book.make(&mine).unwrap();
        book.paste(&[all[0].1.key.clone(), all[3].1.key.clone()], &mine)
            .unwrap();
        let a = archive();
        let mut with = Vec::new();
        a.each_at(&mut |at, f| with.push((at, f))).unwrap();
        let names: Vec<&str> = with.iter().map(|(_, f)| f.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "IMG_1.jpg",
                "IMG_1.jpg",
                "New letter.pdf",
                "PXL_2.jpg",
                "PXL_4.mp4",
                "PXL_4.mp4"
            ]
        );
        assert_eq!(with[1].1.folder(), mine);
        assert_ne!(with[0].1.id(), with[1].1.id());
        let back: Vec<u64> = with.iter().rev().map(|(at, _)| *at).collect();
        let want: Vec<Option<File>> = with.iter().rev().map(|(_, f)| Some(f.clone())).collect();
        assert_eq!(a.at(&back).unwrap(), want);
        // Chosen where it was pasted, it is the file itself, once.
        let in_mine = Filter::new(Ask {
            path: mine.clone(),
            ..Ask::default()
        });
        let mut got = Vec::new();
        a.chosen(&|f| in_mine.finds(f), &mut |f| got.push(f))
            .unwrap();
        assert_eq!(got, [all[0].1.clone(), all[3].1.clone()]);
        let mut n = 0;
        a.each(&mut |_| n += 1).unwrap();
        assert_eq!(n, 4);
        // Taken out since: its place on an older list stays empty.
        book.unmake(&mine).unwrap();
        assert_eq!(archive().at(&[with[1].0]).unwrap(), [None]);
        // An imported photo in the gallery's bin is only there.
        let note = serde_json::json!({"library": "x", "items": {id(1): [
            {"id": id(1), "at": canon, "was": [5, 1, 1]}]}});
        fs::write(d.join("imports-bin"), note.to_string()).unwrap();
        let mut n = 0;
        archive()
            .each(&mut |f| n += u32::from(f.name != "IMG_1.jpg"))
            .unwrap();
        assert_eq!(n, 3);
        assert_eq!(archive().at(&[0]).unwrap(), [None]);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn devices_by_kind() {
        let f = |at: &str, device: &str| File {
            device: device.into(),
            ..File::new(Key::Archive(at.into()), "a.jpg", 1, None)
        };
        for (at, device, kind) in [
            ("Cameras/a/b.jpg", "Canon EOS", DeviceKind::Camera),
            ("Cameras/a/b.jpg", "GoPro HERO12", DeviceKind::Action),
            ("Phones/a/b.jpg", "Pixel", DeviceKind::Phone),
            ("Computers/a/b.jpg", "Laptop", DeviceKind::Computer),
        ] {
            assert_eq!(f(at, device).device_kind(), kind, "{device}");
        }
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

    /// Not a check: how long half a million files take to list, to page and to
    /// count, with the most groups a choice can have. Run by hand:
    /// `cargo test -p alp-live --lib --release many_files_cost -- --ignored
    /// --nocapture`.
    #[test]
    #[ignore = "a measurement, not a check"]
    fn many_files_cost() {
        use crate::filefound::{LISTS, chosen};
        use crate::pick::MOST_GROUPS;
        const MANY: u32 = 500_000;
        let d = std::env::temp_dir().join(format!("alp-many-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let day = |n: u32| format!("20{:02}-{:02}-{:02}", n % 20 + 5, n % 12 + 1, n % 28 + 1);
        let half = |from: u32, line: &dyn Fn(u32) -> String| -> String {
            (from..from + MANY / 2).map(line).collect()
        };
        let sum = "0".repeat(64);
        let canon = |n: u32| format!("{sum} 5 {} Cameras/Canon/2026/IMG_{n}.jpg\n", day(n));
        fs::write(d.join("files.catalog"), half(0, &canon)).unwrap();
        let phone = |n: u32| {
            let id = id(n);
            format!("{id} 9 {} PXL_{n}.jpg Pixel - - - -- 59\n", day(n))
        };
        fs::write(d.join("gallery.list"), half(MANY / 2, &phone)).unwrap();
        fs::write(d.join("gallery.changes"), "").unwrap();
        let a = Archive {
            catalog: d.join("files.catalog"),
            gallery: List::new(&d),
            whose: Notes::new(&d).load(),
            marks: Book::new(&d).load().unwrap(),
            binned: Arc::default(),
        };
        struct All(Archive);
        impl crate::filefound::Rows for All {
            fn each(&self, say: &mut dyn FnMut(u64, File)) -> std::io::Result<()> {
                self.0.each_at(say)
            }
            fn at(&self, places: &[u64]) -> std::io::Result<Vec<Option<File>>> {
                self.0.at(places)
            }
            fn lists(&self) -> Vec<crate::gallerylist::Stamp> {
                Vec::new()
            }
        }
        let (all, t) = (All(a), std::time::Instant::now());
        let ask = |path: &[&str], view| Ask {
            path: path.iter().map(|p| p.to_string()).collect(),
            view,
            sort: Sort::Date,
            ..Ask::default()
        };
        let (_, top) = LISTS.open("many", &ask(&[], View::Folders), &all).unwrap();
        eprintln!(
            "the top folder: {:?}, {} files",
            t.elapsed(),
            top.total.files
        );
        let t = std::time::Instant::now();
        let (_, g) = LISTS.open("many", &ask(&[], View::Gallery), &all).unwrap();
        eprintln!("the gallery: {:?}, {} shown", t.elapsed(), g.shown());
        let t = std::time::Instant::now();
        g.page(400_000, &all).unwrap();
        eprintln!("one page: {:?}", t.elapsed());
        let mut p = Picked::default();
        for n in 0..MOST_GROUPS {
            let year = (2005 + n % 20).to_string();
            p.group(
                Filter::new(ask(&["Pixel", &year], View::Folders)),
                n % 2 == 0,
            );
        }
        let t = std::time::Instant::now();
        let c = chosen(Some(&g), &all, &|f| p.takes(f), &mut |_, _| {}).unwrap();
        eprintln!(
            "counting {MOST_GROUPS} groups: {:?}, {}",
            t.elapsed(),
            c.total.files
        );
        let _ = fs::remove_dir_all(&d);
    }
}
