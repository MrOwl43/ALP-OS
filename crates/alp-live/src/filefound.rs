// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the finder finds, kept so that it can be paged through (demo 0.70:
//! Files, Import and Export).
//!
//! A list can hold a million files. It is read once as a stream; of each file
//! that is found only its place on the list stays, eight bytes, in the order
//! asked for. So every page is quick, also the last one, and the screen knows
//! from the start how long everything is. The names stay on the disk.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::filelist::{Ask, DeviceKind, File, Filter, Kind, Place, Sort, View, extension};
use crate::gallerylist::Stamp;
use crate::layout::Day;

/// Files of one page.
pub const PAGE: usize = 200;
/// Folders of one page: a disk can have a folder for every day of a life.
pub const FOLDERS: usize = 1000;
/// Names in one menu of the filters.
const MOST_NAMES: usize = 500;
/// Lists kept at once (the columns of the finder are one each), and files on
/// all of them together before the oldest goes.
const MOST_LISTS: usize = 16;
const KEPT_FILES: usize = 4_000_000;
/// Single files of one folder in the list of what is chosen, and lines of
/// that list. Beyond it a folder is one line with what is chosen in it.
const SINGLES: usize = 100;
const LINES: usize = 500;

/// A list of files that can be read again at a place.
pub trait Rows {
    /// Every file, and its place on the list.
    fn each(&self, say: &mut dyn FnMut(u64, File)) -> io::Result<()>;
    /// The files at these places; `None`: it is not there any more.
    fn at(&self, places: &[u64]) -> io::Result<Vec<Option<File>>>;
    /// The files the places are in.
    fn lists(&self) -> Vec<Stamp>;
    /// The notes that say more about the files.
    fn notes(&self) -> Vec<Stamp> {
        Vec::new()
    }
    /// The folders the person made.
    fn made(&self) -> Vec<Vec<String>> {
        Vec::new()
    }
}

/// A folder in the open one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Folder {
    pub name: String,
    pub files: u64,
    pub bytes: u64,
    /// The newest day in it.
    pub day: Option<Day>,
    /// The person made it.
    pub own: bool,
}

/// What the menus of the filters offer: made before the filters, so that one
/// can be changed for another.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Menus {
    pub kinds: BTreeSet<Kind>,
    pub devices: BTreeSet<String>,
    pub years: BTreeSet<u16>,
    pub formats: BTreeSet<String>,
    pub tags: BTreeSet<String>,
}

/// How many files, and how much.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Total {
    pub files: u64,
    pub bytes: u64,
    /// By [`Kind::ALL`].
    pub kinds: [u64; 4],
}

impl Total {
    fn add(&mut self, f: &File) {
        self.files += 1;
        self.bytes = self.bytes.saturating_add(f.size);
        if let Some(n) = Kind::ALL.iter().position(|k| *k == f.kind) {
            self.kinds[n] += 1;
        }
    }
}

/// Everything one look found.
#[derive(Debug, Default)]
pub struct Found {
    ask: Ask,
    /// The places of the files that are shown, in order.
    rows: Vec<u64>,
    /// The shape of each picture, in the gallery's view.
    pub shapes: Vec<u8>,
    /// In the gallery's view by date: the days, in order, and how many each
    /// has.
    pub days: Vec<(Option<Day>, u32)>,
    pub folders: Vec<Folder>,
    pub menus: Menus,
    /// All that was found, also in the folders below.
    pub total: Total,
}

/// The letters a name is sorted by: capitals do not count, and "IMG 9" comes
/// before "IMG 10".
fn natural(name: &str, to: &mut Vec<u8>) {
    let low = name.to_lowercase();
    let b = low.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if !b[i].is_ascii_digit() {
            to.push(b[i]);
            i += 1;
            continue;
        }
        let end = i + b[i..].iter().take_while(|c| c.is_ascii_digit()).count();
        let digits = &b[i..end];
        let zeros = digits.iter().take_while(|c| **c == b'0').count();
        let digits = &digits[zeros..];
        to.push(b'0');
        to.push(u8::try_from(digits.len()).unwrap_or(u8::MAX));
        to.extend(digits);
        i = end;
    }
}

fn day_bytes(d: Option<Day>) -> [u8; 4] {
    d.map_or([0; 4], |d| {
        let y = d.year().to_be_bytes();
        [y[0], y[1], d.month(), d.day()]
    })
}

/// What a file is sorted by, as bytes that compare like it.
fn key(sort: Sort, f: &File) -> Box<[u8]> {
    let mut k = Vec::with_capacity(f.name.len() + 16);
    match sort {
        Sort::Name => {}
        // In the bin the date is the day it went there.
        Sort::Date => match f.days_left {
            Some(left) => k.extend(left.to_be_bytes()),
            None => k.extend(day_bytes(f.day)),
        },
        Sort::Kind => {
            k.extend(extension(&f.name).as_bytes());
            k.push(0);
        }
        Sort::Size => k.extend(f.size.to_be_bytes()),
    }
    natural(&f.name, &mut k);
    // Two of one name always stand in the same order.
    k.push(0);
    k.extend(f.id().to_be_bytes());
    k.into_boxed_slice()
}

struct Row {
    key: Box<[u8]>,
    place: u64,
    day: Option<Day>,
    shape: u8,
}

/// Looks through the whole list for what `ask` wants.
pub fn look(ask: &Ask, rows: &dyn Rows) -> io::Result<Found> {
    let filter = Filter::new(ask.clone());
    let gallery = ask.view == View::Gallery;
    // The bin is one list, the last that went there first.
    let flat = gallery || filter.searches() || ask.place == Place::Bin;
    let mut found = Found {
        ask: ask.clone(),
        ..Found::default()
    };
    let mut folders: HashMap<String, Folder> = HashMap::new();
    let mut best: Vec<Row> = Vec::new();
    rows.each(&mut |place, f| {
        if !filter.inside(&f) {
            return;
        }
        found.menus.add(&f);
        if !filter.wants(&f) {
            return;
        }
        let twice = filter.twice(&f);
        if !twice {
            found.total.add(&f);
        } else if flat {
            return;
        }
        if !flat && let Some(name) = filter.next(&f) {
            let o = folders.entry(name).or_default();
            o.files += 1;
            o.bytes = o.bytes.saturating_add(f.size);
            o.day = o.day.max(f.day);
            return;
        }
        if gallery && !f.picture() {
            return;
        }
        best.push(Row {
            key: key(ask.sort, &f),
            place,
            day: f.day,
            shape: f.shape,
        });
    })?;
    if !flat {
        let made = rows.made();
        for (name, own) in filter.made(&made) {
            folders.entry(name.clone()).or_default().own |= own;
        }
    }
    best.sort_unstable_by(|a, b| a.key.cmp(&b.key));
    if ask.back {
        best.reverse();
    }
    if gallery {
        found.shapes = best.iter().map(|r| r.shape).collect();
        if ask.sort == Sort::Date && ask.place != Place::Bin {
            for r in &best {
                match found.days.last_mut() {
                    Some((d, n)) if *d == r.day => *n += 1,
                    _ => found.days.push((r.day, 1)),
                }
            }
        }
    }
    found.rows = best.into_iter().map(|r| r.place).collect();
    found.folders = in_order(folders, ask);
    Ok(found)
}

fn in_order(folders: HashMap<String, Folder>, ask: &Ask) -> Vec<Folder> {
    let mut v: Vec<(Vec<u8>, Folder)> = folders
        .into_iter()
        .map(|(name, mut f)| {
            let mut k = Vec::new();
            match ask.sort {
                Sort::Name | Sort::Kind => {}
                Sort::Date => k.extend(day_bytes(f.day)),
                Sort::Size => k.extend(f.bytes.to_be_bytes()),
            }
            natural(&name, &mut k);
            f.name = name;
            (k, f)
        })
        .collect();
    v.sort_unstable_by(|(a, x), (b, y)| a.cmp(b).then_with(|| x.name.cmp(&y.name)));
    if ask.back {
        v.reverse();
    }
    v.into_iter().map(|(_, f)| f).collect()
}

impl Menus {
    fn add(&mut self, f: &File) {
        // Most files say nothing new: nothing is copied for them.
        fn name(to: &mut BTreeSet<String>, n: &str) {
            if !n.is_empty() && to.len() < MOST_NAMES && !to.contains(n) {
                to.insert(n.to_string());
            }
        }
        self.kinds.insert(f.kind);
        self.years.extend(f.day.map(Day::year));
        name(&mut self.devices, &f.device);
        name(&mut self.formats, &extension(&f.name));
        for t in &f.tags {
            name(&mut self.tags, t);
        }
    }
}

impl Found {
    /// Files that are shown, page by page.
    pub fn shown(&self) -> usize {
        self.rows.len()
    }

    /// The files from `from` on, at most [`PAGE`].
    pub fn page(&self, from: usize, rows: &dyn Rows) -> io::Result<Vec<Option<File>>> {
        let to = self.rows.len().min(from.saturating_add(PAGE));
        rows.at(self.rows.get(from..to).unwrap_or_default())
    }

    /// The numbers of these files, for a choice from one file to another.
    pub fn ids(&self, from: usize, to: usize, rows: &dyn Rows) -> io::Result<Vec<u64>> {
        let places = self.rows.get(from..to).unwrap_or_default();
        Ok(rows.at(places)?.iter().flatten().map(File::id).collect())
    }
}

/// What is chosen of a list: everything, and for each folder and each day of
/// `found` how many of its files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Chosen {
    pub total: Total,
    pub folders: Vec<u64>,
    pub days: Vec<u32>,
}

/// Counts what `has` names.
pub fn chosen(
    found: Option<&Found>,
    rows: &dyn Rows,
    has: &dyn Fn(&File) -> bool,
    say: &mut dyn FnMut(&File, bool),
) -> io::Result<Chosen> {
    let none = Found::default();
    let here = found.unwrap_or(&none);
    let filter = found.map(|f| Filter::new(f.ask.clone()));
    let mut c = Chosen {
        folders: vec![0; here.folders.len()],
        days: vec![0; here.days.len()],
        ..Chosen::default()
    };
    let folders: HashMap<&str, usize> = (here.folders.iter().enumerate())
        .map(|(n, f)| (f.name.as_str(), n))
        .collect();
    let days: HashMap<Option<Day>, usize> = (here.days.iter().enumerate())
        .map(|(n, (d, _))| (*d, n))
        .collect();
    // A file and what was pasted of it come one after the other: it counts
    // once.
    let mut before = false;
    rows.each(&mut |_, f| {
        let on = has(&f);
        let again = f.copy.is_some() && before;
        before = on || again;
        say(&f, on && !again);
        if !on {
            return;
        }
        if !again {
            c.total.add(&f);
        }
        let Some(filter) = filter.as_ref().filter(|x| x.finds(&f)) else {
            return;
        };
        if !folders.is_empty()
            && let Some(n) = filter.next(&f).and_then(|n| folders.get(n.as_str()))
        {
            c.folders[*n] += 1;
        }
        if f.picture()
            && !filter.twice(&f)
            && let Some(n) = days.get(&f.day)
        {
            c.days[*n] += 1;
        }
    })?;
    Ok(c)
}

/// A line of the list of what is chosen (Import and Export).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// Its folders from the top; for a single file those it stands in.
    pub folder: Vec<String>,
    pub file: Option<File>,
    pub files: u64,
    pub bytes: u64,
}

/// The same files as a list a person can read: a folder that is chosen as a
/// whole is one line.
#[derive(Default)]
pub struct Basket {
    top: Node,
    singles: usize,
}

#[derive(Default)]
struct Node {
    all: u64,
    on: u64,
    bytes: u64,
    below: BTreeMap<String, Node>,
    /// The chosen files right in it, as long as they are few.
    files: Vec<File>,
    files_on: u64,
    files_bytes: u64,
}

impl Basket {
    /// Every file of the list, chosen or not.
    pub fn take(&mut self, f: &File, on: bool) {
        let add = |n: &mut Node| {
            n.all += 1;
            if on {
                n.on += 1;
                n.bytes = n.bytes.saturating_add(f.size);
            }
        };
        let mut at = &mut self.top;
        add(at);
        for name in f.folder() {
            at = at.below.entry(name).or_default();
            add(at);
        }
        if on {
            at.files_on += 1;
            at.files_bytes = at.files_bytes.saturating_add(f.size);
            if at.files.len() <= SINGLES && self.singles < LINES * 20 {
                at.files.push(f.clone());
                self.singles += 1;
            }
        }
    }

    /// The lines, folders first, and how many more there are. `whole`: may
    /// everything be one line (a whole device)?
    pub fn lines(self, whole: bool) -> (Vec<Line>, usize) {
        let mut v = Vec::new();
        self.top.lines(&mut Vec::new(), whole, &mut v);
        v.sort_by_key(|l| l.file.is_some());
        let more = v.len().saturating_sub(LINES);
        v.truncate(LINES);
        (v, more)
    }
}

impl Node {
    fn lines(self, at: &mut Vec<String>, whole: bool, to: &mut Vec<Line>) {
        if self.on == 0 {
            return;
        }
        let top = at.is_empty();
        if self.on == self.all && (!top || whole) && (self.all > 1 || top) {
            to.push(Line {
                folder: at.clone(),
                file: None,
                files: self.on,
                bytes: self.bytes,
            });
            return;
        }
        if self.files_on > SINGLES as u64 || (self.files.len() as u64) < self.files_on {
            to.push(Line {
                folder: at.clone(),
                file: None,
                files: self.files_on,
                bytes: self.files_bytes,
            });
        } else {
            to.extend(self.files.into_iter().map(|f| Line {
                folder: at.clone(),
                files: 1,
                bytes: f.size,
                file: Some(f),
            }));
        }
        for (name, n) in self.below {
            at.push(name);
            n.lines(at, whole, to);
            at.pop();
        }
    }
}

/// What the side menu offers: every device and its kind, and how many files
/// each has, the named ones first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Places {
    pub devices: Vec<OfDevice>,
}

/// A device, and how many of its files there are and are photos.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfDevice {
    pub name: String,
    pub kind: DeviceKind,
    pub files: u64,
    pub photos: u64,
}

pub fn places(rows: &dyn Rows) -> io::Result<Places> {
    let mut by: BTreeMap<String, OfDevice> = BTreeMap::new();
    rows.each(&mut |_, f| {
        if f.copy.is_some() {
            return;
        }
        let photo = u64::from(f.kind == Kind::Photo);
        if let Some(p) = by.get_mut(&f.device) {
            p.files += 1;
            p.photos += photo;
        } else if by.len() < MOST_NAMES {
            let p = OfDevice {
                name: f.device.clone(),
                kind: f.device_kind(),
                files: 1,
                photos: photo,
            };
            by.insert(f.device.clone(), p);
        }
    })?;
    let mut devices: Vec<OfDevice> = by.into_values().collect();
    let other = |n: &str| [crate::whose::OTHER_FILES, crate::filelist::OTHER_DEVICES].contains(&n);
    devices.sort_by_key(|p| (other(&p.name), p.name.to_lowercase()));
    Ok(Places { devices })
}

/// The names of the lists in [`LISTS`].
pub const ARCHIVE: &str = "archive";
pub const BIN: &str = "bin";
pub const SECRET: &str = "secret";
pub const DISK: &str = "disk";

/// Every list the screen pages through.
pub static LISTS: Lists = Lists::new();

/// The lists the screen pages through now.
pub struct Lists {
    kept: Mutex<Kept>,
    /// Held while the whole archive is read: who asks the same at that
    /// moment gets what was found, and does not read it once more.
    looking: Mutex<()>,
}

struct Kept {
    last: u64,
    all: VecDeque<One>,
}

struct One {
    number: u64,
    of: &'static str,
    lists: Vec<Stamp>,
    notes: Vec<Stamp>,
    found: Arc<Found>,
}

impl Default for Lists {
    fn default() -> Self {
        Self::new()
    }
}

impl Lists {
    pub const fn new() -> Self {
        Self {
            kept: Mutex::new(Kept {
                last: 0,
                all: VecDeque::new(),
            }),
            looking: Mutex::new(()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Finds `ask` in the list `of`, or what was found before when nothing
    /// changed since. The number is for [`Self::again`].
    pub fn open(
        &self,
        of: &'static str,
        ask: &Ask,
        rows: &dyn Rows,
    ) -> io::Result<(u64, Arc<Found>)> {
        let _one = self.looking.lock().unwrap_or_else(PoisonError::into_inner);
        let (lists, notes) = (rows.lists(), rows.notes());
        if let Some(o) = self
            .lock()
            .all
            .iter()
            .find(|o| (o.of, &o.lists, &o.notes) == (of, &lists, &notes) && o.found.ask == *ask)
        {
            return Ok((o.number, o.found.clone()));
        }
        // Not under the lock of the pages: it can take a second.
        let found = Arc::new(look(ask, rows)?);
        let mut k = self.lock();
        k.last += 1;
        let number = k.last;
        k.all.push_back(One {
            number,
            of,
            lists,
            notes,
            found: found.clone(),
        });
        while k.all.len() > MOST_LISTS
            || (k.all.len() > 1
                && k.all.iter().map(|o| o.found.shown()).sum::<usize>() > KEPT_FILES)
        {
            k.all.pop_front();
        }
        Ok((number, found))
    }

    /// The list of that number, while its places still hold.
    pub fn again(&self, of: &'static str, number: u64, rows: &dyn Rows) -> Option<Arc<Found>> {
        let now = rows.lists();
        let k = self.lock();
        let o = (k.all.iter()).find(|o| o.number == number && o.of == of)?;
        let still = o.lists.len() == now.len() && o.lists.iter().zip(&now).all(|(a, b)| a.still(b));
        still.then(|| o.found.clone())
    }

    /// Nothing of the list `of` stays in memory.
    pub fn forget(&self, of: &'static str) {
        self.lock().all.retain(|o| o.of != of);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filelist::{Key, shape};
    use crate::whose::OTHER_FILES;

    struct Some_(Vec<File>);
    impl Rows for Some_ {
        fn each(&self, say: &mut dyn FnMut(u64, File)) -> io::Result<()> {
            for (n, f) in self.0.iter().enumerate() {
                say(n as u64, f.clone());
            }
            Ok(())
        }
        fn at(&self, places: &[u64]) -> io::Result<Vec<Option<File>>> {
            Ok(places
                .iter()
                .map(|n| self.0.get(*n as usize).cloned())
                .collect())
        }
        fn lists(&self) -> Vec<Stamp> {
            vec![Stamp::default()]
        }
    }

    fn f(name: &str, size: u64, day: &str, device: &str, from: &str) -> File {
        File {
            device: device.into(),
            from: from.into(),
            ..File::new(Key::Gallery(name.into()), name, size, Day::parse(day))
        }
    }

    fn files() -> Some_ {
        let mut v = vec![
            f("IMG_10.jpg", 4, "2026-12-10", "Pixel", ""),
            f("img_9.jpg", 5, "2026-12-11", "Pixel", "Other"),
            f("Shot.png", 6, "2026-11-01", "Pixel", "Screenshots"),
            f("VID.mp4", 100, "2026-11-01", "Pixel", ""),
            f("R6.CR3", 30, "2025-12-10", "Canon EOS", ""),
            f("Letter.pdf", 1, "2025-01-02", "Laptop", ""),
            f("old.jpg", 2, "", OTHER_FILES, ""),
        ];
        v[0].favourite = true;
        v[0].tags = vec!["Family".into()];
        v[4].archived = true;
        Some_(v)
    }

    fn ask(place: &str, path: &[&str]) -> Ask {
        Ask {
            place: Place::from_word(place).unwrap(),
            path: path.iter().map(|p| p.to_string()).collect(),
            sort: Sort::Name,
            ..Ask::default()
        }
    }

    fn names(a: &Ask) -> (Vec<String>, Vec<String>) {
        let rows = files();
        let found = look(a, &rows).unwrap();
        let page = found.page(0, &rows).unwrap();
        (
            (found.folders.iter())
                .map(|f| format!("{} {}", f.name, f.files))
                .collect(),
            page.into_iter().map(|f| f.unwrap().name).collect(),
        )
    }

    #[test]
    fn folders_by_device_app_year_month_and_day() {
        let none: [String; 0] = [];
        let (folders, here) = names(&ask("all", &[]));
        assert_eq!(
            folders,
            ["Canon EOS 1", "Laptop 1", "Other files 1", "Pixel 4"]
        );
        assert_eq!(here, none);
        // An app called "Other" is no folder of its own.
        assert_eq!(
            names(&ask("all", &["Pixel"])).0,
            ["2026 3", "Screenshots 1"]
        );
        assert_eq!(
            names(&ask("all", &["Pixel", "2026"])).0,
            ["11 November 1", "12 December 2"]
        );
        assert_eq!(
            names(&ask("all", &["Pixel", "2026", "12 December"])).0,
            ["2026-12-10 1", "2026-12-11 1"]
        );
        let day = ["Pixel", "2026", "12 December", "2026-12-11"];
        assert_eq!(names(&ask("all", &day)).1, ["img_9.jpg"]);
        assert_eq!(
            names(&ask("all", &day[..3])).1,
            none,
            "its files stand in their days"
        );
        assert_eq!(
            names(&ask("all", &["Other files", "No date"])).1,
            ["old.jpg"]
        );
        // A device's own place begins below it.
        assert_eq!(
            names(&ask(
                "device:Pixel",
                &["Screenshots", "2026", "11 November", "2026-11-01"]
            ))
            .1,
            ["Shot.png"]
        );
        assert_eq!(names(&ask("all", &["Nothing"])), (vec![], vec![]));
    }

    /// A file, what was pasted of it, and folders of the person's own.
    struct Pasted(Some_);
    impl Rows for Pasted {
        fn each(&self, say: &mut dyn FnMut(u64, File)) -> io::Result<()> {
            self.0.each(say)
        }
        fn at(&self, places: &[u64]) -> io::Result<Vec<Option<File>>> {
            self.0.at(places)
        }
        fn lists(&self) -> Vec<Stamp> {
            self.0.lists()
        }
        fn made(&self) -> Vec<Vec<String>> {
            let p = |p: &[&str]| p.iter().map(|x| x.to_string()).collect();
            vec![p(&["Mine"]), p(&["Pixel", "Empty"])]
        }
    }

    fn pasted() -> Pasted {
        let mut v = files().0;
        let mut copy = v[0].clone();
        (copy.shelf, copy.copy) = (Some(vec!["Mine".into()]), Some(1));
        v.insert(1, copy);
        Pasted(Some_(v))
    }

    #[test]
    fn the_bin_is_one_list_by_the_day_a_file_went_there() {
        let mut v = files().0;
        for (n, f) in v.iter_mut().enumerate() {
            f.days_left = Some(if n == 2 { 120 } else { 50 + n as u16 });
        }
        let third = v[2].name.clone();
        let rows = Some_(v);
        let bin = look(
            &Ask {
                sort: Sort::Date,
                back: true,
                ..ask("bin", &[])
            },
            &rows,
        )
        .unwrap();
        assert!(bin.folders.is_empty());
        assert_eq!(bin.shown() as u64, bin.total.files);
        let first = bin.page(0, &rows).unwrap()[0].clone().unwrap();
        assert_eq!(first.name, third);
    }

    #[test]
    fn a_pasted_file_shows_twice_and_counts_once() {
        let rows = pasted();
        let look = |a: &Ask| look(a, &rows).unwrap();
        let folders = |a: &Ask| -> Vec<String> {
            (look(a).folders.iter())
                .map(|f| format!("{} {}{}", f.name, f.files, if f.own { " own" } else { "" }))
                .collect()
        };
        let all = ask("all", &[]);
        assert_eq!(look(&all).total.files, 7);
        assert_eq!(
            folders(&all),
            [
                "Canon EOS 1",
                "Laptop 1",
                "Mine 1 own",
                "Other files 1",
                "Pixel 4"
            ]
        );
        let mine = look(&ask("all", &["Mine"]));
        assert_eq!((mine.total.files, mine.shown()), (1, 1));
        // An empty folder shows where it was made, and not when only some
        // files are wanted.
        assert_eq!(
            folders(&ask("device:Pixel", &[])),
            ["2026 3", "Empty 0 own", "Screenshots 1"]
        );
        let photos = Ask {
            kind: Some(Kind::Photo),
            ..ask("all", &["Pixel"])
        };
        assert_eq!(folders(&photos), ["2026 2", "Screenshots 1"]);
        // All pictures of the archive: each once.
        let gallery = Ask {
            view: View::Gallery,
            ..all.clone()
        };
        let (found, n) = (look(&gallery), 6);
        assert_eq!((found.shown(), found.shapes.len()), (n, n));
        // Everything is chosen, or only what stands in the folder.
        let count = |a: &Ask, list: &Ask| {
            let f = Filter::new(a.clone());
            let found = self::look(list, &rows).unwrap();
            let c = chosen(Some(&found), &rows, &|x| f.finds(x), &mut |_, _| {}).unwrap();
            (c.total.files, c.folders)
        };
        assert_eq!(count(&all, &all), (7, vec![1, 1, 1, 1, 4]));
        assert_eq!(
            count(&ask("all", &["Mine"]), &all),
            (1, vec![0, 0, 1, 0, 0])
        );
        assert_eq!(places(&rows).unwrap().devices.len(), 4);
    }

    #[test]
    fn places_hold_what_they_say() {
        let all = |p: &str| look(&ask(p, &[]), &files()).unwrap().total.files;
        assert_eq!(all("all"), 7);
        assert_eq!(all("favourites"), 1);
        assert_eq!(all("archive"), 1);
        assert_eq!(all("kind:photo"), 5);
        assert_eq!(all("tag:Family"), 1);
        assert_eq!(all("device:Pixel"), 4);
        assert!(Place::from_word("kind:all").is_none() && Place::from_word("x").is_none());
    }

    #[test]
    fn the_best_backgrounds_are_calm_photos_of_ones_own() {
        let id = |n: u128| format!("00000000-0000-4000-8000-{n:012x}");
        let photo = |n: u128, from: &str, shape| File {
            from: from.into(),
            shape,
            ..File::new(Key::Gallery(id(n)), format!("{n}.jpg"), 1, None)
        };
        let mut v = vec![
            photo(1, "", shape(4, 3)),
            photo(2, "", shape(3, 4)),
            photo(3, "Screenshots", shape(4, 3)),
            photo(4, "", shape(4, 3)),
            photo(5, "", shape(4, 3)),
        ];
        v[3].archived = true;
        let found = [1, 2, 3, 4].map(|n| crate::whose::number(&id(n)).unwrap());
        let names = |wide| {
            let a = Ask {
                best: Some(std::sync::Arc::new(found.into())),
                wide,
                view: View::Gallery,
                ..ask("best", &[])
            };
            let rows = Some_(v.clone());
            let page = look(&a, &rows).unwrap().page(0, &rows).unwrap();
            page.into_iter()
                .map(|f| f.unwrap().name)
                .collect::<Vec<_>>()
        };
        assert_eq!(names(None), ["1.jpg", "2.jpg"]);
        assert_eq!(names(Some(true)), ["1.jpg"]);
        assert_eq!(names(Some(false)), ["2.jpg"]);
        assert!(
            look(&ask("best", &[]), &Some_(v.clone()))
                .unwrap()
                .total
                .files
                == 0,
            "not asked"
        );
    }

    #[test]
    fn a_search_and_the_filters() {
        let with = |f: &dyn Fn(&mut Ask)| {
            let mut a = ask("all", &[]);
            f(&mut a);
            names(&a)
        };
        // A search shows files only, from every folder below.
        assert_eq!(
            with(&|a| a.search = "IMG jpg".into()),
            (vec![], vec!["img_9.jpg".into(), "IMG_10.jpg".into()])
        );
        let below = |everywhere| {
            with(&|a| {
                a.path = vec!["Canon EOS".into()];
                a.search = "r".into();
                a.everywhere = everywhere;
            })
            .1
            .len()
        };
        assert_eq!((below(false), below(true)), (1, 2));
        // Filters keep the folders.
        assert_eq!(with(&|a| a.kind = Some(Kind::Video)).0, ["Pixel 1"]);
        assert_eq!(with(&|a| a.year = Some(2025)).0.len(), 2);
        assert_eq!(with(&|a| a.format = Some("pdf".into())).0, ["Laptop 1"]);
        assert_eq!(with(&|a| a.tag = Some("Family".into())).0, ["Pixel 1"]);
        assert_eq!(with(&|a| a.device = Some("Laptop".into())).0.len(), 1);
        // The menus show what there is without the filters.
        let mut a = ask("all", &[]);
        a.kind = Some(Kind::Video);
        let m = look(&a, &files()).unwrap().menus;
        assert_eq!((m.kinds.len(), m.devices.len(), m.years.len()), (3, 4, 2));
        assert_eq!(m.formats.len(), 5);
        assert!(m.tags.contains("Family"));
    }

    #[test]
    fn what_smart_search_found_is_found_too() {
        let id = |n: u32| format!("00000000-0000-4000-8000-{n:012}");
        let mut v = files();
        v.0[0].key = Key::Gallery(id(1));
        v.0[4].key = Key::Archive("Cameras/Canon/R6.CR3".into());
        v.0[4].asset = crate::whose::number(&id(2));
        let mut a = ask("all", &[]);
        a.search = "dog".into();
        assert_eq!(look(&a, &v).unwrap().total.files, 0);
        let both = [1, 2].map(|n| crate::whose::number(&id(n)).unwrap());
        a.smart = Some(Arc::new(both.into_iter().collect()));
        assert_eq!(look(&a, &v).unwrap().total.files, 2);
    }

    #[test]
    fn sorted_both_ways() {
        let all = |sort: &str, back: bool| {
            let mut a = ask("all", &[]);
            a.search = ".".into();
            a.sort = Sort::from_word(sort).unwrap();
            a.back = back;
            names(&a).1
        };
        assert_eq!(all("size", true)[..2], ["VID.mp4", "R6.CR3"]);
        assert_eq!(all("date", true)[..2], ["img_9.jpg", "IMG_10.jpg"]);
        // Without a day: last when the newest come first.
        assert_eq!(all("date", true)[6], "old.jpg");
        assert_eq!(all("kind", false)[0], "R6.CR3");
        for s in ["name", "date", "kind", "size"] {
            let (one, mut other) = (all(s, false), all(s, true));
            other.reverse();
            assert_eq!(one, other, "{s}");
        }
        // Folders follow the same order.
        let mut a = ask("all", &[]);
        a.sort = Sort::Size;
        a.back = true;
        assert_eq!(names(&a).0[0], "Pixel 4");
    }

    #[test]
    fn the_gallery_knows_its_days_and_shapes() {
        let mut a = ask("all", &[]);
        a.view = View::Gallery;
        a.sort = Sort::Date;
        a.back = true;
        let found = look(&a, &files()).unwrap();
        let days: Vec<(Option<Day>, u32)> = found.days.clone();
        assert_eq!(days.len(), 5);
        assert_eq!(days[0], (Day::parse("2026-12-11"), 1));
        assert_eq!(days[2].1, 2);
        assert_eq!(days[4], (None, 1));
        // The letter is no picture, but it is counted below.
        assert_eq!((found.shown(), found.shapes.len()), (6, 6));
        assert_eq!(found.total.files, 7);
        a.sort = Sort::Name;
        assert!(look(&a, &files()).unwrap().days.is_empty());
        assert_eq!(shape(3000, 2000), crate::filelist::USUAL_SHAPE);
        assert_eq!((shape(1, 9), shape(9, 1), shape(0, 5)), (0, 93, 59));
    }

    #[test]
    fn a_long_list_is_paged_to_its_end() {
        let many = Some_(
            (0..5000)
                .rev()
                .map(|n| f(&format!("{n}.jpg"), 1, "2026-12-01", "P", ""))
                .collect(),
        );
        let a = ask("all", &["P", "2026", "12 December", "2026-12-01"]);
        let found = look(&a, &many).unwrap();
        assert_eq!(
            (found.shown(), found.total.files, found.total.bytes),
            (5000, 5000, 5000)
        );
        let name = |from| found.page(from, &many).unwrap()[0].clone().unwrap().name;
        assert_eq!((name(0), name(4900)), ("0.jpg".into(), "4900.jpg".into()));
        assert_eq!(found.page(4900, &many).unwrap().len(), 100);
        assert!(found.page(9999, &many).unwrap().is_empty());
        assert_eq!(found.ids(10, 20, &many).unwrap().len(), 10);
    }

    #[test]
    fn a_list_is_kept_until_something_changes() {
        let (l, rows) = (Lists::new(), files());
        let a = ask("all", &[]);
        let (n, _) = l.open("archive", &a, &rows).unwrap();
        assert_eq!(l.open("archive", &a, &rows).unwrap().0, n);
        assert_ne!(l.open("secret", &a, &rows).unwrap().0, n);
        assert_ne!(
            l.open("archive", &ask("favourites", &[]), &rows).unwrap().0,
            n
        );
        assert!(l.again("archive", n, &rows).is_some());
        // Never the list of another place.
        assert!(l.again("secret", n, &rows).is_none());
        l.forget("archive");
        assert!(l.again("archive", n, &rows).is_none());
        // The oldest goes.
        let first = l.open("archive", &a, &rows).unwrap().0;
        for n in 0..MOST_LISTS {
            let a = ask(&format!("tag:{n}"), &[]);
            l.open("archive", &a, &rows).unwrap();
        }
        assert!(l.again("archive", first, &rows).is_none());
    }

    #[test]
    fn what_is_chosen_is_counted_for_every_folder_and_day() {
        let rows = files();
        let found = look(&ask("all", &["Pixel"]), &rows).unwrap();
        let has = |f: &File| f.device == "Pixel" && f.name != "VID.mp4" || f.name == "old.jpg";
        let c = chosen(Some(&found), &rows, &has, &mut |_, _| {}).unwrap();
        assert_eq!((c.total.files, c.total.bytes), (4, 17));
        assert_eq!(c.folders, [2, 1], "2026 in part, Screenshots whole");
        let mut a = ask("all", &[]);
        (a.view, a.sort) = (View::Gallery, Sort::Date);
        let found = look(&a, &rows).unwrap();
        let c = chosen(Some(&found), &rows, &has, &mut |_, _| {}).unwrap();
        assert_eq!(c.days, [1, 0, 1, 1, 1]);
    }

    #[test]
    fn whole_folders_are_one_line() {
        let lines = |has: &dyn Fn(&File) -> bool, whole| {
            let mut b = Basket::default();
            files().0.iter().for_each(|f| b.take(f, has(f)));
            let (v, more) = b.lines(whole);
            assert_eq!(more, 0);
            v.iter()
                .map(|l| {
                    let mut at = l.folder.clone();
                    at.extend(l.file.as_ref().map(|f| f.name.clone()));
                    format!("{} {}", at.join("/"), l.files)
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(lines(&|f| f.device == "Pixel", false), ["Pixel 4"]);
        // All but one: the rest by folders, then single files.
        assert_eq!(
            lines(&|f| f.device == "Pixel" && f.name != "VID.mp4", false),
            [
                "Pixel/2026/12 December 2",
                "Pixel/Screenshots/2026/11 November/2026-11-01/Shot.png 1"
            ]
        );
        assert_eq!(lines(&|_| true, true), [" 7"]);
        assert_eq!(lines(&|_| true, false).len(), 4);
        assert!(lines(&|_| false, true).is_empty());
    }

    #[test]
    fn very_many_single_files_are_one_line_too() {
        let mut b = Basket::default();
        for n in 0..1000 {
            b.take(&f(&format!("{n}.jpg"), 2, "2026-12-01", "P", ""), n != 5);
        }
        let (v, _) = b.lines(false);
        assert_eq!(v.len(), 1);
        assert_eq!(
            (v[0].files, v[0].bytes, v[0].file.is_some()),
            (999, 1998, false)
        );
    }
}
