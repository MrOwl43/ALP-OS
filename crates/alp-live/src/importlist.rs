// SPDX-License-Identifier: AGPL-3.0-or-later
//! What a look at a disk found, as the finder shows it (demo 0.70, Import):
//! the photos and videos in the folders they have on the disk, and what the
//! person chose of them.

use std::collections::HashSet;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

use crate::filefound::Rows;
use crate::filelist::{File, Filter, Key};
use crate::gallerylist::{Stamp, lines, lines_at};
use crate::import::{Found, Item, Places, items};
use crate::importjob::Days;
use crate::layout::{self, Kind};
use crate::pick::Picked;

/// The list [`crate::import::scan`] wrote.
pub struct DiskList {
    at: PathBuf,
    days: Days,
}

fn kind(at: &Path) -> Kind {
    Kind::of(&at.to_string_lossy())
}

/// Files beside photos (`.xmp`, `.aae`) are not shown: they go with their
/// photo.
fn shown(at: &Path) -> bool {
    matches!(kind(at), Kind::Photo | Kind::Video)
}

impl DiskList {
    pub fn new(p: &Places) -> Self {
        Self {
            at: p.notes.join("list"),
            days: Days::default(),
        }
    }

    /// The time zone is asked for all of them at once: one program, not one
    /// for each week there are photos of.
    fn learn(&self, all: impl Iterator<Item = io::Result<Item>>) -> io::Result<()> {
        let mut weeks = HashSet::new();
        for i in all {
            weeks.extend(Days::around(i?.date));
        }
        self.days.learn(weeks);
        Ok(())
    }

    fn file(&self, i: Item) -> File {
        let names: Vec<String> = (i.path.iter())
            .map(|n| n.to_string_lossy().into_owned())
            .collect();
        let (name, folders) = names
            .split_last()
            .map_or((String::new(), Vec::new()), |(n, f)| {
                (n.clone(), f.to_vec())
            });
        let day = Some(self.days.day(i.date)).filter(|d| *d != layout::NO_DAY);
        File {
            shelf: Some(folders),
            ..File::new(Key::Archive(i.path), name, i.size, day)
        }
    }
}

impl Rows for DiskList {
    fn each(&self, say: &mut dyn FnMut(u64, File)) -> io::Result<()> {
        self.learn(items(&self.at))?;
        lines(std::fs::File::open(&self.at)?, &mut |place, l| {
            if let Some(i) = Item::parse(l)
                && shown(&i.path)
            {
                say(place, self.file(i));
            }
        })
    }

    fn at(&self, places: &[u64]) -> io::Result<Vec<Option<File>>> {
        let all = lines_at(std::fs::File::open(&self.at)?, places)?;
        let all: Vec<Option<Item>> = all.iter().map(|l| Item::parse(l)).collect();
        self.learn(all.iter().flatten().cloned().map(Ok))?;
        Ok(all.into_iter().map(|i| Some(self.file(i?))).collect())
    }

    fn lists(&self) -> Vec<Stamp> {
        vec![Stamp::of(&self.at)]
    }
}

/// Keeps only what was chosen on the list; the new sums. A file beside a
/// photo goes when its photo goes.
pub fn keep(p: &Places, picked: &Picked<Filter>) -> io::Result<Found> {
    let all = DiskList::new(p);
    all.learn(items(&all.at))?;
    let new = p.notes.join("list.new");
    let mut out = BufWriter::new(std::fs::File::create(&new)?);
    let mut found = Found::default();
    let mut say = |i: &Item| -> io::Result<()> {
        match kind(&i.path) {
            Kind::Photo => found.photos += 1,
            Kind::Video => found.videos += 1,
            _ => found.beside += 1,
        }
        found.bytes += i.size;
        writeln!(out, "{}", i.line())
    };
    let pair = |i: &Item| {
        let name = i.path.file_name().unwrap_or_default().to_string_lossy();
        layout::lead(&name).to_lowercase()
    };
    // Folder by folder: the files beside, until its end, and the names chosen.
    let mut dir: Option<PathBuf> = None;
    let mut beside: Vec<Item> = Vec::new();
    let mut names: HashSet<String> = HashSet::new();
    let mut list = items(&all.at);
    loop {
        let next = list.next().transpose()?;
        let at = (next.as_ref())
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
        let Some(i) = next else { break };
        if !shown(&i.path) {
            beside.push(i);
            continue;
        }
        let f = all.file(i.clone());
        if picked.takes(&f) {
            names.insert(pair(&i));
            say(&i)?;
        }
    }
    out.flush()?;
    out.get_ref().sync_all()?;
    std::fs::rename(&new, &all.at)?;
    Ok(found)
}
