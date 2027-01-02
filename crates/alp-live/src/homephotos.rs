// SPDX-License-Identifier: AGPL-3.0-or-later
//! Which photo of the person, or which of them in turn, is behind Home.
//!
//! Only the choice is kept, in the archive's index. A photo that goes into
//! the Secret folder ([`crate::secret_move`]) is no choice any more: not on
//! the screen, and not by its name here.

use std::collections::HashSet;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};

use crate::filelist::Key;
use crate::index;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Choice {
    /// In the archive's own folders.
    At(PathBuf),
    /// In the photo service.
    Gallery(String),
    /// These one after the other: folders and single photos, as the finder
    /// gives a choice ([`crate::pick`]).
    Picked(serde_json::Value),
}

impl Choice {
    pub fn of(k: Key) -> Self {
        match k {
            Key::Archive(at) => Choice::At(at),
            Key::Gallery(id) => Choice::Gallery(id),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kept {
    pub choice: Choice,
    /// How many photos take part.
    pub photos: u64,
    /// Another number with every change: what was shown before is not
    /// shown any longer.
    pub change: u64,
}

static LOCK: Mutex<()> = Mutex::new(());

/// The choice, to look at and change while nobody else does.
pub struct Here {
    at: PathBuf,
    _one: MutexGuard<'static, ()>,
}

pub fn here() -> Here {
    at(index::path("alp/home-photos.json"))
}

fn at(at: PathBuf) -> Here {
    Here {
        at,
        _one: LOCK.lock().unwrap_or_else(PoisonError::into_inner),
    }
}

/// The number after this one; it stays exact as a JSON number.
fn next(change: u64) -> u64 {
    change.wrapping_add(1) & 0xffff_ffff
}

/// A longer file is none of ours.
pub const LONGEST: u64 = 1 << 20;

fn read_kept(at: &Path) -> std::io::Result<Kept> {
    let mut text = Vec::new();
    fs::File::open(at)?.take(LONGEST).read_to_end(&mut text)?;
    Ok(serde_json::from_slice(&text)?)
}

/// The folder's own change (a name that came or went) is on the disk too.
fn folder_kept(at: &Path) -> std::io::Result<()> {
    match at.parent() {
        Some(d) => fs::File::open(d)?.sync_all(),
        None => Ok(()),
    }
}

impl Here {
    pub fn kept(&self) -> Option<Kept> {
        match read_kept(&self.at) {
            Ok(k) => Some(k),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => {
                eprintln!("alpd: home photos: the choice cannot be read: {}", e.kind());
                None
            }
        }
    }

    pub fn set(&self, choice: Choice, photos: u64) -> std::io::Result<Kept> {
        let k = Kept {
            choice,
            photos,
            change: next(self.kept().map_or(0, |k| k.change)),
        };
        self.write(&k)?;
        Ok(k)
    }

    fn write(&self, k: &Kept) -> std::io::Result<()> {
        let tmp = self.at.with_extension("json.tmp");
        let mut f = fs::File::create(&tmp)?;
        f.write_all(&serde_json::to_vec(k)?)?;
        f.sync_all()?;
        fs::rename(&tmp, &self.at)?;
        folder_kept(&self.at)
    }

    /// A colour again.
    pub fn clear(&self) -> std::io::Result<()> {
        match fs::remove_file(&self.at) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            Err(_) => Ok(()),
            Ok(()) => folder_kept(&self.at),
        }
    }

    /// These files leave the archive. A photo among them is no choice any
    /// more; the photos of a larger choice are looked up again.
    fn left(&self, files: &HashSet<PathBuf>, ids: &HashSet<String>) -> std::io::Result<()> {
        let Some(mut k) = self.kept() else {
            return Ok(());
        };
        match &k.choice {
            Choice::At(at) if files.contains(at) => self.clear(),
            Choice::Gallery(id) if ids.contains(id) => self.clear(),
            Choice::Picked(_) => {
                k.change = next(k.change);
                self.write(&k)
            }
            _ => Ok(()),
        }
    }
}

/// These files leave the archive for the Secret folder: called before the
/// first of them is deleted.
pub fn left(files: &HashSet<PathBuf>, ids: &HashSet<String>) -> std::io::Result<()> {
    here().left(files, ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_photo_that_becomes_secret_is_no_choice_any_more() {
        let d = std::env::temp_dir().join(format!("alp-home-photos-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let file = d.join("home-photos.json");
        let h = at(file.clone());
        let files = |p: &str| HashSet::from([PathBuf::from(p)]);
        let ids = |i: &str| HashSet::from([i.to_string()]);
        let (no_files, no_ids) = (HashSet::new(), HashSet::new());

        let photo = Choice::At("Cameras/Canon/a.jpg".into());
        let k = h.set(photo.clone(), 1).unwrap();
        h.left(&files("Cameras/Canon/b.jpg"), &ids("x")).unwrap();
        assert_eq!(h.kept(), Some(k), "another photo changes nothing");
        h.left(&files("Cameras/Canon/a.jpg"), &no_ids).unwrap();
        assert_eq!(h.kept(), None);
        assert!(!file.exists(), "nor does its name stay");

        h.set(Choice::Gallery("0b1c".into()), 1).unwrap();
        h.left(&files("0b1c"), &ids("0b1d")).unwrap();
        assert!(h.kept().is_some());
        h.left(&no_files, &ids("0b1c")).unwrap();
        assert_eq!(h.kept(), None);

        // A larger choice stays, but what was known of it does not count any
        // more.
        let f = Choice::Picked(serde_json::json!([["+", {"path": ["Cameras"]}]]));
        let k = h.set(f.clone(), 20).unwrap();
        h.left(&files("Cameras/Canon/a.jpg"), &no_ids).unwrap();
        let after = h.kept().unwrap();
        assert_eq!((after.choice, after.photos), (f, 20));
        assert_ne!(after.change, k.change);
        drop(h);
        let _ = fs::remove_dir_all(&d);
    }
}
