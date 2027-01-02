// SPDX-License-Identifier: AGPL-3.0-or-later
//! Move files of the archive into the open Secret folder ([`crate::secret`]).
//!
//! Every file is copied, made safe on the disk and read back from there
//! before the original is deleted, also after a power cut: files are moved
//! in lots; a whole lot is put on the disk and read again, and its list
//! ([`Lot`]) is there too before the first original goes.
//! What is left of a move goes on at the next opening. Its lists hold names,
//! so they are in the folder itself, and the archive's own lists lose the
//! names when it ends.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::fail::Fail;
use crate::filelist::{Each, File, Key};
use crate::gallerylist::List;
use crate::import::{self, Catalog, Copy, KEEP_FREE, Places, Stop, Taken, open_file, same_as};
use crate::layout::{self, Day, clean_name};
use crate::marks::Book;
use crate::secret::{self, Hold};
use crate::{archive, export, homephotos, immich, importjob, index};

/// Files moved before their originals are deleted.
const LOT_FILES: usize = 500;
const LOT_BYTES: u64 = 2 << 30;

/// One file to move, as the plan keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Item {
    /// In the archive's own folders.
    #[serde(skip_serializing_if = "Option::is_none")]
    at: Option<PathBuf>,
    /// In the photo service.
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    name: String,
    size: u64,
    day: Option<String>,
    device: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    store: Option<PathBuf>,
}

impl Item {
    fn of(f: File) -> Self {
        let (at, id) = match f.key {
            Key::Archive(at) => (Some(at), None),
            Key::Gallery(id) => (None, Some(id)),
        };
        Self {
            at,
            id,
            name: f.name,
            size: f.size,
            day: f.day.map(Day::day_folder),
            device: f.device,
            store: f.store,
        }
    }

    /// Its folder in the Secret folder: where the archive had it; the photo
    /// service's own files by device and month.
    fn folder(&self, day: Day) -> PathBuf {
        match self.at.as_deref().and_then(Path::parent) {
            Some(p) if p.components().count() > 1 => p.into(),
            _ => Path::new(layout::PHONES)
                .join(clean_name(&self.device, layout::UNKNOWN_DEVICE))
                .join(day.year_folder())
                .join(day.month_folder()),
        }
    }
}

/// An original and its copy.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Pair {
    /// The original in the archive's folders, and what it was when it was
    /// copied (size, date): one that changed since is not deleted.
    at: Option<PathBuf>,
    was: (u64, i64, i64),
    /// The original in the photo service, deleted by its id.
    id: Option<String>,
    /// The photo service's own id of this file (a moving half has one), and
    /// where it keeps it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    store: Option<(String, PathBuf)>,
    /// Its copy.
    copy: PathBuf,
    size: u64,
    sha256: String,
}

/// Copies that are safe, whose originals go now. `upto`: so much of the plan
/// is done after it.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Lot {
    upto: usize,
    at: At,
    pairs: Vec<Pair>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
struct At {
    files: u64,
    all_files: u64,
    bytes: u64,
    all_bytes: u64,
    /// Not moved: could not be read, or changed meanwhile. They stay where
    /// they were.
    failed: u64,
    /// Neither the copy nor the original can be read: the disk is damaged.
    #[serde(default)]
    lost: u64,
}

/// Our lists, in the folder.
struct Lists {
    dir: PathBuf,
}

impl Lists {
    fn plan(&self) -> PathBuf {
        self.dir.join("move.plan")
    }
    /// How far it is: a number of the plan's lines, and [`At`].
    fn at(&self) -> PathBuf {
        self.dir.join("move.at")
    }
    fn lot(&self) -> PathBuf {
        self.dir.join("move.lot")
    }
    /// The person stopped it: only the last lot is brought to its end.
    fn dropped(&self) -> PathBuf {
        self.dir.join("move.stopped")
    }
    /// What the archive's own lists still name.
    fn names(&self) -> PathBuf {
        self.dir.join("move.names")
    }
    /// Every file that was moved, `<SHA-1> <SHA-256> <size>`: a phone that
    /// still has it may send it again.
    fn sums(&self) -> PathBuf {
        self.dir.join("moved.sums")
    }
    /// Files that the photo service was asked to delete, `<id> <place>`, and
    /// its pictures of them, `<id>`: it says yes first and deletes them
    /// afterwards, so a power cut can leave them ([`swept`]).
    fn left(&self) -> PathBuf {
        self.dir.join("moved.left")
    }

    /// Whole on the disk, or as before.
    fn write<T: Serialize>(&self, at: &Path, what: &T) -> std::io::Result<()> {
        let new = at.with_extension("new");
        let mut f = fs::File::create(&new)?;
        f.write_all(&serde_json::to_vec(what)?)?;
        f.sync_all()?;
        fs::rename(&new, at)?;
        fs::File::open(&self.dir)?.sync_all()
    }

    fn read<T: for<'a> Deserialize<'a>>(&self, at: &Path) -> Option<T> {
        serde_json::from_slice(&fs::read(at).ok()?).ok()
    }

    fn append(&self, at: &Path, text: &str) -> std::io::Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        let mut f = fs::OpenOptions::new().create(true).append(true).open(at)?;
        f.write_all(b"\n")?;
        f.write_all(text.as_bytes())?;
        f.sync_all()
    }

    fn remove(&self, at: &Path) -> std::io::Result<()> {
        match fs::remove_file(at) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => fs::File::open(&self.dir)?.sync_all(),
        }
    }
}

/// A photo in the photo service, with the moving half of a live photo:
/// deleting the photo deletes that too.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Half {
    /// It does not have this photo (any more).
    Gone,
    Alone,
    With(String),
}

/// The archive's side.
trait From {
    /// The archive's folders and the photo service's store.
    fn roots(&self) -> (&Path, &Path);
    /// What the photo service has of this one now. `Err`: it does not say.
    fn half(&self, id: &str) -> Result<Half, String>;
    /// Name and place of the moving half of a live photo.
    fn live(&self, id: &str) -> Option<(String, PathBuf)>;
    /// Everything written is on the disks, and what is read next comes from
    /// there.
    fn settle(&self) -> Result<(), String>;
    /// The photo service's ids of these files of the archive's folders,
    /// from a list that is fresh.
    fn ids(&mut self, at: &HashSet<PathBuf>) -> Result<Vec<String>, String>;
    /// Delete these for good.
    fn delete(&mut self, ids: &[String]) -> Result<(), String>;
    /// These are secret from now on: none of them is shown as the person's
    /// photo behind Home any more. Before the first of them is deleted.
    fn hide(&mut self, at: &HashSet<PathBuf>, ids: &HashSet<String>) -> std::io::Result<()>;
    /// Take the names out of the archive's own lists.
    fn forget(&mut self, at: &HashSet<PathBuf>, ids: &HashSet<String>) -> std::io::Result<()>;
}

/// Why a move ended before its end. The rest goes on later.
#[derive(Debug, Clone, PartialEq, Eq)]
enum End {
    Asked,
    Full(u64),
    /// The photo service did not delete: the copies are safe, some
    /// originals are still there.
    Gallery(String),
    /// The photo service does not answer, so its photos wait.
    NoGallery(String),
    Disk(String),
}

fn io(e: std::io::Error) -> End {
    match e.kind() {
        std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded => End::Full(0),
        _ => End::Disk(e.to_string()),
    }
}

/// Write the plan: every file `each` gives.
fn plan(l: &Lists, each: Each) -> std::io::Result<At> {
    // One left by an earlier move that ended when the power went.
    l.remove(&l.dropped())?;
    let new = l.dir.join("move.plan.new");
    let mut out = BufWriter::new(fs::File::create(&new)?);
    let mut at = At::default();
    let mut err = None;
    let read = each(&mut |f| {
        if err.is_some() {
            return;
        }
        at.all_files += 1;
        at.all_bytes += f.size;
        let line = serde_json::to_vec(&Item::of(f)).map_err(std::io::Error::from);
        if let Err(e) = line.and_then(|l| {
            out.write_all(&l)?;
            out.write_all(b"\n")
        }) {
            err = Some(e);
        }
    });
    if let Some(e) = err {
        return Err(e);
    }
    read?;
    out.flush()?;
    out.get_ref().sync_all()?;
    l.write(&l.at(), &(0usize, at))?;
    fs::rename(&new, l.plan())?;
    fs::File::open(&l.dir)?.sync_all()?;
    Ok(at)
}

struct Work<'a> {
    l: &'a Lists,
    /// The Secret folder's side.
    to: &'a Places,
    from: &'a mut dyn From,
    free: &'a dyn Fn() -> u64,
    /// Copy no more: what is copied whole is brought to its end.
    cancel: &'a AtomicBool,
    /// The folder closes: everything ends as soon as it is safe.
    close: &'a AtomicBool,
    say: &'a mut dyn FnMut(At),
    at: At,
    /// It goes on with a plan from before.
    again: bool,
}

impl Work<'_> {
    /// Go on with the plan from where it is, to its end. However it ends,
    /// the archive's lists lose the names of what is moved.
    fn run(&mut self) -> Result<(), End> {
        let res = self.lots();
        // Not while a lot waits: its photos are found in the gallery by
        // these lists.
        if !self.l.lot().exists() {
            let names = self.forget_names();
            res.and(names)?;
        } else {
            res?;
        }
        for p in [self.l.names(), self.l.plan(), self.l.at(), self.l.dropped()] {
            self.l.remove(&p).map_err(io)?;
        }
        Ok(())
    }

    fn lots(&mut self) -> Result<(), End> {
        let (mut done, at) = self.l.read::<(usize, At)>(&self.l.at()).unwrap_or_default();
        self.at = at;
        (self.say)(self.at);
        if self.again {
            Catalog::tidy(&self.to.catalog, &self.to.archive).map_err(io)?;
        }
        // A lot whose originals were not all deleted when it ended.
        if let Some(lot) = self.l.read::<Lot>(&self.l.lot()) {
            if lot.upto > done {
                done = lot.upto;
                self.originals(&lot, true)?;
            } else {
                self.l.remove(&self.l.lot()).map_err(io)?;
            }
        }
        if self.l.dropped().exists() {
            return Ok(());
        }
        let imports = self.to.notes.join("import");
        import::list_cut(
            &imports,
            &self.to.archive,
            &self.to.catalog,
            &|| false,
            self.close,
        )
        .map_err(io)?;
        let mut catalog = Catalog::open(&self.to.catalog).map_err(io)?;
        let mut lines = BufReader::new(fs::File::open(self.l.plan()).map_err(io)?)
            .lines()
            .skip(done);
        loop {
            let mut lot = Lot {
                upto: done,
                at: self.at,
                pairs: Vec::new(),
            };
            let (mut bytes, mut sums, mut end) = (0u64, String::new(), Ok(()));
            let mut last = false;
            while lot.pairs.len() < LOT_FILES && bytes < LOT_BYTES {
                let Some(line) = lines.next() else {
                    last = true;
                    break;
                };
                let i: Option<Item> = serde_json::from_str(&line.map_err(io)?).ok();
                if let Some(i) = i {
                    match self.one(&mut catalog, &i, &mut sums) {
                        Ok(Some(p)) => {
                            bytes += p.iter().map(|p| p.size).sum::<u64>();
                            lot.pairs.extend(p);
                        }
                        Ok(None) => self.at.failed += 1,
                        Err(e) => {
                            end = Err(e);
                            break;
                        }
                    }
                    self.at.files += 1;
                    (self.say)(self.at);
                }
                lot.upto += 1;
                lot.at = self.at;
            }
            // What was copied whole before it had to stop counts all the
            // same.
            if lot.upto > done {
                catalog.keep().map_err(io)?;
                if let Some(bad) = self.read_back(&lot)? {
                    drop(catalog);
                    let _ = import::remove_file(&self.to.archive, &bad);
                    Catalog::without(&self.to.catalog, &|p| p == bad).map_err(io)?;
                    return Err(End::Disk(
                        "a copy did not read back as it was written".into(),
                    ));
                }
                self.l.append(&self.l.sums(), &sums).map_err(io)?;
                self.l.write(&self.l.lot(), &lot).map_err(io)?;
                done = lot.upto;
                self.originals(&lot, false)?;
            }
            end?;
            if last {
                return Ok(());
            }
        }
    }

    /// Every copy of the lot is on the disk and is read from there. The
    /// answer is one that is not what was written; that ends the move: this disk cannot be trusted
    /// with the only copy of anything.
    fn read_back(&self, lot: &Lot) -> Result<Option<PathBuf>, End> {
        self.from.settle().map_err(End::Disk)?;
        for p in &lot.pairs {
            match same_as(&self.to.archive, &p.copy, p.size, &p.sha256, self.close) {
                Ok(true) => {}
                Ok(false) => return Ok(Some(p.copy.clone())),
                Err(_) => return Err(End::Asked),
            }
        }
        Ok(None)
    }

    /// Copy one entry (a live photo is two files). `None`: it stays where it
    /// is.
    fn one(
        &mut self,
        catalog: &mut Catalog,
        i: &Item,
        sums: &mut String,
    ) -> Result<Option<Vec<Pair>>, End> {
        let (files, store) = self.from.roots();
        let (root, rel) = match (&i.at, &i.store) {
            (Some(at), _) => (files.to_path_buf(), at.clone()),
            (None, Some(s)) => (store.to_path_buf(), s.clone()),
            (None, None) => return Ok(None),
        };
        let mut parts = vec![(root, rel, i.name.clone(), i.id.clone())];
        // Asked now: a phone can add the moving half later, and deleting the
        // photo deletes that too.
        let live = match &i.id {
            Some(id) => match self.from.half(id).map_err(End::NoGallery)? {
                Half::Gone => return Ok(None),
                Half::Alone => None,
                Half::With(l) => Some(l),
            },
            None => None,
        };
        if let Some(id) = &live {
            // Without its moving half it would lose something: it stays.
            let Some((name, at)) = self.from.live(id) else {
                self.from.half(id).map_err(End::NoGallery)?;
                return Ok(None);
            };
            let ext = crate::filelist::extension(&name);
            let stem = i.name.rsplit_once('.').map_or(i.name.as_str(), |(s, _)| s);
            let ext = if ext.is_empty() { "mov" } else { &ext };
            let name = format!("{stem}.{ext}");
            parts.push((store.to_path_buf(), at, name, live.clone()));
        }
        let mut pairs = Vec::new();
        let mut number = None;
        let names: Vec<String> = parts
            .iter()
            // One of the archive's keeps its name to the letter.
            .map(|(_, _, name, _)| match i.at {
                Some(_) => name.clone(),
                None => layout::clean_file(name, "file"),
            })
            .collect();
        for ((root, rel, _, id), name) in parts.into_iter().zip(&names) {
            let store = id.map(|id| (id, rel.clone()));
            let Ok(mut src) = open_file(&root, &rel) else {
                return Ok(None);
            };
            let Ok(m) = src.metadata() else {
                return Ok(None);
            };
            let free = (self.free)();
            if free < m.len().saturating_add(KEEP_FREE) {
                let rest = self.at.all_bytes.saturating_sub(self.at.bytes);
                return Err(End::Full(
                    rest.max(m.len()).saturating_add(KEEP_FREE) - free,
                ));
            }
            let day = i
                .day
                .as_deref()
                .and_then(Day::parse)
                .unwrap_or_else(|| importjob::day_of(m.mtime()));
            let mut at = self.at;
            let say = &mut *self.say;
            let folder = i.folder(day);
            // The two files of a live photo get one number.
            let n = *number
                .get_or_insert_with(|| import::free_number(&self.to.archive, &folder, &names));
            let took = import::take(
                self.to,
                catalog,
                &mut src,
                &folder,
                &import::numbered(name, n),
                day,
                self.cancel,
                &mut |n| {
                    at.bytes += n;
                    say(at);
                },
            );
            self.at.bytes = at.bytes;
            let Taken {
                at: copy,
                size,
                sha256,
                sha1,
            } = match took {
                Ok(t) => t,
                Err(Copy::Unread) => return Ok(None),
                Err(Copy::Stop(Stop::Asked)) => return Err(End::Asked),
                Err(Copy::Stop(Stop::Full { more })) => return Err(End::Full(more)),
                Err(Copy::Stop(s)) => return Err(End::Disk(format!("{s:?}"))),
            };
            sums.push_str(&format!("{sha1} {sha256} {size}\n"));
            pairs.push(Pair {
                at: i.at.clone(),
                was: (m.len(), m.mtime(), m.mtime_nsec()),
                // The moving half goes with its photo.
                id: i.id.clone(),
                store,
                copy,
                size,
                sha256,
            });
        }
        Ok(Some(pairs))
    }

    /// Delete the originals of a lot. `again`: the lot is from before a
    /// restart, so every copy is read once more first.
    fn originals(&mut self, lot: &Lot, again: bool) -> Result<(), End> {
        self.at = lot.at;
        self.from
            .hide(
                &lot.pairs.iter().filter_map(|p| p.at.clone()).collect(),
                &lot.pairs.iter().filter_map(|p| p.id.clone()).collect(),
            )
            .map_err(io)?;
        let mut keep: HashSet<String> = HashSet::new();
        let mut paths = HashSet::new();
        let mut ids: HashMap<String, usize> = HashMap::new();
        for p in &lot.pairs {
            // What is deleted already is noted when it goes on.
            if self.close.load(Ordering::Relaxed) {
                return Err(End::Asked);
            }
            let safe = !again
                || match same_as(&self.to.archive, &p.copy, p.size, &p.sha256, self.close) {
                    Ok(ok) => ok,
                    Err(_) => return Err(End::Asked),
                };
            match (&p.at, &p.id) {
                (Some(at), _) if safe => {
                    let root = self.from.roots().0;
                    match remove(root, at, p.was) {
                        Ok(true) => {
                            import::remove_empty(root, at);
                            paths.insert(at.clone());
                        }
                        Ok(false) => self.at.failed += 1,
                        Err(e) => return Err(io(e)),
                    }
                }
                (None, Some(id)) if safe => {
                    *ids.entry(id.clone()).or_default() += 1;
                }
                (at, id) => {
                    let gone = match (at, id) {
                        (Some(at), _) => is_gone(self.from.roots().0, at),
                        (None, Some(id)) => self.from.half(id).map_err(End::Gallery)? == Half::Gone,
                        (None, None) => false,
                    };
                    if gone {
                        self.at.lost += 1;
                    } else {
                        self.at.failed += 1;
                    }
                    keep.extend(id.clone());
                }
            }
        }
        // One half of a live photo without a safe copy keeps both, also one
        // that came after the photo was copied.
        let mut go = Vec::new();
        for (id, parts) in ids {
            if keep.contains(&id) {
                continue;
            }
            match self.from.half(&id).map_err(End::Gallery)? {
                Half::With(_) if parts < 2 => self.at.failed += 1,
                // Gone: deleted when this lot was cut off.
                _ => go.push(id),
            }
        }
        let mut ids = go;
        let mut names = String::new();
        for p in &paths {
            names.push_str(&format!("at {}\n", import::word(p)));
        }
        if !paths.is_empty() {
            ids.extend(self.from.ids(&paths).map_err(End::Gallery)?);
        }
        for i in &ids {
            names.push_str(&format!("id {i}\n"));
        }
        self.l.append(&self.l.names(), &names).map_err(io)?;
        if !ids.is_empty() {
            // Also what the gallery calls the files of the archive's folders.
            self.from
                .hide(&HashSet::new(), &ids.iter().cloned().collect())
                .map_err(io)?;
            let mut left: String = ids.iter().map(|i| format!("{i}\n")).collect();
            for p in &lot.pairs {
                if let (Some(id), Some((own, at))) = (&p.id, &p.store)
                    && ids.contains(id)
                {
                    left.push_str(&format!("{own} {}\n", import::word(at)));
                    if own != id {
                        left.push_str(&format!("{own}\n"));
                    }
                }
            }
            {
                let _one = left_free();
                self.l.append(&self.l.left(), &left).map_err(io)?;
            }
            self.from.delete(&ids).map_err(End::Gallery)?;
        }
        self.l
            .write(&self.l.at(), &(lot.upto, self.at))
            .map_err(io)?;
        self.l.remove(&self.l.lot()).map_err(io)?;
        (self.say)(self.at);
        Ok(())
    }

    /// The archive's own lists lose the names of what was moved so far.
    fn forget_names(&mut self) -> Result<(), End> {
        /// So many names are in memory at once; a move can have millions.
        const MOST: usize = 200_000;
        let Ok(f) = fs::File::open(self.l.names()) else {
            return Ok(());
        };
        let mut lines = BufReader::new(f).lines();
        loop {
            let (mut paths, mut ids) = (HashSet::new(), HashSet::new());
            let mut last = true;
            for l in lines.by_ref() {
                let l = l.map_err(io)?;
                if let Some(p) = l.strip_prefix("at ").and_then(import::unword) {
                    paths.insert(p);
                } else if let Some(i) = l.strip_prefix("id ") {
                    ids.insert(i.to_string());
                }
                if paths.len() + ids.len() >= MOST {
                    last = false;
                    break;
                }
            }
            if !paths.is_empty() || !ids.is_empty() {
                self.from.forget(&paths, &ids).map_err(io)?;
            }
            if last {
                return self.l.remove(&self.l.names()).map_err(io);
            }
        }
    }
}

/// The file is not there, and the archive is.
fn is_gone(root: &Path, at: &Path) -> bool {
    open_file(root, at).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        && fs::read_dir(root).is_ok_and(|mut d| d.next().is_some())
}

/// Delete `at` below `root` when it still is what was copied. `false`: it is
/// another file by now, so it stays. Gone already: `true`.
pub(crate) fn remove(root: &Path, at: &Path, was: (u64, i64, i64)) -> std::io::Result<bool> {
    let f = match open_file(root, at) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // The file, not the whole archive.
            return if fs::read_dir(root)?.next().is_some() {
                Ok(true)
            } else {
                Err(std::io::Error::other("the archive is closed"))
            };
        }
        Err(_) => return Ok(false),
    };
    let m = f.metadata()?;
    if (m.len(), m.mtime(), m.mtime_nsec()) != was {
        return Ok(false);
    }
    import::remove_file(root, at)?;
    Ok(true)
}

/// A move adds to [`Lists::left`] while [`swept`] takes from it.
fn left_free() -> std::sync::MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    ONE.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The photo service's files that are left of photos it deleted before now:
/// they go, with its pictures of them (`pictures`: where it keeps those).
/// `half`: what it still has. The list `left` keeps only what could not be
/// asked or deleted. How many files were left.
fn swept(
    left: &Path,
    store: &Path,
    pictures: &Path,
    half: &dyn Fn(&str) -> Result<Half, String>,
    stop: &AtomicBool,
) -> std::io::Result<usize> {
    let Ok(f) = fs::File::open(left) else {
        return Ok(0);
    };
    // Both are mounted only while the photo service runs: where nothing can
    // be seen, nothing is known to be gone.
    if !pictures.join("thumbs").is_dir() || !store.join("upload").is_dir() {
        return Ok(0);
    }
    let (mut rest, mut read, mut n) = (String::new(), 0u64, 0);
    let mut r = BufReader::new(f);
    let mut line = String::new();
    loop {
        line.clear();
        let len = r.read_line(&mut line)?;
        if len == 0 || stop.load(Ordering::Relaxed) {
            break;
        }
        read += len as u64;
        let l = line.trim_end();
        if l.is_empty() {
            continue;
        }
        let mut keep = || {
            rest.push_str(l);
            rest.push('\n');
        };
        let (id, at) = match l.split_once(' ') {
            Some((id, at)) => (id, import::unword(at)),
            None => (l, None),
        };
        let there: Vec<(&Path, PathBuf)> = match at {
            Some(at) => match open_file(store, &at) {
                Ok(_) => vec![(store, at)],
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
                Err(_) => {
                    keep();
                    continue;
                }
            },
            None => pictures_of(pictures, id)
                .into_iter()
                .map(|p| (pictures, p))
                .collect(),
        };
        // Asked only about what is there: mostly nothing is.
        let gone = there.is_empty()
            || half(id) == Ok(Half::Gone)
                && there.iter().all(|(root, at)| {
                    n += 1;
                    import::remove_file(root, at).is_ok()
                });
        if !gone {
            keep();
        }
    }
    // A move can have added lines meanwhile: they stay, behind those that
    // could not be done.
    let _one = left_free();
    let mut f = fs::File::open(left)?;
    f.seek(SeekFrom::Start(read))?;
    let new = left.with_extension("new");
    let mut out = fs::File::create(&new)?;
    out.write_all(rest.as_bytes())?;
    let more = std::io::copy(&mut f, &mut out)?;
    out.sync_all()?;
    if rest.is_empty() && more == 0 {
        fs::remove_file(&new)?;
        fs::remove_file(left)?;
    } else {
        fs::rename(&new, left)?;
    }
    Ok(n)
}

/// The small pictures and the lighter video the photo service made of one:
/// `<kind>/<whose>/<ab>/<cd>/<id…>`.
pub(crate) fn pictures_of(root: &Path, id: &str) -> Vec<PathBuf> {
    let (Some(a), Some(b)) = (id.get(..2), id.get(2..4)) else {
        return Vec::new();
    };
    let names = |at: PathBuf| -> Vec<std::ffi::OsString> {
        fs::read_dir(at)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.file_name())
            .collect()
    };
    let mut got = Vec::new();
    for kind in ["thumbs", "encoded-video"] {
        for whose in names(root.join(kind)) {
            let at = Path::new(kind).join(whose).join(a).join(b);
            for f in names(root.join(&at)) {
                // An id and no longer one that begins with it.
                if f.to_string_lossy()
                    .strip_prefix(id)
                    .is_some_and(|r| !r.starts_with(|c: char| c.is_ascii_alphanumeric()))
                {
                    got.push(at.join(f));
                }
            }
        }
    }
    got
}

// ------------------------------------------------------------------ alpd

/// Gives every file to move to what it is called with.
pub type Files = Box<dyn FnMut(&mut dyn FnMut(File)) -> std::io::Result<()> + Send>;

/// Brings the gallery's list up to date (the Files page's own reading).
pub type Fresh = Box<dyn FnMut() -> Result<(), String> + Send>;

struct Real {
    fresh: Fresh,
}

impl Real {
    fn list() -> List {
        List::new(&index::path("alp"))
    }
}

impl From for Real {
    fn roots(&self) -> (&Path, &Path) {
        (Path::new(archive::FILES_MNT), Path::new(immich::ORIGINALS))
    }

    fn half(&self, id: &str) -> Result<Half, String> {
        Ok(match immich::asset(id).map_err(|f| f.message)? {
            None => Half::Gone,
            Some(a) => a.live.map_or(Half::Alone, Half::With),
        })
    }

    fn live(&self, id: &str) -> Option<(String, PathBuf)> {
        immich::asset_file(id)
    }

    fn settle(&self) -> Result<(), String> {
        archive::settle_and_forget()
    }

    fn ids(&mut self, at: &HashSet<PathBuf>) -> Result<Vec<String>, String> {
        (self.fresh)()?;
        Self::list().ids_in(at).map_err(|e| e.to_string())
    }

    fn delete(&mut self, ids: &[String]) -> Result<(), String> {
        immich::delete_assets(ids).map_err(|f| f.message)
    }

    fn hide(&mut self, at: &HashSet<PathBuf>, ids: &HashSet<String>) -> std::io::Result<()> {
        homephotos::left(at, ids)
    }

    fn forget(&mut self, at: &HashSet<PathBuf>, ids: &HashSet<String>) -> std::io::Result<()> {
        forget_files(at, ids)
    }
}

/// Files `at` in the archive's folders that are gone, and their items `ids`,
/// leave alpd's own lists.
pub(crate) fn forget_files(at: &HashSet<PathBuf>, ids: &HashSet<String>) -> std::io::Result<()> {
    let mut ids = ids.clone();
    if !at.is_empty() {
        let root = Path::new(archive::FILES_MNT);
        let _one = import::listing();
        // What the person said about them goes too.
        let gone = at.iter().filter(|p| is_gone(root, p));
        ids.extend(gone.map(|p| crate::whose::id_of(p)));
        // Another file can have the place by now.
        Catalog::without(&index::path("alp/files.catalog"), &|p| {
            at.contains(p) && is_gone(root, p)
        })?;
        importjob::forget_names()?;
        export::forget_names()?;
        let gone: HashSet<PathBuf> = at.iter().filter(|p| is_gone(root, p)).cloned().collect();
        Book::new(&index::path("alp")).without(&gone, &ids)?;
    } else {
        Book::new(&index::path("alp")).without(at, &ids)?;
    }
    Real::list().without(&ids)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Running,
    Done,
    Stopped,
}

#[derive(Debug)]
struct Job {
    phase: Phase,
    at: At,
    why: Option<(&'static str, String)>,
    started: Instant,
    /// Bytes that were moved before this start, for the time left.
    before: u64,
}

static JOB: Mutex<Option<Job>> = Mutex::new(None);
static CANCEL: AtomicBool = AtomicBool::new(false);
/// The folder closes: also what [`Work::originals`] does ends.
static CLOSE: AtomicBool = AtomicBool::new(false);
/// The person stopped it: the rest is not moved later either.
static DROP: AtomicBool = AtomicBool::new(false);
/// The look for photos that came back ends too.
static CANCEL_LOOK: AtomicBool = AtomicBool::new(false);
/// Photos a phone sent again after they were moved.
static BACK: Mutex<Vec<Back>> = Mutex::new(Vec::new());

/// Its id in the gallery, and what it is in the folder.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Back {
    id: String,
    sha256: String,
    size: u64,
}

fn job() -> std::sync::MutexGuard<'static, Option<Job>> {
    JOB.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn back() -> std::sync::MutexGuard<'static, Vec<Back>> {
    BACK.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub fn working() -> bool {
    job().as_ref().is_some_and(|j| j.phase == Phase::Running)
}

/// Nobody waits for the look for photos that came back any more.
pub(crate) fn stop_look() {
    CANCEL_LOOK.store(true, Ordering::Relaxed);
}

/// Set when [`stop_look`] was called.
pub(crate) fn looking() -> &'static AtomicBool {
    &CANCEL_LOOK
}

/// The folder was opened: what looks may go on until [`stop_look`].
pub(crate) fn may_look() {
    CANCEL_LOOK.store(false, Ordering::Relaxed);
}

/// It ends at a safe point and goes on at the next opening.
pub fn ask_stop() {
    CANCEL_LOOK.store(true, Ordering::Relaxed);
    CLOSE.store(true, Ordering::Relaxed);
    CANCEL.store(true, Ordering::Relaxed);
}

/// The person's Stop: what is moved stays moved, the rest stays where it is.
pub fn stop() {
    DROP.store(true, Ordering::Relaxed);
    CANCEL.store(true, Ordering::Relaxed);
}

/// What the screen knew about the last move goes with the open folder.
pub fn forget() {
    if !working() {
        *job() = None;
    }
    back().clear();
}

fn lists() -> Lists {
    Lists {
        dir: secret::notes(),
    }
}

fn places() -> Places {
    Places {
        source: PathBuf::new(),
        archive: secret::files(),
        notes: secret::notes(),
        catalog: secret::catalog(),
        owner: None,
        settle: importjob::settle,
        now: |_| {},
        sent: import::Sent::NONE,
    }
}

/// Move the files `each` gives. `hold`: the caller's way into the folder,
/// kept until it ends.
pub fn start(hold: Hold, mut each: Files, fresh: Fresh) -> Result<(), Fail> {
    let l = lists();
    if l.plan().exists() && !working() {
        return Err(Fail::new(
            "secret.move_waits",
            "An earlier move is not finished. It goes on first.",
        ));
    }
    begin()?;
    secret::lists_free();
    if let Err(f) = no_import() {
        *job() = None;
        return Err(f);
    }
    std::thread::spawn(move || {
        let _hold = hold;
        let _writing = import::writing();
        let _fell = crate::job::if_it_falls(fell);
        let planned = plan(&l, &mut |say| {
            // The photo behind Home goes from there as soon as it is chosen
            // to be secret, not only when its turn comes.
            let shown = homephotos::here().kept().map(|k| k.choice);
            each(&mut |f| {
                if shown.is_some() && shown == Some(homephotos::Choice::of(f.key.clone())) {
                    let _ = homephotos::here().clear();
                }
                say(f);
            })
        });
        match planned {
            Ok(at) if at.all_files > 0 => {
                update(|j| j.at = at);
                work(&l, fresh, false);
            }
            Ok(_) => {
                let _ = l.remove(&l.plan());
                end(Some((
                    "secret.nothing",
                    "No files were found to move.".into(),
                )));
            }
            Err(e) => end(Some(why(&io(e)))),
        }
    });
    Ok(())
}

/// Go on with a move that was not finished, once the folder is open.
/// `false`: there is none.
pub fn go_on(hold: Hold, fresh: Fresh) -> Result<bool, Fail> {
    let l = lists();
    if !l.plan().exists() || working() {
        return Ok(false);
    }
    begin()?;
    secret::lists_free();
    if let Err(f) = no_import() {
        // The screen offers to go on.
        end(Some((f.key, f.message.clone())));
        return Err(f);
    }
    std::thread::spawn(move || {
        let _hold = hold;
        let _writing = import::writing();
        let _fell = crate::job::if_it_falls(fell);
        work(&l, fresh, true);
    });
    Ok(true)
}

/// An import writes the same lists. Asked after [`begin`], as the import
/// asks after it began: of two at the same moment never both go on.
fn no_import() -> Result<(), Fail> {
    if importjob::working() {
        return Err(Fail::new(
            "import.busy",
            "An import is running. Wait until it is finished.",
        ));
    }
    Ok(())
}

fn begin() -> Result<(), Fail> {
    let mut j = job();
    if j.as_ref().is_some_and(|j| j.phase == Phase::Running) {
        return Err(Fail::new(
            "secret.move_busy",
            "Files are being moved already.",
        ));
    }
    *j = Some(Job {
        phase: Phase::Running,
        at: At::default(),
        why: None,
        started: Instant::now(),
        before: 0,
    });
    CANCEL.store(false, Ordering::Relaxed);
    CLOSE.store(false, Ordering::Relaxed);
    DROP.store(false, Ordering::Relaxed);
    Ok(())
}

fn update(f: impl FnOnce(&mut Job)) {
    if let Some(j) = job().as_mut() {
        f(j);
    }
}

/// The move's thread ended by a bug: the screen offers to go on.
fn fell() {
    end(Some((
        "secret.move_failed",
        "Moving stopped because of an error. No file was lost: what was not moved is still in your archive.".into(),
    )));
}

fn end(why: Option<(&'static str, String)>) {
    update(|j| {
        j.phase = if why.is_none() {
            Phase::Done
        } else {
            Phase::Stopped
        };
        j.why = why;
    });
}

fn work(l: &Lists, fresh: Fresh, again: bool) {
    let line = crate::work::begin(crate::work::Kind::MoveFiles);
    let to = places();
    let mut from = Real { fresh };
    let first = l.read::<(usize, At)>(&l.at()).unwrap_or_default().1;
    update(|j| {
        j.at = first;
        j.before = first.bytes;
    });
    let mut w = Work {
        l,
        to: &to,
        from: &mut from,
        // Never so far that the photo service would be paused.
        free: &|| {
            index::usage(archive::FILES_MNT)
                .map_or(0, |(size, free)| free.saturating_sub(index::reserve(size)))
        },
        cancel: &CANCEL,
        close: &CLOSE,
        say: &mut |at| {
            update(|j| j.at = at);
            line.bytes(at.bytes, at.all_bytes);
        },
        at: At::default(),
        again,
    };
    let mut res = w.run();
    if res == Err(End::Asked) && DROP.load(Ordering::Relaxed) {
        // Originals whose copies are safe still go; the rest of the plan is
        // dropped.
        let _ = l.write(&l.dropped(), &true);
        CANCEL.store(false, Ordering::Relaxed);
        res = w.run().and(Err(End::Asked));
    }
    let at = w.at;
    // Numbers only: this log is outside the folder.
    eprintln!(
        "alpd: secret folder: {} of {} files moved, {} not, {} lost, {}",
        at.files.saturating_sub(at.failed + at.lost),
        at.all_files,
        at.failed,
        at.lost,
        if res.is_ok() { "done" } else { "stopped" }
    );
    end(res.as_ref().err().map(why));
    match res {
        Ok(()) => line.done(),
        Err(End::Asked) => line.stopped(),
        Err(_) => line.failed(),
    }
}

fn why(e: &End) -> (&'static str, String) {
    match e {
        End::Asked => (
            "secret.move_stopped",
            "Stopped. The files that were not moved are still in your archive.".into(),
        ),
        End::Full(more) => (
            "secret.move_full",
            format!(
                "Your archive needs {} GB more free room to move the rest.",
                more.div_ceil(1_000_000_000).max(1)
            ),
        ),
        End::Gallery(e) => {
            eprintln!("alpd: secret folder: the photo service did not delete: {e}");
            (
                "secret.move_gallery",
                "The copies are in the Secret folder, but the gallery still has some of the originals. They are deleted the next time you open the folder.".into(),
            )
        }
        End::NoGallery(e) => {
            eprintln!("alpd: secret folder: the photo service does not answer: {e}");
            (
                "secret.move_no_gallery",
                "The gallery does not answer now. The files that were not moved are still in your archive. Go on in a few minutes.".into(),
            )
        }
        End::Disk(e) => {
            eprintln!("alpd: secret folder: move: {e}");
            (
                "secret.move_failed",
                "The archive could not be written. No file was lost: what was not moved is still in your archive.".into(),
            )
        }
    }
}

/// Ask the gallery for moved photos that a phone sent again. In the
/// background, with the folder open.
pub fn look_for_returned(hold: Hold) {
    std::thread::spawn(move || {
        let _hold = hold;
        let (sums, left) = (lists().sums(), lists().left());
        if !sums.exists() && !left.exists() {
            return;
        }
        let line = crate::work::begin(crate::work::Kind::FileList);
        let half = |id: &str| {
            Ok(match immich::asset(id).map_err(|f| f.message)? {
                None => Half::Gone,
                Some(_) => Half::Alone,
            })
        };
        match swept(
            &left,
            Path::new(immich::ORIGINALS),
            Path::new(immich::PICTURES),
            &half,
            &CANCEL_LOOK,
        ) {
            Ok(0) => {}
            Ok(n) => eprintln!("alpd: secret folder: {n} files the photo service left are deleted"),
            Err(e) => eprintln!(
                "alpd: secret folder: what the photo service left: {}",
                e.kind()
            ),
        }
        match returned(&sums, &places(), &mut |s| {
            immich::have(s).map_err(|f| f.message)
        }) {
            Ok(found) => {
                *back() = found;
                line.done();
            }
            // It asks again at the next opening.
            Err(e) => {
                eprintln!("alpd: secret folder: the gallery was not asked: {e}");
                line.failed();
            }
        }
    });
}

/// Asks the gallery which of these it has ([`immich::have`]).
type Have<'a> = &'a mut dyn FnMut(&[String]) -> Result<Vec<(String, String)>, String>;

/// The files of the list `sums` that the gallery has again, and that are
/// still in the folder: one that was deleted or lost there since is no
/// second copy, but the only one.
fn returned(sums: &Path, p: &Places, have: Have) -> Result<Vec<Back>, String> {
    let Ok(f) = fs::File::open(sums) else {
        return Ok(Vec::new());
    };
    let mut catalog = Catalog::open(&p.catalog).map_err(|e| e.to_string())?;
    let mut lines = read_sums(f);
    let mut found = Vec::new();
    loop {
        let some: HashMap<String, (String, u64)> = lines
            .by_ref()
            .take(500)
            .collect::<Result<_, _>>()
            .map_err(|e| e.to_string())?;
        if some.is_empty() || CANCEL_LOOK.load(Ordering::Relaxed) {
            return Ok(found);
        }
        let ask: Vec<String> = some.keys().cloned().collect();
        for (sum, id) in have(&ask)? {
            if let Some((sha256, size)) = some.get(&sum)
                && catalog
                    .find(&p.archive, sha256, *size)
                    .is_ok_and(|all| !all.is_empty())
            {
                found.push(Back {
                    id,
                    sha256: sha256.clone(),
                    size: *size,
                });
            }
        }
    }
}

/// The lines of [`Lists::sums`]: SHA-1, and SHA-256 with the size.
fn read_sums(f: fs::File) -> impl Iterator<Item = std::io::Result<(String, (String, u64))>> {
    BufReader::new(f.take(4 << 30)).lines().filter_map(|l| {
        let l = match l {
            Ok(l) => l,
            Err(e) => return Some(Err(e)),
        };
        let mut w = l.split(' ');
        let (a, b, n) = (w.next()?, w.next()?, w.next()?.parse::<u64>().ok()?);
        (a.len() == 40 && b.len() == 64).then(|| Ok((a.to_string(), (b.to_string(), n))))
    })
}

/// Delete the photos that came back from the gallery, for good, beside. When
/// it fails, they show again.
pub fn delete_returned(hold: Hold) {
    std::thread::spawn(move || {
        let _hold = hold;
        let line = crate::work::begin(crate::work::Kind::DeleteFiles);
        match delete_those() {
            Ok(n) => {
                eprintln!("alpd: secret folder: {n} photos that came back were deleted");
                line.done();
            }
            Err(f) => {
                eprintln!("alpd: secret folder: they were not deleted: {}", f.message);
                line.failed();
            }
        }
    });
}

/// Every one is read in the folder first, and so is the moving half that
/// would go with it.
fn delete_those() -> Result<usize, Fail> {
    let all = std::mem::take(&mut *back());
    let res = safe_to_delete(&all, &lists().sums(), &places(), &CANCEL_LOOK, &mut |id| {
        immich::asset(id).ok().flatten()
    })
    .and_then(|ids| {
        // Nor does one that came back stay behind Home.
        homephotos::left(&HashSet::new(), &ids.iter().cloned().collect())
            .map_err(|_| Fail::new("internal", "The photos were not deleted. Please try again."))?;
        immich::delete_assets(&ids).map(|()| ids)
    });
    let ids = match res {
        Ok(i) => i,
        Err(f) => {
            // They show again.
            *back() = all;
            return Err(f);
        }
    };
    let n = ids.len();
    let gone: HashSet<String> = ids.into_iter().collect();
    if let Err(e) = Real::list().without(&gone) {
        eprintln!("alpd: secret folder: the gallery's list: {}", e.kind());
    }
    Ok(n)
}

/// The ids whose every file the folder has, read from it now. `ask`: what
/// the photo service has of an id; `None`: not known, so it stays.
fn safe_to_delete(
    all: &[Back],
    sums: &Path,
    p: &Places,
    cancel: &AtomicBool,
    ask: &mut dyn FnMut(&str) -> Option<immich::Asset>,
) -> Result<Vec<String>, Fail> {
    let bad = || Fail::new("secret.failed", "The Secret folder could not be read.");
    let mut catalog = Catalog::open(&p.catalog).map_err(|_| bad())?;
    // Each with its moving half's SHA-1, where it has one.
    let mut look: Vec<(&Back, Option<String>)> = Vec::new();
    for b in all {
        let Some(a) = ask(&b.id) else { continue };
        match a.live {
            None => look.push((b, None)),
            Some(l) => {
                if let Some(v) = ask(&l).filter(|v| v.sum.len() == 40) {
                    look.push((b, Some(v.sum)));
                }
            }
        }
    }
    let halves: HashSet<&str> = look.iter().filter_map(|(_, h)| h.as_deref()).collect();
    let mut known: HashMap<String, (String, u64)> = HashMap::new();
    if !halves.is_empty() {
        let f = fs::File::open(sums).map_err(|_| bad())?;
        for l in read_sums(f) {
            let (sha1, what) = l.map_err(|_| bad())?;
            if halves.contains(sha1.as_str()) {
                known.insert(sha1, what);
            }
        }
    }
    let mut ids = Vec::new();
    for (b, half) in &look {
        let mut need = vec![(b.sha256.clone(), b.size)];
        if let Some(h) = half {
            let Some(w) = known.get(h) else { continue };
            need.push(w.clone());
        }
        let mut ok = true;
        for (sha256, size) in need {
            let mut here = false;
            for at in catalog.find(&p.archive, &sha256, size).unwrap_or_default() {
                match same_as(&p.archive, &at, size, &sha256, cancel) {
                    Ok(true) => {
                        here = true;
                        break;
                    }
                    Ok(false) => {}
                    Err(_) => {
                        return Err(Fail::new(
                            "secret.move_stopped",
                            "Stopped. Nothing was deleted.",
                        ));
                    }
                }
            }
            ok = ok && here;
        }
        if ok {
            ids.push(b.id.clone());
        }
    }
    Ok(ids)
}

/// `state.secret.move`, only while the folder is open.
pub fn json() -> Value {
    let returned = back().len();
    let g = job();
    let Some(j) = g.as_ref() else {
        return json!({"phase": "none", "returned": returned});
    };
    let moved = j.at.bytes.saturating_sub(j.before);
    let left = (j.phase == Phase::Running && moved > 0)
        .then(|| moved / j.started.elapsed().as_secs().max(1))
        .filter(|s| *s > 0)
        .map(|s| j.at.all_bytes.saturating_sub(j.at.bytes) / s);
    json!({
        "phase": match j.phase {
            Phase::Running => "running",
            Phase::Done => "done",
            Phase::Stopped => "stopped",
        },
        "files": j.at.files, "all_files": j.at.all_files,
        "bytes": j.at.bytes, "all_bytes": j.at.all_bytes, "failed": j.at.failed,
        "lost": j.at.lost,
        "seconds_left": left,
        "returned": returned,
        "error": j.why.as_ref().map(|(k, m)| json!({"key": k, "message": m})),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The archive's side, on folders of the test.
    struct Fake {
        files: PathBuf,
        store: PathBuf,
        /// Id and place in the store of what the photo service has.
        has: Vec<(String, PathBuf)>,
        /// Id of an imported file.
        imported: Vec<(PathBuf, String)>,
        broken: bool,
        /// It answers no question.
        silent: bool,
        deleted: Vec<String>,
        forgot: (usize, usize),
        /// What is behind Home no more, and whether all of it was still
        /// there at that moment.
        hidden: Vec<String>,
        hid_first: bool,
    }

    impl From for Fake {
        fn roots(&self) -> (&Path, &Path) {
            (&self.files, &self.store)
        }
        fn half(&self, id: &str) -> Result<Half, String> {
            if self.silent {
                return Err("no answer".into());
            }
            Ok(match id {
                _ if self.deleted.iter().any(|d| d == id) => Half::Gone,
                "c" => Half::With("half".into()),
                _ => Half::Alone,
            })
        }
        fn settle(&self) -> Result<(), String> {
            Ok(())
        }
        fn live(&self, id: &str) -> Option<(String, PathBuf)> {
            (id == "half").then(|| ("X.MOV".into(), "upload/half.mov".into()))
        }
        fn ids(&mut self, at: &HashSet<PathBuf>) -> Result<Vec<String>, String> {
            Ok(self
                .imported
                .iter()
                .filter(|(p, _)| at.contains(p))
                .map(|(_, i)| i.clone())
                .collect())
        }
        fn delete(&mut self, ids: &[String]) -> Result<(), String> {
            if self.broken {
                return Err("no answer".into());
            }
            for i in ids {
                for (_, p) in self.has.iter().filter(|(x, _)| x == i) {
                    let _ = fs::remove_file(self.store.join(p));
                }
                self.deleted.push(i.clone());
            }
            Ok(())
        }
        fn hide(&mut self, at: &HashSet<PathBuf>, ids: &HashSet<String>) -> std::io::Result<()> {
            for p in at {
                let gone = p.ends_with("GONE.JPG") || self.files.join(p).exists();
                self.hid_first &= gone;
                self.hidden.push(p.display().to_string());
            }
            self.hid_first &= !ids.iter().any(|i| self.deleted.contains(i));
            self.hidden.extend(ids.iter().cloned());
            Ok(())
        }
        fn forget(&mut self, at: &HashSet<PathBuf>, ids: &HashSet<String>) -> std::io::Result<()> {
            self.forgot = (at.len(), ids.len());
            Ok(())
        }
    }

    struct Test {
        d: PathBuf,
        l: Lists,
        to: Places,
        from: Fake,
        cancel: AtomicBool,
        close: AtomicBool,
        room: u64,
    }

    fn put(at: PathBuf, body: &str) {
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        fs::write(at, body).unwrap();
    }

    impl Test {
        fn new(name: &str) -> Self {
            let d = std::env::temp_dir().join(format!("alp-move-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&d);
            let (files, store) = (d.join("archive"), d.join("store"));
            put(files.join("Cameras/Canon/2024/2024-01/A.JPG"), "aaa");
            put(files.join("Cameras/Canon/2024/2024-01/B.JPG"), "bbbb");
            put(store.join("upload/c.heic"), "ccccc");
            put(store.join("upload/half.mov"), "moving");
            let to = Places {
                source: PathBuf::new(),
                archive: d.join("in/files"),
                notes: d.join("in/alp"),
                catalog: d.join("in/alp/files.catalog"),
                owner: None,
                settle: || Ok(()),
                now: |_| {},
                sent: import::Sent::NONE,
            };
            fs::create_dir_all(&to.archive).unwrap();
            fs::create_dir_all(&to.notes).unwrap();
            Self {
                l: Lists {
                    dir: to.notes.clone(),
                },
                to,
                from: Fake {
                    files,
                    store,
                    has: vec![
                        ("c".into(), "upload/c.heic".into()),
                        ("c".into(), "upload/half.mov".into()),
                    ],
                    imported: vec![("Cameras/Canon/2024/2024-01/A.JPG".into(), "a-id".into())],
                    broken: false,
                    silent: false,
                    deleted: Vec::new(),
                    forgot: (0, 0),
                    hidden: Vec::new(),
                    hid_first: true,
                },
                cancel: AtomicBool::new(false),
                close: AtomicBool::new(false),
                room: 1 << 40,
                d,
            }
        }

        fn plan(&self) -> At {
            let f =
                |key: Key, name: &str, size: u64, store: Option<&str>, live: Option<&str>| File {
                    device: "Phone / one".into(),
                    store: store.map(Into::into),
                    live: live.map(Into::into),
                    ..File::new(key, name, size, Day::parse("2024-01-05"))
                };
            let at = |n: &str| Key::Archive(Path::new("Cameras/Canon/2024/2024-01").join(n));
            plan(&self.l, &mut |say| {
                say(f(at("A.JPG"), "A.JPG", 3, None, None));
                say(f(at("B.JPG"), "B.JPG", 4, None, None));
                say(f(
                    Key::Gallery("c".into()),
                    "IMG_1.HEIC",
                    5,
                    Some("upload/c.heic"),
                    Some("half"),
                ));
                say(f(at("GONE.JPG"), "GONE.JPG", 9, None, None));
                Ok(())
            })
            .unwrap()
        }

        fn run(&mut self) -> (Result<(), End>, At) {
            let room = self.room;
            let mut w = Work {
                l: &self.l,
                to: &self.to,
                from: &mut self.from,
                free: &|| room,
                cancel: &self.cancel,
                close: &self.close,
                say: &mut |_| {},
                at: At::default(),
                again: true,
            };
            let r = w.run();
            (r, w.at)
        }

        fn inside(&self, rel: &str) -> Option<String> {
            fs::read_to_string(self.to.archive.join(rel)).ok()
        }

        fn outside(&self, n: &str) -> bool {
            self.from
                .files
                .join("Cameras/Canon/2024/2024-01")
                .join(n)
                .exists()
        }
    }

    impl Drop for Test {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.d);
        }
    }

    const PHONE: &str = "Phones/Phone one/2024/2024-01";

    #[test]
    fn everything_goes_in_and_leaves_the_archive() {
        let mut t = Test::new("all");
        assert_eq!((t.plan().all_files, t.plan().all_bytes), (4, 21));
        let (r, at) = t.run();
        assert_eq!(r, Ok(()));
        assert_eq!((at.files, at.failed), (4, 1), "one was not there");
        let c = "Cameras/Canon/2024/2024-01";
        assert_eq!(t.inside(&format!("{c}/A.JPG")).unwrap(), "aaa");
        assert_eq!(t.inside(&format!("{c}/B.JPG")).unwrap(), "bbbb");
        assert_eq!(t.inside(&format!("{PHONE}/IMG_1.HEIC")).unwrap(), "ccccc");
        // The moving half beside its photo, under its name.
        assert_eq!(t.inside(&format!("{PHONE}/IMG_1.mov")).unwrap(), "moving");
        assert!(!t.outside("A.JPG") && !t.outside("B.JPG"));
        assert!(!t.from.store.join("upload/c.heic").exists());
        // The imported photo leaves the gallery too.
        t.from.deleted.sort();
        assert_eq!(t.from.deleted, ["a-id", "c"]);
        assert_eq!(t.from.forgot, (2, 2));
        // None of them stays behind Home, and that is settled before the
        // first one is deleted.
        for x in [&format!("{c}/A.JPG"), &format!("{c}/B.JPG"), "a-id", "c"] {
            assert!(t.from.hidden.iter().any(|h| h == x), "{x}");
        }
        assert!(t.from.hid_first);
        // All four are on the folder's own list, and no plan is left.
        assert_eq!(Catalog::open(&t.to.catalog).unwrap().len(), 4);
        for p in [t.l.plan(), t.l.at(), t.l.lot(), t.l.names()] {
            assert!(!p.exists(), "{}", p.display());
        }
        // SHA-1 of all: a phone can have any of them.
        let sums = fs::read_to_string(t.l.sums()).unwrap();
        assert_eq!(sums.lines().filter(|l| l.len() > 100).count(), 4);
    }

    #[test]
    fn a_gallery_that_does_not_answer_loses_nothing_and_goes_on_later() {
        let mut t = Test::new("broken");
        t.plan();
        t.from.broken = true;
        assert!(matches!(t.run().0, Err(End::Gallery(_))));
        assert!(t.from.store.join("upload/c.heic").exists());
        assert!(t.inside(&format!("{PHONE}/IMG_1.HEIC")).is_some());
        assert!(t.l.lot().exists() && t.l.plan().exists());
        // The next time only the rest is done: the originals go.
        t.from.broken = false;
        let (r, at) = t.run();
        assert_eq!((r, at.files), (Ok(()), 4));
        assert!(!t.from.store.join("upload/c.heic").exists());
        assert_eq!(Catalog::open(&t.to.catalog).unwrap().len(), 4);
    }

    #[test]
    fn a_copy_that_is_damaged_after_a_power_cut_keeps_its_original() {
        let mut t = Test::new("cut");
        t.plan();
        t.from.broken = true;
        let _ = t.run();
        // The lot's list is safe, but this copy is not what was written.
        put(t.to.archive.join(PHONE).join("IMG_1.mov"), "movinG");
        t.from.broken = false;
        let (r, at) = t.run();
        assert_eq!(r, Ok(()));
        assert_eq!(at.failed, 2);
        // Both halves of the live photo stay.
        assert!(t.from.store.join("upload/c.heic").exists());
        assert!(!t.from.deleted.contains(&"c".to_string()));
    }

    #[test]
    fn a_file_that_changed_after_it_was_copied_stays() {
        let t = Test::new("changed");
        let f = Path::new("Cameras/Canon/2024/2024-01/A.JPG");
        let m = fs::metadata(t.from.files.join(f)).unwrap();
        let was = (m.len(), m.mtime(), m.mtime_nsec());
        assert!(!remove(&t.from.files, f, (4, was.1, was.2)).unwrap());
        assert!(t.outside("A.JPG"));
        assert!(remove(&t.from.files, f, was).unwrap());
        assert!(!t.outside("A.JPG"));
        // Again after a power cut: it is gone, and that is right.
        assert!(remove(&t.from.files, f, was).unwrap());
        // An archive that is not there says nothing about its files.
        fs::remove_dir_all(&t.from.files).unwrap();
        fs::create_dir_all(&t.from.files).unwrap();
        assert!(remove(&t.from.files, f, was).is_err());
    }

    #[test]
    fn a_full_archive_or_a_stop_leaves_the_rest_where_it_is() {
        let mut t = Test::new("stop");
        t.plan();
        t.room = KEEP_FREE + 3;
        let (r, at) = t.run();
        assert!(matches!(r, Err(End::Full(_))), "{r:?}");
        assert_eq!(at.files, 1);
        assert!(!t.outside("A.JPG") && t.outside("B.JPG"));
        t.cancel.store(true, Ordering::Relaxed);
        t.room = 1 << 40;
        assert_eq!(t.run().0, Err(End::Asked));
        assert!(t.outside("B.JPG"));
        // Stopped for good: the lists go, the files stay.
        t.l.write(&t.l.dropped(), &true).unwrap();
        assert_eq!(t.run().0, Ok(()));
        assert!(t.outside("B.JPG") && !t.l.plan().exists() && !t.l.dropped().exists());
    }

    #[test]
    fn a_link_in_the_archive_is_never_followed() {
        let t = Test::new("link");
        put(t.d.join("else/A.JPG"), "aaa");
        std::os::unix::fs::symlink(t.d.join("else"), t.from.files.join("Cameras/Link")).unwrap();
        let m = fs::metadata(t.d.join("else/A.JPG")).unwrap();
        let was = (m.len(), m.mtime(), m.mtime_nsec());
        let _ = remove(&t.from.files, Path::new("Cameras/Link/A.JPG"), was);
        assert!(t.d.join("else/A.JPG").exists());
    }
    #[test]
    fn a_photo_that_came_back_is_a_copy_only_while_ours_is_there() {
        let mut t = Test::new("back");
        t.plan();
        t.run().0.unwrap();
        // The gallery has everything it is asked for.
        let mut all = |s: &[String]| Ok(s.iter().map(|x| (x.clone(), format!("id-{x}"))).collect());
        CANCEL_LOOK.store(false, Ordering::Relaxed);
        assert_eq!(returned(&t.l.sums(), &t.to, &mut all).unwrap().len(), 4);
        // Deleted in the folder since: the gallery's is the only one now.
        fs::remove_file(t.to.archive.join(PHONE).join("IMG_1.HEIC")).unwrap();
        let left = returned(&t.l.sums(), &t.to, &mut all).unwrap();
        assert_eq!(left.len(), 3);
        assert!(left.iter().all(|b| b.size != 5));
        let mut none = |_: &[String]| Err("no answer".to_string());
        assert!(returned(&t.l.sums(), &t.to, &mut none).is_err());
    }

    #[test]
    fn a_photo_that_came_back_with_a_moving_half_we_lack_stays() {
        let mut t = Test::new("half");
        t.plan();
        t.run().0.unwrap();
        let sum = |body: &str| {
            use bitcoin_hashes::{Hash, sha1};
            sha1::Hash::hash(body.as_bytes()).to_string()
        };
        let mut all = |s: &[String]| Ok(s.iter().map(|x| (x.clone(), x.clone())).collect());
        CANCEL_LOOK.store(false, Ordering::Relaxed);
        let back = returned(&t.l.sums(), &t.to, &mut all).unwrap();
        let a = sum("aaa");
        let go = |half: &str| {
            let asset = |sum: String, live: Option<&str>| {
                Some(immich::Asset {
                    sum,
                    live: live.map(Into::into),
                })
            };
            safe_to_delete(&back, &t.l.sums(), &t.to, &t.cancel, &mut |id| match id {
                "v" => asset(sum(half), None),
                x if x == a => asset(a.clone(), Some("v")),
                x if x == sum("bbbb") => asset(x.into(), None),
                // Not known: it stays.
                _ => None,
            })
            .unwrap()
        };
        assert_eq!(go("another video"), [sum("bbbb")]);
        let mut both = go("moving");
        both.sort();
        let mut want = [a.clone(), sum("bbbb")];
        want.sort();
        assert_eq!(both, want);
        // A stop deletes nothing.
        t.cancel.store(true, Ordering::Relaxed);
        assert!(
            safe_to_delete(&back, &t.l.sums(), &t.to, &t.cancel, &mut |x| {
                Some(immich::Asset {
                    sum: x.into(),
                    live: None,
                })
            })
            .is_err()
        );
    }

    #[test]
    fn a_half_that_came_after_the_copy_keeps_its_photo() {
        let mut t = Test::new("later");
        // The lot knows one file of `c`, the photo service has two by now.
        let lot = Lot {
            upto: 1,
            at: At {
                files: 1,
                all_files: 1,
                ..At::default()
            },
            pairs: vec![Pair {
                at: None,
                was: (0, 0, 0),
                id: Some("c".into()),
                store: None,
                copy: "x".into(),
                size: 0,
                sha256: String::new(),
            }],
        };
        let mut w = Work {
            l: &t.l,
            to: &t.to,
            from: &mut t.from,
            free: &|| 1 << 40,
            cancel: &t.cancel,
            close: &t.close,
            say: &mut |_| {},
            at: At::default(),
            again: false,
        };
        w.originals(&lot, false).unwrap();
        assert_eq!(w.at.failed, 1);
        assert!(t.from.deleted.is_empty());
        // Not known is not "it has none".
        t.from.silent = true;
        let mut w = Work {
            l: &t.l,
            to: &t.to,
            from: &mut t.from,
            free: &|| 1 << 40,
            cancel: &t.cancel,
            close: &t.close,
            say: &mut |_| {},
            at: At::default(),
            again: false,
        };
        assert!(matches!(w.originals(&lot, false), Err(End::Gallery(_))));
        assert!(t.from.deleted.is_empty());
    }

    #[test]
    fn a_gallery_that_is_not_up_yet_does_not_use_up_the_plan() {
        let mut t = Test::new("silent");
        t.plan();
        t.from.silent = true;
        let (r, at) = t.run();
        assert!(matches!(r, Err(End::NoGallery(_))), "{r:?}");
        // What was before it is moved, and the rest waits.
        assert_eq!((at.files, at.failed), (2, 0));
        assert!(t.l.plan().exists() && !t.outside("B.JPG"));
        t.from.silent = false;
        let (r, at) = t.run();
        assert_eq!((r, at.files, at.failed), (Ok(()), 4, 1));
        assert_eq!(t.from.deleted.len(), 2);
    }

    #[test]
    fn a_stop_leaves_no_file_in_both_places() {
        let mut t = Test::new("both");
        t.plan();
        // The person stops it after the first file.
        let (l, to, cancel) = (&t.l, &t.to, &t.cancel);
        let mut w = Work {
            l,
            to,
            from: &mut t.from,
            free: &|| 1 << 40,
            cancel,
            close: &t.close,
            say: &mut |at: At| {
                if at.files == 1 {
                    cancel.store(true, Ordering::Relaxed);
                }
            },
            at: At::default(),
            again: false,
        };
        assert_eq!(w.run(), Err(End::Asked));
        assert!(t.inside("Cameras/Canon/2024/2024-01/A.JPG").is_some());
        assert!(!t.outside("A.JPG") && t.outside("B.JPG"));
        assert!(!t.l.lot().exists());
    }

    #[test]
    fn a_line_without_a_file_does_not_stay() {
        let mut t = Test::new("lines");
        // The power went between the line and the file's name.
        let mut c = Catalog::open(&t.to.catalog).unwrap();
        c.keep().unwrap();
        fs::write(
            &t.to.catalog,
            format!(
                "{} 3 2024-01-05 Cameras/Canon/2024/2024-01/A.JPG\n",
                "0".repeat(64)
            ),
        )
        .unwrap();
        t.plan();
        t.run().0.unwrap();
        let mut n = 0;
        Catalog::each(&t.to.catalog, &mut |_, _, p| {
            n += usize::from(p.ends_with("A.JPG"));
        })
        .unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn what_was_there_before_stays_on_the_list() {
        let mut t = Test::new("before");
        // Files of an earlier move, and then one line that the power cut
        // left without its file.
        let line =
            |sum: char, at: &str| format!("{} 3 2024-01-05 {at}\n", sum.to_string().repeat(64));
        let old = ["Other/one.jpg", "Other/two.jpg"];
        fs::create_dir_all(t.to.archive.join("Other")).unwrap();
        for o in old {
            fs::write(t.to.archive.join(o), "old").unwrap();
        }
        let list: String = [
            line('a', old[0]),
            line('b', old[1]),
            line('c', "Other/never.jpg"),
            // The same file twice: the last line is the right one.
            line('d', old[1]),
        ]
        .concat();
        fs::write(&t.to.catalog, list).unwrap();
        t.plan();
        t.run().0.unwrap();
        let text = fs::read_to_string(&t.to.catalog).unwrap();
        let count = |w: &str| text.lines().filter(|l| l.contains(w)).count();
        assert_eq!((count(old[0]), count(old[1])), (1, 1));
        assert_eq!((count("never.jpg"), count(&"d".repeat(64))), (0, 1));
    }

    #[test]
    fn what_the_photo_service_left_goes_too() {
        let mut t = Test::new("left");
        t.plan();
        t.run().0.unwrap();
        // The power went after it said yes: its files are there again.
        let id = "abcd-1";
        // A half that another photo still uses is asked about by its own id.
        let small = t.d.join("pictures/thumbs/me/ab/cd/abcd-1_thumbnail.webp");
        let other = t.d.join("pictures/thumbs/me/ab/cd/abcd-12_thumbnail.webp");
        put(t.from.store.join("upload/c.heic"), "ccccc");
        put(small.clone(), "small");
        put(other.clone(), "small");
        let text = fs::read_to_string(t.l.left()).unwrap();
        assert!(text.contains("c upload/c.heic") && text.contains("half upload/half.mov"));
        t.l.append(&t.l.left(), &format!("{id}\n")).unwrap();
        let sweep = |has: Result<Half, String>| {
            swept(
                &t.l.left(),
                &t.from.store,
                &t.d.join("pictures"),
                &|_| has.clone(),
                &AtomicBool::new(false),
            )
            .unwrap()
        };
        // The photo service does not run: its folders are not even there.
        assert_eq!(
            swept(
                &t.l.left(),
                &t.from.store,
                &t.d.join("nothing"),
                &|_| Ok(Half::Gone),
                &AtomicBool::new(false)
            )
            .unwrap(),
            0
        );
        assert!(t.l.left().exists());
        // It does not answer, or has the photo: nothing is deleted.
        assert_eq!(sweep(Err("no answer".into())), 0);
        assert_eq!(sweep(Ok(Half::Alone)), 0);
        assert!(t.from.store.join("upload/c.heic").exists() && small.exists());
        assert_eq!(sweep(Ok(Half::Gone)), 2);
        assert!(!t.from.store.join("upload/c.heic").exists() && !small.exists());
        assert!(other.exists());
        assert!(!t.l.left().exists(), "nothing is left to look for");
    }

    #[test]
    fn the_halves_of_a_live_photo_keep_one_number() {
        let mut t = Test::new("halves");
        t.plan();
        let device = fs::read_to_string(t.l.plan()).unwrap();
        let i: Item = device
            .lines()
            .filter_map(|l| serde_json::from_str::<Item>(l).ok())
            .find(|i| i.id.as_deref() == Some("c"))
            .unwrap();
        // Another photo has its name already.
        let day = Day::parse(i.day.as_deref().unwrap_or("1971-01-01")).unwrap();
        put(t.to.archive.join(i.folder(day)).join(&i.name), "other");
        t.run().0.unwrap();
        let text = fs::read_to_string(&t.to.catalog).unwrap();
        let stem = i.name.rsplit_once('.').unwrap().0;
        let of = |x: &str| {
            text.lines()
                .filter(|l| l.contains(&format!("{stem}%20(2).{x}")))
                .count()
        };
        assert_eq!(
            (of("HEIC") + of("heic"), of("mov") + of("MOV")),
            (1, 1),
            "{text}"
        );
    }

    #[test]
    fn neither_copy_nor_original_is_said_aloud() {
        let mut t = Test::new("lost");
        t.plan();
        t.from.broken = true;
        let _ = t.run();
        // This original went before the photo service failed, and now the
        // disk lost the copy.
        fs::remove_file(t.to.archive.join("Cameras/Canon/2024/2024-01/B.JPG")).unwrap();
        t.from.broken = false;
        let (r, at) = t.run();
        assert_eq!((r, at.lost, at.failed), (Ok(()), 1, 1));
    }

    #[test]
    fn a_folder_that_is_empty_now_goes_too() {
        let mut t = Test::new("empty");
        t.plan();
        t.run().0.unwrap();
        assert!(!t.from.files.join("Cameras/Canon").exists());
        assert!(t.from.files.join("Cameras").exists(), "the top one stays");
    }
}
