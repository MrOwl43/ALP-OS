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
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::fail::Fail;
use crate::immich::{self, Item};
use crate::{archive, import, index, secret_move};

const EVERY: Duration = Duration::from_secs(60);

/// A file as it was when its item was seen in the bin.
#[derive(Serialize, Deserialize, Clone)]
struct Noted {
    /// The item that shows this file (the moving half of a live photo has
    /// its own).
    id: String,
    at: PathBuf,
    was: (u64, i64, i64),
}

#[derive(Serialize, Deserialize, Default)]
struct Notes {
    /// The photo service's library of imports: another one is another
    /// gallery, and what it does not know says nothing.
    library: String,
    /// By the id of the item in the bin.
    items: BTreeMap<String, Vec<Noted>>,
}

fn notes_path() -> PathBuf {
    index::path("alp/imports-bin")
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
    look();
}

/// Note what is in the bin, and erase what was in it and is gone for good.
/// Called before the bin is emptied, and by [`tick`]. What cannot be asked or
/// seen stays.
pub fn look() {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !index::is_open()
        || !archive::is_open()
        || crate::immich_restore::pending()
        || !immich::ping()
    {
        return;
    }
    if let Err(e) = look_now() {
        eprintln!(
            "alpd: recycle bin: imported files not looked at: {}",
            e.message
        );
    }
}

fn look_now() -> Result<(), Fail> {
    let Some(library) = immich::imports_library_id()? else {
        clear();
        return Ok(());
    };
    sweep(
        &notes_path(),
        &library,
        &immich::binned()?,
        Path::new(archive::FILES_MNT),
        Path::new(immich::PICTURES),
        &mut immich::item,
        &mut secret_move::forget_files,
    )
    .map_err(|e| immich::failed(e.to_string()))
}

fn stamp(root: &Path, at: &Path) -> Option<(u64, i64, i64)> {
    let m = import::open_file(root, at).ok()?.metadata().ok()?;
    Some((m.len(), m.mtime(), m.mtime_nsec()))
}

/// Only what the service reads from the archive's own Cameras folder.
fn noted(root: &Path, id: &str, item: &Item) -> Option<Noted> {
    let at = item.at.clone().filter(|p| p.starts_with("Cameras"))?;
    Some(Noted {
        id: id.to_string(),
        was: stamp(root, &at)?,
        at,
    })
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
type Forget<'a> = dyn FnMut(&HashSet<PathBuf>, &HashSet<String>) -> std::io::Result<()> + 'a;

/// `bin`: the ids in the bin now. `pictures`: where the service keeps its
/// own pictures of an item; while it has any, the item is not gone (a locked
/// item is not shown to alpd's key, but keeps its pictures).
fn sweep(
    notes_at: &Path,
    library: &str,
    bin: &[String],
    root: &Path,
    pictures: &Path,
    ask: &mut Ask,
    forget: &mut Forget,
) -> std::io::Result<()> {
    let mut notes: Notes = fs::read(notes_at)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .filter(|n: &Notes| n.library == library)
        .unwrap_or_default();
    notes.library = library.to_string();
    let fail = |f: Fail| std::io::Error::other(f.message);
    for id in bin {
        if notes.items.contains_key(id) {
            continue;
        }
        let Some(item) = ask(id).map_err(fail)?.filter(|i| i.trashed) else {
            continue;
        };
        let mut files: Vec<Noted> = noted(root, id, &item).into_iter().collect();
        if let Some(half) = &item.live
            && let Some(other) = ask(half).map_err(fail)?
        {
            files.extend(noted(root, half, &other));
        }
        // Others (a phone's upload) are noted as none: not asked about again.
        // One whose file cannot be seen now is.
        if !files.is_empty() || !item.at.is_some_and(|p| p.starts_with("Cameras")) {
            notes.items.insert(id.clone(), files);
        }
    }
    // Lasting before anything is erased, and before the bin is emptied.
    save(notes_at, &notes)?;
    // Where the pictures cannot be seen, nothing is known to be gone.
    if !pictures.join("thumbs").is_dir() {
        return Ok(());
    }
    let gone = |ask: &mut Ask, id: &str| {
        matches!(ask(id), Ok(None)) && secret_move::pictures_of(pictures, id).is_empty()
    };
    let in_bin: HashSet<&String> = bin.iter().collect();
    let left: Vec<String> = notes
        .items
        .keys()
        .filter(|id| !in_bin.contains(id))
        .cloned()
        .collect();
    for id in left {
        if !gone(ask, &id) {
            // Taken back out of the bin: not ours any more.
            if matches!(ask(&id), Ok(Some(i)) if !i.trashed) {
                notes.items.remove(&id);
            }
            continue;
        }
        let mut kept = Vec::new();
        let mut at = HashSet::new();
        let mut ids = HashSet::from([id.clone()]);
        for f in notes.items.remove(&id).unwrap_or_default() {
            // `false`: another file has the place by now.
            match (f.id == id || gone(ask, &f.id)).then(|| secret_move::remove(root, &f.at, f.was))
            {
                Some(Ok(true)) => {
                    ids.insert(f.id);
                    at.insert(f.at);
                }
                Some(Ok(false)) => {}
                _ => kept.push(f),
            }
        }
        // Again later when the lists could not be written.
        if !at.is_empty() && forget(&at, &ids).is_err() {
            kept = at
                .into_iter()
                .map(|at| Noted {
                    id: id.clone(),
                    at,
                    was: (0, 0, 0),
                })
                .collect();
        }
        if !kept.is_empty() {
            notes.items.insert(id, kept);
        }
    }
    save(notes_at, &notes)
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
        ]);
        let mut forgotten = HashSet::new();
        let mut look = |has: &BTreeMap<&str, Item>, library: &str| {
            let bin: Vec<String> = has
                .iter()
                .filter(|(_, i)| i.trashed)
                .map(|(id, _)| id.to_string())
                .collect();
            sweep(
                &notes,
                library,
                &bin,
                &root,
                &pictures,
                &mut |id| Ok(has.get(id).cloned()),
                &mut |at, _| {
                    forgotten.extend(at.clone());
                    Ok(())
                },
            )
            .unwrap();
        };
        look(&has, "one");
        assert!(names.iter().all(|n| file(n).exists()));
        // Another gallery knows none of them: nothing goes.
        look(&BTreeMap::new(), "two");
        assert!(names.iter().all(|n| file(n).exists()));
        look(&has, "one");
        // Emptied; one was taken back first, one file has another in its place.
        has.get_mut("bbbb").unwrap().trashed = false;
        fs::write(file("Cameras/reused.jpg"), "a later import").unwrap();
        for id in ["aaaa", "aaab", "cccc", "dddd", "eeee", "ffff"] {
            has.remove(id);
        }
        look(&has, "one");
        let left: Vec<&str> = names.into_iter().filter(|n| file(n).exists()).collect();
        assert_eq!(left, names[2..]);
        assert_eq!(
            forgotten,
            HashSet::from(["Cameras/gone.jpg".into(), "Cameras/gone.mov".into()])
        );
        let _ = fs::remove_dir_all(&top);
    }
}
