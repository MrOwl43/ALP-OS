// SPDX-License-Identifier: AGPL-3.0-or-later
//! The Secret folder (ADR 0037, demo 0.28 `files`): one folder of the
//! archive that is always encrypted, also in an archive that is not, closed
//! until its password is typed on this computer's own screen.
//!
//! On the disk it is `.alp-secret` in the archive's top folder: gocryptfs'
//! encrypted files in `data`, and its master key wrapped by the folder's own
//! password (`password.conf`). That is the only wrapper: not the ALP-OS
//! Password, not the recovery words, and nothing here can bring it back
//! (owner, 2026-12-22).
//!
//! - **Open** means mounted at [`MNT`], for root alone. The photo service,
//!   the search, the phones and the Terminal never see it.
//! - **What belongs to it stays in it:** the list of its files, the notes of
//!   imports, exports and moves are in the folder itself, never in the index
//!   or a log.
//! - **Closed means unmounted.** Whoever reads or writes in it has a
//!   [`Hold`]; it is unmounted when the last one is gone, never by force and
//!   never "later" (lazily). Until then the state says that it is still
//!   closing.

use std::fs;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt, lchown};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::fail::Fail;
use crate::vault::{self, Error};
use crate::{archive, export, filefound, import, importjob, index, pool, secret_move, work};

/// The folder in the archive, one that is being made, and one that is being
/// deleted.
pub const DIR: &str = ".alp-secret";
const NEW: &str = ".alp-secret.new";
const GONE: &str = ".alp-secret.gone";
/// Where it is seen while it is open. `/run` is memory: no trace is left.
pub const MNT: &str = "/run/alp/secret";
/// In the folder: the person's files, laid out as the archive's own, and
/// our lists.
const FILES: &str = "files";
const NOTES: &str = "alp";
/// scrypt's cost (log2) for a password a person chose, as for the archive's.
const SCRYPTN: u8 = 18;
/// Closed after so long without use.
pub const IDLE: Duration = Duration::from_secs(300);
/// A password of its own: whoever took the disk away can guess without end.
/// 9: the owner's choice (2026-12-25); scrypt makes every guess slow.
pub const MIN_PASSWORD: usize = 9;
/// The longest wait for readers when it must close now.
const LET_GO: Duration = Duration::from_secs(20);

/// Backups stand still so long at most while the folder is made.
const STILL: Duration = Duration::from_secs(60);

type Settle = fn(&Path) -> std::io::Result<()>;

/// [`archive::settle_synced`] for [`Settle`].
fn settle_synced(made: &Path) -> std::io::Result<()> {
    archive::settle_synced(made).map_err(std::io::Error::other)
}

fn sync(at: &Path) -> std::io::Result<()> {
    fs::File::open(at)?.sync_all()
}

/// What gocryptfs has just made in its folder `data` is on the disk: what is
/// in it, and each new folder's own small file, which it never syncs.
fn sync_fresh(data: &Path) -> std::io::Result<()> {
    sync_all(&fresh(data)?)
}

/// What [`sync_fresh`] waits for.
fn fresh(data: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut v = vec![data.to_path_buf()];
    for f in fs::read_dir(data)? {
        let at = f?.path();
        let own = at.join("gocryptfs.diriv");
        match fs::symlink_metadata(&own) {
            Ok(_) => v.push(own),
            // A file, or a folder of ours.
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) => {}
            Err(e) => return Err(e),
        }
        v.push(at);
    }
    Ok(v)
}

/// All of `at` is on the disk. Asked for together: one after the other, each
/// waits anew behind all that a busy disk still has to write (measured: over
/// four minutes for a new folder).
pub(crate) fn sync_all(at: &[PathBuf]) -> std::io::Result<()> {
    std::thread::scope(|s| {
        let all: Vec<_> = at.iter().map(|p| s.spawn(move || sync(p))).collect();
        all.into_iter().try_for_each(|t| {
            t.join()
                .unwrap_or_else(|_| Err(std::io::Error::other("the sync ended badly")))
        })
    })
}

/// A new empty folder in memory, for root alone. The caller removes it.
fn memory_dir(name: &str) -> std::io::Result<PathBuf> {
    static ONE: AtomicU64 = AtomicU64::new(0);
    let dir = Path::new("/run/alp").join(format!(
        "{name}-{}-{}",
        std::process::id(),
        ONE.fetch_add(1, Ordering::Relaxed)
    ));
    remove_all(&dir)?;
    let _ = fs::create_dir_all("/run/alp");
    private_dir(&dir)?;
    Ok(dir)
}

/// The folder on the disk.
#[derive(Debug, Clone)]
pub struct Folder {
    at: PathBuf,
}

impl Folder {
    pub fn in_archive(files: &Path) -> Self {
        Self {
            at: files.join(DIR),
        }
    }

    /// There is one, whole or damaged: what is there can be deleted.
    pub fn exists(&self) -> bool {
        fs::symlink_metadata(&self.at).is_ok()
    }

    /// It has all that is needed to open it, and none of that is a link.
    fn whole(&self) -> bool {
        self.has_files() && is_file(&self.conf())
    }

    fn has_files(&self) -> bool {
        let dir = |p: &Path| fs::symlink_metadata(p).is_ok_and(|m| m.is_dir());
        dir(&self.at) && dir(&self.data())
    }

    /// Nothing in it can be read any more, with whatever password.
    fn damaged(&self) -> bool {
        self.exists() && !(self.has_files() && (is_file(&self.conf()) || is_file(&self.spare())))
    }

    /// Is its key file one that [`Folder::make`] wrote? Whoever had the disk
    /// could have changed what gocryptfs does with new files, for example
    /// so that their names stay readable.
    fn ours(&self) -> bool {
        Self::ours_at(&self.conf())
    }

    /// The flags are what gocryptfs 2.5.1 (the image's) writes; [`make`]
    /// proves them for every new folder before it can hold a file.
    ///
    /// [`make`]: Folder::make
    fn ours_at(conf: &Path) -> bool {
        const FLAGS: [&str; 6] = [
            "DirIV",
            "EMENames",
            "GCMIV128",
            "HKDF",
            "LongNames",
            "Raw64",
        ];
        let v: Value = is_file(conf)
            .then(|| fs::read(conf).ok())
            .flatten()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let mut flags: Vec<&str> = v["FeatureFlags"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        flags.sort_unstable();
        v["Version"] == 2 && flags == FLAGS
    }

    fn data(&self) -> PathBuf {
        self.at.join("data")
    }

    fn conf(&self) -> PathBuf {
        self.at.join("password.conf")
    }

    /// The same key file once more: a disk that cannot read those few bytes
    /// would take every file with them.
    fn spare(&self) -> PathBuf {
        self.at.join("password.spare")
    }

    /// Another password's key file, until it is proven.
    fn next(&self) -> PathBuf {
        self.at.join("password.next")
    }

    /// Both look right, but they are not the same. A change of password never
    /// leaves that ([`Folder::rewrap`]), so one of them is damaged, and only
    /// the password tells which.
    fn two_keys(&self) -> bool {
        let (conf, spare) = (self.conf(), self.spare());
        Self::ours_at(&conf)
            && Self::ours_at(&spare)
            && fs::read(&conf).ok() != fs::read(&spare).ok()
    }

    /// The key file and its spare are the same again: a lost or changed one
    /// is made from the other. What is replaced is kept beside them, in case
    /// it was the right one after all.
    fn mend(&self) -> Result<(), Error> {
        match (Self::ours_at(&self.conf()), Self::ours_at(&self.spare())) {
            // Which one is right is not known here.
            (true, true) | (false, false) => Ok(()),
            (true, false) => self.replace(&self.conf(), &self.spare()),
            (false, true) => self.replace(&self.spare(), &self.conf()),
        }
    }

    /// The key file to open the folder with. Of [`Folder::two_keys`] it is
    /// the one that `password` opens, and the other is made from it.
    fn key(&self, password: &str) -> Result<PathBuf, Error> {
        if !self.two_keys() {
            return Ok(self.conf());
        }
        for (right, other) in [(self.conf(), self.spare()), (self.spare(), self.conf())] {
            // A damaged one can fail in other ways than a wrong password.
            if matches!(self.opens_with(&right, password), Ok(true)) {
                return match self.replace(&right, &other) {
                    Ok(()) => Ok(self.conf()),
                    // On a disk that cannot be written it opens all the same.
                    Err(e) => {
                        eprintln!("alpd: secret folder: its second key file: {e}");
                        Ok(right)
                    }
                };
            }
        }
        Err(Error::WrongPassword)
    }

    /// Put a copy of the key file `from` at `to`, and what was there aside.
    fn replace(&self, from: &Path, to: &Path) -> Result<(), Error> {
        let io = |e: std::io::Error| Error::Failed(format!("the Secret folder: {e}"));
        if fs::symlink_metadata(to).is_ok() {
            fs::rename(to, self.at.join("password.odd")).map_err(io)?;
        }
        let new = self.at.join("password.copy");
        let _ = fs::remove_file(&new);
        fs::copy(from, &new).map_err(io)?;
        fs::File::open(&new)
            .and_then(|f| f.sync_all())
            .and_then(|()| fs::rename(&new, to))
            .map_err(io)?;
        vault::sync_dir(&self.at).map_err(Error::Failed)
    }

    /// Make it, locked with `password`. It gets its name only when it is
    /// whole, so a power cut leaves no half-made folder that looks like one.
    fn make(files: &Path, password: &str, settle: Settle) -> Result<Self, Error> {
        let io = |e: std::io::Error| Error::Failed(format!("the Secret folder: {e}"));
        let new = Self {
            at: files.join(NEW),
        };
        let real = Self::in_archive(files);
        if fs::symlink_metadata(&real.at).is_ok() {
            return Err(Error::Failed("there is a Secret folder already".into()));
        }
        // Never held a file of the person's: those come after the rename.
        // One that cannot be removed (its folders can be unreadable after a
        // power cut) goes with the deleted ones.
        remove_all(&new.at)
            .or_else(|_| fs::rename(&new.at, free_gone(files)))
            .map_err(io)?;
        private_dir(&new.at).map_err(io)?;
        private_dir(&new.data()).map_err(io)?;
        part(2);
        // In memory first: gocryptfs waits for the disk after each file, and
        // the disk can be busy. The key file is wrapped already.
        let tmp = memory_dir("secret-new").map_err(io)?;
        let made = vault::init_n(&tmp, password, SCRYPTN).and_then(|()| {
            // Not beside the files it opens, and not under gocryptfs' own
            // name.
            fs::copy(tmp.join("gocryptfs.conf"), new.conf()).map_err(io)?;
            fs::copy(
                tmp.join("gocryptfs.diriv"),
                new.data().join("gocryptfs.diriv"),
            )
            .map_err(io)
        });
        let _ = fs::remove_dir_all(&tmp);
        made?;
        // Before it can hold a file: a key file that we would not know again
        // is no folder.
        if !new.whole() || !new.ours() {
            return Err(Error::Failed(
                "gocryptfs made a key file that ALP-OS does not know".into(),
            ));
        }
        part(3);
        fs::copy(new.conf(), new.spare()).map_err(io)?;
        sync_all(&[
            new.conf(),
            new.spare(),
            new.data().join("gocryptfs.diriv"),
            new.data(),
            new.at.clone(),
        ])
        .map_err(io)?;
        part(4);
        settle(&new.at).map_err(io)?;
        part(5);
        fs::rename(&new.at, &real.at).map_err(io)?;
        vault::sync_dir(files).map_err(Error::Failed)?;
        Ok(real)
    }

    /// Does `password` open it? A copy of the wrapper in memory is wrapped
    /// again and thrown away.
    fn opens(&self, password: &str) -> Result<bool, Error> {
        match self.key(password) {
            Ok(conf) => self.opens_with(&conf, password),
            Err(Error::WrongPassword) => Ok(false),
            Err(e) => Err(e),
        }
    }

    fn opens_with(&self, conf: &Path, password: &str) -> Result<bool, Error> {
        let io = |e: std::io::Error| Error::Failed(format!("the Secret folder: {e}"));
        let dir = memory_dir("secret-check").map_err(io)?;
        // The new wrapper is thrown away, but it exists for a moment: with
        // the password it already had, it tells nobody anything new.
        let res = vault::copy_rewrapped(conf, &dir.join("conf"), &self.data(), password, password);
        let _ = fs::remove_dir_all(&dir);
        match res {
            Ok(()) => Ok(true),
            Err(Error::WrongPassword) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Its password is `new` from now on, instead of `old`.
    fn rewrap(&self, old: &str, new: &str) -> Result<(), Error> {
        let io = |e: std::io::Error| Error::Failed(format!("the Secret folder: {e}"));
        let next = self.next();
        vault::copy_rewrapped_n(&self.conf(), &next, &self.data(), old, new, Some(SCRYPTN))?;
        // The old one goes only for one that is proven: with a key file that
        // does not open, every file in the folder would be lost.
        let proven = if Self::ours_at(&next) {
            self.opens_with(&next, new)
        } else {
            Ok(false)
        };
        if !matches!(proven, Ok(true)) {
            let _ = fs::remove_file(&next);
            return Err(proven.err().unwrap_or_else(|| {
                Error::Failed("the new password does not open the new key file".into())
            }));
        }
        // Nothing the old password opens may stay, not even as a spare. They
        // go first, for good: so two key files that differ never come from
        // here, also not after a power cut.
        for old in [self.spare(), self.at.join("password.odd")] {
            match fs::remove_file(&old) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(io(e)),
                _ => {}
            }
        }
        vault::sync_dir(&self.at).map_err(Error::Failed)?;
        fs::rename(&next, self.conf()).map_err(io)?;
        vault::sync_dir(&self.at).map_err(Error::Failed)?;
        // It has its new password already: a spare that fails now is made
        // at the next opening.
        if let Err(e) = self.mend() {
            eprintln!("alpd: secret folder: its second key file: {e}");
        }
        Ok(())
    }

    /// Its name goes first, so that a power cut leaves nothing that is
    /// neither a folder nor gone, then the wrapped key. The files themselves
    /// are for [`clear_gone`], which also goes on after a power cut.
    fn forget(&self, files: &Path) -> std::io::Result<()> {
        let gone = free_gone(files);
        fs::rename(&self.at, &gone)?;
        fs::File::open(files)?.sync_all()?;
        burn_keys(&gone)
    }
}

fn is_file(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.is_file())
}

/// Write over the files directly in `at` (the wrapped key) and delete them.
fn burn_keys(at: &Path) -> std::io::Result<()> {
    if !fs::symlink_metadata(at)?.is_dir() {
        return Ok(());
    }
    for f in fs::read_dir(at)?.flatten() {
        if !f.file_type()?.is_file() {
            continue;
        }
        // Written over in place where the file system does that (exFAT,
        // NTFS, ext4). Btrfs and SSDs keep old blocks: the screen makes no
        // promise about those.
        let _ = fs::set_permissions(f.path(), fs::Permissions::from_mode(0o600));
        let len = usize::try_from(f.metadata()?.len().min(1 << 20)).unwrap_or(0);
        if let Ok(mut o) = fs::OpenOptions::new().write(true).open(f.path()) {
            let _ = o.write_all(&vec![0u8; len]);
            let _ = o.sync_all();
        }
        fs::remove_file(f.path())?;
    }
    fs::File::open(at)?.sync_all()
}

/// A free name for a folder on its way out (an earlier one may still be
/// going).
fn free_gone(files: &Path) -> PathBuf {
    (0u32..)
        .map(|n| files.join(format!("{GONE}{n}")))
        .find(|p| fs::symlink_metadata(p).is_err())
        .unwrap_or_else(|| files.join(GONE))
}

/// Delete what is left of deleted Secret folders. Can take long; goes on
/// after a restart ([`tidy`]).
fn clear_gone(files: &Path) {
    for f in fs::read_dir(files).into_iter().flatten().flatten() {
        if !is_gone(&f.file_name()) {
            continue;
        }
        let at = f.path();
        let done = if f.file_type().is_ok_and(|t| t.is_dir()) {
            // The keys first, whatever else fails.
            burn_keys(&at).and_then(|()| fs::remove_dir_all(&at))
        } else {
            fs::remove_file(&at)
        };
        if let Err(e) = done {
            eprintln!(
                "alpd: the deleted Secret folder is not gone yet: {}",
                e.kind()
            );
        }
    }
}

fn has_gone(files: &Path) -> bool {
    fs::read_dir(files)
        .into_iter()
        .flatten()
        .flatten()
        .any(|f| is_gone(&f.file_name()))
}

fn is_gone(name: &std::ffi::OsStr) -> bool {
    name.to_str()
        .and_then(|n| n.strip_prefix(GONE))
        .is_some_and(|r| r.bytes().all(|b| b.is_ascii_digit()))
}

/// [`clear_gone`] in the background, one at a time; [`json`] says so while
/// it runs.
fn clear_beside() {
    static ONE: Mutex<()> = Mutex::new(());
    std::thread::spawn(|| {
        let _one = ONE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let files = Path::new(archive::FILES_MNT);
        if !has_gone(files) {
            return;
        }
        let line = work::begin(work::Kind::DeleteFiles);
        CLEARING.store(true, Ordering::Relaxed);
        clear_gone(files);
        CLEARING.store(false, Ordering::Relaxed);
        if has_gone(files) {
            line.failed();
        } else {
            line.done();
        }
    });
}

/// The files of a deleted folder are being deleted.
static CLEARING: AtomicBool = AtomicBool::new(false);

fn private_dir(at: &Path) -> std::io::Result<()> {
    fs::DirBuilder::new().mode(0o700).create(at)
}

fn remove_all(at: &Path) -> std::io::Result<()> {
    match fs::remove_dir_all(at) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

// ------------------------------------------------------------ wrong tries

/// How many wrong passwords in a row were typed for the folder. Kept, so
/// that switching the computer off and on gives no new tries.
const TRIES: &str = "alp/secret-tries";

pub fn kept_tries() -> u32 {
    fs::read_to_string(index::path(TRIES))
        .ok()
        .and_then(|t| t.trim().parse().ok())
        .unwrap_or(0)
}

pub fn keep_tries(n: u32) {
    let at = index::path(TRIES);
    let done = if n == 0 {
        match fs::remove_file(&at) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        }
    } else {
        index::write_atomic(&at, &n.to_string())
    };
    if let Err(e) = done {
        eprintln!("alpd: secret folder: the count of wrong tries is not kept: {e}");
    }
}

// ------------------------------------------------------------ open or not

/// Who may look into it: the console session that typed the password, for
/// as long as it uses it.
struct Access {
    by: Option<String>,
    used: Instant,
}

/// Why it is open to look and to copy out only: nothing goes in, nothing is
/// changed or deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LookOnly {
    /// The archive is read-only: one of its disks is missing.
    Disk,
    /// Its key file is not as we wrote it. The files are still the person's.
    Key,
}

impl LookOnly {
    fn name(self) -> &'static str {
        match self {
            LookOnly::Disk => "disk",
            LookOnly::Key => "key",
        }
    }
}

#[derive(Default)]
struct Now {
    access: Option<Access>,
    /// It is being opened, made or deleted, and since when.
    step: Option<&'static str>,
    since: Option<Instant>,
    /// Why the last one was not made, or not opened after it was made.
    failed: Option<&'static str>,
    /// How far making it came: one of [`PARTS`], from 1.
    part: usize,
    /// Jobs and requests that are in it.
    holds: usize,
    /// It could not be unmounted at the last try.
    stuck: bool,
    /// It must stay closed: see [`keep_shut`].
    shut: usize,
    /// How often it was locked: an opening that takes long sees that it was
    /// locked meanwhile.
    locks: u64,
    /// How it is mounted.
    look_only: Option<LookOnly>,
}

static NOW: Mutex<Now> = Mutex::new(Now {
    access: None,
    step: None,
    since: None,
    failed: None,
    part: 0,
    holds: 0,
    stuck: false,
    shut: 0,
    locks: 0,
    look_only: None,
});

fn now() -> std::sync::MutexGuard<'static, Now> {
    NOW.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Somebody is in the folder: it is not unmounted before this is dropped.
#[derive(Debug)]
pub struct Hold(());

/// Begins a log line about work in the folder, so that
/// [`crate::live::boot_log_text`] knows it and leaves it out.
pub(crate) fn log_word(way: Option<&Hold>) -> &'static str {
    if way.is_some() { "secret folder: " } else { "" }
}

impl Drop for Hold {
    fn drop(&mut self) {
        // This thread's last folder is kept open by the reader; one in here
        // would keep the folder from closing.
        import::let_go();
        let mut n = now();
        n.holds = n.holds.saturating_sub(1);
    }
}

fn mounted() -> bool {
    vault::is_mounted(Path::new(MNT))
}

/// Can anything be read in it now?
pub fn is_mounted() -> bool {
    mounted()
}

/// Into the folder, for the session `by`. `quiet`: not a use of it (a look
/// that the screen does by itself).
pub fn enter(by: Option<&str>, quiet: bool) -> Result<Hold, Fail> {
    let mut n = now();
    let ok = n
        .access
        .as_ref()
        .is_some_and(|a| a.by.as_deref() == by && a.used.elapsed() < IDLE);
    if !ok || n.step.is_some() || n.shut > 0 || !mounted() {
        return Err(locked());
    }
    if !quiet && let Some(a) = n.access.as_mut() {
        a.used = Instant::now();
    }
    n.holds += 1;
    Ok(Hold(()))
}

fn locked() -> Fail {
    Fail::new("secret.locked", "The Secret folder is locked.")
}

/// The person's files in it, and our lists.
pub fn files() -> PathBuf {
    Path::new(MNT).join(FILES)
}

pub fn notes() -> PathBuf {
    Path::new(MNT).join(NOTES)
}

/// The notes of one copy out of a folder that cannot be written.
pub(crate) fn notes_in_memory() -> PathBuf {
    let at = PathBuf::from("/run/alp/secret-notes");
    let _ = remove_all(&at);
    let _ = private_dir(&at);
    at
}

pub fn catalog() -> PathBuf {
    notes().join("files.catalog")
}

fn folder() -> Folder {
    Folder::in_archive(Path::new(archive::FILES_MNT))
}

/// It can be changed.
fn usable() -> Result<(), Fail> {
    readable()?;
    if pool::is_degraded() {
        return Err(not_open());
    }
    Ok(())
}

/// It can be looked into: also an archive with a disk missing, which is
/// read-only. That is when a person most wants to copy files out.
fn readable() -> Result<(), Fail> {
    if !index::is_open() || !archive::is_open() {
        return Err(not_open());
    }
    Ok(())
}

fn not_open() -> Fail {
    Fail::new(
        "archive.not_open",
        "Your archive is not ready. Check that all its disks are plugged in.",
    )
}

/// Open to look and to copy out only?
pub fn look_only() -> bool {
    now().look_only.is_some()
}

/// Nothing goes into it, or is changed in it, while it is open that way.
pub fn may_change() -> Result<(), Fail> {
    if look_only() {
        return Err(Fail::new(
            "secret.look_only",
            "The Secret folder is open to look and to copy out only.",
        ));
    }
    Ok(())
}

pub fn exists() -> bool {
    archive::is_open() && folder().exists()
}

/// One of the slow steps at a time; ends when dropped.
struct Step;

impl Step {
    fn begin(name: &'static str) -> Result<Self, Fail> {
        let mut n = now();
        if n.step.is_some() || n.shut > 0 {
            return Err(Fail::new(
                "secret.busy",
                "The Secret folder is busy. Try again in a moment.",
            ));
        }
        n.step = Some(name);
        n.since = Some(Instant::now());
        // Not when it is opened: a wrong password does not take away why.
        if matches!(name, "creating" | "deleting") {
            n.failed = None;
            n.part = 0;
        }
        Ok(Self)
    }
}

/// What making it does, one after the other: the journal has when each one
/// began, and the page shows the number of one that takes long.
const PARTS: [&str; 7] = [
    "backups stand still",
    "its key",
    "its files are saved",
    "they are safe on the disk",
    "it gets its name",
    "it is opened",
    "its own folders",
];

/// Making it is at this one of [`PARTS`] now. Not while it is only opened.
fn part(number: usize) {
    let mut n = now();
    if n.step == Some("creating") {
        n.part = number;
        let all = PARTS.len();
        let what = PARTS.get(number - 1).unwrap_or(&"");
        eprintln!("alpd: secret folder: making it, step {number} of {all}: {what}");
    }
}

impl Drop for Step {
    fn drop(&mut self) {
        let mut n = now();
        n.step = None;
        n.since = None;
    }
}

/// While this is kept nobody opens, changes or deletes the folder: the
/// whole archive is being copied or closed.
pub struct KeepShut(());

pub fn keep_shut() -> KeepShut {
    now().shut += 1;
    KeepShut(())
}

impl Drop for KeepShut {
    fn drop(&mut self) {
        let mut n = now();
        n.shut = n.shut.saturating_sub(1);
    }
}

/// What gocryptfs said, for the screen. The password is wrong: `wrong`.
fn say(e: &Error, wrong: Fail) -> Fail {
    match e {
        Error::WrongPassword => wrong,
        e => {
            eprintln!("alpd: secret folder: {e}");
            Fail::new(
                "secret.failed",
                "The Secret folder could not be opened. Nothing in it was changed.",
            )
        }
    }
}

pub fn wrong() -> Fail {
    Fail::new("password.wrong", "That password is not right.")
}

/// Mount it and see that its own folders are there.
fn mount(password: &str, look_only: bool) -> Result<(), Error> {
    let f = folder();
    if !look_only {
        // After Encrypt later the copy belongs to the archive's user. The
        // names in it say nothing, but they are nobody's business either.
        let _ = lchown(&f.at, Some(0), Some(0));
        let _ = fs::set_permissions(&f.at, fs::Permissions::from_mode(0o700));
    }
    let at = Path::new(MNT);
    if !mounted() {
        let _ = fs::create_dir_all(at.parent().unwrap_or(at));
        let _ = fs::remove_dir(at);
        private_dir(at)
            .or_else(|e| {
                if e.kind() == std::io::ErrorKind::AlreadyExists {
                    fs::set_permissions(at, fs::Permissions::from_mode(0o700))
                } else {
                    Err(e)
                }
            })
            .map_err(|e| Error::Failed(e.to_string()))?;
    }
    part(6);
    let conf = f.key(password)?;
    vault::secret_mount(&conf, &f.data(), at, password, look_only)?;
    if look_only {
        return Ok(());
    }
    // Of a change of password that was cut off before it was one.
    for n in fs::read_dir(&f.at).into_iter().flatten().flatten() {
        let name = n.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("password.next") || name == "password.copy" {
            let _ = fs::remove_file(n.path());
        }
    }
    // Unfinished copies of a move or an import that was cut off.
    for d in [import::TAKING, import::STAGING] {
        let _ = import::clear_staging(&files().join(d));
    }
    part(7);
    let mut new = false;
    let mut res = Ok(());
    for d in [files(), notes()] {
        if !d.is_dir() {
            new = true;
            res = res.and_then(|()| private_dir(&d));
        }
    }
    if new {
        res = res
            .and_then(|()| sync_fresh(&f.data()))
            .and_then(|()| settle_synced(&f.at));
    } else if let Err(e) = import::mend_lists(&notes(), &catalog()) {
        eprintln!("alpd: secret folder: its lists: {}", e.kind());
    }
    res.map_err(|e| {
        let _ = vault::secret_unmount(at);
        Error::Failed(format!("the Secret folder: {e}"))
    })
}

/// How the folder may be opened: `None`, as always. One that lost its files
/// or its key files cannot be, and stays as it is.
fn sound(f: &Folder) -> Result<Option<LookOnly>, Fail> {
    if !f.exists() {
        return Err(none());
    }
    if !pool::is_degraded()
        && let Err(e) = f.mend()
    {
        eprintln!("alpd: secret folder: its second key file: {e}");
    }
    if !f.whole() {
        return Err(Fail::new(
            "secret.damaged",
            "The Secret folder is damaged and cannot be opened: its key file is missing. Nothing was deleted.",
        ));
    }
    Ok(if !f.ours() {
        Some(LookOnly::Key)
    } else if pool::is_degraded() {
        Some(LookOnly::Disk)
    } else {
        None
    })
}

/// `locks`: as it was when the opening began.
fn let_in(by: Option<String>, look_only: Option<LookOnly>, locks: u64) -> Result<(), Fail> {
    let mut n = now();
    n.stuck = false;
    n.look_only = look_only;
    if n.locks != locks {
        // It closes by itself: nobody is in it.
        return Err(locked());
    }
    secret_move::may_look();
    n.failed = None;
    n.access = Some(Access {
        by,
        used: Instant::now(),
    });
    Ok(())
}

/// Why this is no password for the folder.
pub fn check_new(password: &str) -> Result<(), Fail> {
    if password.chars().count() < MIN_PASSWORD {
        return Err(Fail::new(
            "secret.password_short",
            format!("Use at least {MIN_PASSWORD} characters."),
        ));
    }
    if password.chars().count() > 200 || password.contains(['\n', '\r', '\0']) {
        return Err(Fail::new(
            "secret.password_letters",
            "This password is too long or has a character that cannot be used.",
        ));
    }
    Ok(())
}

/// [`create`], but nobody waits longer than `limit`: a busy disk can take
/// minutes. After that the answer is `secret.slow`, the work goes on by
/// itself, and the state says how it ends.
/// `made` is called once there is a new folder, however late.
pub fn create_within(
    limit: Duration,
    password: &str,
    by: Option<String>,
    made: impl FnOnce() + Send + 'static,
) -> Result<(), Fail> {
    let pw = zeroize::Zeroizing::new(password.to_string());
    patient(limit, move || {
        let r = create(&pw, by);
        // Locked: it was made, and closed at once or not opened yet.
        if r.as_ref().map_or_else(
            |f| matches!(f.key, "secret.locked" | "secret.made_locked"),
            |()| true,
        ) {
            made();
        }
        r
    })
}

fn patient(
    limit: Duration,
    work: impl FnOnce() -> Result<(), Fail> + Send + 'static,
) -> Result<(), Fail> {
    let (tell, told) = std::sync::mpsc::sync_channel(0);
    std::thread::Builder::new()
        .name("secret".into())
        .spawn(move || {
            let r = crate::job::caught(work).unwrap_or_else(|| {
                Err(Fail::new(
                    "secret.not_made",
                    "The Secret folder could not be made.",
                ))
            });
            if let Err(std::sync::mpsc::SendError(Err(f))) = tell.send(r) {
                eprintln!("alpd: secret folder: making it ended late: {}", f.key);
                now().failed = Some(f.key);
            }
        })
        .map_err(|e| {
            eprintln!("alpd: secret folder: {e}");
            Fail::new("secret.not_made", "The Secret folder could not be made.")
        })?;
    told.recv_timeout(limit).unwrap_or_else(|_| {
        Err(Fail::new(
            "secret.slow",
            "Your backup disk is busy, so this takes longer. It goes on by itself.",
        ))
    })
}

/// Make the folder with its new password and open it for `by`.
pub fn create(password: &str, by: Option<String>) -> Result<(), Fail> {
    usable()?;
    check_new(password)?;
    let _step = Step::begin("creating")?;
    let locks = now().locks;
    if exists() || mounted() {
        return Err(Fail::new(
            "secret.exists",
            "There is a Secret folder already.",
        ));
    }
    // Behind a running backup it would wait for minutes (owner, 2026-12-28).
    part(1);
    let _still = crate::breather::hold(STILL);
    let root = Path::new(archive::FILES_MNT);
    // The page keeps why, and how far it came.
    let failed = |f: Fail| {
        now().failed = Some(f.key);
        f
    };
    let f = Folder::make(root, password, settle_synced).map_err(|e| failed(not_made(e)))?;
    // It took long, and meanwhile it had to stay closed: it is there, locked.
    {
        let n = now();
        if n.shut > 0 || n.locks != locks {
            return Err(locked());
        }
    }
    // Opened with the password as the person typed it, before anything can
    // go in.
    if let Err(e) = mount(password, false) {
        return Err(failed(not_opened(&f, root, e)));
    }
    let_in(by, None, locks)?;
    eprintln!("alpd: secret folder: making it: done");
    Ok(())
}

fn not_made(e: Error) -> Fail {
    eprintln!("alpd: secret folder: not made: {e}");
    Fail::new("secret.not_made", "The Secret folder could not be made.")
}

/// It is whole, but the first opening came to nothing. One that its own
/// password does not open is no folder. A slow disk or a busy system says
/// nothing against it: it stays, and its password opens it later (before,
/// it was deleted, and the page asked to make it again; owner 0.3.65).
fn not_opened(f: &Folder, root: &Path, e: Error) -> Fail {
    if e == Error::WrongPassword {
        let _ = f.forget(root);
        clear_beside();
        return not_made(e);
    }
    eprintln!("alpd: secret folder: made, but not opened: {e}");
    Fail::new(
        "secret.made_locked",
        "Your Secret folder was made, but it could not be opened yet. Type its password to open it.",
    )
}

/// Open it for `by`. `password.wrong` when that is not its password.
pub fn open(password: &str, by: Option<String>) -> Result<(), Fail> {
    readable()?;
    let _step = Step::begin("opening")?;
    let locks = now().locks;
    let mut only = sound(&folder())?;
    let ok = if mounted() {
        only = only.or(now().look_only);
        // Still open for a copy that is not finished: the password is asked
        // all the same.
        folder()
            .opens(password)
            .and_then(|ok| ok.then_some(()).ok_or(Error::WrongPassword))
    } else {
        mount(password, only.is_some())
    };
    ok.map_err(|e| say(&e, wrong()))?;
    let_in(by, only, locks)
}

fn none() -> Fail {
    Fail::new("secret.none", "There is no Secret folder.")
}

fn changeable(f: &Folder) -> Result<(), Fail> {
    match sound(f)? {
        None => Ok(()),
        Some(_) => Err(Fail::new(
            "secret.look_only",
            "The Secret folder can only be looked at and copied out now.",
        )),
    }
}

/// Is this the folder's password?
pub fn check(password: &str) -> Result<(), Fail> {
    usable()?;
    let _step = Step::begin("checking")?;
    changeable(&folder())?;
    match folder().opens(password) {
        Ok(true) => Ok(()),
        Ok(false) => Err(wrong()),
        Err(e) => Err(say(&e, wrong())),
    }
}

/// Another password instead of `old`.
pub fn change(old: &str, new: &str) -> Result<(), Fail> {
    usable()?;
    check_new(new)?;
    let _step = Step::begin("checking")?;
    let f = folder();
    changeable(&f)?;
    f.rewrap(old, new).map_err(|e| say(&e, wrong()))
}

/// Nobody may look into it any more; what is being copied ends at a safe
/// point (`stop`), or goes to its end first.
pub fn lock(stop: bool) {
    {
        let mut n = now();
        n.access = None;
        n.locks += 1;
        // What only looks has no end worth waiting for.
        secret_move::stop_look();
    }
    if stop {
        importjob::stop_secret();
        export::stop_secret();
        secret_move::ask_stop();
    }
    close_if_free();
}

/// Called every second or so while it is open: `session` says whether the
/// session `by` is still signed in. `false`: it is closed, and need not be
/// looked at any more.
pub fn tick(session: &dyn Fn(Option<&str>) -> bool) -> bool {
    {
        let mut n = now();
        let over = n
            .access
            .as_ref()
            .is_some_and(|a| a.used.elapsed() >= IDLE || !session(a.by.as_deref()));
        if over {
            n.access = None;
            secret_move::stop_look();
        }
    }
    if !archive::is_open() {
        now().access = None;
    }
    close_if_free();
    mounted()
}

/// Unmount it when nobody may look and nobody is in it.
fn close_if_free() {
    {
        let mut n = now();
        if n.access.is_some() || n.step.is_some() || n.holds > 0 || !mounted() {
            return;
        }
        // Nobody gets in meanwhile, and the state can still be asked.
        n.step = Some("closing");
    }
    let _step = Step;
    let r = vault::secret_unmount(Path::new(MNT));
    if r.is_ok() {
        forget_jobs();
    }
    let mut n = now();
    if let Err(e) = &r
        && !n.stuck
    {
        eprintln!("alpd: secret folder: still open: {e}");
    }
    n.stuck = r.is_err();
}

/// What the screen knew about work in the folder goes with it.
fn forget_jobs() {
    importjob::forget_secret();
    filefound::LISTS.forget(filefound::SECRET);
    export::forget_secret();
    secret_move::forget();
}

/// It must close now (switching off, closing the archive, alpd's start).
/// The jobs in it are asked to stop; an error: it is still open. Also from
/// another process than alpd (`alpctl live archive close`).
pub fn shut() -> Result<(), String> {
    shut_but(None)
}

/// `mine`: the step the caller itself is in.
fn shut_but(mine: Option<&str>) -> Result<(), String> {
    let t = Instant::now();
    loop {
        // Again and again: one may have been about to start.
        importjob::stop_secret();
        export::stop_secret();
        secret_move::ask_stop();
        let late = t.elapsed() > LET_GO;
        let (busy, holds) = {
            let mut n = now();
            n.access = None;
            n.locks += 1;
            (n.step.is_some_and(|s| Some(s) != mine), n.holds)
        };
        if late || (!busy && holds == 0) {
            if !mounted() {
                // It could still be mounted behind the caller's back.
                return if busy {
                    Err("the Secret folder is still being made or opened".into())
                } else {
                    Ok(())
                };
            }
            let r = vault::secret_unmount(Path::new(MNT));
            if r.is_ok() {
                forget_jobs();
            }
            if r.is_ok() || late {
                // The reason names where it is seen; this goes into errors
                // and logs that others read.
                return r.map_err(|e| {
                    eprintln!("alpd: secret folder: still open: {e}");
                    "the Secret folder is still in use".into()
                });
            }
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Delete the folder and all that is in it, for good. The caller checked who
/// asks.
pub fn delete() -> Result<(), Fail> {
    usable()?;
    let not = |e: String| {
        eprintln!("alpd: secret folder: not deleted: {e}");
        Fail::new(
            "secret.not_deleted",
            "The Secret folder is still in use and was not deleted. Try again in a moment.",
        )
    };
    let _step = Step::begin("deleting")?;
    shut_but(Some("deleting")).map_err(not)?;
    let f = folder();
    if fs::symlink_metadata(&f.at).is_err() {
        return Err(none());
    }
    let root = Path::new(archive::FILES_MNT);
    let r = f.forget(root);
    clear_beside();
    // Without its name it is gone, whatever else failed: that goes on by
    // itself.
    if f.exists() {
        r.map_err(|e| not(e.to_string()))?;
    }
    Ok(())
}

/// Its lists are being written for a deleted file.
static LISTS: Mutex<()> = Mutex::new(());

/// Work that adds to the folder's lists waits here once it said that it
/// began: a file that is being deleted is off them first.
pub fn lists_free() {
    drop(
        LISTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    );
}

/// Delete one file in the open folder, for good.
pub fn remove(_hold: &Hold, at: &Path) -> Result<(), Fail> {
    may_change()?;
    // Asked with the lists taken: work that begins now waits for them, and
    // work that began before is seen here.
    let _lists = LISTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let free = import::not_listing();
    if free.is_none() || secret_move::working() || (importjob::working() && importjob::for_secret())
    {
        return Err(Fail::new(
            "secret.busy",
            "Files are being copied into the Secret folder. Wait until that is finished.",
        ));
    }
    let not = |e: std::io::Error| {
        eprintln!("alpd: secret folder: a file was not deleted: {}", e.kind());
        Fail::new("secret.not_removed", "This file could not be deleted.")
    };
    match import::remove_file(&files(), at) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(not(e)),
        _ => {}
    }
    import::Catalog::without(&catalog(), &|p| p == at).map_err(not)
}

/// Once the archive is open: go on deleting what was deleted, and drop a
/// folder that was never finished.
pub fn tidy() {
    let root = Path::new(archive::FILES_MNT);
    if let Ok(_step) = Step::begin("checking") {
        let _ = remove_all(&root.join(NEW));
    }
    if fs::read_dir(root).is_ok_and(|mut d| d.any(|f| f.is_ok_and(|f| is_gone(&f.file_name())))) {
        clear_beside();
    }
}

/// `state.secret`, for the signed-in session `by` only.
pub fn json(by: Option<&str>) -> Value {
    if !archive::is_open() {
        return json!({"phase": "none"});
    }
    let (open, step, stuck, holds, since, failed, part) = {
        let n = now();
        let open = n
            .access
            .as_ref()
            .filter(|a| a.by.as_deref() == by)
            .map(|a| IDLE.saturating_sub(a.used.elapsed()).as_secs());
        (
            open,
            n.step,
            n.stuck,
            n.holds,
            n.since.map(|t| t.elapsed().as_secs()),
            n.failed,
            n.part,
        )
    };
    let is = mounted();
    let f = folder();
    let there = f.exists();
    let phase = match (step, open) {
        (Some(s), _) if s != "checking" => s,
        (_, Some(_)) if is => "open",
        _ if is && stuck && holds == 0 => "still_open",
        _ if is => "closing",
        _ if there => "locked",
        _ => "none",
    };
    let mut v = json!({
        "phase": phase,
        "min_password": MIN_PASSWORD,
        // The files of a deleted one are still going.
        "clearing": CLEARING.load(Ordering::Relaxed),
        "closes_in": open.filter(|_| phase == "open"),
    });
    // The page says so when it takes long, or why it came to nothing.
    if step == Some(phase) {
        v["seconds"] = since.into();
    }
    let failed = failed.filter(|_| matches!(phase, "none" | "locked"));
    v["failed"] = failed.into();
    if part > 0 && (phase == "creating" || failed.is_some()) {
        v["part"] = part.into();
        v["parts"] = PARTS.len().into();
    }
    if phase == "open" {
        v["move"] = secret_move::json();
        v["look_only"] = now().look_only.map(LookOnly::name).into();
    }
    // No password helps: the page says so instead of asking for one.
    if phase == "locked" {
        v["damaged"] = f.damaged().into();
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    /// Tests with real folders need gocryptfs. A computer without it skips
    /// them; where they are required (CI) that is a failure.
    fn there(cmd: &str) -> bool {
        let is = Command::new(cmd)
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok();
        assert!(
            is || std::env::var_os("ALP_REQUIRE_GOCRYPTFS").is_none(),
            "{cmd} is missing"
        );
        is
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("alp-secret-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    const PW: &str = "a long password";

    #[test]
    fn nobody_waits_for_ever() {
        assert!(patient(Duration::from_secs(5), || Ok(())).is_ok());
        let no = || Err(Fail::new("secret.exists", ""));
        assert_eq!(
            patient(Duration::from_secs(5), no).unwrap_err().key,
            "secret.exists"
        );
        let t = Instant::now();
        let slow = patient(Duration::from_millis(50), || {
            std::thread::sleep(Duration::from_millis(400));
            Err(Fail::new("secret.not_made", ""))
        });
        assert_eq!(slow.unwrap_err().key, "secret.slow");
        assert!(t.elapsed() < Duration::from_millis(350));
        // How it ended is told by the state.
        let end = Instant::now() + Duration::from_secs(5);
        while now().failed.is_none() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(now().failed.take(), Some("secret.not_made"));
    }

    /// Owner report 0.3.65: a new folder that could not be opened in time was
    /// deleted, and the page asked to make it again.
    #[test]
    fn a_new_folder_stays_when_only_opening_it_failed() {
        if !there("gocryptfs") {
            return;
        }
        let d = dir("not-opened");
        let f = Folder::make(&d, PW, |_| Ok(())).unwrap();
        for e in [Error::Timeout("slow".into()), Error::Failed("busy".into())] {
            assert_eq!(not_opened(&f, &d, e).key, "secret.made_locked");
            assert!(f.exists() && f.whole() && f.ours());
            assert!(f.opens(PW).unwrap());
        }
        // One that does not open with its own password is none.
        assert_eq!(
            not_opened(&f, &d, Error::WrongPassword).key,
            "secret.not_made"
        );
        assert!(!f.exists());
    }

    #[test]
    fn a_password_of_nine_characters_is_enough() {
        assert_eq!(
            check_new("12345678").unwrap_err().key,
            "secret.password_short"
        );
        // Characters, not bytes.
        assert!(check_new("ééééééééé").is_ok());
        assert!(check_new("éééééééé").is_err());
    }

    #[test]
    fn a_password_of_its_own_is_long() {
        assert!(check_new("eight ch").is_err());
        assert!(check_new("twelve chars").is_ok());
        assert!(check_new("ΒΓκξ τΒΑε αζΓ").is_ok(), "letters, not bytes");
        assert!(check_new("twelve chars\nand a line").is_err());
    }

    #[test]
    fn new_folders_of_gocryptfs_are_synced_with_their_own_file() {
        let d = dir("fresh");
        fs::create_dir_all(d.join("a")).unwrap();
        fs::write(d.join("a/gocryptfs.diriv"), "x").unwrap();
        fs::create_dir_all(d.join("b")).unwrap();
        fs::write(d.join("gocryptfs.diriv"), "x").unwrap();
        sync_fresh(&d).unwrap();
        assert!(
            sync_fresh(&d.join("none")).is_err(),
            "nothing is passed over"
        );
    }

    #[test]
    fn a_folder_is_whole_or_not_there() {
        if !there("gocryptfs") {
            return;
        }
        let d = dir("make");
        // What a power cut left while it was made is replaced.
        fs::create_dir_all(d.join(NEW).join("data")).unwrap();
        fs::write(d.join(NEW).join("data/gocryptfs.conf"), "half").unwrap();
        let f = Folder::make(&d, PW, |_| Ok(())).unwrap();
        assert!(f.exists());
        assert!(!d.join(NEW).exists());
        // The key is not beside the files it opens.
        assert!(!f.data().join("gocryptfs.conf").exists());
        for at in [&f.at, &f.data()] {
            let mode = fs::metadata(at).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
        assert!(f.opens(PW).unwrap());
        assert!(!f.opens("another password").unwrap());
        // One wrapper: nothing but its password opens it.
        let mut names: Vec<_> = fs::read_dir(&f.at)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, ["data", "password.conf", "password.spare"]);
        assert_eq!(fs::read(f.conf()).unwrap(), fs::read(f.spare()).unwrap());
        // Never a second one over the first.
        assert!(Folder::make(&d, PW, |_| Ok(())).is_err());
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn a_key_file_that_was_changed_opens_nothing() {
        if !there("gocryptfs") {
            return;
        }
        let d = dir("ours");
        let f = Folder::make(&d, PW, |_| Ok(())).unwrap();
        assert!(f.whole() && f.ours());
        assert_eq!(sound(&f), Ok(None));
        let conf = fs::read_to_string(f.conf()).unwrap();
        // gocryptfs would open this one, and keep names readable.
        let odd = conf.replace("\"EMENames\"", "\"PlaintextNames\"");
        assert_ne!(odd, conf);
        let put = |at: &Path, text: &str| {
            let _ = fs::remove_file(at);
            fs::write(at, text).unwrap();
        };
        // The second one takes its place, and the odd one is kept.
        put(&f.conf(), &odd);
        assert_eq!(sound(&f), Ok(None));
        assert_eq!(fs::read_to_string(f.conf()).unwrap(), conf);
        assert_eq!(fs::read_to_string(f.at.join("password.odd")).unwrap(), odd);
        // So it does for one that is gone, or that is only half there.
        fs::remove_file(f.conf()).unwrap();
        assert!(!f.damaged());
        assert_eq!(sound(&f), Ok(None));
        put(&f.spare(), &conf[..40]);
        assert_eq!(sound(&f), Ok(None));
        assert_eq!(fs::read_to_string(f.spare()).unwrap(), conf);
        assert!(f.opens(PW).unwrap());
        // Both changed: its files can be copied out, but nothing goes in.
        put(&f.conf(), &odd);
        put(&f.spare(), &odd);
        assert_eq!(sound(&f), Ok(Some(LookOnly::Key)));
        assert_eq!(changeable(&f).unwrap_err().key, "secret.look_only");
        assert!(!f.damaged());
        // Without any it stays as it is. There is still something to delete,
        // and never a second folder in its place.
        fs::remove_file(f.conf()).unwrap();
        fs::remove_file(f.spare()).unwrap();
        assert_eq!(sound(&f).unwrap_err().key, "secret.damaged");
        assert!(f.exists() && !f.whole() && f.damaged());
        assert!(Folder::make(&d, PW, |_| Ok(())).is_err());
        f.forget(&d).unwrap();
        assert!(!f.exists());
        // A link is no folder of ours.
        std::os::unix::fs::symlink(&d, &f.at).unwrap();
        assert!(f.exists() && !f.whole());
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn a_new_password_replaces_the_old_one() {
        if !there("gocryptfs") {
            return;
        }
        let d = dir("rewrap");
        let f = Folder::make(&d, PW, |_| Ok(())).unwrap();
        assert_eq!(
            f.rewrap("not the one", "new password"),
            Err(Error::WrongPassword)
        );
        assert!(f.opens(PW).unwrap(), "unchanged");
        f.rewrap(PW, "new password").unwrap();
        assert!(!f.opens(PW).unwrap());
        assert!(f.opens("new password").unwrap());
        // Not even a spare opens with the old one.
        assert!(!f.opens_with(&f.spare(), PW).unwrap());
        let mut names: Vec<_> = fs::read_dir(&f.at)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, ["data", "password.conf", "password.spare"]);
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn a_damaged_key_file_never_replaces_the_right_one() {
        if !there("gocryptfs") {
            return;
        }
        for hurt in ["password.conf", "password.spare"] {
            let d = dir("damaged-key");
            let f = Folder::make(&d, PW, |_| Ok(())).unwrap();
            // One letter of the wrapped key, as a bad block or a disk
            // without checksums can change it: it still looks right.
            let at = f.at.join(hurt);
            let _ = fs::set_permissions(&at, fs::Permissions::from_mode(0o600));
            let mut v: Value = serde_json::from_slice(&fs::read(&at).unwrap()).unwrap();
            let key = v["EncryptedKey"].as_str().unwrap().to_string();
            let other = if &key[9..10] == "A" { "B" } else { "A" };
            v["EncryptedKey"] = format!("{}{other}{}", &key[..9], &key[10..]).into();
            fs::write(&at, v.to_string()).unwrap();
            assert!(f.two_keys());
            f.mend().unwrap();
            assert!(f.two_keys(), "not known yet which one is right");
            assert!(!f.opens("not the password").unwrap());
            assert!(f.two_keys(), "a wrong password does not tell either");
            assert!(f.opens(PW).unwrap(), "{hurt}");
            assert!(!f.two_keys());
            assert!(f.opens_with(&f.conf(), PW).unwrap());
            assert!(f.opens_with(&f.spare(), PW).unwrap());
            // And no change of password leaves two that differ.
            f.rewrap(PW, "new password").unwrap();
            assert!(!f.two_keys() && f.opens("new password").unwrap());
            assert!(!f.at.join("password.odd").exists());
            let _ = fs::remove_dir_all(d);
        }
    }

    #[test]
    fn a_torn_list_is_mended() {
        if !there("gocryptfs") || !there("fusermount3") {
            return;
        }
        let d = dir("torn");
        let f = Folder::make(&d, PW, |_| Ok(())).unwrap();
        let at = d.join("open");
        fs::create_dir(&at).unwrap();
        let mounted = |yes: bool| {
            let mut c = if yes {
                let mut c = Command::new("gocryptfs");
                c.args(["-q", "-nosyslog", "-config"])
                    .args([&f.conf(), &f.data(), &at]);
                c
            } else {
                let mut c = Command::new("fusermount3");
                c.arg("-u").arg(&at);
                c
            };
            let mut c = c
                .stdin(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            // fusermount3 reads nothing and may be gone by now: the exit code tells.
            let _ = c.stdin.take().unwrap().write_all(PW.as_bytes());
            c.wait().unwrap().success()
        };
        if !mounted(true) {
            assert!(std::env::var_os("ALP_REQUIRE_GOCRYPTFS").is_none());
            return;
        }
        let list = at.join("files.catalog");
        let line = |n: usize| format!("{n:064} 3 2024-01-05 Other/{n}.jpg\n");
        let text: String = (0..200).map(line).collect();
        fs::write(&list, &text).unwrap();
        assert!(mounted(false));
        // Half of the last block, as a power cut leaves it on ext4.
        let file = fs::read_dir(f.data())
            .unwrap()
            .flatten()
            .find(|e| e.metadata().unwrap().len() > 4096)
            .unwrap()
            .path();
        let len = fs::metadata(&file).unwrap().len();
        fs::OpenOptions::new()
            .write(true)
            .open(&file)
            .unwrap()
            .set_len(len - 40)
            .unwrap();
        assert!(mounted(true));
        assert!(fs::read(&list).is_err(), "as torn as on the disk");
        import::mend_lists(&at, &list).unwrap();
        let now = fs::read_to_string(&list).unwrap();
        assert!(text.starts_with(&now) && now.ends_with('\n') && now.lines().count() > 100);
        assert!(
            at.join("files.relist").exists(),
            "the lost lines are looked for"
        );
        // And it takes lines again.
        let mut o = fs::OpenOptions::new().append(true).open(&list).unwrap();
        o.write_all(line(1000).as_bytes()).unwrap();
        drop(o);
        import::mend_lists(&at, &list).unwrap();
        assert!(fs::read_to_string(&list).unwrap().ends_with(&line(1000)));
        assert!(mounted(false));
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn a_lock_while_it_opens_counts() {
        let before = now().locks;
        lock(false);
        assert_eq!(let_in(None, None, before).unwrap_err().key, "secret.locked");
        assert!(now().access.is_none());
    }

    #[test]
    fn deleting_takes_the_keys_first() {
        if !there("gocryptfs") {
            return;
        }
        let d = dir("forget");
        fs::create_dir_all(d.join("Cameras")).unwrap();
        fs::create_dir_all(d.join(".alp-secret.gone-not-ours")).unwrap();
        let f = Folder::make(&d, PW, |_| Ok(())).unwrap();
        fs::write(f.data().join("abc"), "encrypted").unwrap();
        f.forget(&d).unwrap();
        assert!(!f.exists());
        let gone = d.join(format!("{GONE}0"));
        assert!(gone.join("data/abc").exists());
        assert!(!gone.join("password.conf").exists());
        // A new one can be made while the old files go.
        Folder::make(&d, PW, |_| Ok(())).unwrap();
        // Also one whose key was still there when the power went.
        let cut = d.join(format!("{GONE}7"));
        private_dir(&cut).unwrap();
        fs::write(cut.join("password.conf"), "a key").unwrap();
        clear_gone(&d);
        assert!(!gone.exists() && !cut.exists());
        assert!(d.join("Cameras").exists() && d.join(".alp-secret.gone-not-ours").exists());
        assert!(f.exists());
        let _ = fs::remove_dir_all(d);
    }

    /// The real command line, but for `systemd-run`: files go in, are
    /// unreadable on the disk and come back.
    #[test]
    fn files_go_in_and_come_back() {
        if !there("gocryptfs") || !Path::new("/dev/fuse").exists() {
            return;
        }
        let d = dir("mount");
        let f = Folder::make(&d, PW, |_| Ok(())).unwrap();
        let at = d.join("seen");
        private_dir(&at).unwrap();
        let args = vault::secret_mount_args(&f.conf(), &f.data(), &at, false);
        let from = args.iter().position(|a| a == "gocryptfs").unwrap();
        let run = |pw: &str| {
            let mut c = Command::new(&args[from])
                .args(&args[from + 1..])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            let mut i = c.stdin.take().unwrap();
            i.write_all(format!("{pw}\n").as_bytes()).unwrap();
            drop(i);
            c.wait().unwrap().code()
        };
        assert_eq!(run("not the one"), Some(vault::EXIT_WRONG_PASSWORD));
        assert!(!vault::is_mounted(&at));
        if run(PW) != Some(0) {
            assert!(std::env::var_os("ALP_REQUIRE_GOCRYPTFS").is_none());
            // No mounts allowed here.
            let _ = fs::remove_dir_all(d);
            return;
        }
        let mi = fs::read_to_string("/proc/self/mountinfo").unwrap();
        let l = mi
            .lines()
            .find(|l| l.contains(at.to_str().unwrap()))
            .unwrap();
        for w in ["nosuid", "nodev", "noexec"] {
            assert!(l.contains(w), "{w}: {l}");
        }
        assert!(!l.contains("allow_other"), "root alone: {l}");
        fs::write(at.join("photo.jpg"), "a private picture").unwrap();
        let raw = Command::new("grep")
            .args(["-r", "private picture"])
            .arg(f.data())
            .output()
            .unwrap();
        assert!(raw.stdout.is_empty());
        assert!(!f.data().join("photo.jpg").exists());
        let end = |at: &Path| {
            assert!(Command::new("umount").arg(at).status().unwrap().success());
        };
        end(&at);
        assert!(!at.join("photo.jpg").exists());
        assert_eq!(run(PW), Some(0));
        assert_eq!(
            fs::read_to_string(at.join("photo.jpg")).unwrap(),
            "a private picture"
        );
        end(&at);
        let _ = fs::remove_dir_all(d);
    }
}
