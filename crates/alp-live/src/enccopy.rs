// SPDX-License-Identifier: AGPL-3.0-or-later
//! The copy that Encrypt later makes (ADR 0018 step 6): every file of the
//! open archive into the encrypted one, then every copy read back and
//! compared, before anything is switched or deleted.
//!
//! An archive holds hundreds of gigabytes at least, so both halves go on
//! where they stopped (power cut, unplugged disk, a failure): what is done
//! is listed in the index with the file's size, date and SHA-256. A file
//! that changed since then is copied again. The photo service is stopped
//! all the while; when an earlier run failed, it ran again on the open
//! archive, so files may be new, changed or gone since.
//!
//! The open files are only read here, never changed or deleted.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

const BLOCK: usize = 1 << 20;
/// The list is made safe on the stick this often; what was copied after the
/// last time is copied again after a power cut.
const KEEP_FILES: u32 = 100;
const KEEP_BYTES: u64 = 256 << 20;

/// Which half runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Half {
    Copy,
    Check,
}

/// How far it is. Files done before a restart count as done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct At {
    pub half: Half,
    pub files: usize,
    pub all_files: usize,
    pub bytes: u64,
    pub all_bytes: u64,
}

pub struct Job<'a> {
    /// The open archive and the encrypted view.
    pub plain: &'a Path,
    pub enc: &'a Path,
    /// Every file and folder of `plain`, relative to it.
    pub files: &'a [PathBuf],
    pub dirs: &'a [PathBuf],
    /// The two lists: copied, and read back.
    pub copied: &'a Path,
    pub checked: &'a Path,
    /// The owner of what is written (`None` in tests).
    pub owner: Option<u32>,
}

/// One file as it was when it was copied.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Seen {
    size: u64,
    date: (i64, i64),
    sha: String,
}

impl Seen {
    fn same_file(&self, m: &fs::Metadata) -> bool {
        self.size == m.len() && self.date == (m.mtime(), m.mtime_nsec())
    }
}

/// A path as one word: any name a disk can hold, also with a line break or
/// letters that are not text.
fn word(p: &Path) -> String {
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

fn line(s: &Seen, name: &str) -> String {
    format!("2 {} {} {}.{} {name}", s.sha, s.size, s.date.0, s.date.1)
}

/// In place of the checksum: what the list said about this name before does
/// not count any more.
const TAKEN_BACK: &str = "-";

/// A list from an earlier run. A line cut off by a power cut, or of an
/// older version, says nothing: also not when the cut is in the name, so
/// the last line counts only with its end.
fn read_list(at: &Path) -> Result<HashMap<String, Seen>, String> {
    let mut out = HashMap::new();
    let text = match fs::read(at) {
        Ok(b) => String::from_utf8_lossy(&b).into_owned(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("{}: {e}", at.display())),
    };
    let whole = text.rfind('\n').map_or("", |n| &text[..n]);
    for l in whole.lines() {
        let w: Vec<&str> = l.split(' ').collect();
        let ["2", sha, size, date, name] = w[..] else {
            continue;
        };
        let Some((Ok(s), Ok(ns))) = date.split_once('.').map(|(a, b)| (a.parse(), b.parse()))
        else {
            continue;
        };
        if sha == TAKEN_BACK {
            out.remove(name);
        } else if let (64, Ok(size)) = (sha.len(), size.parse()) {
            out.insert(
                name.to_string(),
                Seen {
                    size,
                    date: (s, ns),
                    sha: sha.to_string(),
                },
            );
        }
    }
    Ok(out)
}

struct List {
    file: fs::File,
    files: u32,
    bytes: u64,
}

impl List {
    fn open(at: &Path) -> Result<Self, String> {
        let named = |e: std::io::Error| format!("{}: {e}", at.display());
        let mut file = fs::OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(at)
            .map_err(named)?;
        // A line that a power cut left unfinished goes: with an end put
        // to it, half a name would be a name.
        let mut old = Vec::new();
        file.read_to_end(&mut old).map_err(named)?;
        let whole = old.iter().rposition(|b| *b == b'\n').map_or(0, |n| n + 1);
        if whole < old.len() {
            file.set_len(whole as u64).map_err(named)?;
        }
        Ok(Self {
            file,
            files: 0,
            bytes: 0,
        })
    }

    fn add(&mut self, s: &Seen, name: &str) -> Result<(), String> {
        writeln!(self.file, "{}", line(s, name)).map_err(|e| e.to_string())?;
        self.files += 1;
        self.bytes += s.size;
        if self.files >= KEEP_FILES || self.bytes >= KEEP_BYTES {
            self.keep()?;
        }
        Ok(())
    }

    /// On the disk when it returns.
    fn take_back(&mut self, name: &str) -> Result<(), String> {
        writeln!(self.file, "2 {TAKEN_BACK} 0 0.0 {name}").map_err(|e| e.to_string())?;
        self.keep()
    }

    fn keep(&mut self) -> Result<(), String> {
        (self.files, self.bytes) = (0, 0);
        self.file.sync_data().map_err(|e| e.to_string())
    }
}

/// Reads `from` to its end, writes it to `to` where given; the SHA-256 and
/// the number of bytes. `tick` hears how many so far.
fn pass(
    from: &mut fs::File,
    mut to: Option<&mut fs::File>,
    tick: &mut dyn FnMut(u64),
) -> std::io::Result<(String, u64)> {
    let mut e = crate::fasthash::Sha256::default();
    let mut buf = vec![0u8; BLOCK];
    let mut all = 0u64;
    loop {
        let n = from.read(&mut buf)?;
        if n == 0 {
            break;
        }
        e.input(&buf[..n]);
        if let Some(t) = to.as_deref_mut() {
            t.write_all(&buf[..n])?;
        }
        all += n as u64;
        tick(all);
    }
    Ok((e.finish(), all))
}

fn sync_dir(dir: &Path) -> std::io::Result<()> {
    fs::File::open(dir)?.sync_all()
}

/// The name a copy has until it is complete: one that nothing in the archive
/// has, so a person's own file is never written over.
fn free_name(j: &Job) -> String {
    const FIRST: &str = ".alp-copy";
    let taken: HashSet<&str> = j
        .files
        .iter()
        .chain(j.dirs)
        .filter_map(|f| f.file_name()?.to_str())
        .filter(|n| n.starts_with(FIRST))
        .collect();
    let mut name = FIRST.to_string();
    let mut n = 0u64;
    while taken.contains(name.as_str()) {
        n += 1;
        name = format!("{FIRST}-{n}");
    }
    name
}

/// Copy one file: the temporary name `tmp`, its own date, on the disk, then
/// its real name.
fn copy_one(j: &Job, f: &Path, tmp: &str, tick: &mut dyn FnMut(u64)) -> std::io::Result<Seen> {
    let mut src = fs::File::open(j.plain.join(f))?;
    let m = src.metadata()?;
    let to = j.enc.join(f);
    let parent = to.parent().unwrap_or(j.enc);
    let tmp = parent.join(tmp);
    let mut out = fs::File::create(&tmp)?;
    let (sha, size) = pass(&mut src, Some(&mut out), tick)?;
    if size != m.len() {
        return Err(std::io::Error::other("it changed while it was read"));
    }
    // A photo without a date inside has only this one.
    out.set_times(fs::FileTimes::new().set_modified(m.modified()?))?;
    if let Some(o) = j.owner {
        std::os::unix::fs::fchown(&out, Some(o), Some(o))?;
    }
    out.sync_all()?;
    drop(out);
    fs::rename(&tmp, &to)?;
    sync_dir(parent)?;
    Ok(Seen {
        size,
        date: (m.mtime(), m.mtime_nsec()),
        sha,
    })
}

/// Files in the encrypted copy that the open archive does not have (deleted
/// there after an earlier run, a copy cut half way, or a folder where a file
/// is now and the other way round). `j.enc` is only the new copy, not in use
/// yet.
fn remove_strays(
    j: &Job,
    rel: &Path,
    files: &HashSet<&Path>,
    dirs: &HashSet<&Path>,
) -> std::io::Result<()> {
    for e in fs::read_dir(j.enc.join(rel))? {
        let e = e?;
        let r = rel.join(e.file_name());
        if e.file_type()?.is_dir() {
            remove_strays(j, &r, files, dirs)?;
            // A folder that was deleted between two runs goes too: the
            // copy would otherwise hold what the archive doesn't.
            if !dirs.contains(r.as_path()) {
                fs::remove_dir(e.path())?;
            }
        } else if !files.contains(r.as_path()) {
            fs::remove_file(e.path())?;
        }
    }
    Ok(())
}

/// Copy every file, then read every copy back and compare. `fresh` is
/// called between the two: what was written must come from the disk, not
/// from memory. `Ok`: the encrypted copy holds every file of the open
/// archive, byte for byte.
pub fn run(
    j: &Job,
    fresh: &mut dyn FnMut() -> Result<(), String>,
    say: &mut dyn FnMut(At),
) -> Result<(), String> {
    let named = |f: &Path, e: std::io::Error| format!("{}: {e}", f.display());
    // Every folder, with the folders on the way to it and to every file.
    let files: HashSet<&Path> = j.files.iter().map(|f| f.as_path()).collect();
    let mut dirs: HashSet<&Path> = HashSet::new();
    for p in j
        .files
        .iter()
        .filter_map(|f| f.parent())
        .chain(j.dirs.iter().map(|d| d.as_path()))
    {
        let mut all = p.ancestors();
        while all.next().is_some_and(|a| dirs.insert(a)) {}
    }
    // First: a file where a folder must be would stop every try.
    remove_strays(j, Path::new(""), &files, &dirs).map_err(|e| e.to_string())?;
    for d in j.dirs {
        let to = j.enc.join(d);
        fs::create_dir_all(&to).map_err(|e| named(d, e))?;
        if let Some(o) = j.owner {
            std::os::unix::fs::chown(&to, Some(o), Some(o)).map_err(|e| named(d, e))?;
        }
    }
    let tmp = free_name(j);

    let mut sizes = Vec::with_capacity(j.files.len());
    for f in j.files {
        sizes.push(
            fs::metadata(j.plain.join(f))
                .map_err(|e| named(f, e))?
                .len(),
        );
    }
    let mut at = At {
        half: Half::Copy,
        files: 0,
        all_files: j.files.len(),
        bytes: 0,
        all_bytes: sizes.iter().sum(),
    };
    say(at);
    let mut copied = read_list(j.copied)?;
    let checked = read_list(j.checked)?;
    let mut list = List::open(j.copied)?;
    for (f, size) in j.files.iter().zip(&sizes) {
        let name = word(f);
        let m = fs::metadata(j.plain.join(f)).map_err(|e| named(f, e))?;
        let done = copied.get(&name).is_some_and(|s| s.same_file(&m))
            && fs::metadata(j.enc.join(f)).is_ok_and(|c| c.is_file() && c.len() == m.len());
        if !done {
            // A copy that was read back once and is gone since: what is
            // written now must be read back too, also after a power cut.
            if checked.contains_key(&name) {
                List::open(j.checked)?.take_back(&name)?;
            }
            let s = copy_one(j, f, &tmp, &mut |n| {
                say(At {
                    bytes: at.bytes + n.min(*size),
                    ..at
                });
            })
            .map_err(|e| named(f, e))?;
            list.add(&s, &name)?;
            copied.insert(name, s);
        }
        at.files += 1;
        at.bytes += size;
        say(at);
    }
    list.keep()?;

    fresh()?;
    at = At {
        half: Half::Check,
        files: 0,
        bytes: 0,
        ..at
    };
    say(at);
    let checked = read_list(j.checked)?;
    let mut list = List::open(j.checked)?;
    for (f, size) in j.files.iter().zip(&sizes) {
        let name = word(f);
        let want = copied
            .get(&name)
            .cloned()
            .ok_or_else(|| format!("{}: it was not copied", f.display()))?;
        if checked.get(&name) != Some(&want) {
            let mut tick = |n: u64| {
                say(At {
                    bytes: at.bytes + n.min(*size),
                    ..at
                });
            };
            let mut back = |f: &Path| -> std::io::Result<String> {
                Ok(pass(&mut fs::File::open(j.enc.join(f))?, None, &mut tick)?.0)
            };
            let mut want = want;
            if back(f).ok().as_ref() != Some(&want.sha) {
                // Once more; a disk that does it twice cannot be trusted.
                want = copy_one(j, f, &tmp, &mut |_| {}).map_err(|e| named(f, e))?;
                // What was just written is still in memory, and would match
                // whatever the disk made of it.
                fresh()?;
                if back(f).map_err(|e| named(f, e))? != want.sha {
                    return Err(format!(
                        "{} differs after copying; nothing was deleted",
                        f.display()
                    ));
                }
            }
            list.add(&want, &name)?;
        }
        at.files += 1;
        at.bytes += size;
        say(at);
    }
    list.keep()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    struct Two(PathBuf);
    impl Two {
        fn new(name: &str) -> Self {
            let d = std::env::temp_dir().join(format!("alp-enccopy-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&d);
            fs::create_dir_all(d.join("plain/a/b")).unwrap();
            fs::create_dir_all(d.join("enc")).unwrap();
            Self(d)
        }
        fn put(&self, rel: &str, body: &[u8]) {
            fs::write(self.0.join("plain").join(rel), body).unwrap();
        }
        /// How many files were copied and how many read back is not said,
        /// so the lists are counted.
        fn run(&self, files: &[&str]) -> Result<(usize, usize), String> {
            self.run_with(files, Ok(()))
        }
        /// `between`: how the step between copying and checking ends.
        fn run_with(
            &self,
            files: &[&str],
            between: Result<(), String>,
        ) -> Result<(usize, usize), String> {
            let d = &self.0;
            let files: Vec<PathBuf> = files.iter().map(PathBuf::from).collect();
            let dirs = [PathBuf::from("a"), PathBuf::from("a/b")];
            let (copied, checked) = (d.join("copied"), d.join("checked"));
            let count = |p: &Path| {
                fs::read_to_string(p)
                    .unwrap_or_default()
                    .lines()
                    .filter(|l| !l.is_empty())
                    .count()
            };
            let before = (count(&copied), count(&checked));
            run(
                &Job {
                    plain: &d.join("plain"),
                    enc: &d.join("enc"),
                    files: &files,
                    dirs: &dirs,
                    copied: &copied,
                    checked: &checked,
                    owner: None,
                },
                &mut || between.clone(),
                &mut |_| {},
            )?;
            Ok((count(&copied) - before.0, count(&checked) - before.1))
        }
        fn enc(&self, rel: &str) -> Option<Vec<u8>> {
            fs::read(self.0.join("enc").join(rel)).ok()
        }
    }
    impl Drop for Two {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_copy_made_again_is_read_back_again() {
        let t = Two::new("again");
        t.put("a/1.jpg", b"one");
        assert_eq!(t.run(&["a/1.jpg"]).unwrap(), (1, 1));
        assert_eq!(t.run(&["a/1.jpg"]).unwrap(), (0, 0));
        fs::remove_file(t.0.join("enc/a/1.jpg")).unwrap();
        // The check's list has the line that takes the old one back too.
        assert_eq!(t.run(&["a/1.jpg"]).unwrap(), (1, 2));
        assert_eq!(t.run(&["a/1.jpg"]).unwrap(), (0, 0));
    }

    #[test]
    fn a_copy_made_again_is_read_back_also_after_a_cut() {
        let t = Two::new("cut");
        t.put("a/1.jpg", b"one");
        t.run(&["a/1.jpg"]).unwrap();
        fs::remove_file(t.0.join("enc/a/1.jpg")).unwrap();
        assert!(t.run_with(&["a/1.jpg"], Err("cut".into())).is_err());
        // What the disk made of it is not what was written.
        fs::write(t.0.join("enc/a/1.jpg"), b"onX").unwrap();
        assert_eq!(t.run(&["a/1.jpg"]).unwrap(), (0, 1));
        assert_eq!(t.enc("a/1.jpg").unwrap(), b"one");
    }

    #[test]
    fn copies_everything_with_its_date_and_goes_on_later() {
        let t = Two::new("all");
        t.put("a/1.jpg", b"one");
        t.put("a/b/line\nbreak.jpg", b"two");
        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        fs::File::options()
            .append(true)
            .open(t.0.join("plain/a/1.jpg"))
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(old))
            .unwrap();
        let files = ["a/1.jpg", "a/b/line\nbreak.jpg"];
        assert_eq!(t.run(&files), Ok((2, 2)));
        assert_eq!(t.enc("a/1.jpg").unwrap(), b"one");
        assert_eq!(t.enc("a/b/line\nbreak.jpg").unwrap(), b"two");
        let m = fs::metadata(t.0.join("enc/a/1.jpg")).unwrap();
        assert_eq!(m.modified().unwrap(), old);
        // Again: nothing is copied or read twice.
        assert_eq!(t.run(&files), Ok((0, 0)));
    }

    #[test]
    fn what_changed_since_a_failed_run_is_copied_again() {
        let t = Two::new("changed");
        t.put("a/1.jpg", b"one");
        t.put("a/gone.jpg", b"gone");
        assert_eq!(t.run(&["a/1.jpg", "a/gone.jpg"]), Ok((2, 2)));
        // The gallery ran on the open archive: same size, other content.
        t.put("a/1.jpg", b"ONE");
        fs::File::options()
            .append(true)
            .open(t.0.join("plain/a/1.jpg"))
            .unwrap()
            .set_times(
                fs::FileTimes::new().set_modified(SystemTime::now() + Duration::from_secs(9)),
            )
            .unwrap();
        fs::remove_file(t.0.join("plain/a/gone.jpg")).unwrap();
        fs::write(t.0.join("enc/a/.alp-copy"), b"half").unwrap();
        // A folder that the archive no longer has, with a file in it.
        fs::create_dir_all(t.0.join("enc/secret/data")).unwrap();
        fs::write(t.0.join("enc/secret/data/x"), b"x").unwrap();
        // Two lines in the check's list: the old one taken back, the new one.
        assert_eq!(t.run(&["a/1.jpg"]), Ok((1, 2)));
        assert!(!t.0.join("enc/secret").exists());
        assert!(t.0.join("enc/a/b").is_dir());
        assert_eq!(t.enc("a/1.jpg").unwrap(), b"ONE");
        assert_eq!(t.enc("a/gone.jpg"), None);
        assert_eq!(t.enc("a/.alp-copy"), None);
    }

    #[test]
    fn a_copy_that_went_bad_is_found_and_made_again() {
        let t = Two::new("bad");
        t.put("a/1.jpg", b"one");
        assert_eq!(t.run(&["a/1.jpg"]), Ok((1, 1)));
        // Not read back yet, and the disk lost it: same size, other bytes.
        fs::remove_file(t.0.join("checked")).unwrap();
        fs::write(t.0.join("enc/a/1.jpg"), b"\0\0\0").unwrap();
        assert_eq!(t.run(&["a/1.jpg"]), Ok((0, 1)));
        assert_eq!(t.enc("a/1.jpg").unwrap(), b"one");
    }

    /// A disk that loses what is written to it: the second look must come
    /// from the disk too, or the only good copy is deleted later.
    #[test]
    fn a_disk_that_does_it_twice_is_not_trusted() {
        let t = Two::new("twice");
        t.put("a/1.jpg", b"one");
        let d = t.0.clone();
        let go = |fresh: &mut dyn FnMut() -> Result<(), String>| {
            run(
                &Job {
                    plain: &d.join("plain"),
                    enc: &d.join("enc"),
                    files: &[PathBuf::from("a/1.jpg")],
                    dirs: &[PathBuf::from("a")],
                    copied: &d.join("copied"),
                    checked: &d.join("checked"),
                    owner: None,
                },
                fresh,
                &mut |_| {},
            )
        };
        // What memory forgets is replaced by what the disk really holds.
        let r = go(&mut || fs::write(d.join("enc/a/1.jpg"), b"\0\0\0").map_err(|e| e.to_string()));
        assert!(r.as_ref().is_err_and(|e| e.contains("differs")), "{r:?}");
        // Cannot be read from the disk: nothing was checked.
        assert_eq!(go(&mut || Err("no".into())), Err("no".into()));
        assert_eq!(fs::read_to_string(d.join("checked")).unwrap().trim(), "");
    }

    #[test]
    fn half_a_line_says_nothing() {
        let d = std::env::temp_dir().join(format!("alp-enclist-{}", std::process::id()));
        let s = Seen {
            size: 3,
            date: (-5, 7),
            sha: "a".repeat(64),
        };
        let whole = line(&s, "a/1.jpg");
        fs::write(&d, format!("{whole}\na/old-version.jpg\n{}", &whole[..40])).unwrap();
        let l = read_list(&d).unwrap();
        assert_eq!(l.len(), 1);
        assert_eq!(l["a/1.jpg"], s);
        // The next line does not join the broken one.
        List::open(&d).unwrap().add(&s, "b").unwrap();
        assert_eq!(read_list(&d).unwrap().len(), 2);
        // Cut in the name: that is not another file's name.
        let cut = whole.strip_suffix(".jpg").unwrap();
        fs::write(&d, format!("{whole}\n{cut}")).unwrap();
        assert_eq!(read_list(&d).unwrap().len(), 1);
        List::open(&d).unwrap().add(&s, "b").unwrap();
        let l = read_list(&d).unwrap();
        assert_eq!(l.len(), 2);
        assert!(!l.contains_key("a/1"));
        // Not there is an empty list; what cannot be read is not.
        assert!(read_list(&d.join("x")).is_err());
        assert!(read_list(&d.with_extension("none")).unwrap().is_empty());
        fs::remove_file(&d).unwrap();
        assert_eq!(word(Path::new("a b%/é")), "a%20b%25/%c3%a9");
    }
}
