// SPDX-License-Identifier: AGPL-3.0-or-later
//! Import: photos and videos from a plugged-in disk or card into the
//! archive's folders (plan `files-import-archive-only.md` section 4, ADR
//! 0051), built for cards of a few gigabytes and disks of many terabytes
//! alike.
//!
//! - **The source is only read.** It is mounted read-only
//!   ([`crate::media`]); links are never followed.
//! - **Nothing in the archive is changed or replaced.** A name that is
//!   taken gets a number.
//! - **It can stop at any moment** (power cut, unplugged, full, the person)
//!   and goes on later: what is done is noted per disk, by name, size and
//!   date, so nothing is read twice and a card put in again shows only what
//!   is new. The list of files lives on the disk, not in memory; one folder
//!   of the source is worked on at a time.
//! - **Every file is checked:** SHA-256 while it is read, and again from the
//!   finished copy, before it counts. The sum stays in the catalog
//!   ([`Catalog`]), which also finds a photo that is in the archive already.
//!
//! This module knows no disk ids, mounts or tools: the caller gives the
//! folders, and the metadata through [`Meta`].

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use bitcoin_hashes::{Hash, HashEngine, sha256};

use crate::layout::{self, Day, FileFacts, Kind, MonthState, Source};
use crate::pick::{Picked, last_group, short};

const BLOCK: usize = 1 << 20;
/// Files read for metadata, and placed, in one go.
const BATCH: usize = 250;
/// Bytes copied before the disk is waited for ([`Work::finish`]).
const GROUP: u64 = 256 << 20;
/// Files the disk is asked to make safe at the same time.
const SYNCS: usize = 8;
/// Room that always stays free in the archive.
pub const KEEP_FREE: u64 = 2 << 30;
/// Unfinished copies, in the archive (so the last step is only a new name).
pub const STAGING: &str = ".alp-import";
/// Folders deeper than this are left out (a disk made to be endless).
const DEPTH: usize = 64;
const O_NOFOLLOW: i32 = 0o400_000;

/// What is known about a file from inside it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts {
    pub taken: Option<Day>,
    pub make: Option<String>,
    pub model: Option<String>,
}

/// Reads dates and cameras (an outside program; no parser of our own).
/// Answers in the order asked. `None`: the program does not work at all;
/// the import stops, for every photo would land under "Other photos".
pub trait Meta {
    fn read(&mut self, files: &[PathBuf]) -> Option<Vec<Facts>>;
}

/// Why an import ended before its end. Each can go on later.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    /// The person stopped it.
    Asked,
    /// The disk was unplugged.
    SourceGone,
    /// No room left in the archive; this much more is needed.
    Full { more: u64 },
    /// The archive cannot be written.
    Archive(String),
    /// Dates and cameras cannot be read.
    Meta,
}

/// What was found on the disk.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Found {
    pub photos: u64,
    pub videos: u64,
    /// Files beside photos (`.xmp`, `.aae`): they go with them.
    pub beside: u64,
    pub bytes: u64,
    /// Imported from this disk before.
    pub known: u64,
    /// Folders or names that could not be read.
    pub unread: u64,
    /// Files that are no photos or videos: they stay on the disk.
    pub left: u64,
}

/// How far an import is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct At {
    pub files: u64,
    pub all_files: u64,
    pub bytes: u64,
    pub all_bytes: u64,
    /// Copied into the archive.
    pub photos: u64,
    pub videos: u64,
    /// In the archive already, so not copied again.
    pub same: u64,
    /// Could not be read from the disk; everything else went on.
    pub failed: u64,
}

/// The folders an import works with.
#[derive(Debug, Clone)]
pub struct Places {
    /// The disk's root.
    pub source: PathBuf,
    /// The archive's top folder.
    pub archive: PathBuf,
    /// Our notes about this disk ([`Notes`]), in the index.
    pub notes: PathBuf,
    /// The catalog of the archive's files, in the index.
    pub catalog: PathBuf,
    /// Who owns the archive's files (`None` in tests).
    pub owner: Option<u32>,
    /// Puts everything written on the archive's disk. gocryptfs keeps a
    /// small file in every folder that names in it cannot be read without,
    /// and never syncs it: only this makes a new folder safe
    /// ([`crate::archive::settle`]).
    pub settle: fn() -> std::io::Result<()>,
    /// Photos that a phone sent with the app: not copied a second time.
    pub sent: Sent,
}

/// What phones sent, for [`Places`]: the photo service keeps it, not our
/// catalog.
#[derive(Debug, Clone, Copy)]
pub struct Sent {
    /// Those of these sizes: a gallery may have millions.
    pub list: fn(&HashSet<u64>) -> std::io::Result<Vec<SentPhoto>>,
    /// Is this one shown in the gallery now? One in its bin is about to go,
    /// so it does not count. `None`: no answer.
    pub shown: fn(&str) -> Option<bool>,
}

impl Sent {
    pub const NONE: Self = Self {
        list: |_| Ok(Vec::new()),
        shown: |_| None,
    };
}

pub struct SentPhoto {
    pub id: String,
    pub size: u64,
    /// Its place in the archive.
    pub at: PathBuf,
    /// Its SHA-256, once it was read; empty: it cannot be read.
    pub sha: Option<String>,
}

/// A path as one word: any name a disk can hold.
pub(crate) fn word(p: &Path) -> String {
    let mut out = String::new();
    for &b in p.as_os_str().as_bytes() {
        if b.is_ascii_graphic() && b != b'%' {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02x}"));
        }
    }
    out
}

pub(crate) fn unword(w: &str) -> Option<PathBuf> {
    let b = w.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    let p = PathBuf::from(<std::ffi::OsStr as OsStrExt>::from_bytes(&out));
    // Our own lists, but never a way out of the folder all the same.
    p.components()
        .all(|c| matches!(c, Component::Normal(_)))
        .then_some(p)
}

/// One file of the source as the list has it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Item {
    path: PathBuf,
    size: u64,
    date: i64,
}

impl Item {
    fn line(&self) -> String {
        format!("{} {} {}", self.size, self.date, word(&self.path))
    }

    fn parse(l: &str) -> Option<Self> {
        let mut w = l.split(' ');
        let (size, date, path) = (w.next()?, w.next()?, w.next()?);
        if w.next().is_some() {
            return None;
        }
        Some(Self {
            path: unword(path)?,
            size: size.parse().ok()?,
            date: date.parse().ok()?,
        })
    }

    /// Short enough to keep one for every file of a full disk in memory.
    fn key(&self) -> u64 {
        short(&self.line())
    }

    /// Its line in the list of what is done: no name, so a file that leaves
    /// the archive leaves none behind there.
    fn done(&self, mark: u64) -> String {
        format!("#{:016x}.{mark:016x}", self.key())
    }
}

/// The start and the end of a file, as a number: a photo edited or exchanged
/// under its old name, size and date has another one (ADR 0079). Reading all
/// of every known file would take as long as the import did.
fn mark(f: &mut fs::File, size: u64) -> std::io::Result<u64> {
    let mut e = sha256::HashEngine::default();
    let mut buf = Vec::new();
    f.rewind()?;
    f.take(MARK).read_to_end(&mut buf)?;
    e.input(&buf);
    if size > MARK {
        buf.clear();
        f.seek(SeekFrom::Start((size - MARK).max(MARK)))?;
        f.take(MARK).read_to_end(&mut buf)?;
        e.input(&buf);
    }
    let b = sha256::Hash::from_engine(e).to_byte_array();
    f.rewind()?;
    Ok(b[..8].iter().fold(0, |n, x| n << 8 | u64::from(*x)))
}

/// So much of a file's start and of its end.
const MARK: u64 = 64 << 10;

/// What was imported from a disk before.
#[derive(Default)]
struct Known {
    /// By name, size and date only (lists from before 2026-12-24).
    old: HashSet<u64>,
    keys: HashSet<u64>,
    marks: HashSet<(u64, u64)>,
}

impl Known {
    fn read(at: &Path) -> std::io::Result<Self> {
        let mut k = Self::default();
        for l in lines(at) {
            match done_key(&l?) {
                Some((key, Some(mark))) => {
                    k.keys.insert(key);
                    k.marks.insert((key, mark));
                }
                Some((key, None)) => {
                    k.old.insert(key);
                }
                None => {}
            }
        }
        Ok(k)
    }

    /// Is this file in the archive's notes as it is now? One that cannot be
    /// read is not: the import then counts it.
    fn has(&self, source: &Path, i: &Item) -> bool {
        let key = i.key();
        self.old.contains(&key)
            || self.keys.contains(&key)
                && open_file(source, &i.path)
                    .and_then(|mut f| mark(&mut f, i.size))
                    .is_ok_and(|m| self.marks.contains(&(key, m)))
    }
}

/// The key of a line of the list of what is done; lists from before
/// 2026-12-22 have the names, and those from before 2026-12-24 no [`mark`].
fn done_key(l: &str) -> Option<(u64, Option<u64>)> {
    let hex = |t: &str| u64::from_str_radix(t, 16).ok();
    match l.strip_prefix('#').map(|l| l.split_once('.')) {
        Some(Some((k, m))) => Some((hex(k)?, Some(hex(m)?))),
        Some(None) => Some((hex(l.strip_prefix('#')?)?, None)),
        None => Item::parse(l).map(|i| (i.key(), None)),
    }
}

/// Held by whoever writes the archive's lists or goes by which files a disk
/// had: an import and its look, a Secret folder move, and the recycle bin
/// while it erases.
pub(crate) static WRITING: Mutex<()> = Mutex::new(());

pub(crate) fn writing() -> std::sync::MutexGuard<'static, ()> {
    WRITING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Forgets which files every disk had (`all`: the folder of the notes about
/// them), for good before it returns: the next import of a disk compares
/// with what the archive holds, and copies what was deleted.
pub(crate) fn forget_done(all: &Path) -> std::io::Result<()> {
    use std::io::ErrorKind::{NotADirectory, NotFound};
    for d in fs::read_dir(all).into_iter().flatten().flatten() {
        let n = Notes { dir: d.path() };
        match fs::remove_file(n.done()) {
            Ok(()) => fs::File::open(&n.dir)?.sync_all()?,
            Err(e) if matches!(e.kind(), NotFound | NotADirectory) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Marks a file the archive holds already as wanted now: its ctime moves, so
/// the recycle bin does not erase it for having been put there before
/// (ADR 0070).
pub(crate) fn seen_again(root: &Path, at: &Path) -> std::io::Result<()> {
    let f = open_file(root, at)?;
    f.set_permissions(f.metadata()?.permissions())?;
    f.sync_all()
}

/// A file that another program wrote, and its folders, safe on the disk.
fn safe_there(root: &Path, at: &Path) -> std::io::Result<()> {
    seen_again(root, at)?;
    for d in at.ancestors().skip(1) {
        fs::File::open(root.join(d))?.sync_all()?;
    }
    Ok(())
}

/// Takes the names out of the notes about every disk that was imported
/// (`all`: the folder of these). Nothing may be importing.
pub(crate) fn forget_names(all: &Path) -> std::io::Result<()> {
    for d in fs::read_dir(all).into_iter().flatten().flatten() {
        let n = Notes { dir: d.path() };
        for l in [n.list(), n.dir.join("list.new")] {
            match fs::remove_file(l) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        rewrite(&n.done(), &|l| {
            (!l.is_empty() && !l.starts_with('#'))
                .then(|| Item::parse(l).map(|i| format!("#{:016x}", i.key())))
        })?;
    }
    Ok(())
}

/// Lines of a list; one that is not there has none. A disk error is the last
/// thing said: whoever took the lines before it for all of them would leave
/// files out without a word.
fn lines(at: &Path) -> impl Iterator<Item = std::io::Result<String>> + use<> {
    let mut f = match fs::File::open(at) {
        Ok(f) => Some(Ok(BufReader::new(f))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => Some(Err(e)),
    };
    std::iter::from_fn(move || {
        let mut r = match f.take()? {
            Ok(r) => r,
            Err(e) => return Some(Err(e)),
        };
        let mut l = Vec::new();
        match r.read_until(b'\n', &mut l) {
            Ok(0) => None,
            Ok(_) => {
                f = Some(Ok(r));
                let l = l.strip_suffix(b"\n").unwrap_or(&l);
                Some(Ok(String::from_utf8_lossy(l).into_owned()))
            }
            Err(e) => Some(Err(e)),
        }
    })
}

/// The files on a list; a line cut off by a power cut is none.
fn items(at: &Path) -> impl Iterator<Item = std::io::Result<Item>> + use<> {
    lines(at).filter_map(|l| l.map(|l| Item::parse(&l)).transpose())
}

/// Adds lines to a list; they are safe after [`List::keep`].
struct List {
    file: BufWriter<fs::File>,
}

impl List {
    fn open(at: &Path) -> std::io::Result<Self> {
        let mut f = fs::OpenOptions::new().create(true).append(true).open(at)?;
        if f.metadata()?.len() > 0 {
            // A line cut off by a power cut ends here.
            f.write_all(b"\n")?;
        }
        Ok(Self {
            file: BufWriter::new(f),
        })
    }

    fn add(&mut self, line: &str) -> std::io::Result<()> {
        writeln!(self.file, "{line}")
    }

    fn keep(&mut self) -> std::io::Result<()> {
        self.file.flush()?;
        self.file.get_ref().sync_data()
    }
}

/// Names that are never a person's photos: what macOS, Windows, Android and
/// cameras keep for themselves.
fn system_name(name: &str) -> bool {
    name.starts_with("._")
        || [
            ".trashes",
            ".trash",
            ".spotlight-v100",
            ".fseventsd",
            ".temporaryitems",
            ".thumbnails",
            "$recycle.bin",
            "system volume information",
            "lost.dir",
            "lost+found",
        ]
        .contains(&name.to_ascii_lowercase().as_str())
}

/// What was imported from this disk before, and the list of what to import.
struct Notes {
    dir: PathBuf,
}

impl Notes {
    fn list(&self) -> PathBuf {
        self.dir.join("list")
    }
    fn done(&self) -> PathBuf {
        self.dir.join("done")
    }
    /// The archive's folders that files go into now, a line each: until
    /// they are on the catalog ([`list_cut`]).
    fn open(&self) -> PathBuf {
        self.dir.join("into")
    }

    fn known(&self) -> std::io::Result<Known> {
        Known::read(&self.done())
    }
}

/// One at a time: the catalog is written in [`list_cut`].
static LISTING: Mutex<()> = Mutex::new(());

/// Nobody puts files on the catalog in [`list_cut`] while this is kept.
pub(crate) fn listing() -> std::sync::MutexGuard<'static, ()> {
    LISTING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// [`listing`] when nobody else has it.
pub(crate) fn not_listing() -> Option<std::sync::MutexGuard<'static, ()>> {
    match LISTING.try_lock() {
        Ok(g) => Some(g),
        Err(std::sync::TryLockError::Poisoned(g)) => Some(g.into_inner()),
        Err(std::sync::TryLockError::WouldBlock) => None,
    }
}

/// Was an import from any disk (`all`: the folder of the notes about them)
/// cut off while files got their names?
pub(crate) fn was_cut(all: &Path, catalog: &Path) -> bool {
    cut(all).next().is_some() || relist(catalog).exists()
}

/// Is there when the catalog lost lines ([`mend_lists`]): every folder is
/// looked through then.
fn relist(catalog: &Path) -> PathBuf {
    catalog.with_extension("relist")
}

/// A list in the Secret folder that a power cut tore. gocryptfs writes a
/// list's last block again for every line that is added, and a disk that is
/// not Btrfs can keep half of that: then the block cannot be read, and
/// nothing can be added to the list any more.
fn is_torn(list: &Path) -> std::io::Result<bool> {
    const EIO: i32 = 5;
    let mut f = fs::File::open(list)?;
    let len = f.metadata()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(8192)))?;
    match std::io::copy(&mut f, &mut std::io::sink()) {
        Ok(_) => Ok(false),
        Err(e) if e.raw_os_error() == Some(EIO) => Ok(true),
        Err(e) => Err(e),
    }
}

/// What is before the part that cannot be read stays ([`is_torn`]).
fn mend_tail(list: &Path) -> std::io::Result<()> {
    let mut f = fs::File::open(list)?;
    let mut block = [0u8; 4096];
    let new = list.with_extension("mended");
    let mut out = fs::File::create(&new)?;
    let mut line = Vec::new();
    // Block by block, so that all of the last good one is had.
    while let Ok(n @ 1..) = f.read(&mut block) {
        line.extend_from_slice(&block[..n]);
        // Whole lines only.
        if let Some(at) = line.iter().rposition(|b| *b == b'\n') {
            out.write_all(&line[..=at])?;
            line.drain(..=at);
        }
    }
    out.sync_all()?;
    fs::rename(&new, list)?;
    fs::File::open(list.parent().unwrap_or(list))?.sync_all()
}

/// Mends every list in the folder `notes` and below ([`is_torn`]). The files
/// that the catalog lost get their lines again in [`list_cut`].
pub(crate) fn mend_lists(notes: &Path, catalog: &Path) -> std::io::Result<()> {
    for e in fs::read_dir(notes)?.flatten() {
        let at = e.path();
        let t = e.file_type()?;
        if t.is_dir() {
            mend_lists(&at, catalog)?;
        } else if t.is_file() && is_torn(&at)? {
            if at == catalog {
                // Before it is mended: a power cut in between loses nothing.
                let mark = relist(catalog);
                fs::write(&mark, "")?;
                fs::File::open(&mark)?.sync_all()?;
            }
            mend_tail(&at)?;
        }
    }
    Ok(())
}

/// Every folder of the archive that can hold the person's files.
fn all_folders(archive: &Path) -> std::io::Result<HashSet<PathBuf>> {
    let (mut all, mut todo) = (HashSet::new(), vec![PathBuf::new()]);
    while let Some(d) = todo.pop() {
        for e in open_dir(archive, &d).and_then(fs::read_dir)? {
            let e = e?;
            let name = e.file_name();
            if e.file_type()?.is_dir()
                && !(d.as_os_str().is_empty() && name.as_bytes().starts_with(b"."))
            {
                todo.push(d.join(name));
            }
        }
        all.insert(d);
    }
    Ok(all)
}

fn cut(all: &Path) -> impl Iterator<Item = PathBuf> + use<> {
    fs::read_dir(all)
        .into_iter()
        .flatten()
        .flatten()
        .map(|d| Notes { dir: d.path() }.open())
        .filter(|p| p.is_file())
}

/// An import that the power, or alpd's end, cut off can leave files in the
/// archive that are on no list: nobody would ever see them. They are looked
/// for in the folders it was at, and get their lines. Quick when there was
/// none. Nobody else may be writing the catalog: `busy` is asked once
/// nobody else can begin. How many there were.
pub(crate) fn list_cut(
    all: &Path,
    archive: &Path,
    catalog: &Path,
    busy: &dyn Fn() -> bool,
    stop: &AtomicBool,
) -> std::io::Result<usize> {
    let _one = listing();
    if busy() {
        return Ok(0);
    }
    let mut n = 0;
    let every = relist(catalog);
    for note in every
        .exists()
        .then(|| every.clone())
        .into_iter()
        .chain(cut(all))
        .collect::<Vec<_>>()
    {
        let folders: HashSet<PathBuf> = if note == every {
            all_folders(archive)?
        } else {
            lines(&note)
                .filter_map(|l| l.map(|l| unword(&l)).transpose())
                .collect::<Result<_, _>>()?
        };
        // What is on the list of those folders, by number: one can hold very
        // many.
        let mut there: HashSet<u64> = HashSet::new();
        Catalog::each(catalog, &mut |_, _, p| {
            if p.parent().is_some_and(|d| folders.contains(d)) {
                there.insert(short(&word(&p)));
            }
        })?;
        let mut list = Catalog::open(catalog)?;
        let mut unread = false;
        for f in &folders {
            let names = match open_dir(archive, f).and_then(fs::read_dir) {
                Ok(d) => d,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            for e in names {
                let e = e?;
                let at = f.join(e.file_name());
                if !e.file_type()?.is_file()
                    || Kind::of(&at.to_string_lossy()) == Kind::Other
                    || there.contains(&short(&word(&at)))
                {
                    continue;
                }
                let mut file = open_file(archive, &at)?;
                let day = crate::importjob::day_of(file.metadata()?.mtime());
                match pass(&mut file, None, stop, &mut |_| {}) {
                    Ok((sha, size)) => list.add(&sha, size, day, &at)?,
                    Err(Copy::Stop(_)) => return Ok(n),
                    Err(Copy::Unread) => {
                        unread = true;
                        continue;
                    }
                }
                n += 1;
            }
        }
        list.keep()?;
        // A file that did not read is still on no list: the note stays, so
        // the next start looks for it again.
        if !unread {
            fs::remove_file(&note)?;
        }
    }
    Ok(n)
}

/// Look through the disk (or the folders `only`) and write the list of what
/// can be imported. Fast: names, sizes and dates only.
pub fn scan(
    p: &Places,
    only: &[PathBuf],
    cancel: &AtomicBool,
    say: &mut dyn FnMut(Found),
) -> Result<Found, Stop> {
    let notes = Notes {
        dir: p.notes.clone(),
    };
    let io = |e: std::io::Error| Stop::Archive(e.to_string());
    if !notes.dir.is_dir() {
        fs::create_dir_all(&notes.dir)
            .and_then(|()| (p.settle)())
            .map_err(io)?;
    }
    let known = notes.known().map_err(io)?;
    let new = notes.dir.join("list.new");
    let mut out = BufWriter::new(fs::File::create(&new).map_err(io)?);
    let mut found = Found::default();
    let mut todo: Vec<PathBuf> = if only.is_empty() {
        vec![PathBuf::new()]
    } else {
        only.iter()
            .filter(|o| o.components().all(|c| matches!(c, Component::Normal(_))))
            .cloned()
            .collect()
    };
    while let Some(dir) = todo.pop() {
        if cancel.load(Ordering::Relaxed) {
            return Err(Stop::Asked);
        }
        let read = open_dir(&p.source, &dir).and_then(fs::read_dir);
        let Ok(read) = read else {
            if !alive(&p.source) {
                return Err(Stop::SourceGone);
            }
            found.unread += 1;
            continue;
        };
        // One folder in memory, so pairs stay beside each other.
        let mut here: Vec<Item> = Vec::new();
        for e in read {
            // One folder can hold a whole life of photos.
            if cancel.load(Ordering::Relaxed) {
                return Err(Stop::Asked);
            }
            let Ok(e) = e else {
                found.unread += 1;
                // A broken folder can repeat its error for ever.
                break;
            };
            let name = e.file_name();
            let text = name.to_string_lossy();
            let Ok(t) = e.file_type() else {
                found.unread += 1;
                continue;
            };
            if system_name(&text) || !(t.is_dir() || t.is_file()) {
                continue;
            }
            let path = dir.join(&name);
            if t.is_dir() {
                if path.components().count() <= DEPTH {
                    todo.push(path);
                }
                continue;
            }
            if Kind::of(&text) == Kind::Other {
                found.left += 1;
                continue;
            }
            let Ok(m) = e.metadata() else {
                found.unread += 1;
                continue;
            };
            if m.len() == 0 {
                found.left += 1;
                continue;
            }
            here.push(Item {
                path,
                size: m.len(),
                date: m.mtime(),
            });
        }
        here.sort_by(|a, b| a.path.cmp(&b.path));
        for i in here {
            // Only now: it opens the file, which lets go of the folder, and
            // the image's C library (musl) then finds no other file in it.
            if !really_video(&p.source, &i.path) {
                found.left += 1;
                continue;
            }
            if known.has(&p.source, &i) {
                found.known += 1;
                continue;
            }
            match Kind::of(&i.path.to_string_lossy()) {
                Kind::Photo => found.photos += 1,
                Kind::Video => found.videos += 1,
                _ => found.beside += 1,
            }
            found.bytes += i.size;
            writeln!(out, "{}", i.line()).map_err(io)?;
        }
        say(found);
    }
    if !alive(&p.source) {
        return Err(Stop::SourceGone);
    }
    out.flush().map_err(io)?;
    out.get_ref().sync_all().map_err(io)?;
    fs::rename(&new, notes.list()).map_err(io)?;
    Ok(found)
}

/// `.ts`, `.mod` and `.dv` also name program code, music and other things:
/// such a file is a video only when it starts like one (MPEG stream with its
/// 188 or 192 byte packets, MPEG programme, DV). One that cannot be read
/// stays in, so that the copy counts it.
fn really_video(source: &Path, at: &Path) -> bool {
    let ext = at.extension().and_then(|e| e.to_str()).unwrap_or_default();
    if !["ts", "mod", "dv"]
        .iter()
        .any(|x| ext.eq_ignore_ascii_case(x))
    {
        return true;
    }
    let mut head = Vec::new();
    let read = open_file(source, at).and_then(|f| f.take(200).read_to_end(&mut head));
    if read.is_err() {
        return true;
    }
    let is = |n: usize| head.get(n) == Some(&0x47);
    (is(0) && is(188))
        || (is(4) && is(196))
        || head.starts_with(&[0, 0, 1, 0xBA])
        || head.starts_with(&[0x1F, 0x07, 0x00])
}

/// Most folders the screen shows to choose from.
pub const MOST_FOLDERS: usize = 200;

/// A folder of the disk the person can leave out, with what is new in it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Folder {
    /// Its names from the disk's root down (at most two); none for the
    /// files that lie in the root itself.
    pub at: PathBuf,
    /// Not one folder but all that found no place among [`MOST_FOLDERS`].
    pub others: bool,
    pub photos: u64,
    pub videos: u64,
    /// Files beside photos (`.xmp`, `.aae`), which go with them.
    pub beside: u64,
    pub bytes: u64,
}

/// The folders of the list [`scan`] wrote, as a person knows a card:
/// `DCIM/100CANON`. A disk with very many is shown by its top folders.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Folders {
    depth: usize,
    pub list: Vec<Folder>,
}

impl Folders {
    pub fn read(p: &Places) -> std::io::Result<Self> {
        let mut depth = 2;
        let mut by: BTreeMap<PathBuf, Folder> = BTreeMap::new();
        let notes = Notes {
            dir: p.notes.clone(),
        };
        for i in items(&notes.list()) {
            let i = i?;
            let mut at = top(&i.path, depth);
            if depth == 2 && by.len() >= MOST_FOLDERS - 1 && !by.contains_key(&at) {
                depth = 1;
                for (k, f) in std::mem::take(&mut by) {
                    by.entry(top(&k.join("x"), 1)).or_default().take(&f);
                }
                at = top(&i.path, depth);
            }
            // The last place is for all the others.
            if by.len() >= MOST_FOLDERS - 1 && !by.contains_key(&at) {
                at = PathBuf::from("/");
            }
            let one = match Kind::of(&i.path.to_string_lossy()) {
                Kind::Photo => (1, 0, 0),
                Kind::Video => (0, 1, 0),
                _ => (0, 0, 1),
            };
            by.entry(at).or_default().take(&Folder {
                photos: one.0,
                videos: one.1,
                beside: one.2,
                bytes: i.size,
                ..Folder::default()
            });
        }
        let mut list: Vec<Folder> = by
            .into_iter()
            .map(|(at, f)| Folder {
                others: at.is_absolute(),
                at: if at.is_absolute() { PathBuf::new() } else { at },
                ..f
            })
            .collect();
        list.sort_by_key(|f| f.others);
        Ok(Self { depth, list })
    }

    /// Which of them a file is in.
    fn of(&self, file: &Path) -> Option<usize> {
        let at = top(file, self.depth);
        self.list
            .iter()
            .position(|f| !f.others && f.at == at)
            .or_else(|| self.list.iter().position(|f| f.others))
    }

    /// Does `w` find this photo or video?
    fn finds(&self, w: &Wish, i: &Item) -> bool {
        let name = || i.path.to_string_lossy().to_lowercase();
        w.format.as_ref().is_none_or(|x| {
            i.path
                .extension()
                .is_some_and(|e| e.to_string_lossy().eq_ignore_ascii_case(x))
        }) && w.folder.is_none_or(|n| self.of(&i.path) == Some(n))
            && (w.words.is_empty() || {
                let name = name();
                w.words.iter().all(|x| name.contains(x.as_str()))
            })
    }

    /// One page of the photos and videos on the list, in the disk's order.
    /// Files beside photos are not shown: they go with their photo.
    pub fn page(
        &self,
        p: &Places,
        w: &Wish,
        groups: &[Wish],
        offset: u64,
    ) -> std::io::Result<Page> {
        let notes = Notes {
            dir: p.notes.clone(),
        };
        let mut page = Page::default();
        let mut formats = std::collections::BTreeSet::new();
        for i in items(&notes.list()) {
            let i = i?;
            if !matches!(
                Kind::of(&i.path.to_string_lossy()),
                Kind::Photo | Kind::Video
            ) {
                continue;
            }
            if let Some(e) = i.path.extension()
                && formats.len() < 200
            {
                formats.insert(e.to_string_lossy().to_lowercase());
            }
            if !self.finds(w, &i) {
                continue;
            }
            if page.all >= offset && page.rows.len() < PAGE {
                page.rows.push(Row {
                    id: i.key(),
                    group: last_group(groups, |g| self.finds(g, &i)),
                    path: i.path,
                    size: i.size,
                    date: i.date,
                });
            }
            page.all += 1;
            page.bytes += i.size;
        }
        page.formats = formats.into_iter().collect();
        Ok(page)
    }

    /// The list without what was not chosen, folder by folder: a file
    /// beside a photo goes when its photo goes. `say` gets every line kept.
    fn chosen(
        &self,
        p: &Places,
        picked: &Picked<Wish>,
        say: &mut dyn FnMut(&Item) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        let notes = Notes {
            dir: p.notes.clone(),
        };
        let pair = |i: &Item| {
            let name = i.path.file_name().unwrap_or_default().to_string_lossy();
            layout::lead(&name).to_lowercase()
        };
        // The files beside, until the folder's end, and the names chosen.
        let mut dir: Option<PathBuf> = None;
        let mut beside: Vec<Item> = Vec::new();
        let mut names: HashSet<String> = HashSet::new();
        let mut all = items(&notes.list());
        loop {
            let next = all.next().transpose()?;
            let at = next
                .as_ref()
                .and_then(|i| i.path.parent())
                .map(Path::to_path_buf);
            if next.is_none() || at != dir {
                for b in beside.drain(..) {
                    if names.contains(&pair(&b)) {
                        say(&b)?;
                    }
                }
                names.clear();
                dir = at;
            }
            let Some(i) = next else { return Ok(()) };
            if !matches!(
                Kind::of(&i.path.to_string_lossy()),
                Kind::Photo | Kind::Video
            ) {
                beside.push(i);
            } else if picked.has(i.key(), |g| self.finds(g, &i)) {
                names.insert(pair(&i));
                say(&i)?;
            }
        }
    }

    /// How many files that is, and how much.
    pub fn sum(&self, p: &Places, picked: &Picked<Wish>) -> std::io::Result<(u64, u64)> {
        let (mut n, mut bytes) = (0, 0);
        self.chosen(p, picked, &mut |i| {
            // As the page counts: photos and videos.
            if matches!(
                Kind::of(&i.path.to_string_lossy()),
                Kind::Photo | Kind::Video
            ) {
                n += 1;
                bytes += i.size;
            }
            Ok(())
        })?;
        Ok((n, bytes))
    }

    /// Keep only the folders `picked` on the list; the new sums.
    pub fn pick(&self, p: &Places, picked: &[usize]) -> std::io::Result<Found> {
        self.keep(p, &mut |say| {
            let notes = Notes {
                dir: p.notes.clone(),
            };
            for i in items(&notes.list()) {
                let i = i?;
                if self.of(&i.path).is_some_and(|n| picked.contains(&n)) {
                    say(&i)?;
                }
            }
            Ok(())
        })
    }

    /// Keep only the files `picked` on the list; the new sums.
    pub fn pick_files(&self, p: &Places, picked: &Picked<Wish>) -> std::io::Result<Found> {
        self.keep(p, &mut |say| self.chosen(p, picked, say))
    }

    /// Writes the list anew with what `each` gives.
    fn keep(&self, p: &Places, each: Keep) -> std::io::Result<Found> {
        let notes = Notes {
            dir: p.notes.clone(),
        };
        let new = notes.dir.join("list.new");
        let mut out = BufWriter::new(fs::File::create(&new)?);
        let mut found = Found::default();
        each(&mut |i| {
            match Kind::of(&i.path.to_string_lossy()) {
                Kind::Photo => found.photos += 1,
                Kind::Video => found.videos += 1,
                _ => found.beside += 1,
            }
            found.bytes += i.size;
            writeln!(out, "{}", i.line())
        })?;
        out.flush()?;
        out.get_ref().sync_all()?;
        fs::rename(&new, notes.list())?;
        Ok(found)
    }
}

/// Gives every file to keep to what it is called with.
type Keep<'a> =
    &'a mut dyn FnMut(&mut dyn FnMut(&Item) -> std::io::Result<()>) -> std::io::Result<()>;

/// Files of one page of the picker.
pub const PAGE: usize = 200;

/// What the picker's filters ask of a disk.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Wish {
    /// By its place in [`Folders::list`].
    pub folder: Option<usize>,
    /// Letters after the last dot.
    pub format: Option<String>,
    /// Lower case; each is in the file's place or name.
    pub words: Vec<String>,
}

/// A photo or video of the disk, for the picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub id: u64,
    pub path: PathBuf,
    pub size: u64,
    /// Changed at (seconds since 1970).
    pub date: i64,
    /// The last group that finds it.
    pub group: Option<usize>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Page {
    pub rows: Vec<Row>,
    pub all: u64,
    pub bytes: u64,
    pub formats: Vec<String>,
}

impl Folder {
    fn take(&mut self, more: &Folder) {
        self.photos += more.photos;
        self.videos += more.videos;
        self.beside += more.beside;
        self.bytes += more.bytes;
    }
}

/// The first `depth` folders a file is in.
fn top(file: &Path, depth: usize) -> PathBuf {
    file.parent()
        .unwrap_or(Path::new(""))
        .components()
        .take(depth)
        .collect()
}

/// Where the files are that an import added to the catalog since it was
/// `from` bytes long, as the Files page shows it ([`layout::shown`]): the
/// first folder, and how many there are (counted to 1000).
pub fn added(catalog: &Path, from: u64) -> (Option<PathBuf>, usize) {
    let mut at: std::collections::BTreeSet<PathBuf> = std::collections::BTreeSet::new();
    let Ok(mut f) = fs::File::open(catalog) else {
        return (None, 0);
    };
    if f.seek(SeekFrom::Start(from)).is_err() {
        return (None, 0);
    }
    for l in BufReader::new(f).lines().map_while(Result::ok) {
        if let Some(d) = l
            .split(' ')
            .nth(3)
            .and_then(unword)
            .and_then(|p| layout::shown(p.parent()?))
            && at.len() < 1000
        {
            at.insert(d);
        }
    }
    (at.first().cloned(), at.len())
}

/// Is the disk still there? An unplugged disk's root cannot be read.
fn alive(root: &Path) -> bool {
    fs::read_dir(root).is_ok_and(|mut r| r.next().is_none_or(|e| e.is_ok()))
}

thread_local! {
    /// The folder [`open_dir`] opened last on this thread.
    static HELD: std::cell::RefCell<Vec<fs::File>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Closes the folder that was opened last on this thread, so that its disk
/// can be unmounted.
pub(crate) fn let_go() {
    // Never fails a thread that is ending already.
    let _ = HELD.try_with(|h| h.borrow_mut().clear());
}

/// Opens a folder of the disk one name at a time, never through a link.
/// The answer is a path of the open folder itself.
fn open_dir(root: &Path, rel: &Path) -> std::io::Result<PathBuf> {
    const O_DIRECTORY: i32 = 0o200_000;
    use std::os::fd::AsRawFd;
    let open = |p: &Path| {
        fs::OpenOptions::new()
            .read(true)
            .custom_flags(O_NOFOLLOW | O_DIRECTORY)
            .open(p)
    };
    let mut dir = open(root)?;
    for c in rel.components() {
        // A name, never a way out: "..", or a path from the top.
        if !matches!(c, std::path::Component::Normal(_)) {
            return Err(std::io::Error::other("not a folder of this disk"));
        }
        let at = PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd())).join(c);
        dir = open(&at)?;
    }
    let path = PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd()));
    // Held until the next folder is opened: the path lives as long.
    HELD.with(|h| *h.borrow_mut() = vec![dir]);
    Ok(path)
}

/// Opens a normal file of the disk, never through a link.
pub fn open_file(root: &Path, rel: &Path) -> std::io::Result<fs::File> {
    const O_NONBLOCK: i32 = 0o4_000;
    let name = rel
        .file_name()
        .ok_or_else(|| std::io::Error::other("not a file of this disk"))?;
    let dir = open_dir(root, rel.parent().unwrap_or(Path::new("")))?;
    let f = fs::OpenOptions::new()
        .read(true)
        .custom_flags(O_NOFOLLOW | O_NONBLOCK)
        .open(dir.join(name))?;
    if f.metadata()?.is_file() {
        Ok(f)
    } else {
        Err(std::io::Error::other("not a normal file"))
    }
}

/// Deletes a file, never one that a link leads to.
pub(crate) fn remove_file(root: &Path, rel: &Path) -> std::io::Result<()> {
    let name = rel
        .file_name()
        .ok_or_else(|| std::io::Error::other("not a file of this disk"))?;
    let dir = open_dir(root, rel.parent().unwrap_or(Path::new("")))?;
    fs::remove_file(dir.join(name))?;
    fs::File::open(dir)?.sync_all()
}

/// Every file the archive's folders hold, by its SHA-256: one line each
/// (sum, size, day, path), in the index. In memory only 16 bytes a file, so millions fit.
pub struct Catalog {
    at: PathBuf,
    /// The sum's first half and where its line starts, sorted.
    old: Vec<(u64, u64)>,
    /// Added since it was read.
    new: HashMap<u64, u64>,
    list: BufWriter<fs::File>,
    end: u64,
}

impl Catalog {
    pub fn open(at: &Path) -> std::io::Result<Self> {
        if let Some(d) = at.parent() {
            fs::create_dir_all(d)?;
        }
        let mut f = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .read(true)
            .open(at)?;
        if f.metadata()?.len() > 0 {
            f.write_all(b"\n")?;
        }
        let end = f.metadata()?.len();
        let (mut old, mut pos) = (Vec::new(), 0u64);
        let mut r = BufReader::new(fs::File::open(at)?);
        let mut l = Vec::new();
        loop {
            l.clear();
            let n = r.read_until(b'\n', &mut l)?;
            if n == 0 {
                break;
            }
            if let Some(k) = l.get(..16).and_then(half) {
                old.push((k, pos));
            }
            pos += n as u64;
        }
        old.sort_unstable();
        Ok(Self {
            at: at.into(),
            old,
            new: HashMap::new(),
            list: BufWriter::new(f),
            end,
        })
    }

    /// Every file on the list, one after the other: size, day, path. For
    /// the Files page; the list may be written meanwhile.
    pub fn each(at: &Path, say: &mut dyn FnMut(u64, Option<Day>, PathBuf)) -> std::io::Result<()> {
        for l in lines(at) {
            let l = l?;
            let w: Vec<&str> = l.split(' ').collect();
            if let [_, size, day, path] = w[..]
                && let (Ok(size), Some(path)) = (size.parse(), unword(path))
            {
                say(size, Day::parse(day), path);
            }
        }
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.old.len() + self.new.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Everywhere the archive has this file, as far as it still is there.
    pub(crate) fn find(
        &mut self,
        archive: &Path,
        sha: &str,
        size: u64,
    ) -> std::io::Result<Vec<PathBuf>> {
        let Some(k) = half(sha.as_bytes().get(..16).unwrap_or_default()) else {
            return Ok(Vec::new());
        };
        self.list.flush()?;
        let from = self.old.partition_point(|(x, _)| *x < k);
        let places: Vec<u64> = self.old[from..]
            .iter()
            .take_while(|(x, _)| *x == k)
            .map(|(_, at)| *at)
            .chain(self.new.get(&k).copied())
            .collect();
        let mut all = Vec::new();
        for at in places {
            let mut f = fs::File::open(&self.at)?;
            f.seek(SeekFrom::Start(at))?;
            let mut l = String::new();
            if BufReader::new(f).read_line(&mut l).is_err() {
                continue;
            }
            let mut w = l.trim_end().split(' ');
            if (w.next(), w.next().and_then(|s| s.parse().ok())) != (Some(sha), Some(size)) {
                continue;
            }
            let Some(path) = w.nth(1).and_then(unword) else {
                continue;
            };
            // Deleted or moved by the person since: not in the archive.
            if fs::symlink_metadata(archive.join(&path))
                .is_ok_and(|m| m.is_file() && m.len() == size)
            {
                all.push(path);
            }
        }
        Ok(all)
    }

    fn add(&mut self, sha: &str, size: u64, day: Day, path: &Path) -> std::io::Result<()> {
        let l = format!("{sha} {size} {} {}\n", day.day_folder(), word(path));
        if let Some(k) = half(sha.as_bytes().get(..16).unwrap_or_default()) {
            self.new.insert(k, self.end);
        }
        self.list.write_all(l.as_bytes())?;
        self.end += l.len() as u64;
        Ok(())
    }

    pub(crate) fn keep(&mut self) -> std::io::Result<()> {
        self.list.flush()?;
        self.list.get_ref().sync_data()
    }

    /// After a power cut: takes the lines off the list whose files never got
    /// their names, and all but the last about one file. Nobody may have it
    /// open for writing.
    pub(crate) fn tidy(at: &Path, archive: &Path) -> std::io::Result<()> {
        // Only a file that is known not to be there: with a disk that cannot
        // be read now, all of them would leave the list.
        let gone = |p: &Path| {
            fs::symlink_metadata(archive.join(p))
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        };
        let Ok(f) = fs::File::open(at) else {
            return Ok(());
        };
        let mut r = BufReader::new(f);
        // A number a file, not its name: there can be a million.
        let (mut seen, mut off) = (HashMap::new(), HashSet::new());
        let (mut l, mut pos) = (Vec::new(), 0u64);
        loop {
            l.clear();
            let n = r.read_until(b'\n', &mut l)?;
            if n == 0 {
                break;
            }
            if let Some(p) = std::str::from_utf8(&l)
                .ok()
                .and_then(|l| l.trim_end().split(' ').nth(3))
                .and_then(unword)
            {
                if gone(&p) {
                    off.insert(pos);
                } else if let Some(before) = seen.insert(short(&word(&p)), pos) {
                    off.insert(before);
                }
            }
            pos += n as u64;
        }
        if off.is_empty() {
            return Ok(());
        }
        write_again(at, &|pos, _| off.contains(&pos).then_some(None))
    }

    /// Write the list again without the files `gone` names. Nobody may have
    /// it open for writing.
    pub(crate) fn without(at: &Path, gone: &dyn Fn(&Path) -> bool) -> std::io::Result<()> {
        without(at, &|l| {
            l.split(' ')
                .nth(3)
                .and_then(unword)
                .is_some_and(|p| gone(&p))
        })
    }
}

/// Write the list `at` again without the lines `gone` names, whole or not at
/// all. `gone` is asked more than once about a line.
pub(crate) fn without(at: &Path, gone: &dyn Fn(&str) -> bool) -> std::io::Result<()> {
    rewrite(at, &|l| gone(l).then_some(None))
}

/// Write the list `at` again, whole or not at all. `new`: `None` keeps a
/// line, `Some(None)` drops it, `Some(line)` replaces it. It is asked more
/// than once about a line, so it must not remember what it was asked.
pub(crate) fn rewrite(
    at: &Path,
    new: &dyn Fn(&str) -> Option<Option<String>>,
) -> std::io::Result<()> {
    // Mostly there is nothing to change, and a list can be long.
    let Ok(f) = fs::File::open(at) else {
        return Ok(());
    };
    let mut r = BufReader::new(f);
    let mut l = Vec::new();
    loop {
        l.clear();
        if r.read_until(b'\n', &mut l)? == 0 {
            return Ok(());
        }
        if std::str::from_utf8(&l).is_ok_and(|l| new(l.trim_end()).is_some()) {
            break;
        }
    }
    write_again(at, &|_, l| new(l))
}

/// [`rewrite`] without the look whether it is needed. `change` gets where a
/// line begins, and the line.
fn write_again(
    at: &Path,
    change: &dyn Fn(u64, &str) -> Option<Option<String>>,
) -> std::io::Result<()> {
    let mut new = at.as_os_str().to_owned();
    new.push(".new");
    let new = PathBuf::from(new);
    let mut out = BufWriter::new(fs::File::create(&new)?);
    let mut r = BufReader::new(fs::File::open(at)?);
    let (mut l, mut pos) = (Vec::new(), 0u64);
    loop {
        l.clear();
        // A read error ends it: half a list must not replace the whole one.
        let n = r.read_until(b'\n', &mut l)?;
        if n == 0 {
            break;
        }
        match std::str::from_utf8(&l)
            .ok()
            .and_then(|l| change(pos, l.trim_end()))
        {
            None => out.write_all(&l)?,
            Some(Some(l)) => writeln!(out, "{l}")?,
            Some(None) => {}
        }
        pos += n as u64;
    }
    out.flush()?;
    out.get_ref().sync_all()?;
    drop(out);
    fs::rename(&new, at)?;
    fs::File::open(at.parent().unwrap_or(Path::new("/")))?.sync_all()
}

/// One file taken in by [`take`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Taken {
    /// Its place in the archive.
    pub at: PathBuf,
    pub size: u64,
    pub sha256: String,
    /// What the photo service knows a file by.
    pub sha1: String,
}

/// Unfinished copies of [`take`], in the archive.
pub(crate) const TAKING: &str = ".alp-move";

/// Copy the open file `src` into the archive of `p` as `folder`/`name`, with
/// its date. A file that is there already is not copied again. The caller
/// reads the copies back from the disk before an original goes.
#[allow(clippy::too_many_arguments)]
pub(crate) fn take(
    p: &Places,
    catalog: &mut Catalog,
    src: &mut fs::File,
    folder: &Path,
    name: &str,
    day: Day,
    cancel: &AtomicBool,
    moved: &mut dyn FnMut(u64),
) -> Result<Taken, Copy> {
    let m = src.metadata().map_err(|_| Copy::Unread)?;
    let staging = p.archive.join(TAKING);
    match fs::create_dir(&staging) {
        Ok(()) => (p.settle)().map_err(Copy::written)?,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(Copy::written(e)),
    }
    let tmp = staging.join("copy");
    let mut out = fs::File::create(&tmp).map_err(Copy::written)?;
    let (mut a, mut b) = (
        crate::fasthash::Sha256::default(),
        crate::fasthash::Sha1::default(),
    );
    let mut buf = vec![0u8; BLOCK];
    let mut size = 0u64;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(Copy::Stop(Stop::Asked));
        }
        crate::breather::gate();
        let n = src.read(&mut buf).map_err(|_| Copy::Unread)?;
        if n == 0 {
            break;
        }
        a.input(&buf[..n]);
        b.input(&buf[..n]);
        out.write_all(&buf[..n]).map_err(Copy::written)?;
        size += n as u64;
        moved(n as u64);
    }
    if size != m.len() {
        return Err(Copy::Unread);
    }
    let sha256 = a.finish();
    let sha1 = b.finish();
    let done = |at: PathBuf| Taken {
        at,
        size,
        sha256: sha256.clone(),
        sha1: sha1.clone(),
    };
    let mut again = None;
    for at in catalog
        .find(&p.archive, &sha256, size)
        .map_err(Copy::written)?
    {
        if !same_as(&p.archive, &at, size, &sha256, cancel)? {
            continue;
        }
        if !nameless(&p.archive, &at) {
            return Ok(done(at));
        }
        again = Some(at);
    }
    if let Ok(t) = m.modified() {
        let _ = out.set_times(fs::FileTimes::new().set_modified(t));
    }
    if let Some(o) = p.owner {
        std::os::unix::fs::fchown(&out, Some(o), Some(o)).map_err(Copy::written)?;
    }
    out.sync_all().map_err(Copy::written)?;
    drop(out);
    if let Some(at) = again {
        // The copy just made takes its place; it is on the list already.
        remove_file(&p.archive, &at).map_err(Copy::written)?;
        put(p, &tmp, &at).map_err(Copy::written)?;
        return Ok(done(at));
    }
    make_folders(p, [folder], &staging)
        .and_then(|above| {
            (above.iter()).try_for_each(|d| fs::File::open(d).and_then(|d| d.sync_all()))
        })
        .map_err(Copy::written)?;
    let to = p.archive.join(folder);
    let new = (1..)
        .map(|n| numbered(name, n))
        .find(|n| fs::symlink_metadata(to.join(n)).is_err())
        .unwrap_or_else(|| name.into());
    let at = folder.join(&new);
    // On the list first: a power cut in between leaves a line without a
    // file, which is looked for in vain, and never a file on no list.
    catalog
        .add(&sha256, size, day, &at)
        .and_then(|()| catalog.keep())
        .map_err(Copy::written)?;
    put(p, &tmp, &at).map_err(Copy::written)?;
    Ok(done(at))
}

/// Names longer than this, encrypted, are too long for a disk: gocryptfs
/// keeps each in a small file of its own, which it never syncs.
const LONG_NAME: usize = 170;

fn is_long(at: &Path) -> bool {
    at.file_name().is_some_and(|n| n.len() > LONG_NAME)
}

/// Is this file there, but under no name that a folder shows? A power cut
/// can leave a long name's own file empty ([`LONG_NAME`]): ALP-OS finds the
/// photo by its list all the same, another program does not.
fn nameless(archive: &Path, at: &Path) -> bool {
    is_long(at)
        && open_dir(archive, at.parent().unwrap_or(Path::new("")))
            .and_then(fs::read_dir)
            .is_ok_and(|d| {
                !d.flatten()
                    .any(|e| Some(e.file_name().as_os_str()) == at.file_name())
            })
}

/// An edit file, which belongs to one photo.
fn is_edit(at: &Path) -> bool {
    Kind::of(&at.to_string_lossy()) == Kind::Sidecar
}

/// The finished copy `tmp` gets its name `at`, safely.
fn put(p: &Places, tmp: &Path, at: &Path) -> std::io::Result<()> {
    let to = p.archive.join(at);
    fs::rename(tmp, &to)?;
    fs::File::open(to.parent().unwrap_or(&p.archive))?.sync_all()?;
    if is_long(at) {
        (p.settle)()?;
    }
    Ok(())
}

/// Makes these files or folders safe on the disk, some at a time: a file
/// system writes its journal once for all that wait together. `false`: not
/// all of them, for `end` said so.
fn sync_each(all: &[&Path], end: &(dyn Fn() -> bool + Sync)) -> std::io::Result<bool> {
    std::thread::scope(|s| {
        let part = all.len().div_ceil(SYNCS).max(1);
        let each: Vec<_> = (all.chunks(part))
            .map(|c| {
                s.spawn(move || {
                    for p in c {
                        if end() {
                            return Ok(false);
                        }
                        fs::File::open(p)?.sync_all()?;
                    }
                    Ok(true)
                })
            })
            .collect();
        let mut whole = true;
        for t in each {
            whole &= t
                .join()
                .unwrap_or_else(|_| Err(std::io::Error::other("a copy was not made safe")))?;
        }
        Ok(whole)
    })
}

/// What [`read_each`] read, in the order it was asked; and what ended it.
type ReadBack = (Vec<Option<(String, u64)>>, Option<Copy>);

/// SHA-256 and size of each of these copies, read again through the archive,
/// some at a time: one processor alone is slower than the disk. `end`: asked
/// before each; the others are not read then.
fn read_each(all: &[&Path], cancel: &AtomicBool, end: &(dyn Fn() -> bool + Sync)) -> ReadBack {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let readers = std::thread::available_parallelism().map_or(1, |n| n.get().min(4));
    let found = std::sync::Mutex::new((vec![None; all.len()], None));
    let keep = |f: &mut dyn FnMut(&mut ReadBack)| {
        f(&mut found
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner));
    };
    std::thread::scope(|s| {
        for _ in 0..readers.min(all.len()) {
            s.spawn(|| {
                loop {
                    let n = next.fetch_add(1, Ordering::Relaxed);
                    let Some(p) = all.get(n) else {
                        return;
                    };
                    let got = if end() {
                        Err(Copy::Stop(Stop::Asked))
                    } else {
                        (fs::File::open(p).map_err(Copy::written))
                            .and_then(|mut f| pass(&mut f, None, cancel, &mut |_| {}))
                    };
                    match got {
                        Ok(g) => keep(&mut |f| f.0[n] = Some(g.clone())),
                        Err(e) => {
                            let mut e = Some(e);
                            keep(&mut |f| f.1 = f.1.take().or(e.take()));
                            return;
                        }
                    }
                }
            });
        }
    });
    found
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The person stopped some seconds ago: those who wait for the import's end
/// (turning off, locking the Secret folder) wait 20.
struct Late<'a> {
    cancel: &'a AtomicBool,
    since: std::sync::OnceLock<std::time::Instant>,
}

impl Late<'_> {
    fn is(&self) -> bool {
        self.over(8)
    }

    fn over(&self, secs: u64) -> bool {
        self.cancel.load(Ordering::Relaxed)
            && self
                .since
                .get_or_init(std::time::Instant::now)
                .elapsed()
                .as_secs()
                >= secs
    }
}

/// A copy that has no name in the archive yet ([`Work::fetch`]).
struct Copied<'a> {
    i: &'a Item,
    pl: &'a layout::Placement,
    tmp: PathBuf,
    sha: String,
    size: u64,
    /// Its line in the notes ([`Item::done`]).
    done: String,
}

/// Is the archive's file `at` still these bytes?
pub(crate) fn same_as(
    archive: &Path,
    at: &Path,
    size: u64,
    sha256: &str,
    cancel: &AtomicBool,
) -> Result<bool, Copy> {
    let Ok(mut f) = open_file(archive, at) else {
        return Ok(false);
    };
    match pass(&mut f, None, cancel, &mut |_| {}) {
        Ok(got) => Ok(got == (sha256.to_string(), size)),
        Err(Copy::Unread) => Ok(false),
        Err(e) => Err(e),
    }
}

fn half(hex: &[u8]) -> Option<u64> {
    (hex.len() == 16)
        .then(|| std::str::from_utf8(hex).ok())
        .flatten()
        .and_then(|h| u64::from_str_radix(h, 16).ok())
}

/// Reads to the end, writes where given; SHA-256 and size.
fn pass(
    from: &mut fs::File,
    mut to: Option<&mut fs::File>,
    cancel: &AtomicBool,
    moved: &mut dyn FnMut(u64),
) -> Result<(String, u64), Copy> {
    let mut e = crate::fasthash::Sha256::default();
    let mut buf = vec![0u8; BLOCK];
    let mut all = 0u64;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(Copy::Stop(Stop::Asked));
        }
        crate::breather::gate();
        let n = from.read(&mut buf).map_err(|_| Copy::Unread)?;
        if n == 0 {
            break;
        }
        e.input(&buf[..n]);
        if let Some(t) = to.as_deref_mut() {
            t.write_all(&buf[..n]).map_err(Copy::written)?;
        }
        all += n as u64;
        moved(n as u64);
    }
    Ok((e.finish(), all))
}

/// Copies `from` to `to`; SHA-256 and size. One thread reads and reckons
/// while the other writes: on an encrypted archive both take about as long.
fn copy(
    from: &mut fs::File,
    to: &mut fs::File,
    cancel: &AtomicBool,
    moved: &mut dyn FnMut(u64),
) -> Result<(String, u64), Copy> {
    std::thread::scope(|s| {
        // A few blocks in memory at most.
        let (give, blocks) = std::sync::mpsc::sync_channel::<Vec<u8>>(4);
        let reader = s.spawn(move || {
            let mut e = crate::fasthash::Sha256::default();
            let mut all = 0u64;
            loop {
                if cancel.load(Ordering::Relaxed) {
                    return Err(Copy::Stop(Stop::Asked));
                }
                crate::breather::gate();
                let mut buf = vec![0u8; BLOCK];
                let n = from.read(&mut buf).map_err(|_| Copy::Unread)?;
                if n == 0 {
                    return Ok((e.finish(), all));
                }
                buf.truncate(n);
                e.input(&buf);
                all += n as u64;
                if give.send(buf).is_err() {
                    // The writer stopped, and says why.
                    return Err(Copy::Unread);
                }
            }
        });
        let mut wrote = Ok(());
        for b in blocks {
            crate::breather::gate();
            wrote = to.write_all(&b).map_err(Copy::written);
            if wrote.is_err() {
                break;
            }
            moved(b.len() as u64);
        }
        let read = reader.join().unwrap_or(Err(Copy::Unread));
        wrote.and(read)
    })
}

/// Why one file was not copied.
pub(crate) enum Copy {
    /// This file cannot be read; the others may.
    Unread,
    Stop(Stop),
}

impl Copy {
    fn written(e: std::io::Error) -> Self {
        Self::Stop(match e.kind() {
            std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded => {
                Stop::Full { more: 0 }
            }
            _ => Stop::Archive(e.to_string()),
        })
    }
}

/// The month folder as it is now: loose files, day folders.
fn month_state(at: &Path) -> MonthState {
    let mut s = MonthState::default();
    for e in fs::read_dir(at).into_iter().flatten().flatten() {
        match e.file_type() {
            Ok(t) if t.is_dir() => s.has_day_folders = true,
            Ok(t) if t.is_file() => s.loose_files += 1,
            _ => {}
        }
    }
    s
}

/// The first number that is free in `folder` for all of `names`.
pub(crate) fn free_number(archive: &Path, folder: &Path, names: &[String]) -> u32 {
    let to = archive.join(folder);
    (1..)
        .find(|n| {
            names
                .iter()
                .all(|x| fs::symlink_metadata(to.join(numbered(x, *n))).is_err())
        })
        .unwrap_or(1)
}

/// `name` with number `n` before its extensions; 1 is the name itself.
pub(crate) fn numbered(name: &str, n: u32) -> String {
    layout::with_number(name, n, layout::lead(name).len())
}

/// The number that [`numbered`] gave `name` in the archive's file `at`.
fn number_of(name: &str, at: &Path) -> Option<u32> {
    let there = at.file_name()?.to_string_lossy();
    (1..1000).find(|n| numbered(name, *n) == there)
}

/// Removes a folder of unfinished copies ([`STAGING`], [`TAKING`]). With
/// gocryptfs a power cut can leave a new folder in it, or itself, that
/// cannot be listed; those are empty, and an empty one can be removed all
/// the same.
pub(crate) fn clear_staging(at: &Path) -> std::io::Result<()> {
    match fs::remove_dir(at) {
        Ok(()) => return Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => {}
    }
    for e in fs::read_dir(at)?.flatten() {
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            fs::remove_dir(e.path()).or_else(|_| fs::remove_dir_all(e.path()))?;
        } else {
            fs::remove_file(e.path())?;
        }
    }
    fs::remove_dir(at)
}

/// Makes these folders of the archive, with their owner. Every new level is
/// made in `staging` first, side by side, and all get their names once they
/// are safe on the disk: with gocryptfs a power cut could otherwise leave a
/// folder nothing can be read from or put into. Side by side, because such a
/// folder can only be removed while it is empty. The disk is waited for once
/// and not once a folder (ADR 0099).
///
/// Answers with the folders that got a new one: their names are safe once
/// those are synced.
fn make_folders<'a>(
    p: &Places,
    all: impl IntoIterator<Item = &'a Path>,
    staging: &Path,
) -> std::io::Result<std::collections::BTreeSet<PathBuf>> {
    // In this order a folder comes before those in it.
    let mut new: BTreeMap<PathBuf, PathBuf> = BTreeMap::new();
    for rel in all {
        let mut at = PathBuf::new();
        for c in rel.components() {
            at.push(c);
            if new.contains_key(&at) {
                continue;
            }
            match fs::symlink_metadata(p.archive.join(&at)) {
                Ok(m) if m.is_dir() => continue,
                Ok(_) => return Err(std::io::Error::other("a folder's name is taken by a file")),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
            let there = staging.join(format!("folder{}", new.len()));
            // Of one that was cut off.
            let _ = fs::remove_dir(&there);
            fs::create_dir(&there)?;
            if let Some(o) = p.owner {
                std::os::unix::fs::chown(&there, Some(o), Some(o))?;
            }
            new.insert(at.clone(), there);
        }
    }
    let mut above = std::collections::BTreeSet::new();
    if new.is_empty() {
        return Ok(above);
    }
    (p.settle)()?;
    for (at, there) in &new {
        if let Err(e) = fs::rename(there, p.archive.join(at)) {
            // Those that have their names keep them.
            for d in &above {
                let _ = fs::File::open(d).and_then(|d| d.sync_all());
            }
            return Err(e);
        }
        above.insert(p.archive.join(at.parent().unwrap_or(Path::new(""))));
    }
    Ok(above)
}

/// Deletes the folders `rel` was in that are empty now, up to the top one.
pub(crate) fn remove_empty(root: &Path, rel: &Path) {
    for d in rel.ancestors().skip(1) {
        if d.components().count() < 2 {
            return;
        }
        let (Some(name), Some(up)) = (d.file_name(), d.parent()) else {
            return;
        };
        // One that is not empty is not removed; a link is none.
        if !open_dir(root, up).is_ok_and(|p| fs::remove_dir(p.join(name)).is_ok()) {
            return;
        }
    }
}

/// The work of [`run`] that lasts longer than one batch.
struct Work<'a> {
    p: &'a Places,
    cancel: &'a AtomicBool,
    catalog: Catalog,
    done: List,
    at: At,
    free: &'a dyn Fn() -> Result<u64, String>,
    /// Bytes copied before the disk is waited for.
    group: u64,
    /// Files got their names and are on no list yet.
    unlisted: bool,
    /// By size: the photos that phones sent.
    sent: HashMap<u64, Vec<SentPhoto>>,
    /// Folders of an earlier import with a file that did not read: they stay
    /// on this one's note.
    left: String,
}

/// Import everything on the list [`scan`] wrote. `free`: bytes free in the
/// archive now. `day`: a file's own date as a day in the server's time zone.
pub fn run(
    p: &Places,
    source: &Source,
    meta: &mut dyn Meta,
    free: &dyn Fn() -> Result<u64, String>,
    day: &dyn Fn(i64) -> Day,
    cancel: &AtomicBool,
    say: &mut dyn FnMut(At),
) -> Result<At, (Stop, At)> {
    run_by(GROUP, p, source, meta, free, day, cancel, say)
}

/// [`run`], waiting for the disk after `group` bytes.
#[allow(clippy::too_many_arguments)]
fn run_by(
    group: u64,
    p: &Places,
    source: &Source,
    meta: &mut dyn Meta,
    free: &dyn Fn() -> Result<u64, String>,
    day: &dyn Fn(i64) -> Day,
    cancel: &AtomicBool,
    say: &mut dyn FnMut(At),
) -> Result<At, (Stop, At)> {
    let notes = Notes {
        dir: p.notes.clone(),
    };
    let mut at = At::default();
    let first = |e: std::io::Error| (Stop::Archive(e.to_string()), At::default());
    let known = notes.known().map_err(first)?;
    let mut sizes = HashSet::new();
    for i in items(&notes.list()) {
        if cancel.load(Ordering::Relaxed) {
            return Err((Stop::Asked, at));
        }
        let i = i.map_err(first)?;
        if !known.has(&p.source, &i) {
            at.all_files += 1;
            at.all_bytes += i.size;
            sizes.insert(i.size);
        }
    }
    say(at);
    let start = |e: std::io::Error| (Stop::Archive(e.to_string()), at);
    if let Some(all) = p.notes.parent() {
        list_cut(all, &p.archive, &p.catalog, &|| false, cancel).map_err(start)?;
    }
    // Stopped in there, some may be on no list still: their note stays.
    if cancel.load(Ordering::Relaxed) {
        return Err((Stop::Asked, at));
    }
    let left = match fs::read_to_string(notes.open()) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(start(e)),
        l => l.unwrap_or_default(),
    };
    // Only ours, and only unfinished copies.
    let staging = p.archive.join(STAGING);
    clear_staging(&staging).map_err(start)?;
    fs::create_dir(&staging)
        .and_then(|()| (p.settle)())
        .map_err(start)?;
    let mut w = Work {
        p,
        cancel,
        catalog: Catalog::open(&p.catalog).map_err(start)?,
        done: List::open(&notes.done()).map_err(start)?,
        at,
        free,
        group,
        unlisted: false,
        sent: HashMap::new(),
        left,
    };
    // Without that list a photo may be there twice, and none is missing.
    match (p.sent.list)(&sizes) {
        Ok(all) => {
            for s in all {
                w.sent.entry(s.size).or_default().push(s);
            }
        }
        Err(e) => eprintln!(
            "alpd: import: what the phones sent is not known: {}",
            e.kind()
        ),
    }
    let res = w.all(&notes, &known, source, meta, day, say);
    let kept = w.keep(&notes);
    let _ = clear_staging(&staging);
    if res.is_ok() {
        // The names on it are not needed any more.
        let _ = fs::remove_file(notes.list());
    }
    match (res, kept) {
        // A disk that takes no more is said first, also after a stop.
        (_, Err(e)) => Err((Stop::Archive(e.to_string()), w.at)),
        (Err(s), Ok(())) => Err((s, w.at)),
        (Ok(()), Ok(())) => Ok(w.at),
    }
}

impl Work<'_> {
    fn all(
        &mut self,
        notes: &Notes,
        known: &Known,
        source: &Source,
        meta: &mut dyn Meta,
        day: &dyn Fn(i64) -> Day,
        say: &mut dyn FnMut(At),
    ) -> Result<(), Stop> {
        let mut batch: Vec<Item> = Vec::new();
        let open = notes.open();
        // The edit files last: their photos have their numbers by then.
        let edit = |i: &Item| is_edit(&i.path);
        for i in items(&notes.list()) {
            let i = i.map_err(|e| Stop::Archive(e.to_string()))?;
            if known.has(&self.p.source, &i) {
                continue;
            }
            // A new batch between two files that are not a pair.
            let name = |i: &Item| {
                i.path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            };
            let pair = batch.last().is_some_and(|l| {
                l.path.parent() == i.path.parent()
                    && layout::lead(&name(l)).eq_ignore_ascii_case(layout::lead(&name(&i)))
            });
            // Names with many dots all look like one pair: not for ever.
            if batch.len() >= BATCH && (!pair || batch.len() >= 4 * BATCH) {
                batch.sort_by_key(edit);
                self.batch(&open, &batch, source, meta, day, say)?;
                self.keep(notes).map_err(|e| Stop::Archive(e.to_string()))?;
                batch.clear();
            }
            batch.push(i);
        }
        if !batch.is_empty() {
            batch.sort_by_key(edit);
            self.batch(&open, &batch, source, meta, day, say)?;
        }
        Ok(())
    }

    /// The catalog first: a file that is noted as done is looked for on no
    /// disk any more, so it has to be on the archive's list by then.
    fn keep(&mut self, notes: &Notes) -> std::io::Result<()> {
        self.catalog.keep()?;
        self.done.keep()?;
        if self.unlisted || !self.left.is_empty() {
            // They are looked for where this note says ([`list_cut`]).
            return Ok(());
        }
        match fs::remove_file(notes.open()) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    fn batch(
        &mut self,
        open: &Path,
        items: &[Item],
        source: &Source,
        meta: &mut dyn Meta,
        day: &dyn Fn(i64) -> Day,
        say: &mut dyn FnMut(At),
    ) -> Result<(), Stop> {
        // Never a disk filled to the brim. Without room for the whole batch
        // it is asked before each file: many may be in the archive already
        // and need none.
        let need = items.iter().map(|i| i.size).sum::<u64>() + KEEP_FREE;
        let tight = (self.free)().map_err(Stop::Archive)? < need;
        if self.cancel.load(Ordering::Relaxed) {
            return Err(Stop::Asked);
        }
        let paths: Vec<PathBuf> = items.iter().map(|i| i.path.clone()).collect();
        // One for each, or nobody knows whose they are.
        let facts = meta
            .read(&paths)
            .filter(|f| f.len() == items.len())
            .ok_or(Stop::Meta)?;
        if self.cancel.load(Ordering::Relaxed) {
            return Err(Stop::Asked);
        }
        let files: Vec<FileFacts> = items
            .iter()
            .zip(facts)
            .map(|(i, f)| FileFacts {
                path: i.path.clone(),
                taken: f.taken,
                modified: day(i.date),
                make: f.make,
                model: f.model,
            })
            .collect();
        let months: BTreeMap<PathBuf, MonthState> = layout::month_folders(source, &files)
            .into_iter()
            .map(|m| {
                let s = month_state(&self.p.archive.join(&m));
                (m, s)
            })
            .collect();
        let mut plan = layout::plan(source, &files, &months);
        let found = self.late_sidecars(items, &mut plan.placements)?;
        let mut folders: std::collections::BTreeSet<String> =
            plan.placements.iter().map(|p| word(&p.folder)).collect();
        folders.extend(self.left.lines().map(str::to_string));
        let list: String = folders.iter().map(|f| format!("{f}\n")).collect();
        fs::write(open, list)
            .and_then(|()| fs::File::open(open)?.sync_all())
            .and_then(|()| fs::File::open(open.parent().unwrap_or(open))?.sync_all())
            .map_err(|e| Stop::Archive(e.to_string()))?;
        // One number for a pair: the names it wants, in the folder it goes to.
        let mut numbers: HashMap<(PathBuf, String), u32> = HashMap::new();
        let mut wants: HashMap<(PathBuf, String), Vec<String>> = HashMap::new();
        let pair = |folder: &Path, i: &Item| {
            let parent = i.path.parent().unwrap_or(Path::new(""));
            let name = i.path.file_name().unwrap_or_default().to_string_lossy();
            (
                // Two source folders may both have an IMG_1: two pairs.
                folder.join(word(parent)),
                layout::lead(&name).to_lowercase(),
            )
        };
        for (i, pl) in items.iter().zip(&plan.placements) {
            wants.entry(pair(&pl.folder, i)).or_default().push(
                i.path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
            );
        }
        let mut group: Vec<Copied> = Vec::new();
        let mut waits = 0u64;
        let mut res = Ok(());
        for (n, (i, pl)) in items.iter().zip(&plan.placements).enumerate() {
            if tight {
                let free = match (self.free)() {
                    Ok(f) => f,
                    Err(e) => {
                        res = Err(Stop::Archive(e));
                        break;
                    }
                };
                if free < i.size + KEEP_FREE {
                    let rest = self.at.all_bytes.saturating_sub(self.at.bytes + waits) + KEEP_FREE;
                    res = Err(Stop::Full {
                        more: rest.saturating_sub(free),
                    });
                    break;
                }
            }
            let shown = At {
                bytes: self.at.bytes + waits,
                ..self.at
            };
            // Its photo is new, or there under a number: the edit file goes
            // beside it, whatever else the archive has.
            // Unless that place has another edit file: then this one may be
            // there under the next number.
            let key = pair(&pl.folder, i);
            let name = i.path.file_name().unwrap_or_default().to_string_lossy();
            let to = self.p.archive.join(&pl.folder);
            let beside = is_edit(&i.path)
                && (found.contains_key(&i.path)
                    || numbers.get(&key).is_some_and(|n| {
                        fs::symlink_metadata(to.join(numbered(&name, *n))).is_err()
                    })
                    || group.iter().any(|c| pair(&c.pl.folder, c.i) == key));
            match self.fetch((i, pl, beside), n, shown, say) {
                Ok(Ok(c)) => {
                    waits += i.size;
                    group.push(c);
                }
                Ok(Err(at)) => {
                    // Its new edit file goes beside it there.
                    if !is_edit(&i.path)
                        && at.parent() == Some(pl.folder.as_path())
                        && let Some(n) = number_of(&name, &at)
                    {
                        numbers.entry(key).or_insert(n);
                    }
                    self.at.same += 1;
                    self.at.files += 1;
                    self.at.bytes += i.size;
                }
                Err(Copy::Unread) => {
                    if !alive(&self.p.source) {
                        res = Err(Stop::SourceGone);
                        break;
                    }
                    self.at.failed += 1;
                    self.at.files += 1;
                    self.at.bytes += i.size;
                }
                Err(Copy::Stop(s)) => {
                    res = Err(s);
                    break;
                }
            }
            if waits >= self.group {
                self.finish(&mut group, &pair, &wants, &found, &mut numbers)?;
                waits = 0;
            }
            say(At {
                bytes: self.at.bytes + waits,
                ..self.at
            });
        }
        // Also when it stops: what was copied by then counts.
        let last = self.finish(&mut group, &pair, &wants, &found, &mut numbers);
        match (res, last) {
            // A disk that takes no more is said first, also after a stop.
            (_, Err(e @ Stop::Archive(_))) | (Ok(()), Err(e)) => return Err(e),
            (res, _) => res?,
        }
        say(self.at);
        Ok(())
    }

    /// One file, copied beside the archive's folders ([`STAGING`]) and not
    /// safe on the disk yet ([`Work::finish`]), or where the archive has it.
    fn fetch<'a>(
        &mut self,
        (i, pl, beside): (&'a Item, &'a layout::Placement, bool),
        n: usize,
        mut at: At,
        say: &mut dyn FnMut(At),
    ) -> Result<Result<Copied<'a>, PathBuf>, Copy> {
        let mut src = open_file(&self.p.source, &i.path).map_err(|_| Copy::Unread)?;
        let m = src.metadata().map_err(|_| Copy::Unread)?;
        let done = i.done(mark(&mut src, m.len()).map_err(|_| Copy::Unread)?);
        let tmp = self.p.archive.join(STAGING).join(format!("copy{n}"));
        let got = self.fetch_to(
            tmp.clone(),
            (i, pl, beside),
            (&mut src, &m),
            done,
            &mut at,
            say,
        );
        if !matches!(got, Ok(Ok(_))) {
            // Half of a very long video would take the room of the next ones.
            let _ = fs::remove_file(&tmp);
        }
        got
    }

    fn fetch_to<'a>(
        &mut self,
        tmp: PathBuf,
        (i, pl, beside): (&'a Item, &'a layout::Placement, bool),
        (src, m): (&mut fs::File, &fs::Metadata),
        done: String,
        at: &mut At,
        say: &mut dyn FnMut(At),
    ) -> Result<Result<Copied<'a>, PathBuf>, Copy> {
        let mut out = fs::File::create(&tmp).map_err(Copy::written)?;
        let (sha, size) = copy(src, &mut out, self.cancel, &mut |n| {
            at.bytes += n;
            say(*at);
        })?;
        if size != m.len() {
            return Err(Copy::Unread);
        }
        if !beside && let Some(at) = self.has(&i.path, &sha, size)? {
            self.done.add(&done).map_err(Copy::written)?;
            return Ok(Err(at));
        }
        // Its own date: a photo without one inside has only this.
        if let Ok(t) = m.modified() {
            let _ = out.set_times(fs::FileTimes::new().set_modified(t));
        }
        if let Some(o) = self.p.owner {
            std::os::unix::fs::fchown(&out, Some(o), Some(o)).map_err(Copy::written)?;
        }
        Ok(Ok(Copied {
            i,
            pl,
            tmp,
            sha,
            size,
            done,
        }))
    }

    /// Where the archive has these bytes; they are wanted there now.
    /// An edit file also needs its name: the same edit on another photo is
    /// another file.
    fn has(&mut self, from: &Path, sha: &str, size: u64) -> Result<Option<PathBuf>, Copy> {
        let name = from.file_name().unwrap_or_default().to_string_lossy();
        let edit = is_edit(from);
        let all = self
            .catalog
            .find(&self.p.archive, sha, size)
            .map_err(Copy::written)?;
        // The list says what was put there once: the card may be emptied
        // after this, so the archive's file is read (K035-02). One that was
        // changed since does not hide a good one behind it.
        for at in all {
            if edit && number_of(&name, &at).is_none() {
                continue;
            }
            if !nameless(&self.p.archive, &at)
                && same_as(&self.p.archive, &at, size, sha, self.cancel)?
            {
                // Before the file counts as done.
                seen_again(&self.p.archive, &at).map_err(Copy::written)?;
                return Ok(Some(at));
            }
        }
        // A phone sends photos, and an edit file belongs beside its own.
        if edit {
            return Ok(None);
        }
        // Compared byte by byte here too: the phone's cable may give another
        // version of the photo than its app.
        for s in self.sent.get_mut(&size).into_iter().flatten() {
            if s.sha.is_none() {
                // Read once: a camera's raw photos may all be of one size.
                let mut f = open_file(&self.p.archive, &s.at).ok();
                let got = f.as_mut().map(|f| pass(f, None, self.cancel, &mut |_| {}));
                s.sha = Some(match got {
                    Some(Ok((sha, n))) if n == size => sha,
                    Some(Err(Copy::Stop(e))) => return Err(Copy::Stop(e)),
                    _ => String::new(),
                });
            }
            if s.sha.as_deref() != Some(sha) {
                continue;
            }
            let ask = || {
                // Held back, the photo service does not answer.
                crate::breather::gate();
                (self.p.sent.shown)(&s.id)
            };
            match ask().or_else(ask) {
                Some(true) => {}
                Some(false) => continue,
                None => {
                    // Not once more for every photo: they are copied then.
                    eprintln!("alpd: import: the photo service does not answer");
                    self.sent.clear();
                    return Ok(None);
                }
            }
            // The card may be emptied after this, and the photo may have come
            // a moment ago: read as it is now, and safe on the disk.
            if same_as(&self.p.archive, &s.at, size, sha, self.cancel)? {
                safe_there(&self.p.archive, &s.at).map_err(Copy::written)?;
                return Ok(Some(s.at.clone()));
            }
        }
        Ok(None)
    }

    /// The copies of a group become the archive's: all of them safe on the
    /// disk first, then checked and named one by one, then the names safe,
    /// and only then noted as done. Each step waits for the disk once and
    /// not once a file (ADR 0091).
    fn finish(
        &mut self,
        group: &mut Vec<Copied>,
        pair: &dyn Fn(&Path, &Item) -> (PathBuf, String),
        wants: &HashMap<(PathBuf, String), Vec<String>>,
        found: &HashMap<PathBuf, u32>,
        numbers: &mut HashMap<(PathBuf, String), u32>,
    ) -> Result<(), Stop> {
        let stop = |e: Copy| match e {
            Copy::Stop(s) => s,
            Copy::Unread => Stop::Archive("a copy cannot be read".into()),
        };
        let group = std::mem::take(group);
        // Quick, so it is not left half done when the person stops, unless the
        // disk is very slow; one very long video is.
        let on = AtomicBool::new(false);
        let all = group.iter().map(|c| c.size).sum::<u64>();
        let cancel = if all <= 2 * GROUP { &on } else { self.cancel };
        let late = Late {
            cancel: self.cancel,
            since: std::sync::OnceLock::new(),
        };
        let copies: Vec<&Path> = group.iter().map(|c| c.tmp.as_path()).collect();
        if !sync_each(&copies, &|| late.is()).map_err(|e| stop(Copy::written(e)))? {
            return Err(Stop::Asked);
        }
        // Those that read back as they were written get their names, also when
        // one of the others did not.
        let (back, ended) = read_each(&copies, cancel, &|| late.is());
        let good: Vec<bool> = (group.iter().zip(&back))
            .map(|(c, b)| b.as_ref().is_some_and(|b| (&b.0, b.1) == (&c.sha, c.size)))
            .collect();
        let mut once = HashSet::new();
        let above = make_folders(
            self.p,
            (group.iter().zip(&good))
                // The same edit file twice goes to two places.
                .filter(|(c, good)| **good && (is_edit(&c.i.path) || once.insert((&c.sha, c.size))))
                .map(|(c, _)| c.pl.folder.as_path()),
            &self.p.archive.join(STAGING),
        )
        .map_err(|e| stop(Copy::written(e)))?;
        // Until the lists have them.
        self.unlisted = !group.is_empty();
        let mut named: std::collections::BTreeSet<PathBuf> = std::collections::BTreeSet::new();
        let mut long = false;
        // What the lists get once the names are safe: a power cut leaves no
        // line about a file that is not there.
        let mut new: Vec<(&Copied, Option<PathBuf>)> = Vec::new();
        let mut res = match ended {
            Some(e) => Err(stop(e)),
            None if good.contains(&false) => Err(Stop::Archive(
                "a copy did not read back as it was written".into(),
            )),
            None => Ok(()),
        };
        let mut at = self.at;
        for (c, _) in group.iter().zip(&good).filter(|(_, good)| **good) {
            // Names are quick; the reading back stopped some seconds before.
            if late.over(14) {
                res = Err(Stop::Asked);
                break;
            }
            let key = pair(&c.pl.folder, c.i);
            let names = wants.get(&key).map(Vec::as_slice).unwrap_or_default();
            let number = numbers.get(&key).or(found.get(&c.i.path)).copied();
            // The same photo twice in this group. An edit file never is: the
            // same edit on two photos, and each needs its own.
            let edit = is_edit(&c.i.path);
            let twin = |(o, to): &(&Copied, Option<PathBuf>)| {
                !edit && to.is_some() && (&o.sha, o.size) == (&c.sha, c.size)
            };
            let placed = if new.iter().any(twin) {
                let _ = fs::remove_file(&c.tmp);
                Ok((None, None))
            } else {
                self.place(c, names, number, cancel)
                    .map(|(n, to)| (n, Some(to)))
            };
            let to = match placed {
                Ok((Some(n), to)) => {
                    // An edit file that had to take another number does not
                    // take the photo's next edit files with it.
                    if edit {
                        numbers.entry(key).or_insert(n);
                    } else {
                        numbers.insert(key, n);
                    }
                    long |= to.as_deref().is_some_and(is_long);
                    named.insert(c.pl.folder.clone());
                    match Kind::of(&c.i.path.to_string_lossy()) {
                        Kind::Photo => at.photos += 1,
                        Kind::Video => at.videos += 1,
                        _ => {}
                    }
                    to
                }
                Ok((None, to)) => {
                    at.same += 1;
                    to
                }
                Err(e) => {
                    res = Err(stop(e));
                    break;
                }
            };
            at.files += 1;
            at.bytes += c.i.size;
            new.push((c, to));
        }
        let mut folders = above;
        folders.extend(named.iter().map(|f| self.p.archive.join(f)));
        let folders: Vec<&Path> = folders.iter().map(PathBuf::as_path).collect();
        sync_each(&folders, &|| false)
            .and_then(|_| if long { (self.p.settle)() } else { Ok(()) })
            .and_then(|()| {
                new.iter().try_for_each(|(c, to)| {
                    if let Some(to) = to {
                        self.catalog.add(&c.sha, c.size, c.pl.day, to)?;
                    }
                    self.done.add(&c.done)
                })
            })
            .map_err(|e| stop(Copy::written(e)))?;
        self.unlisted = false;
        self.at = at;
        res
    }

    /// A safe copy gets its name in a folder that is there: its number and
    /// its place. Without a number:
    /// it was there under that name already.
    fn place(
        &mut self,
        c: &Copied,
        names: &[String],
        number: Option<u32>,
        cancel: &AtomicBool,
    ) -> Result<(Option<u32>, PathBuf), Copy> {
        let folder = c.pl.folder.as_path();
        let (sha, size) = (&c.sha, c.size);
        let to = self.p.archive.join(folder);
        let name = c.i.path.file_name().unwrap_or_default().to_string_lossy();
        let taken = |n: u32, x: &str| fs::symlink_metadata(to.join(numbered(x, n))).is_ok();
        // A power cut after the new name and before our notes: this very
        // file is there under its name, so it is only noted.
        let at = folder.join(numbered(&name, number.unwrap_or(1)));
        let mine = self.p.archive.join(&at);
        if fs::symlink_metadata(&mine).is_ok_and(|m| m.is_file() && m.len() == size) {
            // One that cannot be read is another one.
            let same = match fs::File::open(&mine).map_err(|_| Copy::Unread) {
                Ok(mut there) => pass(&mut there, None, cancel, &mut |_| {}),
                Err(e) => Err(e),
            };
            let same = match same {
                Ok(there) => there.0 == *sha,
                Err(Copy::Unread) => false,
                Err(e) => return Err(e),
            };
            if same {
                if nameless(&self.p.archive, &at) {
                    remove_file(&self.p.archive, &at)
                        .and_then(|()| put(self.p, &c.tmp, &at))
                        .map_err(Copy::written)?;
                }
                seen_again(&self.p.archive, &at).map_err(Copy::written)?;
                return Ok((None, at));
            }
        }
        let n = match number {
            Some(n) if !taken(n, &name) => n,
            _ => (1..)
                .find(|n| !taken(*n, &name) && names.iter().all(|x| !taken(*n, x)))
                .unwrap_or(1),
        };
        let at = folder.join(numbered(&name, n));
        // Never over a file that is there: a name taken a moment ago is an
        // error, and the copy is tried again under the next number.
        crate::publish::no_replace(&c.tmp, &self.p.archive.join(&at)).map_err(Copy::written)?;
        Ok((Some(n), at))
    }

    /// An edit file (`.xmp`) that comes after its photo was imported goes
    /// beside it, under its number: the photo may be `IMG (2).jpg` by now.
    /// The number for each such file.
    fn late_sidecars(
        &mut self,
        items: &[Item],
        placements: &mut [layout::Placement],
    ) -> Result<HashMap<PathBuf, u32>, Stop> {
        let mut out = HashMap::new();
        let text = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned());
        let family = |p: &Path| {
            let name = text(p).unwrap_or_default();
            (
                p.parent().map(Path::to_path_buf),
                layout::lead(&name).to_lowercase(),
            )
        };
        let media = |p: &Path| Kind::of(&p.to_string_lossy()).is_media();
        let with: HashSet<_> = items
            .iter()
            .filter(|i| media(&i.path))
            .map(|i| family(&i.path))
            .collect();
        // The photos on the disk that each such file is for; every folder is
        // looked through once.
        let mut folders: HashMap<PathBuf, HashMap<_, Vec<PathBuf>>> = HashMap::new();
        let mut late: Vec<(usize, PathBuf, String, u64)> = Vec::new();
        for (n, i) in items.iter().enumerate() {
            let key = family(&i.path);
            if media(&i.path) || with.contains(&key) {
                continue;
            }
            let dir = i.path.parent().unwrap_or(Path::new(""));
            let there = folders.entry(dir.to_path_buf()).or_insert_with(|| {
                let mut all: HashMap<_, Vec<PathBuf>> = HashMap::new();
                let list = open_dir(&self.p.source, dir).and_then(fs::read_dir);
                for e in list.into_iter().flatten().flatten() {
                    let p = dir.join(e.file_name());
                    if media(&p) {
                        all.entry(family(&p)).or_default().push(p);
                    }
                }
                all.values_mut().for_each(|v| v.sort());
                all
            });
            for photo in there.get(&key).into_iter().flatten() {
                let size = open_file(&self.p.source, photo).and_then(|f| Ok(f.metadata()?.len()));
                if let (Ok(size), Some(name)) = (size, text(photo)) {
                    late.push((n, photo.clone(), name, size));
                }
            }
        }
        if late.is_empty() {
            return Ok(out);
        }
        // Where the archive has them: by name and size in one look through
        // the list, then by their start and end. Reading them whole again
        // took as long as the first import.
        let mut by_size: HashMap<u64, Vec<usize>> = HashMap::new();
        for (n, l) in late.iter().enumerate() {
            by_size.entry(l.3).or_default().push(n);
        }
        let mut has: HashMap<usize, Vec<(u32, PathBuf)>> = HashMap::new();
        self.catalog
            .list
            .flush()
            .map_err(|e| Stop::Archive(e.to_string()))?;
        Catalog::each(&self.catalog.at, &mut |size, _, at| {
            let Some(wanted) = by_size.get(&size) else {
                return;
            };
            let name = text(&at).unwrap_or_default();
            for l in wanted {
                if let Some(n) = (1..1000).find(|n| numbered(&late[*l].2, *n) == name) {
                    has.entry(*l).or_default().push((n, at.clone()));
                }
            }
        })
        .map_err(|e| Stop::Archive(e.to_string()))?;
        for (l, (item, photo, _, size)) in late.iter().enumerate() {
            if self.cancel.load(Ordering::Relaxed) {
                return Err(Stop::Asked);
            }
            if out.contains_key(&items[*item].path) {
                continue;
            }
            let of = |root: &Path, at: &Path| {
                let mut f = open_file(root, at).ok()?;
                (f.metadata().ok()?.len() == *size).then_some(())?;
                mark(&mut f, *size).ok()
            };
            for (n, at) in has.get(&l).into_iter().flatten() {
                let Some(mine) = of(&self.p.source, photo) else {
                    break;
                };
                if of(&self.p.archive, at) == Some(mine) {
                    out.insert(items[*item].path.clone(), *n);
                    placements[*item].folder = at.parent().unwrap_or(Path::new("")).to_path_buf();
                    break;
                }
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Disk {
        d: PathBuf,
        p: Places,
    }

    impl Disk {
        fn new(name: &str) -> Self {
            let d = std::env::temp_dir().join(format!("alp-import-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&d);
            let p = Places {
                source: d.join("card"),
                archive: d.join("archive"),
                notes: d.join("notes"),
                catalog: d.join("catalog"),
                owner: None,
                settle: || Ok(()),
                sent: Sent::NONE,
            };
            fs::create_dir_all(&p.source).unwrap();
            fs::create_dir_all(&p.archive).unwrap();
            Self { d, p }
        }
        fn put(&self, rel: &str, body: &str) {
            let at = self.p.source.join(rel);
            fs::create_dir_all(at.parent().unwrap()).unwrap();
            fs::write(at, body).unwrap();
        }
        fn scan(&self) -> Found {
            scan(&self.p, &[], &AtomicBool::new(false), &mut |_| {}).unwrap()
        }
        fn run(&self, free: u64) -> Result<At, (Stop, At)> {
            run(
                &self.p,
                &Source::Import {
                    from: "CARD".into(),
                    by_cable_camera: false,
                },
                &mut Canon,
                &|| Ok(free),
                &|_| Day::new(2024, 1, 5).unwrap(),
                &AtomicBool::new(false),
                &mut |_| {},
            )
        }
        fn has(&self) -> Vec<String> {
            fn all(root: &Path, rel: &Path, out: &mut Vec<String>) {
                for e in fs::read_dir(root.join(rel)).unwrap().flatten() {
                    let r = rel.join(e.file_name());
                    if e.path().is_dir() {
                        all(root, &r, out);
                    } else {
                        out.push(r.to_string_lossy().into_owned());
                    }
                }
            }
            let mut v = Vec::new();
            all(&self.p.archive, Path::new(""), &mut v);
            v.sort();
            v
        }
    }

    impl Drop for Disk {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.d);
        }
    }

    /// Every `.jpg` was taken with a Canon on 14 August 2023.
    struct Canon;
    impl Meta for Canon {
        fn read(&mut self, files: &[PathBuf]) -> Option<Vec<Facts>> {
            files
                .iter()
                .map(|f| {
                    Some(if f.to_string_lossy().ends_with(".jpg") {
                        Facts {
                            taken: Day::new(2023, 8, 14),
                            make: Some("Canon".into()),
                            model: Some("Canon EOS R6".into()),
                        }
                    } else {
                        Facts::default()
                    })
                })
                .collect()
        }
    }

    const ROOM: u64 = KEEP_FREE + (1 << 20);
    const AUG: &str = "Cameras/Canon EOS R6/2023/2023-08";

    #[test]
    fn what_is_left_on_the_disk_is_counted() {
        let t = Disk::new("left");
        for name in ["a.HIF", "b.jxl", "c.insv", "d.3g2"] {
            t.put(name, "x");
        }
        t.put("notes.txt", "no photo");
        t.put("empty.jpg", "");
        t.put("app.ts", "export const a = 1;");
        t.put("go.mod", "module x");
        let mut clip = vec![0u8; 400];
        (clip[0], clip[188]) = (0x47, 0x47);
        t.put("dash.ts", std::str::from_utf8(&clip).unwrap());
        let f = t.scan();
        assert_eq!((f.photos, f.videos, f.left), (2, 3, 4));
    }

    #[test]
    fn a_card_goes_into_its_folders_once() {
        let t = Disk::new("once");
        t.put("DCIM/100/IMG_1.jpg", "one");
        t.put("DCIM/100/IMG_1.CR2", "raw");
        t.put("DCIM/100/clip.mp4", "film");
        t.put("DCIM/100/notes.txt", "no photo");
        t.put("DCIM/100/._IMG_1.jpg", "macOS");
        t.put(".Trashes/IMG_0.jpg", "deleted");
        let f = t.scan();
        assert_eq!((f.photos, f.videos, f.known, f.bytes), (2, 1, 0, 10));
        let at = t.run(ROOM).unwrap();
        assert_eq!((at.photos, at.videos, at.same, at.failed), (2, 1, 0, 0));
        assert_eq!((at.files, at.bytes), (at.all_files, at.all_bytes));
        assert_eq!(
            t.has(),
            [
                format!("{AUG}/IMG_1.CR2"),
                format!("{AUG}/IMG_1.jpg"),
                "Cameras/Other photos/2024/2024-01/clip.mp4".into(),
            ]
        );
        // The card is as it was, and put in again it has nothing new.
        assert!(t.p.source.join("DCIM/100/IMG_1.jpg").exists());
        let f = t.scan();
        assert_eq!((f.photos, f.videos, f.known), (0, 0, 3));
        assert_eq!(t.run(ROOM).unwrap().files, 0);
    }

    /// What a phone sent is not copied again: only the very same photo, and
    /// only while the gallery shows it.
    #[test]
    fn a_photo_that_the_phone_sent_is_not_kept_twice() {
        let mut t = Disk::new("sent");
        for (at, body) in [("a.jpg", "one"), ("b.jpg", "bin"), ("c.jpg", "abc")] {
            let at = t.p.archive.join("immich/upload").join(at);
            fs::create_dir_all(at.parent().unwrap()).unwrap();
            fs::write(at, body).unwrap();
        }
        t.p.sent = Sent {
            list: |sizes| {
                assert_eq!(sizes, &HashSet::from([3]));
                Ok(["gone", "c", "b", "a"]
                    .map(|n| SentPhoto {
                        id: n.into(),
                        size: 3,
                        at: format!("immich/upload/{n}.jpg").into(),
                        sha: None,
                    })
                    .into())
            },
            shown: |id| Some(id != "b"),
        };
        // Sent already; sent, but in the gallery's bin; as large, but another.
        t.put("DCIM/IMG_1.jpg", "one");
        t.put("DCIM/IMG_2.jpg", "bin");
        t.put("DCIM/IMG_3.jpg", "xyz");
        t.scan();
        let at = t.run(ROOM).unwrap();
        assert_eq!((at.same, at.photos, at.failed), (1, 2, 0));
        let new: Vec<_> = t
            .has()
            .into_iter()
            .filter(|f| !f.starts_with("immich"))
            .collect();
        assert_eq!(
            new,
            [format!("{AUG}/IMG_2.jpg"), format!("{AUG}/IMG_3.jpg")]
        );
        // No answer: asked twice and not for every photo, and all are copied.
        static ASKED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        t.p.sent.shown = |_| {
            ASKED.fetch_add(1, Ordering::Relaxed);
            None
        };
        fs::write(t.p.archive.join("immich/upload/a.jpg"), "new").unwrap();
        t.put("DCIM/IMG_4.jpg", "new");
        t.put("DCIM/IMG_5.jpg", "abc");
        t.scan();
        let at = t.run(ROOM).unwrap();
        assert_eq!((at.same, at.photos, at.failed), (0, 2, 0));
        assert_eq!(ASKED.load(Ordering::Relaxed), 2);
    }

    /// The photo is the phone's, its edit file is only here: it is kept, also
    /// when the same edit goes to another folder, and never beside another
    /// photo of that name.
    #[test]
    fn the_edit_file_of_a_photo_that_the_phone_sent_is_kept() {
        let mut t = Disk::new("sent-edit");
        fs::create_dir_all(t.p.archive.join("immich/upload")).unwrap();
        for n in ["one", "two"] {
            fs::write(t.p.archive.join(format!("immich/upload/{n}.jpg")), n).unwrap();
        }
        t.p.sent = Sent {
            list: |_| {
                Ok(["one", "two"]
                    .map(|n| SentPhoto {
                        id: n.into(),
                        size: 3,
                        at: format!("immich/upload/{n}.jpg").into(),
                        sha: None,
                    })
                    .into())
            },
            shown: |_| Some(true),
        };
        t.put("a/IMG_1.jpg", "one");
        t.put("a/IMG_1.aae", "the same edit");
        t.put("b/LOST.aae", "the same edit");
        t.scan();
        let at = t.run(ROOM).unwrap();
        assert_eq!((at.same, at.failed), (1, 0));
        let has = t.has();
        assert!(has.contains(&format!("{AUG}/IMG_1.aae")), "{has:?}");
        assert!(has.iter().any(|f| f.ends_with("/LOST.aae")), "{has:?}");
        assert_eq!(has.len(), 4, "{has:?}");
        // Another photo has the name in the archive.
        t.put("c/IMG_2.jpg", "xyz");
        t.scan();
        t.run(ROOM).unwrap();
        t.put("d/IMG_2.jpg", "two");
        t.put("d/IMG_2.aae", "another edit");
        t.scan();
        t.run(ROOM).unwrap();
        let has = t.has();
        assert!(has.contains(&format!("{AUG}/IMG_2.jpg")), "{has:?}");
        assert!(has.contains(&format!("{AUG}/IMG_2 (2).aae")), "{has:?}");
        assert_eq!(has.len(), 6, "{has:?}");
    }

    #[test]
    fn the_same_photo_is_kept_once_and_another_of_that_name_gets_a_number() {
        let t = Disk::new("same");
        t.put("a/IMG_1.jpg", "one");
        t.put("b/IMG_1.jpg", "one");
        t.put("c/IMG_1.jpg", "two");
        t.put("c/IMG_1.CR2", "raw of two");
        t.scan();
        let at = t.run(ROOM).unwrap();
        assert_eq!((at.photos, at.same), (3, 1));
        assert_eq!(
            t.has(),
            [
                format!("{AUG}/IMG_1 (2).CR2"),
                format!("{AUG}/IMG_1 (2).jpg"),
                format!("{AUG}/IMG_1.jpg"),
            ]
        );
        let two = fs::read_to_string(t.p.archive.join(AUG).join("IMG_1 (2).jpg")).unwrap();
        assert_eq!(two, "two");
    }

    #[test]
    fn stops_before_the_disk_is_full_and_goes_on_later() {
        let t = Disk::new("full");
        t.put("IMG_1.jpg", "one");
        t.scan();
        let (stop, at) = t.run(KEEP_FREE + 2).unwrap_err();
        assert_eq!((stop, at.files), (Stop::Full { more: 1 }, 0));
        assert!(t.has().is_empty());
        assert_eq!(t.run(ROOM).unwrap().photos, 1);
    }

    #[test]
    fn nothing_is_sorted_by_guesses_when_dates_cannot_be_read() {
        struct Broken;
        impl Meta for Broken {
            fn read(&mut self, _: &[PathBuf]) -> Option<Vec<Facts>> {
                None
            }
        }
        let t = Disk::new("nometa");
        t.put("IMG_1.jpg", "one");
        t.scan();
        let (stop, at) = run(
            &t.p,
            &Source::Inbox,
            &mut Broken,
            &|| Ok(ROOM),
            &|_| Day::new(2024, 1, 5).unwrap(),
            &AtomicBool::new(false),
            &mut |_| {},
        )
        .unwrap_err();
        assert_eq!((stop, at.files), (Stop::Meta, 0));
        assert!(t.has().is_empty());
        assert_eq!(t.run(ROOM).unwrap().photos, 1);
    }

    #[test]
    fn a_list_that_does_not_read_is_not_an_empty_one() {
        let t = Disk::new("unread");
        let at = t.d.join("list");
        assert_eq!(lines(&at).count(), 0, "not there: nothing on it");
        fs::write(&at, b"one\n\xff\nthree").unwrap();
        let all: Vec<String> = lines(&at).map(Result::unwrap).collect();
        assert_eq!(all, ["one", "\u{fffd}", "three"]);
        // A folder opens and then gives an error, as a bad disk does.
        fs::remove_file(&at).unwrap();
        fs::create_dir(&at).unwrap();
        assert!(matches!(lines(&at).collect::<Vec<_>>()[..], [Err(_)]));
        assert!(Catalog::each(&at, &mut |_, _, _| {}).is_err());
        assert!(Known::read(&at).is_err());
        // An import with such a list does not end as if it were done.
        t.put("a.jpg", "one");
        t.scan();
        let list = t.p.notes.join("list");
        fs::remove_file(&list).unwrap();
        fs::create_dir(&list).unwrap();
        assert!(matches!(t.run(ROOM), Err((Stop::Archive(_), _))));
    }

    #[test]
    fn files_on_no_list_after_a_power_cut_get_on_it() {
        let t = Disk::new("listing");
        t.put("IMG_1.jpg", "one");
        t.put("IMG_2.jpg", "two");
        t.scan();
        t.run(ROOM).unwrap();
        let open = t.p.notes.join("into");
        assert!(!open.exists(), "nothing is open once it ended");
        // The list lost what was not on the disk yet; what was open stayed.
        let text = fs::read_to_string(&t.p.catalog).unwrap();
        let one: String = text.lines().take(1).map(|l| format!("{l}\n")).collect();
        fs::write(&t.p.catalog, &one).unwrap();
        fs::write(&open, format!("{}\n", word(Path::new(AUG)))).unwrap();
        let cut = |busy: bool| {
            let all = t.p.notes.parent().unwrap();
            let no = AtomicBool::new(false);
            list_cut(all, &t.p.archive, &t.p.catalog, &|| busy, &no).unwrap()
        };
        assert!(was_cut(t.p.notes.parent().unwrap(), &t.p.catalog));
        assert_eq!(cut(true), 0, "not while another one writes the list");
        assert_eq!((cut(false), cut(false)), (1, 0));
        let mut names = Vec::new();
        Catalog::each(&t.p.catalog, &mut |size, _, p| {
            assert_eq!(size, 3);
            names.push(p.display().to_string());
        })
        .unwrap();
        names.sort();
        assert_eq!(names, t.has());
        // The very same sums as before.
        let mut now: Vec<String> = fs::read_to_string(&t.p.catalog)
            .unwrap()
            .lines()
            .filter_map(|l| l.split(' ').next().map(str::to_string))
            .filter(|l| !l.is_empty())
            .collect();
        now.sort();
        let mut was: Vec<String> = text
            .lines()
            .filter_map(|l| l.split(' ').next().map(str::to_string))
            .collect();
        was.sort();
        assert_eq!(now, was);
        assert!(!open.exists());
        // The list lost lines: the whole archive is looked through.
        fs::write(&t.p.catalog, &one).unwrap();
        fs::write(relist(&t.p.catalog), "").unwrap();
        assert_eq!((cut(false), cut(false)), (1, 0));
        assert!(!relist(&t.p.catalog).exists());
    }

    #[test]
    fn a_power_cut_before_the_notes_makes_no_second_copy() {
        let t = Disk::new("cut");
        t.put("IMG_1.jpg", "one");
        t.scan();
        t.run(ROOM).unwrap();
        fs::remove_file(&t.p.catalog).unwrap();
        fs::remove_file(t.p.notes.join("done")).unwrap();
        fs::create_dir(t.p.archive.join(STAGING)).unwrap();
        fs::write(t.p.archive.join(STAGING).join("copy"), "ha").unwrap();
        t.scan();
        assert_eq!(t.run(ROOM).unwrap().same, 1);
        assert_eq!(t.has(), [format!("{AUG}/IMG_1.jpg")]);
    }

    #[test]
    fn what_an_import_found_is_kept_and_what_was_erased_is_copied_again() {
        let t = Disk::new("kept");
        t.put("IMG_1.jpg", "one");
        t.scan();
        t.run(ROOM).unwrap();
        // The done list is gone: the same disk compares again.
        fs::remove_file(t.p.notes.join("done")).unwrap();
        t.scan();
        let changed = || {
            let m = fs::metadata(t.p.archive.join(AUG).join("IMG_1.jpg")).unwrap();
            std::os::unix::fs::MetadataExt::ctime(&m) * 1_000_000_000
                + std::os::unix::fs::MetadataExt::ctime_nsec(&m)
        };
        let before = changed();
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert_eq!(t.run(ROOM).unwrap().same, 1);
        assert!(changed() > before);
        // Erased: forgetting what each disk had makes it new again.
        fs::remove_file(t.p.archive.join(AUG).join("IMG_1.jpg")).unwrap();
        assert_eq!(t.scan().known, 1);
        forget_done(&t.d).unwrap();
        t.scan();
        assert_eq!(t.run(ROOM).unwrap().photos, 1);
        assert_eq!(t.has(), [format!("{AUG}/IMG_1.jpg")]);
    }

    #[test]
    fn deleted_from_the_archive_can_be_imported_from_another_card() {
        let t = Disk::new("again");
        t.put("IMG_1.jpg", "one");
        t.scan();
        t.run(ROOM).unwrap();
        fs::remove_file(t.p.archive.join(AUG).join("IMG_1.jpg")).unwrap();
        let mut other = t.p.clone();
        other.notes = t.d.join("other");
        scan(&other, &[], &AtomicBool::new(false), &mut |_| {}).unwrap();
        fs::remove_dir_all(&t.p.notes).unwrap();
        fs::rename(&other.notes, &t.p.notes).unwrap();
        assert_eq!(t.run(ROOM).unwrap().photos, 1);
    }

    #[test]
    fn a_photo_exchanged_under_its_name_size_and_date_is_new() {
        let t = Disk::new("exchanged");
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        let put = |body: &str| {
            t.put("IMG.jpg", body);
            let f = fs::File::options()
                .write(true)
                .open(t.p.source.join("IMG.jpg"));
            f.and_then(|f| f.set_modified(old)).unwrap();
        };
        put("AAAA");
        t.scan();
        t.run(ROOM).unwrap();
        assert_eq!((t.scan().known, t.scan().photos), (1, 0));
        put("BBBB");
        let f = t.scan();
        assert_eq!((f.known, f.photos), (0, 1));
        assert_eq!(t.run(ROOM).unwrap().photos, 1);
        let both = [format!("{AUG}/IMG (2).jpg"), format!("{AUG}/IMG.jpg")];
        assert_eq!(t.has(), both);
        assert_eq!(t.scan().known, 1);
        // Its edit file comes later: it goes with the photo it is for.
        t.put("IMG.xmp", "edit");
        let f = t.scan();
        assert_eq!((f.known, f.beside), (1, 1));
        t.run(ROOM).unwrap();
        assert!(
            t.has().contains(&format!("{AUG}/IMG (2).xmp")),
            "{:?}",
            t.has()
        );
        // A list from before, without marks: known by name, size and date.
        let done = t.p.notes.join("done");
        let text = fs::read_to_string(&done).unwrap();
        let cut: Vec<&str> = text
            .lines()
            .map(|l| l.split_once('.').map_or(l, |(k, _)| k))
            .collect();
        fs::write(&done, cut.join("\n") + "\n").unwrap();
        assert_eq!(t.scan().known, 2);
    }

    #[test]
    fn only_the_folders_ticked_are_imported() {
        let t = Disk::new("ticks");
        t.put("DCIM/100CANON/a.jpg", "one");
        t.put("DCIM/100CANON/more/b.jpg", "two2");
        t.put("DCIM/101CANON/c.mp4", "film");
        t.put("top.jpg", "top");
        t.scan();
        let f = Folders::read(&t.p).unwrap();
        let seen: Vec<_> = f
            .list
            .iter()
            .map(|f| (f.at.to_str().unwrap(), f.photos, f.videos, f.bytes))
            .collect();
        assert_eq!(
            seen,
            [
                ("", 1, 0, 3),
                ("DCIM/100CANON", 2, 0, 7),
                ("DCIM/101CANON", 0, 1, 4)
            ]
        );
        let got = f.pick(&t.p, &[1]).unwrap();
        assert_eq!((got.photos, got.videos, got.bytes), (2, 0, 7));
        assert_eq!(t.run(ROOM).unwrap().photos, 2);
        let (first, n) = added(&t.p.catalog, 0);
        assert_eq!(
            (first, n),
            (Some("Imported/Canon EOS R6/2023/08".into()), 1)
        );
        // What was left out is found again.
        let f = t.scan();
        assert_eq!((f.photos, f.videos, f.known), (1, 1, 2));
    }

    #[test]
    fn a_disk_with_very_many_folders_is_shown_by_its_top_ones() {
        let t = Disk::new("many");
        for n in 0..MOST_FOLDERS + 5 {
            t.put(&format!("Pictures/{n}/a.jpg"), "one");
        }
        t.put("Old/x/b.jpg", "two");
        t.scan();
        let f = Folders::read(&t.p).unwrap();
        let seen: Vec<_> = f.list.iter().map(|f| (f.at.to_str(), f.photos)).collect();
        assert_eq!(
            seen,
            [
                (Some("Old"), 1),
                (Some("Pictures"), MOST_FOLDERS as u64 + 5)
            ]
        );
        assert_eq!(f.pick(&t.p, &[0]).unwrap().photos, 1);

        let t = Disk::new("wide");
        for n in 0..MOST_FOLDERS + 5 {
            t.put(&format!("{n:03}/a.jpg"), "one");
        }
        t.scan();
        let f = Folders::read(&t.p).unwrap();
        assert_eq!(f.list.len(), MOST_FOLDERS);
        let last = f.list.last().unwrap();
        assert_eq!((last.others, last.photos), (true, 6));
        assert_eq!(f.pick(&t.p, &[MOST_FOLDERS - 1]).unwrap().photos, 6);
    }

    #[test]
    fn links_and_an_unplugged_disk() {
        let t = Disk::new("links");
        t.put("IMG_1.jpg", "one");
        fs::write(t.d.join("secret.jpg"), "secret").unwrap();
        std::os::unix::fs::symlink(t.d.join("secret.jpg"), t.p.source.join("x.jpg")).unwrap();
        std::os::unix::fs::symlink(&t.d, t.p.source.join("up")).unwrap();
        assert_eq!(t.scan().photos, 1);
        assert!(open_file(&t.p.source, Path::new("x.jpg")).is_err());
        assert!(open_file(&t.p.source, Path::new("up/secret.jpg")).is_err());
        fs::remove_dir_all(&t.p.source).unwrap();
        let (stop, _) = t.run(ROOM).unwrap_err();
        assert_eq!(stop, Stop::SourceGone);
        assert!(t.has().is_empty());
    }

    #[test]
    fn stopping_keeps_what_is_done() {
        let t = Disk::new("stop");
        t.put("a.jpg", "one");
        t.put("b.jpg", "two");
        t.scan();
        let cancel = AtomicBool::new(false);
        let mut one = 0;
        let res = run(
            &t.p,
            &Source::Inbox,
            &mut Canon,
            &|| Ok(ROOM),
            &|_| Day::new(2024, 1, 5).unwrap(),
            &cancel,
            &mut |at| {
                // The second time: the first file is read to its end.
                one += u32::from(at.bytes == 3);
                if one == 2 {
                    cancel.store(true, Ordering::Relaxed);
                }
            },
        );
        let (stop, at) = res.unwrap_err();
        assert_eq!((stop, at.files), (Stop::Asked, 1));
        assert_eq!(t.has().len(), 1);
        assert_eq!(t.run(ROOM).unwrap().files, 1);
        assert_eq!(t.has().len(), 2);
    }

    /// Many new folders wait for the disk once: one wait each took minutes
    /// beside a working photo service.
    #[test]
    fn new_folders_wait_for_the_disk_together() {
        static WAITS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let mut t = Disk::new("folders");
        let staging = t.d.join("staging");
        static AT: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);
        *AT.lock().unwrap() = Some(staging.clone());
        t.p.settle = || {
            WAITS.fetch_add(1, Ordering::Relaxed);
            // Until here the power may go: only empty folders can be removed.
            for d in fs::read_dir(AT.lock().unwrap().as_ref().unwrap())?.flatten() {
                assert_eq!(fs::read_dir(d.path())?.count(), 0);
            }
            Ok(())
        };
        // What a power cut left there.
        fs::create_dir_all(staging.join("folder0")).unwrap();
        fs::create_dir_all(t.p.archive.join("Cameras/A")).unwrap();
        let all = [
            "Cameras/A/2024/2024-01",
            "Cameras/A/2024/2024-02",
            "Cameras/A",
            "Cameras/B/2023/2023-05",
            "Other files/X",
        ];
        let make = || make_folders(&t.p, all.map(Path::new), &staging).unwrap();
        let above: Vec<PathBuf> = make().into_iter().collect();
        assert_eq!(
            above,
            [
                "",
                "Cameras",
                "Cameras/A",
                "Cameras/A/2024",
                "Cameras/B",
                "Cameras/B/2023",
                "Other files"
            ]
            .map(|d| t.p.archive.join(d))
        );
        for d in all {
            assert!(t.p.archive.join(d).is_dir(), "{d}");
        }
        assert_eq!(WAITS.load(Ordering::Relaxed), 1);
        assert_eq!(fs::read_dir(&staging).unwrap().count(), 0);
        // All there: nothing is waited for.
        assert!(make().is_empty());
        assert_eq!(WAITS.load(Ordering::Relaxed), 1);
        fs::write(t.p.archive.join("Cameras/C"), "a file").unwrap();
        assert!(make_folders(&t.p, [Path::new("Cameras/C/2024")], &staging).is_err());
    }

    /// Files of many blocks arrive whole, and a disk without room is told.
    #[test]
    fn a_copy_is_the_same_bytes() {
        let t = Disk::new("copy");
        let body: Vec<u8> = (0..3 * BLOCK + 7).map(|n| (n % 251) as u8).collect();
        let (a, b) = (t.d.join("a"), t.d.join("b"));
        fs::write(&a, &body).unwrap();
        let mut from = fs::File::open(&a).unwrap();
        let mut to = fs::File::create(&b).unwrap();
        let no = AtomicBool::new(false);
        let mut seen = 0;
        let Ok(got) = copy(&mut from, &mut to, &no, &mut |n| seen += n) else {
            panic!("not copied")
        };
        assert_eq!(fs::read(&b).unwrap(), body);
        assert_eq!(got.1, seen);
        // One that cannot be read does not lose the others.
        let gone = t.d.join("gone");
        let (back, ended) = read_each(&[&b, &a, &gone, &b], &no, &|| false);
        assert_eq!(back[..2], [Some(got.clone()), Some(got)]);
        assert!(back[2].is_none() && ended.is_some());
        let (back, ended) = read_each(&[&b], &no, &|| true);
        assert!(back == [None] && matches!(ended, Some(Copy::Stop(Stop::Asked))));
        let mut from = fs::File::open(&a).unwrap();
        let mut full = fs::OpenOptions::new()
            .write(true)
            .open("/dev/full")
            .unwrap();
        assert!(matches!(
            copy(&mut from, &mut full, &no, &mut |_| {}),
            Err(Copy::Stop(Stop::Full { .. }))
        ));
    }

    /// The same edit on two photos is two files, and a card that comes a
    /// second time, also with its notes lost, makes no copies.
    #[test]
    fn each_photo_keeps_its_own_edit_file() {
        let t = Disk::new("edits");
        for n in ["IMG_1", "IMG_2"] {
            t.put(&format!("a/{n}.jpg"), n);
            t.put(&format!("a/{n}.aae"), "the same edit");
        }
        // The name of another one in another folder of the card: its own too.
        t.put("b/IMG_1.jpg", "another");
        t.put("b/IMG_1.aae", "the same edit");
        t.scan();
        t.run(ROOM).unwrap();
        let has = t.has();
        for n in ["IMG_1.aae", "IMG_1 (2).aae", "IMG_2.aae"] {
            assert!(has.contains(&format!("{AUG}/{n}")), "{n}: {has:?}");
        }
        assert_eq!(has.len(), 6, "{has:?}");
        // The same name and edit once more, in a later import.
        t.put("c/IMG_1.jpg", "a third");
        t.put("c/IMG_1.aae", "the same edit");
        t.scan();
        t.run(ROOM).unwrap();
        let has = t.has();
        assert!(has.contains(&format!("{AUG}/IMG_1 (3).aae")), "{has:?}");
        // One more edit file for a photo that is there.
        t.put("a/IMG_2.xmp", "the same edit");
        t.scan();
        t.run(ROOM).unwrap();
        assert!(t.has().contains(&format!("{AUG}/IMG_2.xmp")));
        fs::remove_file(t.p.notes.join("done")).unwrap();
        t.scan();
        assert_eq!(t.run(ROOM).unwrap().same, 9);
        assert_eq!(t.has().len(), 9, "{:?}", t.has());
        // A photo the archive has under a number, on another card: its new
        // edit files go beside it, or under the next number.
        t.put("d/IMG_1.jpg", "another");
        t.put("d/IMG_1.xmp", "a new edit");
        t.put("d/IMG_1.aae", "edited again");
        t.scan();
        t.run(ROOM).unwrap();
        let has = t.has();
        // The card's folders come in any order: `b` may have had the name first.
        let it = has
            .iter()
            .find(|p| p.ends_with(".jpg") && fs::read(t.p.archive.join(p)).unwrap() == b"another");
        let xmp = it.unwrap().replace(".jpg", ".xmp");
        assert!(has.contains(&xmp), "{xmp}: {has:?}");
        assert_eq!(has.len(), 11, "{has:?}");
        fs::remove_file(t.p.notes.join("done")).unwrap();
        t.scan();
        assert_eq!(t.run(ROOM).unwrap().same, 12);
        assert_eq!(t.has(), has);
    }

    /// Stopped while the files of a power cut are looked for: the note that
    /// says where they are stays for the next time.
    #[test]
    fn stopping_early_keeps_the_note_about_files_on_no_list() {
        let t = Disk::new("stop-note");
        t.put("IMG_1.jpg", "one");
        t.scan();
        t.run(ROOM).unwrap();
        fs::write(&t.p.catalog, "").unwrap();
        let open = t.p.notes.join("into");
        fs::write(&open, format!("{}\n", word(Path::new(AUG)))).unwrap();
        t.put("IMG_2.jpg", "two");
        t.scan();
        let cancel = AtomicBool::new(false);
        let res = run(
            &t.p,
            &Source::Inbox,
            &mut Canon,
            &|| Ok(ROOM),
            &|_| Day::new(2024, 1, 5).unwrap(),
            &cancel,
            &mut |_| cancel.store(true, Ordering::Relaxed),
        );
        assert_eq!(res.unwrap_err().0, Stop::Asked);
        assert!(open.exists(), "the note is gone");
        t.run(ROOM).unwrap();
        let list = fs::read_to_string(&t.p.catalog).unwrap();
        assert!(list.contains("IMG_1.jpg"), "{list}");
        assert!(!open.exists());
    }

    /// A file that did not read stays on the note through a whole import.
    #[test]
    fn an_unfinished_note_is_kept_by_the_next_import() {
        let t = Disk::new("left-note");
        fs::create_dir_all(&t.p.notes).unwrap();
        let (open, cancel) = (t.p.notes.join("into"), AtomicBool::new(false));
        let notes = Notes {
            dir: t.p.notes.clone(),
        };
        let mut w = Work {
            p: &t.p,
            cancel: &cancel,
            catalog: Catalog::open(&t.p.catalog).unwrap(),
            done: List::open(&notes.done()).unwrap(),
            at: At::default(),
            free: &|| Ok(ROOM),
            group: GROUP,
            unlisted: false,
            sent: HashMap::new(),
            left: "old\n".into(),
        };
        let day = |_| Day::new(2024, 1, 5).unwrap();
        w.batch(&open, &[], &Source::Inbox, &mut Canon, &day, &mut |_| {})
            .unwrap();
        w.keep(&notes).unwrap();
        assert_eq!(fs::read_to_string(&open).unwrap(), "old\n");
        w.left.clear();
        w.keep(&notes).unwrap();
        assert!(!open.exists());
    }

    /// Stopped by the person, and the disk fails at the same time: the disk
    /// is what they hear about.
    #[test]
    fn a_disk_error_is_said_before_the_stop() {
        let mut t = Disk::new("stop-error");
        let long = format!("{}.jpg", "x".repeat(LONG_NAME));
        t.put(&format!("a/{long}"), "one");
        t.put("b/IMG_2.jpg", "two");
        t.scan();
        // In a fixed order: the long name is there when the second is read.
        let mut lines: Vec<String> = fs::read_to_string(t.p.notes.join("list"))
            .unwrap()
            .lines()
            .map(|l| format!("{l}\n"))
            .collect();
        lines.sort_by_key(|l| !l.contains("xxx"));
        fs::write(t.p.notes.join("list"), lines.concat()).unwrap();
        static AT: Mutex<Option<PathBuf>> = Mutex::new(None);
        *AT.lock().unwrap() = Some(t.p.archive.join(AUG).join(&long));
        t.p.settle = || match &*AT.lock().unwrap() {
            Some(p) if p.exists() => Err(std::io::Error::other("test")),
            _ => Ok(()),
        };
        let stopped = |t: &Disk, also: &dyn Fn()| {
            let (cancel, mut one) = (AtomicBool::new(false), 0);
            run(
                &t.p,
                &Source::Import {
                    from: "CARD".into(),
                    by_cable_camera: false,
                },
                &mut Canon,
                &|| Ok(ROOM),
                &|_| Day::new(2024, 1, 5).unwrap(),
                &cancel,
                &mut |at| {
                    one += u32::from(at.bytes == 3);
                    if one == 2 {
                        also();
                        cancel.store(true, Ordering::Relaxed);
                    }
                },
            )
            .unwrap_err()
            .0
        };
        let stop = stopped(&t, &|| {});
        assert!(matches!(stop, Stop::Archive(_)), "{stop:?}");
        // The same when only the end of the notes fails.
        *AT.lock().unwrap() = None;
        let open = t.p.notes.join("into");
        let stop = stopped(&t, &|| {
            let _ = fs::remove_file(&open);
            fs::create_dir(&open).unwrap();
        });
        assert!(matches!(stop, Stop::Archive(_)), "{stop:?}");
    }

    /// The names are there, and then the disk fails before they are listed.
    #[test]
    fn an_error_after_the_names_leaves_no_file_off_the_list() {
        let mut t = Disk::new("unlisted");
        let long = format!("{}.jpg", "x".repeat(LONG_NAME));
        for n in ["IMG_1.jpg", "IMG_2.jpg", &long] {
            t.put(n, n);
        }
        t.scan();
        // Fails once there is a long name: after the group was named.
        static AT: Mutex<Option<PathBuf>> = Mutex::new(None);
        *AT.lock().unwrap() = Some(t.p.archive.join(AUG).join(&long));
        t.p.settle = || match &*AT.lock().unwrap() {
            Some(p) if p.exists() => Err(std::io::Error::other("test")),
            _ => Ok(()),
        };
        assert!(matches!(t.run(ROOM), Err((Stop::Archive(_), _))));
        assert_eq!(t.has().len(), 3);
        assert_eq!(fs::read_to_string(&t.p.catalog).unwrap_or_default(), "");
        *AT.lock().unwrap() = None;
        let at = t.run(ROOM).unwrap();
        assert_eq!((at.same, at.photos), (3, 0));
        assert_eq!(t.has().len(), 3);
        let list = fs::read_to_string(&t.p.catalog).unwrap();
        assert_eq!(list.lines().filter(|l| !l.is_empty()).count(), 3, "{list}");
    }

    /// A pair keeps one number when the disk is waited for between its files,
    /// and the same photo in two groups is kept once.
    #[test]
    fn groups_end_anywhere() {
        let t = Disk::new("groups");
        t.put("a/IMG_1.jpg", "one");
        t.put("b/IMG_1.CR2", "raw of two");
        t.put("b/IMG_1.jpg", "two");
        t.put("c/IMG_9.jpg", "one");
        t.scan();
        let mut last = At::default();
        let at = run_by(
            1,
            &t.p,
            &Source::Import {
                from: "CARD".into(),
                by_cable_camera: false,
            },
            &mut Canon,
            &|| Ok(ROOM),
            &|_| Day::new(2024, 1, 5).unwrap(),
            &AtomicBool::new(false),
            &mut |at| {
                assert!(at.bytes >= last.bytes && at.files >= last.files);
                last = at;
            },
        )
        .unwrap();
        assert_eq!((at.photos, at.same, last), (3, 1, at));
        // The card's folders come in the order of its file system: the pair or
        // the single photo is first. The pair has one number either way.
        let raw = fs::read_to_string(t.p.archive.join(AUG).join("IMG_1.CR2")).is_ok();
        let (pair, single) = if raw {
            ("IMG_1", "IMG_1 (2)")
        } else {
            ("IMG_1 (2)", "IMG_1")
        };
        let body = |n: String| fs::read_to_string(t.p.archive.join(AUG).join(n)).unwrap();
        assert_eq!(body(format!("{pair}.CR2")), "raw of two");
        assert_eq!(body(format!("{pair}.jpg")), "two");
        assert_eq!(body(format!("{single}.jpg")), "one");
        assert_eq!(t.has().len(), 3);
    }

    /// `cargo test -p alp-live --release import_speed -- --ignored --nocapture`,
    /// with TMPDIR on the disk to measure.
    #[test]
    #[ignore = "a measurement"]
    fn import_speed() {
        let t = Disk::new("speed");
        for n in 0..300u32 {
            let body: String = std::iter::repeat_n(format!("{n:07} "), 3 << 17).collect();
            t.put(&format!("IMG_{n}.jpg"), &body);
        }
        t.scan();
        std::process::Command::new("sync").status().unwrap();
        let now = std::time::Instant::now();
        assert_eq!(t.run(ROOM + (2 << 30)).unwrap().photos, 300);
        let s = now.elapsed().as_secs_f64();
        println!("300 photos of 3 MB in {s:.1} s, {:.0} MB/s", 943.7 / s);
    }

    #[test]
    fn words_hold_any_name_and_never_leave_the_folder() {
        for n in ["a b%.jpg", "Βνζξ/x.jpg", "line\nbreak.jpg"] {
            assert_eq!(unword(&word(Path::new(n))), Some(PathBuf::from(n)));
        }
        assert_eq!(unword("../x.jpg"), None);
        assert_eq!(unword("/etc/x.jpg"), None);
        assert_eq!(unword("x%2"), None);
        let i = Item {
            path: "a b.jpg".into(),
            size: 3,
            date: -5,
        };
        assert_eq!(Item::parse(&i.line()), Some(i));
        assert_eq!(Item::parse("3 5"), None);
        assert_eq!(numbered("IMG_1.CR2.xmp", 2), "IMG_1 (2).CR2.xmp");
        assert_eq!(numbered("IMG_1.CR2", 1), "IMG_1.CR2");
    }

    #[test]
    fn single_files_of_a_card() {
        let t = Disk::new("picker");
        for (at, body) in [
            ("DCIM/100CANON/IMG_1.CR2", "a"),
            ("DCIM/100CANON/IMG_1.CR2.xmp", "b"),
            ("DCIM/100CANON/IMG_2.JPG", "cc"),
            ("DCIM/100CANON/IMG_2.aae", "d"),
            ("DCIM/101CANON/IMG_1.jpg", "e"),
            ("DCIM/101CANON/MOV_1.mp4", "ffff"),
            ("notes.txt", "x"),
        ] {
            t.put(at, body);
        }
        t.scan();
        let f = Folders::read(&t.p).unwrap();
        let one = f
            .list
            .iter()
            .position(|x| x.at == Path::new("DCIM/100CANON"));
        let page = |w: &Wish, g: &[Wish], from| f.page(&t.p, w, g, from).unwrap();
        let names = |p: &Page| -> Vec<String> {
            let mut v: Vec<_> = p
                .rows
                .iter()
                .map(|r| r.path.file_name().unwrap().to_string_lossy().into_owned())
                .collect();
            v.sort();
            v
        };
        let all = page(&Wish::default(), &[], 0);
        // Files beside photos are not files to choose.
        assert_eq!((all.all, all.rows.len()), (4, 4));
        assert_eq!(all.formats, ["cr2", "jpg", "mp4"]);
        assert_eq!(page(&Wish::default(), &[], 3).rows.len(), 1);
        let jpg = Wish {
            format: Some("jpg".into()),
            ..Wish::default()
        };
        assert_eq!(names(&page(&jpg, &[], 0)), ["IMG_1.jpg", "IMG_2.JPG"]);
        let here = Wish {
            folder: one,
            ..Wish::default()
        };
        let p = page(&here, std::slice::from_ref(&jpg), 0);
        assert_eq!(names(&p), ["IMG_1.CR2", "IMG_2.JPG"]);
        assert_eq!(p.rows.iter().filter(|r| r.group == Some(0)).count(), 1);
        let words = Wish {
            words: vec!["101".into(), "mov".into()],
            ..Wish::default()
        };
        assert_eq!(names(&page(&words, &[], 0)), ["MOV_1.mp4"]);

        // The raw photo by itself, and every JPEG but the one of 101CANON.
        let id = |n: &str, d: &str| {
            all.rows
                .iter()
                .find(|r| r.path == Path::new("DCIM").join(d).join(n))
                .unwrap()
                .id
        };
        let picked = Picked {
            files: HashSet::from([id("IMG_1.CR2", "100CANON"), 12345]),
            groups: vec![jpg],
            except: HashMap::from([(id("IMG_1.jpg", "101CANON"), 1)]),
        };
        assert_eq!(f.sum(&t.p, &picked).unwrap(), (2, 3));
        let got = f.pick_files(&t.p, &picked).unwrap();
        assert_eq!((got.photos, got.videos, got.beside), (2, 0, 2));
        t.run(u64::MAX).unwrap();
        let has = t.has();
        assert_eq!(has.len(), 4, "{has:?}");
        assert!(!has.iter().any(|h| h.ends_with(".mp4")), "{has:?}");
        // Nothing chosen is nothing.
        t.scan();
        assert_eq!(f.sum(&t.p, &Picked::default()).unwrap(), (0, 0));
    }
}
