//! Imported photos deleted for good (ADR 0070). The photo service only reads
//! the folders they are in, so it forgets such a photo and leaves the file,
//! and its next look there brings it back. alpd notes which imported files
//! are in the recycle bin, and erases one only when the photo service no
//! longer has its item. Snapshots are not touched.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::fail::Fail;
use crate::gallerylist::Stamp;
use crate::immich::{self, Item};
use crate::marks::{Book, Swept};
use crate::{archive, clock, import, index, secret_move, whose};

const EVERY: Duration = Duration::from_secs(60);

/// A file as it was when its item was seen in the bin.
#[derive(Serialize, Deserialize, Clone)]
struct Noted {
    /// The item that shows this file (the moving half of a live photo has
    /// its own).
    id: String,
    at: PathBuf,
    was: (u64, i64, i64),
    /// Its ctime: any new file, and one an import found again, has another.
    #[serde(default)]
    changed: (i64, i64),
}

#[derive(Serialize, Deserialize, Default)]
struct Notes {
    /// The photo service's library of imports: another one is another
    /// gallery, and what it does not know says nothing.
    library: String,
    /// By the id of the item in the bin.
    items: BTreeMap<String, Vec<Noted>>,
    /// Newly noted: the disks these files came from must not skip them as
    /// "imported before" any more.
    #[serde(default)]
    tell: bool,
}

const NOTES: &str = "imports-bin";

fn notes_path() -> PathBuf {
    index::path("alp").join(NOTES)
}

/// The notes as a file, for who keeps what was made from them.
pub fn stamp(folder: &Path) -> Stamp {
    Stamp::of(&folder.join(NOTES))
}

/// The imported files whose photo is in the gallery's bin: Files shows them
/// there and nowhere else. `folder`: the index's.
pub fn binned(folder: &Path) -> std::io::Result<Arc<HashSet<PathBuf>>> {
    type Kept = Option<(PathBuf, Stamp, Arc<HashSet<PathBuf>>)>;
    static KEPT: Mutex<Kept> = Mutex::new(None);
    let now = stamp(folder);
    let mut kept = KEPT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((at, then, files)) = kept.as_ref()
        && (at.as_path(), then) == (folder, &now)
    {
        return Ok(files.clone());
    }
    let notes: Notes = match fs::read(folder.join(NOTES)) {
        Ok(b) => serde_json::from_slice(&b).unwrap_or_default(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Notes::default(),
        Err(e) => return Err(e),
    };
    let files = notes.items.into_values().flatten().map(|n| n.at).collect();
    let files = Arc::new(files);
    *kept = Some((folder.to_path_buf(), now, Arc::clone(&files)));
    Ok(files)
}

/// The gallery's database is about to be replaced.
pub(crate) fn clear() {
    let _ = fs::remove_file(notes_path());
}

/// alpd's tick.
pub fn tick() {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    {
        let mut last = LAST
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if last.is_some_and(|t| t.elapsed() < EVERY) {
            return;
        }
        *last = Some(Instant::now());
    }
    if let Err(f) = look() {
        eprintln!(
            "alpd: recycle bin: imported files not looked at: {}",
            f.message
        );
    }
    if !index::is_open() || !archive::is_open() {
        return;
    }
    match may_write().and_then(|one| erase(&one, &|_| false)) {
        Ok(s) if s.failed > 0 => {
            eprintln!("alpd: recycle bin: {} files were not deleted", s.failed);
        }
        Err(f) if f.key != "archive.busy" => eprintln!("alpd: recycle bin: {}", f.message),
        _ => {}
    }
    tidy_once();
}

/// The book of what the person said gets short again, once after a start: an
/// undo of this start needs what the book has too much.
fn tidy_once() {
    static DONE: AtomicBool = AtomicBool::new(false);
    if DONE.swap(true, Ordering::Relaxed) {
        return;
    }
    if let Err(e) = book().tidy() {
        eprintln!("alpd: files: what was said about them was not written anew: {e}");
    }
}

fn book() -> Book {
    Book::new(&index::path("alp"))
}

/// Held by who deletes files of the archive: an import or a move works with
/// the same lists.
pub struct Writing {
    _one: MutexGuard<'static, ()>,
}

/// An error while an import or a move works. Asked before anything is
/// deleted, so that it is all or nothing.
pub fn may_write() -> Result<Writing, Fail> {
    match import::WRITING.try_lock() {
        Ok(g) => Ok(Writing { _one: g }),
        Err(TryLockError::Poisoned(g)) => Ok(Writing {
            _one: g.into_inner(),
        }),
        Err(TryLockError::WouldBlock) => Err(Fail::new("archive.busy", "The archive is busy.")),
    }
}

/// Into alpd's own bin ([`crate::marks`]): files the photo service does not
/// have.
pub fn put(files: &[PathBuf]) -> std::io::Result<()> {
    if files.is_empty() {
        return Ok(());
    }
    book().bin(Path::new(archive::FILES_MNT), files, clock::synced())?;
    // A disk must not skip such a photo as "imported before" any more.
    import::forget_done(&index::path("alp/import"))
}

/// The gallery has these imported photos by now, with their ids: it gets
/// those that are in alpd's own bin into its own. One that an import found
/// again since is wanted, and leaves the bin instead. Which ones went.
pub fn hand_over(_: &Writing, photos: &[(PathBuf, String)]) -> Result<Vec<String>, Fail> {
    give(&book(), Path::new(archive::FILES_MNT), photos, &mut |ids| {
        immich::trash_assets(ids).map(|_| ())
    })
}

fn give(
    book: &Book,
    root: &Path,
    photos: &[(PathBuf, String)],
    trash: &mut dyn FnMut(&[String]) -> Result<(), Fail>,
) -> Result<Vec<String>, Fail> {
    let failed = |e: std::io::Error| immich::failed(e.to_string());
    let marks = book.load().map_err(failed)?;
    let (mut ids, mut out) = (Vec::new(), Vec::new());
    for (at, id) in photos {
        let Some(b) = marks.binned(at) else { continue };
        match b.still(root, at).map_err(failed)? {
            Some(true) => ids.push(id.clone()),
            Some(false) => {}
            // No file: the next erase forgets it.
            None => continue,
        }
        out.push(at.as_path());
    }
    if !ids.is_empty() {
        trash(&ids)?;
    }
    book.restore(out).map_err(failed)?;
    Ok(ids)
}

/// Deletes for good what alpd's own bin ([`crate::marks`]: documents, and
/// photos the gallery does not have) kept long enough, and what `also` names.
/// A clock that no network set may be years off: then nothing is old enough.
pub fn erase(_: &Writing, also: &dyn Fn(&Path) -> bool) -> Result<Swept, Fail> {
    if !index::is_open() || !archive::is_open() {
        return Err(Fail::new("archive.not_open", "Your archive is not ready."));
    }
    let failed = |e: std::io::Error| {
        eprintln!("alpd: recycle bin: not everything was deleted: {e}");
        Fail::new(
            "files.not_deleted",
            "Not everything could be deleted. What is left is still in the recycle bin.",
        )
    };
    let book = book();
    if book.load().map_err(failed)?.bin().next().is_none() {
        return Ok(Swept::default());
    }
    let root = Path::new(archive::FILES_MNT);
    let now = clock::synced().then(whose::unix_now);
    let swept = book
        .sweep(root, now, also, &mut |at, was| {
            secret_move::remove(root, at, was)
        })
        .map_err(failed)?;
    if !swept.gone.is_empty() {
        secret_move::forget_files(&swept.gone, &HashSet::new()).map_err(failed)?;
    }
    Ok(swept)
}

/// Note what is in the bin, and erase what was in it and is gone for good.
/// Called before the bin is emptied (an error: do not empty it), and by
/// [`tick`]. What cannot be asked or seen stays.
pub fn look() -> Result<(), Fail> {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !index::is_open() || !archive::is_open() {
        return Ok(());
    }
    look_now().map_err(|e| {
        eprintln!("alpd: recycle bin: {}", e.message);
        Fail::new(
            "gallery.bin_not_noted",
            "The recycle bin was not emptied: the photo service did not answer about every photo in it. Please try again.",
        )
    })
}

fn look_now() -> Result<(), Fail> {
    if crate::immich_restore::pending() || !immich::ping() {
        return Err(immich::failed("the photo service is not ready"));
    }
    let Some(library) = immich::imports_library_id()? else {
        clear();
        return Ok(());
    };
    let places = Where {
        notes: &notes_path(),
        root: Path::new(archive::FILES_MNT),
        pictures: Path::new(immich::PICTURES),
        imports: &index::path("alp/import"),
        writing: &import::WRITING,
    };
    sweep(
        &places,
        &library,
        &immich::binned()?,
        &mut immich::item,
        &mut immich::binned_after,
        &mut secret_move::forget_files,
    )
    .map_err(|e| immich::failed(e.to_string()))
}

/// Only what the service reads from the archive's own Cameras folder.
/// `Ok(None)`: not one of those, or not there.
fn noted(root: &Path, id: &str, item: &Item) -> std::io::Result<Option<Noted>> {
    let Some(at) = item.at.clone().filter(|p| p.starts_with("Cameras")) else {
        return Ok(None);
    };
    match import::open_file(root, &at).and_then(|f| f.metadata()) {
        Ok(m) => Ok(Some(Noted {
            id: id.to_string(),
            was: (m.len(), m.mtime(), m.mtime_nsec()),
            changed: (m.ctime(), m.ctime_nsec()),
            at,
        })),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn save(at: &Path, notes: &Notes) -> std::io::Result<()> {
    let dir = at.parent().unwrap_or(Path::new("/"));
    fs::create_dir_all(dir)?;
    let bytes = serde_json::to_vec(notes)?;
    if fs::read(at).is_ok_and(|old| old == bytes) {
        return Ok(());
    }
    let new = at.with_extension("new");
    let mut f = fs::File::create(&new)?;
    f.write_all(&bytes)?;
    f.sync_all()?;
    fs::rename(&new, at)?;
    fs::File::open(dir)?.sync_all()
}

type Ask<'a> = dyn FnMut(&str) -> Result<Option<Item>, Fail> + 'a;
/// [`immich::binned_after`].
type Since<'a> = dyn FnMut(&str, i64) -> Result<bool, Fail> + 'a;
type Forget<'a> = dyn FnMut(&HashSet<PathBuf>, &HashSet<String>) -> std::io::Result<()> + 'a;

struct Where<'a> {
    notes: &'a Path,
    root: &'a Path,
    /// Where the service keeps its own pictures of an item.
    pictures: &'a Path,
    /// The notes about every disk that was imported.
    imports: &'a Path,
    writing: &'a Mutex<()>,
}

/// `bin`: the ids in the bin now. An item is gone only when the service says
/// so and keeps no pictures of it (a locked item is not shown to alpd's key,
/// but keeps its pictures). An error when not every item could be noted, after
/// the rest is done.
fn sweep(
    w: &Where,
    library: &str,
    bin: &[String],
    ask: &mut Ask,
    since: &mut Since,
    forget: &mut Forget,
) -> std::io::Result<()> {
    let mut notes: Notes = fs::read(w.notes)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .filter(|n: &Notes| n.library == library)
        .unwrap_or_default();
    notes.library = library.to_string();
    let mut missed = None;
    for id in bin {
        if notes.items.contains_key(id) {
            continue;
        }
        match note(w.root, id, ask, since) {
            Ok(Some(files)) => {
                notes.tell |= !files.is_empty();
                notes.items.insert(id.clone(), files);
            }
            Ok(None) => {}
            Err(e) => missed = Some(e),
        }
    }
    let all = |missed: Option<std::io::Error>| missed.map_or(Ok(()), Err);
    // Lasting before anything is erased, and before the bin is emptied.
    save(w.notes, &notes)?;
    // Not while an import or a move works: they write the lists, and an
    // import is still saying what the archive has already.
    let _writing = match w.writing.try_lock() {
        Ok(g) => g,
        Err(TryLockError::Poisoned(g)) => g.into_inner(),
        Err(TryLockError::WouldBlock) => return all(missed),
    };
    // From the bin on, not from the erase on: a disk that skips a photo in the
    // bin says "imported before", and may be wiped before the bin is emptied.
    if notes.tell {
        import::forget_done(w.imports)?;
        notes.tell = false;
        save(w.notes, &notes)?;
    }
    // Where the pictures cannot be seen, nothing is known to be gone.
    if !w.pictures.join("thumbs").is_dir() {
        return all(missed);
    }
    let gone = |ask: &mut Ask, id: &str| {
        matches!(ask(id), Ok(None)) && secret_move::pictures_of(w.pictures, id).is_empty()
    };
    let in_bin: HashSet<&String> = bin.iter().collect();
    let left: Vec<String> = notes
        .items
        .keys()
        .filter(|id| !in_bin.contains(id))
        .cloned()
        .collect();
    let (mut at, mut ids) = (HashSet::new(), HashSet::new());
    for id in left {
        if !gone(ask, &id) {
            // Taken back out of the bin: not ours any more.
            if matches!(ask(&id), Ok(Some(i)) if !i.trashed) {
                notes.items.remove(&id);
            }
            continue;
        }
        let mut stay = Vec::new();
        for f in notes.items.remove(&id).unwrap_or_default() {
            if f.id != id && !gone(ask, &f.id) {
                stay.push(f);
                continue;
            }
            // Another file has the place by now, or an import found this one
            // again: it stays.
            let changed = import::open_file(w.root, &f.at)
                .and_then(|o| o.metadata())
                .is_ok_and(|m| (m.ctime(), m.ctime_nsec()) != f.changed);
            if changed {
                continue;
            }
            match secret_move::remove(w.root, &f.at, f.was) {
                Ok(true) => {
                    ids.extend([id.clone(), f.id]);
                    at.insert(f.at);
                }
                Ok(false) => {}
                Err(_) => stay.push(f),
            }
        }
        if !stay.is_empty() {
            notes.items.insert(id, stay);
        }
    }
    // Once for all of them. When it fails the notes stay as they were, and
    // a file that is gone already counts as erased next time.
    if !at.is_empty() {
        forget(&at, &ids)?;
    }
    save(w.notes, &notes)?;
    all(missed)
}

/// The files of the item `id` in the bin; `None`: not to be noted now.
fn note(
    root: &Path,
    id: &str,
    ask: &mut Ask,
    since: &mut Since,
) -> std::io::Result<Option<Vec<Noted>>> {
    let fail = |f: Fail| std::io::Error::other(f.message);
    let Some(item) = ask(id).map_err(fail)?.filter(|i| i.trashed) else {
        return Ok(None);
    };
    // One whose file cannot be read now is asked about again later.
    let Ok(still) = noted(root, id, &item) else {
        return Ok(None);
    };
    let mut files: Vec<Noted> = still.into_iter().collect();
    if let Some(half) = &item.live
        && let Some(other) = ask(half).map_err(fail)?
    {
        let Ok(moving) = noted(root, half, &other) else {
            return Ok(None);
        };
        files.extend(moving);
    }
    // Erasable only when the item was binned after the file last changed: an
    // import that found it since then wants it kept.
    if let Some(last) = files.iter().map(|f| f.changed.0).max()
        && !since(id, last).map_err(fail)?
    {
        files.clear();
    }
    // Others (a phone's upload) are noted as none: not asked about again.
    Ok(Some(files))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(at: &str, trashed: bool, live: Option<&str>) -> Item {
        Item {
            at: Some(at.into()),
            trashed,
            live: live.map(str::to_string),
        }
    }

    #[test]
    fn only_what_was_in_the_bin_and_is_gone_is_erased() {
        let top = std::env::temp_dir().join(format!("alp-bin-{}", std::process::id()));
        let _ = fs::remove_dir_all(&top);
        let (root, pictures, notes) = (top.join("files"), top.join("data"), top.join("notes"));
        fs::create_dir_all(root.join("Cameras")).unwrap();
        fs::create_dir_all(root.join("Documents")).unwrap();
        fs::create_dir_all(pictures.join("thumbs/u/dd/dd")).unwrap();
        fs::write(pictures.join("thumbs/u/dd/dd/dddd-preview.jpg"), "x").unwrap();
        let file = |n: &str| root.join(n);
        let names = [
            "Cameras/gone.jpg",
            "Cameras/gone.mov",
            "Cameras/back.jpg",
            "Cameras/locked.jpg",
            "Cameras/never.jpg",
            "Cameras/reused.jpg",
            "Documents/other.jpg",
            "Cameras/there.jpg",
        ];
        for n in names {
            fs::write(file(n), n).unwrap();
        }
        let mut has: BTreeMap<&str, Item> = BTreeMap::from([
            ("aaaa", item("Cameras/gone.jpg", true, Some("aaab"))),
            ("aaab", item("Cameras/gone.mov", false, None)),
            ("bbbb", item("Cameras/back.jpg", true, None)),
            ("cccc", item("Cameras/never.jpg", false, None)),
            ("dddd", item("Cameras/locked.jpg", true, None)),
            ("eeee", item("Cameras/reused.jpg", true, None)),
            ("ffff", item("Documents/other.jpg", true, None)),
            ("gggg", item("Cameras/there.jpg", true, None)),
        ]);
        let mut forgotten = HashSet::new();
        let mut calls = 0;
        let imports = top.join("import");
        let writing = Mutex::new(());
        fs::create_dir_all(imports.join("card")).unwrap();
        fs::write(imports.join("card/done"), "#1\n").unwrap();
        let w = Where {
            notes: &notes,
            root: &root,
            pictures: &pictures,
            imports: &imports,
            writing: &writing,
        };
        let mut look = |has: &BTreeMap<&str, Item>, library: &str, fails: &str| {
            let bin: Vec<String> = has
                .iter()
                .filter(|(_, i)| i.trashed)
                .map(|(id, _)| id.to_string())
                .collect();
            sweep(
                &w,
                library,
                &bin,
                &mut |id| {
                    if id == fails {
                        return Err(immich::failed("no answer"));
                    }
                    Ok(has.get(id).cloned())
                },
                // "gggg" was binned before an import found its file.
                &mut |id, _| Ok(id != "gggg"),
                &mut |at, _| {
                    calls += 1;
                    forgotten.extend(at.clone());
                    Ok(())
                },
            )
        };
        // One that does not answer is told, and the others are noted. An
        // import works: what the disks had is forgotten after it.
        let busy = writing.lock().unwrap();
        assert!(look(&has, "one", "bbbb").is_err());
        assert!(imports.join("card/done").exists());
        drop(busy);
        assert!(
            fs::read_to_string(&notes)
                .unwrap()
                .contains("Cameras/gone.jpg")
        );
        let mut look = |has: &BTreeMap<&str, Item>, library: &str| look(has, library, "").unwrap();
        look(&has, "one");
        assert!(names.iter().all(|n| file(n).exists()));
        // In the bin, nothing erased yet: a disk compares again already.
        assert!(!imports.join("card/done").exists());
        // Another gallery knows none of them: nothing goes.
        look(&BTreeMap::new(), "two");
        assert!(names.iter().all(|n| file(n).exists()));
        look(&has, "one");
        // Emptied; one was taken back first, one file has another in its place.
        has.get_mut("bbbb").unwrap().trashed = false;
        fs::write(file("Cameras/reused.jpg"), "a later import").unwrap();
        for id in ["aaaa", "aaab", "cccc", "dddd", "eeee", "ffff", "gggg"] {
            has.remove(id);
        }
        // An import works: nothing goes.
        let busy = writing.lock().unwrap();
        look(&has, "one");
        assert!(names.iter().all(|n| file(n).exists()));
        drop(busy);
        look(&has, "one");
        let left: Vec<&str> = names.into_iter().filter(|n| file(n).exists()).collect();
        assert_eq!(left, names[2..]);
        assert_eq!(
            forgotten,
            HashSet::from(["Cameras/gone.jpg".into(), "Cameras/gone.mov".into()])
        );
        // Every file was forgotten in one go.
        assert_eq!(calls, 1);
        let _ = fs::remove_dir_all(&top);
    }

    #[test]
    fn a_fresh_or_seen_again_copy_is_never_erased() {
        let top = std::env::temp_dir().join(format!("alp-bin-again-{}", std::process::id()));
        let _ = fs::remove_dir_all(&top);
        let (root, pictures, notes) = (top.join("files"), top.join("data"), top.join("notes"));
        fs::create_dir_all(root.join("Cameras")).unwrap();
        fs::create_dir_all(pictures.join("thumbs")).unwrap();
        let x = root.join("Cameras/x.jpg");
        let writing = Mutex::new(());
        let w = Where {
            notes: &notes,
            root: &root,
            pictures: &pictures,
            imports: &top.join("import"),
            writing: &writing,
        };
        // `binned`: when the item went to the bin; `None`: it is gone.
        let look = |binned: Option<i64>, power_fails: bool| {
            let bin: Vec<String> = binned.iter().map(|_| "aaaa".to_string()).collect();
            sweep(
                &w,
                "one",
                &bin,
                &mut |_| Ok(binned.map(|_| item("Cameras/x.jpg", true, None))),
                &mut |_, after| Ok(binned.is_some_and(|t| t > after)),
                &mut |_, _| match power_fails {
                    true => Err(std::io::Error::other("power")),
                    false => Ok(()),
                },
            )
        };
        let pause = || std::thread::sleep(Duration::from_millis(1100));
        // Erased, the power fails before the notes are written, and the card
        // brings the same file back, with its old time.
        fs::write(&x, "photo").unwrap();
        let time = fs::metadata(&x).unwrap().modified().unwrap();
        look(Some(i64::MAX), false).unwrap();
        assert!(look(None, true).is_err());
        assert!(!x.exists());
        pause();
        fs::write(&x, "photo").unwrap();
        let f = fs::File::options().write(true).open(&x).unwrap();
        f.set_times(fs::FileTimes::new().set_modified(time))
            .unwrap();
        look(None, false).unwrap();
        assert!(x.exists());
        // Binned, then an import finds it; the notes are cleared by a gallery
        // restore (or were never made), and it is noted only now.
        let binned = fs::metadata(&x).unwrap().ctime() + 1;
        pause();
        import::seen_again(&root, Path::new("Cameras/x.jpg")).unwrap();
        clear_at(&notes);
        look(Some(binned), false).unwrap();
        look(None, false).unwrap();
        assert!(x.exists());
        // Noted first, then found by an import.
        clear_at(&notes);
        look(Some(i64::MAX), false).unwrap();
        pause();
        import::seen_again(&root, Path::new("Cameras/x.jpg")).unwrap();
        look(None, false).unwrap();
        assert!(x.exists());
        // Binned again after all that: it goes.
        clear_at(&notes);
        look(Some(i64::MAX), false).unwrap();
        look(None, false).unwrap();
        assert!(!x.exists());
        let _ = fs::remove_dir_all(&top);
    }

    #[test]
    fn the_gallery_gets_only_what_no_import_wants_again() {
        let top = std::env::temp_dir().join(format!("alp-bin-give-{}", std::process::id()));
        let _ = fs::remove_dir_all(&top);
        fs::create_dir_all(top.join("Cameras")).unwrap();
        let photos = ["one", "again", "gone", "never"].map(|n| {
            let at = PathBuf::from(format!("Cameras/{n}.jpg"));
            fs::write(top.join(&at), n).unwrap();
            (at, n.to_string())
        });
        let book = Book::new(&top);
        let files: Vec<PathBuf> = photos[..3].iter().map(|(p, _)| p.clone()).collect();
        book.bin(&top, &files, true).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        import::seen_again(&top, &files[1]).unwrap();
        fs::remove_file(top.join(&files[2])).unwrap();
        let binned = || book.load().unwrap().bin().count();
        // The photo service does not take it: everything stays as it was.
        let no = give(&book, &top, &photos, &mut |_| Err(immich::failed("no")));
        assert!(no.is_err());
        assert_eq!(binned(), 3);
        let mut asked = Vec::new();
        let went = give(&book, &top, &photos, &mut |ids| {
            asked.extend_from_slice(ids);
            Ok(())
        });
        assert_eq!(
            (went.unwrap(), asked),
            (vec!["one".into()], vec!["one".into()])
        );
        assert_eq!(binned(), 1, "the one without a file");
        let _ = fs::remove_dir_all(&top);
    }

    fn clear_at(notes: &Path) {
        fs::remove_file(notes).unwrap();
    }
}
