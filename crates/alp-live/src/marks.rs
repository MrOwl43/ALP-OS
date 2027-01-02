// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the person said about files that the photo service does not keep
//! (demo 0.70, Files): a favourite, the Archive, another name, the recycle
//! bin (ADR 0110).
//!
//! The photo service has its own star, archive and bin, and they are used for
//! every photo it knows, so that Files and the Gallery always agree. It knows
//! no document, and an imported photo only after its next look at the disk:
//! for those alpd keeps the same four things here, beside `whose`. A photo's
//! go over to the service once it has the photo ([`waiting`]).
//!
//! A new name is only what the screen and an export call the file. The file
//! keeps the name it has on the disk.
//!
//! One line for each thing said, in the index; a later line wins.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::filelist::File;
use crate::gallerylist::Stamp;
use crate::immich::TRASH_DAYS;
use crate::import::{self, unword, word};
use crate::whose::{number, unix_now};

const DAY: u64 = 24 * 3600;
/// Letters of a name.
pub const NAME_MOST: usize = 200;

/// What a file was: its size and when it was written (`import`).
pub type Was = (u64, i64, i64);

/// A file in the bin, as it was when it went there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Binned {
    /// Unix time.
    pub since: u64,
    pub was: Was,
    /// Its ctime: a new file, and one an import found again, has another.
    changed: (i64, i64),
}

impl Binned {
    /// Days until it is deleted for good.
    pub fn days_left(&self, now: u64) -> u16 {
        let gone = now.saturating_sub(self.since) / DAY;
        u16::try_from((TRASH_DAYS as u64).saturating_sub(gone)).unwrap_or(0)
    }
}

/// What was said about one file of the archive's own folders.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Said {
    pub favourite: bool,
    pub archived: bool,
    pub name: Option<String>,
    pub binned: Option<Binned>,
}

#[derive(Debug, Default)]
pub struct Marks {
    own: HashMap<PathBuf, Said>,
    /// New names of the gallery's own photos.
    names: HashMap<u128, String>,
}

impl Marks {
    /// Puts what was said on the file. `false`: it is in the bin.
    pub fn on(&self, at: &Path, f: &mut File) -> bool {
        let Some(s) = self.own.get(at) else {
            return true;
        };
        f.favourite |= s.favourite;
        f.archived |= s.archived;
        if let Some(n) = &s.name {
            f.name.clone_from(n);
        }
        s.binned.is_none()
    }

    /// The new name of a photo of the gallery.
    pub fn name(&self, id: &str) -> Option<String> {
        if self.names.is_empty() {
            return None;
        }
        self.names.get(&number(id)?).cloned()
    }

    /// Is this file in the bin?
    pub fn binned(&self, at: &Path) -> Option<&Binned> {
        self.own.get(at)?.binned.as_ref()
    }

    /// The files of the archive in the bin.
    pub fn bin(&self) -> impl Iterator<Item = (&Path, &Binned)> {
        self.own
            .iter()
            .filter_map(|(at, s)| Some((at.as_path(), s.binned.as_ref()?)))
    }

    /// Those with something the photo service could keep itself.
    pub fn waiting(&self) -> impl Iterator<Item = (&Path, &Said)> {
        self.own
            .iter()
            .filter(|(_, s)| s.favourite || s.archived || s.binned.is_some())
            .map(|(at, s)| (at.as_path(), s))
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One writer at a time.
static WRITES: Mutex<()> = Mutex::new(());
static KEPT: Mutex<Option<(PathBuf, Stamp, Arc<Marks>)>> = Mutex::new(None);

/// The file the marks are in.
pub struct Book(PathBuf);

/// What can be said about a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Favourite,
    Archive,
}

impl Book {
    /// `folder`: the index's, beside the gallery's list.
    pub fn new(folder: &Path) -> Self {
        Self(folder.join("files.marks"))
    }

    pub fn stamp(&self) -> Stamp {
        Stamp::of(&self.0)
    }

    pub fn load(&self) -> io::Result<Arc<Marks>> {
        let now = self.stamp();
        let mut kept = lock(&KEPT);
        if let Some((at, then, m)) = kept.as_ref()
            && (at, then) == (&self.0, &now)
        {
            return Ok(m.clone());
        }
        let mut m = Marks::default();
        match fs::File::open(&self.0) {
            Ok(f) => crate::gallerylist::lines(f, &mut |_, l| m.take(l))?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        m.own.retain(|_, s| *s != Said::default());
        let m = Arc::new(m);
        *kept = Some((self.0.clone(), now, m.clone()));
        Ok(m)
    }

    fn add(&self, lines: &str) -> io::Result<()> {
        if lines.is_empty() {
            return Ok(());
        }
        let _one = lock(&WRITES);
        let mut f = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.0)?;
        // A line cut off by a power cut ends here.
        f.write_all(format!("\n{lines}").as_bytes())?;
        f.sync_all()
    }

    pub fn mark(&self, what: Mark, files: &[PathBuf], on: bool) -> io::Result<()> {
        let letter = match what {
            Mark::Favourite => 'f',
            Mark::Archive => 'a',
        };
        let say = |at: &PathBuf| format!("{letter} {} {}\n", word(at), u8::from(on));
        self.add(&files.iter().map(say).collect::<String>())
    }

    /// Another name for one file; the ending stays.
    pub fn rename(&self, key: &crate::filelist::Key, name: &str) -> io::Result<()> {
        use crate::filelist::Key;
        let name = word(Path::new(name));
        self.add(&match key {
            Key::Archive(at) => format!("n {} {name}\n", word(at)),
            Key::Gallery(id) => format!("g {id} {name}\n"),
        })
    }

    /// Into the bin, each as it is now below `root`. One that is not there
    /// (any more), or is no normal file, is left out: how many went.
    pub fn bin(&self, root: &Path, files: &[PathBuf]) -> io::Result<usize> {
        let now = unix_now();
        let (mut add, mut n) = (String::new(), 0);
        for at in files {
            let m = match import::open_file(root, at).and_then(|f| f.metadata()) {
                Ok(m) => m,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            add += &format!(
                "b {} {now} {} {} {} {} {}\n",
                word(at),
                m.len(),
                m.mtime(),
                m.mtime_nsec(),
                m.ctime(),
                m.ctime_nsec()
            );
            n += 1;
        }
        self.add(&add)?;
        Ok(n)
    }

    /// Back where they were.
    pub fn restore<'a>(&self, files: impl IntoIterator<Item = &'a Path>) -> io::Result<()> {
        let say = |at: &Path| format!("r {}\n", word(at));
        self.add(&files.into_iter().map(say).collect::<String>())
    }

    /// The files are gone for good, or went to the Secret folder: nothing of
    /// them stays here.
    pub fn without(&self, at: &HashSet<PathBuf>, ids: &HashSet<String>) -> io::Result<()> {
        let _one = lock(&WRITES);
        import::without(&self.0, &|l| {
            let mut w = l.split(' ');
            match (w.next(), w.next()) {
                (Some("g"), Some(id)) => ids.contains(id),
                (Some(_), Some(p)) => unword(p).is_some_and(|p| at.contains(&p)),
                _ => false,
            }
        })
    }

    /// Deletes for good what the bin kept long enough, or what `now` names.
    /// The files that went. One that changed since it was put there (an
    /// import found it again) is taken out of the bin instead.
    pub fn sweep(
        &self,
        root: &Path,
        now: u64,
        also: &dyn Fn(&Path) -> bool,
        remove: &mut dyn FnMut(&Path, Was) -> io::Result<bool>,
    ) -> io::Result<HashSet<PathBuf>> {
        let marks = self.load()?;
        let (mut gone, mut back, mut failed) = (HashSet::new(), Vec::new(), None);
        for (at, b) in marks.bin() {
            match import::open_file(root, at).and_then(|f| f.metadata()) {
                Ok(m) if (m.ctime(), m.ctime_nsec()) != b.changed => back.push(at),
                Ok(_) if b.days_left(now) > 0 && !also(at) => {}
                Ok(_) => match remove(at, b.was) {
                    Ok(true) => {
                        gone.insert(at.to_path_buf());
                    }
                    Ok(false) => back.push(at),
                    Err(e) => failed = Some(e),
                },
                // The person deleted it by hand.
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    gone.insert(at.to_path_buf());
                }
                // Not to be looked at now: it stays.
                Err(e) => failed = Some(e),
            }
        }
        self.restore(back)?;
        match failed {
            Some(e) if gone.is_empty() => Err(e),
            _ => Ok(gone),
        }
    }
}

impl Marks {
    fn take(&mut self, l: &str) {
        let w: Vec<&str> = l.split(' ').collect();
        if let ["g", id, name] = w[..] {
            if let (Some(id), Some(n)) = (number(id), unword(name)) {
                self.names.insert(id, n.to_string_lossy().into_owned());
            }
            return;
        }
        let Some(at) = w.get(1).and_then(|p| unword(p)) else {
            return;
        };
        let s = self.own.entry(at).or_default();
        match w[..] {
            ["f", _, on] => s.favourite = on == "1",
            ["a", _, on] => s.archived = on == "1",
            ["n", _, name] => {
                s.name = unword(name).map(|n| n.to_string_lossy().into_owned());
            }
            ["b", _, since, len, mtime, mnsec, ctime, cnsec] => {
                let n = |t: &str| t.parse::<i64>().ok();
                s.binned = (|| {
                    Some(Binned {
                        since: since.parse().ok()?,
                        was: (len.parse().ok()?, n(mtime)?, n(mnsec)?),
                        changed: (n(ctime)?, n(cnsec)?),
                    })
                })();
            }
            ["r", _] => s.binned = None,
            _ => {}
        }
    }
}

/// A name a person gave a file: one line, no way into a folder, and with the
/// ending `old` has, so that it stays the kind of file it is.
pub fn good_name(new: &str, old: &str) -> Option<String> {
    let ext = old
        .rsplit_once('.')
        .filter(|(stem, _)| !stem.is_empty())
        .map(|(_, x)| x);
    let mut stem = new.trim();
    if let Some(x) = ext
        && let Some((s, y)) = stem.rsplit_once('.')
        && y.eq_ignore_ascii_case(x)
    {
        stem = s.trim_end();
    }
    let plain = !stem.is_empty()
        && stem != "."
        && stem != ".."
        && stem.chars().count() <= NAME_MOST
        && !stem.contains(['/', '\\'])
        && crate::fail::display_safe(stem, NAME_MOST) == stem;
    plain.then(|| match ext {
        Some(x) => format!("{stem}.{x}"),
        None => stem.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filelist::Key;

    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> Self {
            let d = std::env::temp_dir().join(format!("alp-marks-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&d);
            fs::create_dir_all(d.join("Computers/a")).unwrap();
            Self(d)
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn file(at: &str) -> File {
        File::new(Key::Archive(at.into()), "x.pdf", 1, None)
    }

    #[test]
    fn what_was_said_stays_and_the_last_word_wins() {
        let d = Dir::new("said");
        let b = Book::new(&d.0);
        let (one, two) = (
            PathBuf::from("Computers/a/one two.pdf"),
            PathBuf::from("Computers/a/b.pdf"),
        );
        let both = [one.clone(), two.clone()];
        b.mark(Mark::Favourite, &both, true).unwrap();
        b.mark(Mark::Archive, &both[..1], true).unwrap();
        b.mark(Mark::Favourite, &both[1..], false).unwrap();
        b.rename(&Key::Archive(one.clone()), "My letter.pdf")
            .unwrap();
        let id = "00000000-0000-4000-8000-000000000001";
        b.rename(&Key::Gallery(id.into()), "Sea side.jpg").unwrap();
        let m = b.load().unwrap();
        let mut f = file("x");
        assert!(m.on(&one, &mut f));
        assert!(f.favourite && f.archived && f.name == "My letter.pdf");
        let mut f = file("x");
        assert!(m.on(&two, &mut f) && !f.favourite);
        assert_eq!(m.name(id).as_deref(), Some("Sea side.jpg"));
        assert_eq!(m.waiting().count(), 1);
        // Gone for good: nothing of it stays, not even its name.
        b.without(&HashSet::from([one.clone()]), &HashSet::from([id.into()]))
            .unwrap();
        let text = fs::read_to_string(&b.0).unwrap();
        assert!(!text.contains("one%20two") && !text.contains("Sea"));
        assert_eq!(b.load().unwrap().name(id), None);
    }

    #[test]
    fn the_bin_deletes_only_what_it_was_given() {
        let d = Dir::new("bin");
        let b = Book::new(&d.0);
        let at = |n: &str| PathBuf::from(format!("Computers/a/{n}"));
        for n in ["old.pdf", "new.pdf", "again.pdf"] {
            fs::write(d.0.join(at(n)), n).unwrap();
        }
        std::os::unix::fs::symlink("/etc/passwd", d.0.join(at("link.pdf"))).unwrap();
        // A link is never followed, and never put there.
        assert!(b.bin(&d.0, &[at("link.pdf")]).is_err());
        let three = [at("old.pdf"), at("again.pdf"), at("not there.pdf")];
        assert_eq!(b.bin(&d.0, &three).unwrap(), 2);
        let m = b.load().unwrap();
        assert!(!m.on(&at("old.pdf"), &mut file("x")));
        assert!(m.on(&at("new.pdf"), &mut file("x")));
        assert_eq!(m.bin().count(), 2);
        let mut asked = Vec::new();
        let now = unix_now();
        let mut sweep = |now: u64, also: &dyn Fn(&Path) -> bool| {
            b.sweep(&d.0, now, also, &mut |p, _| {
                asked.push(p.to_path_buf());
                fs::remove_file(d.0.join(p)).map(|()| true)
            })
            .unwrap()
        };
        assert!(sweep(now + 119 * DAY, &|_| false).is_empty());
        // An import found this one again: it is wanted, and comes back.
        fs::set_permissions(
            d.0.join(at("again.pdf")),
            std::os::unix::fs::PermissionsExt::from_mode(0o600),
        )
        .unwrap();
        assert_eq!(
            sweep(now + 120 * DAY, &|_| false),
            HashSet::from([at("old.pdf")])
        );
        // Its own line goes when the lists forget it.
        b.without(&HashSet::from([at("old.pdf")]), &HashSet::new())
            .unwrap();
        assert!(sweep(now, &|p| p == at("again.pdf")).is_empty());
        assert_eq!(asked, [at("old.pdf")]);
        assert!(d.0.join(at("again.pdf")).exists() && d.0.join(at("new.pdf")).exists());
    }

    #[test]
    fn days_left_as_the_screen_counts_them() {
        let b = Binned {
            since: 1000,
            was: (1, 1, 1),
            changed: (1, 1),
        };
        assert_eq!(b.days_left(1000), 120);
        assert_eq!(b.days_left(1000 + 3 * DAY + 5), 117);
        assert_eq!(b.days_left(1000 + 400 * DAY), 0);
    }

    #[test]
    fn a_new_name_keeps_the_ending_and_leads_nowhere() {
        for (new, want) in [
            ("Sea", Some("Sea.jpg")),
            (" Sea.JPG ", Some("Sea.jpg")),
            ("v1.2", Some("v1.2.jpg")),
            ("a.pdf", Some("a.pdf.jpg")),
            ("", None),
            (".jpg", None),
            ("..", None),
            ("../x", None),
            ("a\nb", None),
            ("a\u{202e}gpj", None),
        ] {
            assert_eq!(good_name(new, "IMG_1.jpg").as_deref(), want, "{new:?}");
        }
        assert_eq!(good_name("Read me", "README").as_deref(), Some("Read me"));
        assert!(good_name(&"x".repeat(NAME_MOST + 1), "a.jpg").is_none());
    }
}
