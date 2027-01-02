// SPDX-License-Identifier: AGPL-3.0-or-later
//! Copy files out of the archive to a disk of the person's (demo 0.28
//! `export`). The archive is only read. On the disk everything goes into
//! one folder of ours, by device, year, month and day; nothing that is there
//! is changed or deleted.
//!
//! Made for hundreds of gigabytes: files are taken from the lists one by
//! one, only names are held in memory, and an export that stopped (the disk
//! unplugged or full, a power cut) goes on where it was: what is safely on
//! the disk is on a list of ours and is not copied again. Every copy is read
//! back from the disk before it gets its name, and the list says under which
//! name each file is there: one that was deleted or changed since is copied
//! again (ADR 0079).

use std::collections::HashSet;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use bitcoin_hashes::{Hash, sha256};
use serde_json::{Value, json};

use crate::fail::Fail;
use crate::filelist::{File, Key};
use crate::import::{open_file, word};
use crate::layout::{clean_file, clean_name};
use crate::secret::{self, Hold};
use crate::{archive, immich, index, media};

/// The folder on the person's disk.
pub const FOLDER: &str = "ALP-Archive files";
/// Copies that are not safely on the disk yet are in here, numbered, below
/// [`FOLDER`]; a power cut leaves them here, never under a photo's name.
const PARTS: &str = ".ALP-OS is copying";
const PART_EXT: &str = "alp-part";
const BLOCK: usize = 1 << 20;
/// Room that stays free on the disk.
const KEEP_FREE: u64 = 32 << 20;
/// FAT32's largest file.
const FAT32_MAX: u64 = u32::MAX as u64;
/// So many of a file's numbered names in no use end the look for it: the
/// person may have deleted one between two others.
const HOLES: u32 = 4;
/// The disk is asked to keep what it has after so much, or so many files.
const KEEP_BYTES: u64 = 512 << 20;
const KEEP_FILES: usize = 500;

/// Why an export ended before its end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    Asked,
    /// The person's disk is gone or cannot be written.
    Disk(String),
    /// No room left on it; so much more is needed.
    Full {
        more: u64,
    },
    /// The archive was closed.
    Archive,
    /// The list of phone photos could not be read: nothing was copied.
    List(String),
    /// A list of files ended early: there are more than were copied.
    Cut(String),
    /// The list is read and nothing in it is wanted.
    Nothing,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct At {
    pub files: u64,
    pub all_files: u64,
    pub bytes: u64,
    pub all_bytes: u64,
    /// On the disk from an earlier export.
    pub same: u64,
    /// Could not be read from the archive.
    pub failed: u64,
    /// Too large for a FAT32 disk.
    pub large: u64,
}

/// One file to copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// Folder of the archive it is under, and its place there.
    pub root: PathBuf,
    pub at: PathBuf,
    pub name: String,
    /// Its folder on the disk, below [`FOLDER`].
    pub folder: PathBuf,
    /// Where an export before 0.3.5 put it: "Other phones" is no more, and a
    /// file without a date stood under a made-up one.
    pub before: Option<PathBuf>,
    pub size: u64,
}

impl Item {
    /// The files of one entry of the Files page: itself, and the moving
    /// half of a live photo. `live`: name and place of that half.
    /// `files`: the top folder of [`Key::Archive`]'s files.
    pub fn of(
        f: &File,
        files: &str,
        live: &dyn Fn(&str) -> Option<(String, PathBuf)>,
    ) -> Vec<Item> {
        let mut folder = PathBuf::from(clean_name(&f.device, "Unknown device"));
        if !f.from.is_empty() {
            folder.push(clean_name(&f.from, "Other"));
        }
        if let Some(d) = f.day {
            folder.extend(crate::filelist::dated(d));
        }
        let old = |device: &str, d| {
            let mut p = PathBuf::from(device);
            p.extend(crate::filelist::dated(d));
            p
        };
        let before = match (&f.key, f.day) {
            (Key::Gallery(_), Some(d)) if f.placed() => Some(old("Other phones", d)),
            (Key::Archive(_), None) => Some(old(
                &clean_name(&f.device, "Unknown device"),
                crate::layout::NO_DAY,
            )),
            _ => None,
        };
        let one = |root: &str, at: PathBuf, name: &str, size| Item {
            root: root.into(),
            at,
            name: clean_file(name, "file"),
            folder: folder.clone(),
            before: before.clone(),
            size,
        };
        let mut v = Vec::new();
        match (&f.key, &f.store) {
            (Key::Archive(at), _) => {
                v.push(one(files, at.clone(), &f.name, f.size));
            }
            (Key::Gallery(_), Some(at)) => {
                v.push(one(immich::ORIGINALS, at.clone(), &f.name, f.size));
            }
            // Its place is not known: counted as not read.
            (Key::Gallery(_), None) => {
                v.push(one(immich::ORIGINALS, "-".into(), &f.name, f.size));
            }
        }
        if let Some(id) = f.live.as_deref() {
            // Not found: counted as not read, never silently left out.
            let (name, at) = live(id).unwrap_or_else(|| (String::new(), "-".into()));
            // Beside its photo, under the photo's name.
            let ext = crate::filelist::extension(&name);
            let stem = f.name.rsplit_once('.').map_or(f.name.as_str(), |(s, _)| s);
            v.push(one(
                immich::ORIGINALS,
                at,
                &format!("{stem}.{}", if ext.is_empty() { "mov" } else { &ext }),
                0,
            ));
        }
        v
    }

    fn line(&self) -> String {
        word(&self.root.join(&self.at))
    }
}

/// A line of the list of what is on a disk: no name, so a file that leaves
/// the archive leaves none behind there. Lists from before 2026-12-22 have
/// the names (`<size> <place>`).
fn noted(line: &str) -> String {
    sha256::Hash::hash(line.as_bytes()).to_string()
}

/// Takes the names out of the lists of every disk that got an export.
pub(crate) fn forget_names() -> std::io::Result<()> {
    for f in fs::read_dir(index::path("alp/export"))
        .into_iter()
        .flatten()
        .flatten()
    {
        crate::import::rewrite(&f.path(), &|l| l.contains(' ').then(|| Some(noted(l))))?;
    }
    Ok(())
}

/// The disk's side of an export.
pub struct Target<'a> {
    pub root: &'a Path,
    pub fat32: bool,
    /// Free room now.
    pub free: &'a dyn Fn() -> Result<u64, String>,
    /// Everything written is really on the disk.
    pub keep: &'a dyn Fn() -> Result<(), String>,
    /// Our list of what is safely on it.
    pub done: &'a Path,
}

enum Copied {
    New,
    Same,
    Failed,
    Large,
}

/// A whole copy that waits for the disk to have it.
struct Fresh {
    part: PathBuf,
    folder: PathBuf,
    name: String,
    line: String,
    /// What was read from the archive.
    sha: String,
}

/// The line of the file `line` (its size and place) that is on the disk under
/// its `n`th name.
fn there_as(line: &str, n: u32) -> String {
    noted(&format!("{line} > {n}"))
}

/// Do both have the same date? FAT keeps every second one only.
fn same_date(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    a.mtime().abs_diff(b.mtime()) <= 2
}

/// What the disk itself has, not what the memory still knows of it. Best
/// effort: without it the copy is still compared.
fn from_the_disk(at: &Path) {
    let _ = Command::new("dd")
        .arg(format!("if={}", at.display()))
        .args(["iflag=nocache", "count=0", "status=none"])
        .stderr(std::process::Stdio::null())
        .status();
}

fn sha_of(at: &Path) -> std::io::Result<String> {
    let mut f = fs::File::open(at)?;
    let mut e = crate::fasthash::Sha256::default();
    let mut buf = vec![0u8; BLOCK];
    loop {
        match f.read(&mut buf)? {
            0 => return Ok(e.finish()),
            n => e.input(&buf[..n]),
        }
    }
}

struct Work<'a> {
    t: &'a Target<'a>,
    cancel: &'a AtomicBool,
    known: HashSet<String>,
    /// Copied since the last [`Work::keep`], still in [`PARTS`].
    fresh: Vec<Fresh>,
    fresh_bytes: u64,
    /// There already but not in our list: noted with the next ones.
    found: Vec<String>,
    /// Where those will be, in lower case (the person's disk may see
    /// `IMG.JPG` and `img.jpg` as one).
    fresh_at: HashSet<String>,
    /// The next number in [`PARTS`].
    next: u64,
    at: At,
}

/// Gives every item to what it is called with, until that says `false`.
type Each<'a> = &'a mut dyn FnMut(&mut dyn FnMut(Item) -> bool) -> std::io::Result<()>;

/// Copy every file `each` gives. `all`: how many and how much that is.
pub fn run(
    t: &Target,
    all: (u64, u64),
    each: Each,
    cancel: &AtomicBool,
    say: &mut dyn FnMut(At),
) -> Result<At, (Stop, At)> {
    let known = fs::File::open(t.done)
        .map(|f| {
            BufReader::new(f)
                .lines()
                .map_while(Result::ok)
                .map(|l| if l.contains(' ') { noted(&l) } else { l })
                .collect()
        })
        .unwrap_or_default();
    let mut w = Work {
        t,
        cancel,
        known,
        fresh: Vec::new(),
        fresh_bytes: 0,
        found: Vec::new(),
        fresh_at: HashSet::new(),
        next: 0,
        at: At {
            all_files: all.0,
            all_bytes: all.1,
            ..At::default()
        },
    };
    say(w.at);
    if let Err(e) = no_links(t.root, &Path::new(FOLDER).join(PARTS)) {
        return Err((disk(e), w.at));
    }
    clear_parts(&t.root.join(FOLDER).join(PARTS));
    let mut stop = None;
    let read = each(&mut |i: Item| match w.one(&i, say) {
        Ok(c) => {
            w.at.files += 1;
            match c {
                Copied::New => {}
                Copied::Same => w.at.same += 1,
                Copied::Failed => w.at.failed += 1,
                Copied::Large => w.at.large += 1,
            }
            say(w.at);
            true
        }
        Err(s) => {
            stop = Some(s);
            false
        }
    });
    if let (None, Err(e)) = (&stop, read) {
        stop = Some(Stop::Cut(e.to_string()));
    }
    let kept = w.keep();
    clear_parts(&t.root.join(FOLDER).join(PARTS));
    // That the last copies did not get safely onto the disk is told first:
    // "Stopped. The files copied so far are on the disk" would be untrue.
    match (kept, stop) {
        (Err(s), _) | (Ok(()), Some(s)) => Err((s, w.at)),
        (Ok(()), None) => Ok(w.at),
    }
}

/// No folder on the way to `rel` below `root` may be a link: on a disk that
/// knows links it would lead the copies, and what is cleaned up, somewhere
/// else (K028-03). Folders that are not there yet are fine.
fn no_links(root: &Path, rel: &Path) -> std::io::Result<()> {
    let mut at = root.to_path_buf();
    for c in rel.components() {
        at.push(c);
        match fs::symlink_metadata(&at) {
            Ok(m) if m.is_dir() => {}
            Ok(_) => {
                return Err(std::io::Error::other(
                    "a folder of the export is a link or a file",
                ));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Removes our unfinished copies, and their folder when nothing else is in
/// it. Only files named as we name them.
fn clear_parts(dir: &Path) {
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name();
        let ours = name
            .to_str()
            .and_then(|n| n.strip_suffix(PART_EXT)?.strip_suffix('.'))
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        if ours && e.file_type().is_ok_and(|t| t.is_file()) {
            let _ = fs::remove_file(e.path());
        }
    }
    let _ = fs::remove_dir(dir);
}

/// The first of a file's names in `folder` that is free.
fn free_name(folder: &Path, name: &str) -> Result<(u32, PathBuf), Stop> {
    for n in 1..10_000 {
        let at = folder.join(numbered(name, n));
        match fs::symlink_metadata(&at) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((n, at)),
            Err(e) => return Err(disk(e)),
            Ok(_) => {}
        }
    }
    Err(Stop::Disk("no free name".into()))
}

fn disk(e: std::io::Error) -> Stop {
    match e.kind() {
        std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded => {
            Stop::Full { more: 0 }
        }
        _ => Stop::Disk(e.to_string()),
    }
}

impl Work<'_> {
    /// Make what was copied safe, read it back, then give it its name, then
    /// note it:
    /// never the other way round. A file under a photo's name is whole, also
    /// after a power cut.
    fn keep(&mut self) -> Result<(), Stop> {
        if self.fresh.is_empty() && self.found.is_empty() {
            return Ok(());
        }
        (self.t.keep)().map_err(Stop::Disk)?;
        let mut text = String::new();
        for line in self.found.drain(..) {
            text.push_str(&line);
            text.push('\n');
        }
        for f in std::mem::take(&mut self.fresh) {
            from_the_disk(&f.part);
            if !sha_of(&f.part).is_ok_and(|s| s == f.sha) {
                // Not what was written (or the disk is gone, which the
                // removal tells): counted, not noted, so copied next time.
                eprintln!("alpd: export: a copy did not read back as it was written");
                fs::remove_file(&f.part).map_err(disk)?;
                self.at.failed += 1;
                continue;
            }
            let (n, to) = free_name(&f.folder, &f.name)?;
            crate::publish::no_replace(&f.part, &to).map_err(disk)?;
            text.push_str(&there_as(&f.line, n));
            text.push('\n');
        }
        self.fresh_at.clear();
        self.fresh_bytes = 0;
        (self.t.keep)().map_err(Stop::Disk)?;
        let note = || {
            if let Some(d) = self.t.done.parent() {
                fs::create_dir_all(d)?;
            }
            let mut f = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(self.t.done)?;
            f.write_all(b"\n")?;
            f.write_all(text.as_bytes())?;
            f.sync_all()
        };
        if let Err(e) = note() {
            // Only a later export would copy these again.
            eprintln!("alpd: export: the list was not kept: {e}");
        }
        Ok(())
    }

    fn one(&mut self, i: &Item, say: &mut dyn FnMut(At)) -> Result<Copied, Stop> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(Stop::Asked);
        }
        let folder = self.t.root.join(FOLDER).join(&i.folder);
        no_links(self.t.root, &Path::new(FOLDER).join(&i.folder)).map_err(disk)?;
        let Ok(mut src) = open_file(&i.root, &i.at) else {
            if fs::read_dir(&i.root).is_err() {
                return Err(Stop::Archive);
            }
            self.at.bytes += i.size;
            return Ok(Copied::Failed);
        };
        let m = src.metadata().map_err(|_| Stop::Archive)?;
        let size = m.len();
        // What the list did not know yet (the half of a live photo).
        self.at.all_bytes = (self.at.all_bytes + size).saturating_sub(i.size);
        let before = self.at.bytes;
        let there = |n: u32| folder.join(numbered(&i.name, n));
        let line = format!("{size} {}", i.line());
        // Noted under this very name, with the size and date the copy got.
        // Else (also by a list from before 2026-12-24, that has no names)
        // what is there is compared below.
        let mut missing = 0;
        for n in 1..10_000 {
            match fs::metadata(there(n)) {
                Ok(t)
                    if t.is_file()
                        && t.len() == size
                        && same_date(&t, &m)
                        && self.known.contains(&there_as(&line, n)) =>
                {
                    self.at.bytes = before + size;
                    return Ok(Copied::Same);
                }
                Ok(_) => {}
                Err(_) => missing += 1,
            }
            if missing == HOLES {
                break;
            }
        }
        // In the folder of an export from before 0.3.5: left there.
        if let Some(b) = &i.before {
            let b = self.t.root.join(FOLDER).join(b);
            let mut missing = 0;
            for n in 1..10_000 {
                let at = b.join(numbered(&i.name, n));
                match fs::metadata(&at) {
                    Ok(t) if t.is_file() && t.len() == size && self.equal(&mut src, &at)? => {
                        self.at.bytes = before + size;
                        return Ok(Copied::Same);
                    }
                    Ok(_) => {}
                    Err(_) => missing += 1,
                }
                if missing == HOLES {
                    break;
                }
            }
        }
        if self.t.fat32 && size > FAT32_MAX {
            self.at.bytes = before + size;
            return Ok(Copied::Large);
        }
        // One of this name waits for its own: it goes first, so that the
        // look below sees it.
        let key = i.folder.join(&i.name).to_string_lossy().to_lowercase();
        if self.fresh_at.contains(&key) {
            self.keep()?;
        }
        fs::create_dir_all(&folder).map_err(disk)?;
        // The very same file under one of the names is a file that an
        // earlier export copied but could not note any more.
        let mut missing = 0;
        for n in 1..10_000 {
            let at = there(n);
            match fs::metadata(&at) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    missing += 1;
                    if missing == HOLES {
                        break;
                    }
                }
                Err(e) => return Err(disk(e)),
                Ok(t) if t.is_file() && t.len() == size => {
                    if self.equal(&mut src, &at)? {
                        self.found.push(there_as(&line, n));
                        self.at.bytes = before + size;
                        if self.found.len() >= KEEP_FILES {
                            self.keep()?;
                        }
                        return Ok(Copied::Same);
                    }
                }
                Ok(_) => {}
            }
        }
        // Only now: what is there already needs no room.
        let free = (self.t.free)().map_err(Stop::Disk)?;
        if free < size + KEEP_FREE {
            let rest = self.at.all_bytes.saturating_sub(before) + KEEP_FREE;
            return Err(Stop::Full {
                more: rest.saturating_sub(free),
            });
        }
        let (part, mut out) = self.part()?;
        let mut buf = vec![0u8; BLOCK];
        let mut sha = crate::fasthash::Sha256::default();
        let mut all = 0u64;
        let mut read_ok = true;
        let res = loop {
            if self.cancel.load(Ordering::Relaxed) {
                break Err(Stop::Asked);
            }
            crate::breather::gate();
            let n = match src.read(&mut buf) {
                Ok(0) => break Ok(()),
                Ok(n) => n,
                Err(_) => {
                    read_ok = false;
                    break Ok(());
                }
            };
            if let Err(e) = out.write_all(&buf[..n]) {
                break Err(disk(e));
            }
            sha.input(&buf[..n]);
            all += n as u64;
            self.at.bytes = before + all;
            say(self.at);
        };
        if res.is_err() || !read_ok || all != size {
            drop(out);
            let _ = fs::remove_file(&part);
            self.at.bytes = before + if res.is_err() { 0 } else { size };
            return res.map(|()| Copied::Failed);
        }
        if let Ok(t) = m.modified() {
            let _ = out.set_times(fs::FileTimes::new().set_modified(t));
        }
        drop(out);
        self.at.bytes = before + size;
        self.fresh.push(Fresh {
            part,
            folder,
            name: i.name.clone(),
            line,
            sha: sha.finish(),
        });
        self.fresh_at.insert(key);
        self.fresh_bytes += size;
        if self.fresh.len() >= KEEP_FILES || self.fresh_bytes >= KEEP_BYTES {
            self.keep()?;
        }
        Ok(Copied::New)
    }

    /// A new file for a copy; never one that is there already.
    fn part(&mut self) -> Result<(PathBuf, fs::File), Stop> {
        let dir = self.t.root.join(FOLDER).join(PARTS);
        fs::create_dir_all(&dir).map_err(disk)?;
        loop {
            self.next += 1;
            let at = dir.join(format!("{}.{PART_EXT}", self.next));
            match fs::File::create_new(&at) {
                Ok(f) => return Ok((at, f)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(disk(e)),
            }
        }
    }

    /// Is the file at `there` the same as `src`? Leaves `src` at its start.
    fn equal(&self, src: &mut fs::File, there: &Path) -> Result<bool, Stop> {
        use std::io::Seek;
        let mut other = fs::File::open(there).map_err(disk)?;
        let (mut a, mut b) = (vec![0u8; BLOCK], vec![0u8; BLOCK]);
        // Whole only: a photo that ends early while it is read is no proof.
        let mut left = other.metadata().map_err(disk)?.len();
        let same = loop {
            if self.cancel.load(Ordering::Relaxed) {
                return Err(Stop::Asked);
            }
            let Ok(n) = src.read(&mut a) else { break false };
            if n == 0 {
                break left == 0;
            }
            left = left.saturating_sub(n as u64);
            if other.read_exact(&mut b[..n]).is_err() || a[..n] != b[..n] {
                break false;
            }
        };
        src.rewind().map_err(|_| Stop::Archive)?;
        Ok(same)
    }
}

/// `IMG_1.jpg`, `IMG_1 (2).jpg`, …
fn numbered(name: &str, n: u32) -> String {
    let at = name.rfind('.').filter(|at| *at > 0).unwrap_or(name.len());
    crate::layout::with_number(name, n, at)
}

// ------------------------------------------------------------------ alpd

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Running,
    Done,
    Stopped,
}

#[derive(Debug)]
struct Job {
    phase: Phase,
    /// Another one for each export.
    number: u64,
    media: String,
    label: String,
    /// Out of the Secret folder.
    secret: bool,
    at: At,
    /// The file that is copied now: its name, and its key for its picture.
    now: Option<(String, Value)>,
    why: Option<(&'static str, String)>,
    started: Instant,
}

static JOB: Mutex<Option<Job>> = Mutex::new(None);
static CANCEL: AtomicBool = AtomicBool::new(false);
static EXPORTS: AtomicU64 = AtomicU64::new(0);

fn job() -> std::sync::MutexGuard<'static, Option<Job>> {
    JOB.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn update(f: impl FnOnce(&mut Job)) {
    if let Some(j) = job().as_mut() {
        f(j);
    }
}

pub fn working() -> bool {
    job().as_ref().is_some_and(|j| j.phase == Phase::Running)
}

pub fn ask_stop() {
    CANCEL.store(true, Ordering::Relaxed);
}

/// An export out of the Secret folder ends, because the folder is closing.
pub fn stop_secret() {
    if job().as_ref().is_some_and(|j| j.secret) {
        ask_stop();
    }
}

/// See [`crate::importjob::forget_secret`].
pub fn forget_secret() {
    let mut j = job();
    if j.as_ref()
        .is_some_and(|j| j.secret && j.phase != Phase::Running)
    {
        *j = None;
    }
}

/// Ask it to stop and wait for it. `true`: nothing is copied any more.
pub fn stop(wait: Duration) -> bool {
    let t = Instant::now();
    while working() {
        ask_stop();
        if t.elapsed() >= wait {
            return false;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    true
}

fn why(s: &Stop) -> (&'static str, String) {
    match s {
        Stop::Asked => (
            "export.stopped",
            "Stopped. The files copied so far are on the disk.".into(),
        ),
        Stop::Disk(e) => {
            eprintln!("alpd: export: {e}");
            (
                "export.gone",
                "The disk was unplugged or cannot be written. Plug it in again and export once more; nothing is copied twice.".into(),
            )
        }
        Stop::Full { more } => (
            "export.full",
            format!(
                "The disk needs {} GB more free room for the rest.",
                more.div_ceil(1_000_000_000).max(1)
            ),
        ),
        Stop::Archive => (
            "export.archive",
            "Your archive was closed. Open it and export once more; nothing is copied twice."
                .into(),
        ),
        Stop::List(e) => {
            eprintln!("alpd: export: the list was not read: {e}");
            (
                "export.list",
                "The list of your phone photos could not be read, so nothing was copied. Wait until the gallery is running and export again. The Imported, Documents and Other folders can be exported without it.".into(),
            )
        }
        Stop::Cut(e) => {
            eprintln!("alpd: export: the list was not read to its end: {e}");
            (
                "export.cut",
                "The list of your files could not be read to its end, so some files may be missing on the disk. Export once more; nothing is copied twice.".into(),
            )
        }
        Stop::Nothing => ("export.nothing", "No files were found to export.".into()),
    }
}

/// Gives every file wanted to what it is called with, which says `false`
/// when no more are needed.
pub type Files = Box<dyn FnMut(&mut dyn FnMut(File) -> bool) -> std::io::Result<()> + Send>;

/// How many files and how much that is, for who only knows it after a wait
/// (the list of phone photos). `true` to the call: the person said stop.
pub type Later = Box<dyn FnOnce(&dyn Fn() -> bool) -> Result<(u64, u64), String> + Send>;

/// How much [`start`] copies.
pub enum All {
    Known(u64, u64),
    Later(Later),
}

/// The wait of [`All::Later`] and the check after it.
fn counted(all: All, cancel: &AtomicBool) -> Result<(u64, u64), Stop> {
    let all = match all {
        All::Known(files, bytes) => (files, bytes),
        All::Later(wait) => wait(&|| cancel.load(Ordering::Relaxed)).map_err(|e| {
            if cancel.load(Ordering::Relaxed) {
                Stop::Asked
            } else {
                Stop::List(e)
            }
        })?,
    };
    if all.0 == 0 {
        return Err(Stop::Nothing);
    }
    Ok(all)
}

/// Copy `files` (so many, so much) to the disk `media`. `secret`: they are in
/// the Secret folder, with the caller's way into it.
pub fn start(media: &str, all: All, mut files: Files, secret: Option<Hold>) -> Result<(), Fail> {
    if !index::is_open() || !archive::is_open() {
        return Err(Fail::new(
            "archive.not_open",
            "Your archive is not ready. Check that all its disks are plugged in.",
        ));
    }
    if matches!(all, All::Known(0, _)) {
        return Err(Fail::new(
            "export.nothing",
            "No files were found to export.",
        ));
    }
    if crate::importjob::uses(media) {
        return Err(Fail::new(
            "media.busy",
            "Photos are being imported from this disk. Stop the import first.",
        ));
    }
    let (label, same) = media::known_as(media)?;
    {
        let mut j = job();
        if j.as_ref().is_some_and(|j| j.phase == Phase::Running) {
            return Err(Fail::new("export.busy", "An export is running already."));
        }
        *j = Some(Job {
            phase: Phase::Running,
            number: EXPORTS.fetch_add(1, Ordering::Relaxed) + 1,
            media: media.into(),
            label,
            secret: secret.is_some(),
            at: match all {
                All::Known(all_files, all_bytes) => At {
                    all_files,
                    all_bytes,
                    ..At::default()
                },
                All::Later(_) => At::default(),
            },
            now: None,
            why: None,
            started: Instant::now(),
        });
        CANCEL.store(false, Ordering::Relaxed);
    }
    let w = match media::mount_rw(media) {
        Ok(w) => w,
        Err(f) => {
            *job() = None;
            return Err(f);
        }
    };
    let work = move || {
        let _fell = crate::job::if_it_falls(|| {
            update(|j| {
                j.phase = Phase::Stopped;
                j.why = Some((
                    "export.failed",
                    "Copying stopped because of an error. The files copied so far are on the disk; export once more, nothing is copied twice.".into(),
                ));
            });
        });
        let root = w.root.clone();
        let at_text = root.to_string_lossy().into_owned();
        // The list names the files: the Secret folder's stays in it.
        let look = secret.is_some() && secret::look_only();
        let (done, top) = if look {
            // Nothing can be written in it: for this one time in memory,
            // for root alone.
            (secret::notes_in_memory(), secret::files())
        } else if secret.is_some() {
            (secret::notes().join("export"), secret::files())
        } else {
            (index::path("alp/export"), archive::FILES_MNT.into())
        };
        let (done, top) = (done.join(same), top.to_string_lossy().into_owned());
        let t = Target {
            root: &root,
            fat32: w.fat32,
            free: &|| {
                index::usage(&at_text)
                    .map(|(_, free)| free)
                    .ok_or_else(|| "its free room could not be read".into())
            },
            keep: &|| keep(&at_text),
            done: &done,
        };
        let res = match counted(all, &CANCEL) {
            Err(s) => Err((s, At::default())),
            Ok(all) => run(
                &t,
                all,
                &mut |copy| {
                    files(&mut |f| {
                        // No name of the Secret folder is told outside it.
                        if secret.is_none() {
                            let now = (f.name.clone(), f.key.json());
                            update(|j| j.now = Some(now));
                        }
                        Item::of(&f, &top, &immich::asset_file)
                            .into_iter()
                            .all(&mut *copy)
                    })
                },
                &CANCEL,
                &mut |at| update(|j| j.at = at),
            ),
        };
        if look && let Some(d) = done.parent() {
            let _ = std::fs::remove_dir_all(d);
        }
        let ended = w.finish();
        let (at, stopped) = match res {
            Ok(at) => (at, ended.err().map(Stop::Disk)),
            // A disk that did not end well is told before the person's own
            // stop, which says that the copies are on it.
            Err((Stop::Asked, at)) => (at, Some(ended.err().map_or(Stop::Asked, Stop::Disk))),
            Err((s, at)) => (at, Some(s)),
        };
        eprintln!(
            "alpd: {}export: {} of {} files, {} there already, {} not read, {} too large, {}",
            secret::log_word(secret.as_ref()),
            at.files,
            at.all_files,
            at.same,
            at.failed,
            at.large,
            if stopped.is_none() { "done" } else { "stopped" }
        );
        update(|j| {
            j.at = at;
            j.now = None;
            j.phase = if stopped.is_none() {
                Phase::Done
            } else {
                Phase::Stopped
            };
            j.why = stopped.as_ref().map(why);
        });
        drop(secret);
    };
    if let Err(e) = std::thread::Builder::new().spawn(work) {
        // The disk was let go with the work.
        eprintln!("alpd: export: it could not be started: {e}");
        *job() = None;
        return Err(Fail::new(
            "export.failed",
            "Copying stopped because of an error. The files copied so far are on the disk; export once more, nothing is copied twice.",
        ));
    }
    Ok(())
}

/// Everything written to the disk at `at` is really on it.
fn keep(at: &str) -> Result<(), String> {
    let o = Command::new("sync")
        .args(["--file-system", at])
        .output()
        .map_err(|e| e.to_string())?;
    if o.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&o.stderr).trim().to_string())
    }
}

/// `state.export`: only for a signed-in console (it names the disk).
pub fn json() -> Value {
    let g = job();
    let Some(j) = g.as_ref() else {
        return json!({"phase": "none"});
    };
    let copied = j.at.bytes;
    let left = (j.phase == Phase::Running && copied > 0)
        .then(|| copied / j.started.elapsed().as_secs().max(1))
        .filter(|s| *s > 0)
        .map(|s| j.at.all_bytes.saturating_sub(copied) / s);
    json!({
        "phase": match j.phase {
            Phase::Running => "running",
            Phase::Done => "done",
            Phase::Stopped => "stopped",
        },
        "number": j.number,
        "secret": j.secret,
        "media": j.media, "label": j.label, "folder": FOLDER,
        "files": j.at.files, "all_files": j.at.all_files,
        "bytes": copied, "all_bytes": j.at.all_bytes,
        "same": j.at.same, "failed": j.at.failed, "large": j.at.large,
        "seconds_left": left,
        "now": j.now.as_ref().map(|(name, key)| json!({"name": name, "key": key})),
        "error": j.why.as_ref().map(|(k, m)| json!({"key": k, "message": m})),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Day;

    struct Two {
        d: PathBuf,
    }

    impl Two {
        fn new(name: &str) -> Self {
            let d = std::env::temp_dir().join(format!("alp-export-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&d);
            for x in ["archive", "disk"] {
                fs::create_dir_all(d.join(x)).unwrap();
            }
            Self { d }
        }

        fn item(&self, at: &str, body: Option<&str>) -> Item {
            if let Some(b) = body {
                let p = self.d.join("archive").join(at);
                fs::create_dir_all(p.parent().unwrap()).unwrap();
                fs::write(p, b).unwrap();
            }
            Item {
                root: self.d.join("archive"),
                at: at.into(),
                name: Path::new(at)
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
                folder: "Pixel/2026/12".into(),
                before: None,
                size: body.map_or(3, |b| b.len() as u64),
            }
        }

        fn run(
            &self,
            items: &[Item],
            free: u64,
            keep: &dyn Fn() -> Result<(), String>,
        ) -> Result<At, (Stop, At)> {
            let disk = self.d.join("disk");
            let done = self.d.join("notes/done");
            let t = Target {
                root: &disk,
                fat32: false,
                free: &|| Ok(free),
                keep,
                done: &done,
            };
            let bytes = items.iter().map(|i| i.size).sum();
            run(
                &t,
                (items.len() as u64, bytes),
                &mut |copy| {
                    let _ = items.iter().cloned().all(copy);
                    Ok(())
                },
                &AtomicBool::new(false),
                &mut |_| {},
            )
        }

        fn has(&self) -> Vec<(String, String)> {
            let at = self.d.join("disk").join(FOLDER).join("Pixel/2026/12");
            let mut v: Vec<_> = fs::read_dir(at)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| {
                    (
                        e.file_name().to_string_lossy().into_owned(),
                        fs::read_to_string(e.path()).unwrap(),
                    )
                })
                .collect();
            v.sort();
            v
        }
    }

    impl Drop for Two {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.d);
        }
    }

    const ROOM: u64 = KEEP_FREE + (1 << 20);

    #[test]
    fn a_copy_in_the_folder_of_an_older_export_counts() {
        let t = Two::new("before");
        let mut i = t.item("a.jpg", Some("photo"));
        i.before = Some("Other phones/2026".into());
        let disk = t.d.join("disk").join(FOLDER);
        let old = disk.join("Other phones/2026");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("a.jpg"), "phot0").unwrap();
        fs::write(old.join("a (2).jpg"), "photo").unwrap();
        let one = std::slice::from_ref(&i);
        let at = t.run(one, u64::MAX, &|| Ok(())).unwrap();
        assert_eq!((at.files, at.same), (1, 1));
        assert!(!disk.join(&i.folder).exists());
        // Gone there: copied to its new folder.
        fs::remove_file(old.join("a (2).jpg")).unwrap();
        let at = t.run(one, u64::MAX, &|| Ok(())).unwrap();
        assert_eq!((at.files, at.same), (1, 0));
        assert!(disk.join(&i.folder).join("a.jpg").exists());
    }

    #[test]
    fn two_photos_of_one_name_and_again() {
        let t = Two::new("names");
        let items = [
            t.item("a/IMG_1.jpg", Some("one")),
            t.item("b/IMG_1.jpg", Some("two")),
            t.item("b/gone.jpg", None),
        ];
        let at = t.run(&items, ROOM, &|| Ok(())).unwrap();
        assert_eq!((at.files, at.same, at.failed), (3, 0, 1));
        assert_eq!(at.bytes, at.all_bytes);
        let two = [
            ("IMG_1 (2).jpg".to_string(), "two".to_string()),
            ("IMG_1.jpg".to_string(), "one".to_string()),
        ];
        assert_eq!(t.has(), two);
        // Once more: nothing is copied twice, with our notes or without.
        assert_eq!(t.run(&items, ROOM, &|| Ok(())).unwrap().same, 2);
        fs::remove_dir_all(t.d.join("notes")).unwrap();
        assert_eq!(t.run(&items, ROOM, &|| Ok(())).unwrap().same, 2);
        // Found again, so noted again: the next time nothing is compared.
        let notes = fs::read_to_string(t.d.join("notes/done")).unwrap();
        assert_eq!(notes.lines().filter(|l| !l.is_empty()).count(), 2);
        assert_eq!(t.has(), two);
    }

    #[test]
    fn a_copy_that_is_gone_or_changed_is_made_again() {
        let t = Two::new("gone-copy");
        let items = [
            t.item("a/IMG.jpg", Some("AAAA")),
            t.item("b/IMG.jpg", Some("BBBB")),
        ];
        let dir = t.d.join("disk").join(FOLDER).join("Pixel/2026/12");
        let bodies = || t.has().into_iter().map(|(_, b)| b).collect::<Vec<_>>();
        t.run(&items, ROOM, &|| Ok(())).unwrap();
        // The second photo's copy is deleted: the first one's is not taken
        // for it.
        fs::remove_file(dir.join("IMG (2).jpg")).unwrap();
        let at = t.run(&items, ROOM, &|| Ok(())).unwrap();
        assert_eq!((at.same, at.failed), (1, 0));
        assert_eq!(bodies(), ["BBBB", "AAAA"]);
        // The first one's: the name is free, the second stays where it is.
        fs::remove_file(dir.join("IMG.jpg")).unwrap();
        t.run(&items, ROOM, &|| Ok(())).unwrap();
        assert_eq!(bodies(), ["BBBB", "AAAA"]);
        // Changed on the disk to other bytes of the same length: kept, and
        // the photo copied beside it.
        fs::write(dir.join("IMG.jpg"), "CCCC").unwrap();
        let later = std::time::SystemTime::now() + Duration::from_secs(60);
        fs::File::options()
            .write(true)
            .open(dir.join("IMG.jpg"))
            .and_then(|f| f.set_modified(later))
            .unwrap();
        t.run(&items, ROOM, &|| Ok(())).unwrap();
        assert_eq!(bodies(), ["BBBB", "AAAA", "CCCC"]);
        assert_eq!(t.run(&items, ROOM, &|| Ok(())).unwrap().same, 2);
        // A list from before that has no names: compared.
        let old = |at: &str| {
            noted(&format!(
                "4 {}",
                t.item(at, Some(if at < "b" { "AAAA" } else { "BBBB" }))
                    .line()
            ))
        };
        fs::write(
            t.d.join("notes/done"),
            format!("{}\n{}\n", old("a/IMG.jpg"), old("b/IMG.jpg")),
        )
        .unwrap();
        fs::remove_file(dir.join("IMG (2).jpg")).unwrap();
        t.run(&items, ROOM, &|| Ok(())).unwrap();
        assert_eq!(bodies(), ["BBBB", "AAAA", "CCCC"]);
    }

    #[test]
    fn a_copy_that_reads_back_wrong_is_no_copy() {
        let t = Two::new("wrong");
        let items = [t.item("a.jpg", Some("12345678"))];
        let parts = t.d.join("disk").join(FOLDER).join(PARTS);
        let at = t
            .run(&items, ROOM, &|| {
                for e in fs::read_dir(&parts).into_iter().flatten().flatten() {
                    fs::write(e.path(), "123X5678").unwrap();
                }
                Ok(())
            })
            .unwrap();
        assert_eq!((at.files, at.failed), (1, 1));
        assert!(t.has().is_empty());
        // The next export makes it.
        let at = t.run(&items, ROOM, &|| Ok(())).unwrap();
        assert_eq!((at.same, at.failed), (0, 0));
        assert_eq!(t.has(), [("a.jpg".into(), "12345678".into())]);
    }

    #[test]
    fn what_was_not_kept_is_not_noted() {
        let t = Two::new("kept");
        let items = [t.item("a.jpg", Some("one"))];
        let (s, _) = t
            .run(&items, ROOM, &|| Err("unplugged".into()))
            .unwrap_err();
        assert_eq!(s, Stop::Disk("unplugged".into()));
        assert!(!t.d.join("notes/done").exists());
        // Nothing has a photo's name that is not safely there.
        assert!(t.has().is_empty());
        // A file of the same size by that name is not ours: it stays.
        let at = t.d.join("disk").join(FOLDER).join("Pixel/2026/12/a.jpg");
        fs::write(&at, "o\0\0").unwrap();
        let done = t.run(&items, ROOM, &|| Ok(())).unwrap();
        assert_eq!(done.same, 0);
        assert_eq!(t.has()[0], ("a (2).jpg".into(), "one".into()));
    }

    #[test]
    fn a_folder_that_is_a_link_is_never_followed() {
        for link in [
            FOLDER.to_string(),
            format!("{FOLDER}/Pixel"),
            format!("{FOLDER}/{PARTS}"),
        ] {
            let t = Two::new("linked");
            let away = t.d.join("away");
            fs::create_dir_all(&away).unwrap();
            fs::write(away.join("1.alp-part"), "theirs").unwrap();
            let at = t.d.join("disk").join(&link);
            fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(&away, &at).unwrap();
            let r = t.run(&[t.item("a.jpg", Some("one"))], ROOM, &|| Ok(()));
            assert!(matches!(r, Err((Stop::Disk(_), _))), "{link}");
            assert_eq!(fs::read_dir(&away).unwrap().count(), 1, "{link}");
        }
    }

    #[test]
    fn a_copy_gets_its_name_only_once_the_disk_has_it() {
        let t = Two::new("named");
        let items = [
            t.item("a/x.jpg", Some("one")),
            t.item("b/X.JPG", Some("one")),
            t.item("c/x.jpg", Some("one")),
        ];
        let seen = std::cell::RefCell::new(Vec::new());
        let at = t
            .run(&items, ROOM, &|| {
                seen.borrow_mut().push(t.has().len());
                Ok(())
            })
            .unwrap();
        // Before each first sync the new copy has no name yet; the second and
        // the third are the same photo by one name for the person's disk.
        assert_eq!(seen.borrow()[0], 0);
        assert_eq!(at.files, 3);
        assert!(t.has().iter().all(|(_, b)| b == "one"));
        assert!(!t.d.join("disk").join(FOLDER).join(PARTS).exists());
    }

    #[test]
    fn a_persons_own_file_is_never_overwritten() {
        let t = Two::new("own");
        let dir = t.d.join("disk").join(FOLDER).join(PARTS);
        fs::create_dir_all(&dir).unwrap();
        // Left by a power cut: ours. The others are not.
        for n in ["1.alp-part", "note.txt", "x.alp-part", ".alp-part"] {
            fs::write(dir.join(n), "theirs").unwrap();
        }
        let old = t.d.join("disk").join(FOLDER).join("Pixel/2026/12");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join(".alp-copy.part"), "theirs").unwrap();
        t.run(&[t.item("a.jpg", Some("one"))], ROOM, &|| Ok(()))
            .unwrap();
        assert!(!dir.join("1.alp-part").exists());
        for n in ["note.txt", "x.alp-part", ".alp-part"] {
            assert_eq!(fs::read_to_string(dir.join(n)).unwrap(), "theirs", "{n}");
        }
        assert_eq!(
            fs::read_to_string(old.join(".alp-copy.part")).unwrap(),
            "theirs"
        );
        assert!(t.has().contains(&("a.jpg".into(), "one".into())));
    }

    #[test]
    fn a_full_disk_stops_before_the_file() {
        let t = Two::new("full");
        let items = [t.item("a.jpg", Some("one"))];
        let (s, at) = t.run(&items, KEEP_FREE + 2, &|| Ok(())).unwrap_err();
        assert_eq!((s, at.files), (Stop::Full { more: 1 }, 0));
        assert!(t.has().is_empty());
    }

    #[test]
    fn links_in_the_archive_are_not_followed() {
        let t = Two::new("links");
        fs::write(t.d.join("secret"), "secret").unwrap();
        std::os::unix::fs::symlink(t.d.join("secret"), t.d.join("archive/x.jpg")).unwrap();
        assert_eq!(
            t.run(&[t.item("x.jpg", None)], ROOM, &|| Ok(()))
                .unwrap()
                .failed,
            1
        );
        assert!(t.has().is_empty());
    }

    #[test]
    fn where_each_file_goes() {
        let mut f = File {
            device: "Apple iPhone 15".into(),
            store: Some("upload/a/b.heic".into()),
            live: Some("y".into()),
            ..File::new(
                Key::Gallery("x".into()),
                "IMG:1.HEIC",
                5,
                Day::new(2026, 12, 10),
            )
        };
        let live = |id: &str| (id == "y").then(|| ("z.MOV".into(), "upload/a/c.mov".into()));
        let v = Item::of(&f, archive::FILES_MNT, &live);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].folder, Path::new("Apple iPhone 15/2026/12/2026-12-10"));
        assert_eq!(
            (v[0].name.as_str(), v[1].name.as_str()),
            ("IMG 1.HEIC", "IMG 1.mov")
        );
        assert_eq!(v[1].at, Path::new("upload/a/c.mov"));
        // The moving half is not found: an item still, so that it is
        // counted as not copied.
        f.live = Some("lost".into());
        let v = Item::of(&f, archive::FILES_MNT, &live);
        assert_eq!(v.len(), 2);
        assert_eq!(v[1].at, Path::new("-"));
        // A screenshot has its folder below the phone.
        f.from = "Screenshots".into();
        assert_eq!(
            Item::of(&f, archive::FILES_MNT, &live)[0].folder,
            Path::new("Apple iPhone 15/Screenshots/2026/12/2026-12-10")
        );
        f.from.clear();
        f.day = None;
        f.live = None;
        f.device = "../x".into();
        let v = Item::of(&f, archive::FILES_MNT, &live);
        assert_eq!(v[0].folder.components().count(), 1);
        assert!(!v[0].folder.to_string_lossy().contains('/'));
    }

    #[test]
    fn an_export_waits_for_the_whole_list() {
        let go = AtomicBool::new(false);
        let later = |r: Result<(u64, u64), String>| All::Later(Box::new(move |_| r));
        assert_eq!(counted(later(Ok((2, 7))), &go), Ok((2, 7)));
        assert_eq!(counted(later(Ok((0, 0))), &go), Err(Stop::Nothing));
        let failed = counted(later(Err("starting".into())), &go).unwrap_err();
        assert_eq!(why(&failed).0, "export.list");
        go.store(true, Ordering::Relaxed);
        assert_eq!(counted(later(Err("stopped".into())), &go), Err(Stop::Asked));
    }

    #[test]
    fn numbers_go_before_the_extension() {
        assert_eq!(numbered("a.b.jpg", 1), "a.b.jpg");
        assert_eq!(numbered("a.b.jpg", 3), "a.b (3).jpg");
        assert_eq!(numbered("Read me", 2), "Read me (2)");
    }

    /// Not a check: how fast the copy's read-back hashes (the read-back
    /// reads each copy once more). By hand: `cargo test -p alp-live --lib
    /// --release hash_speed -- --ignored --nocapture`.
    #[test]
    #[ignore = "a measurement, not a check"]
    fn hash_speed() {
        use bitcoin_hashes::HashEngine;
        let buf = vec![0xa5u8; BLOCK];
        let t = std::time::Instant::now();
        let mut e = sha256::HashEngine::default();
        for _ in 0..256 {
            e.input(&buf);
        }
        let old = sha256::Hash::from_engine(e).to_string();
        eprintln!(
            "sha256 bitcoin_hashes: {:.0} MB/s",
            256.0 / t.elapsed().as_secs_f64()
        );
        let t = std::time::Instant::now();
        let mut e = crate::fasthash::Sha256::default();
        for _ in 0..256 {
            e.input(&buf);
        }
        let new = e.finish();
        eprintln!(
            "sha256 sha2:           {:.0} MB/s",
            256.0 / t.elapsed().as_secs_f64()
        );
        assert_eq!(old, new);
    }
}
