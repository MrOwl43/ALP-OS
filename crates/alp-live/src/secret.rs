// SPDX-License-Identifier: AGPL-3.0-or-later
//! The Secret folder (ADR 0037, demo 0.28 `files`): one folder of the
//! archive that is always encrypted, also in an archive that is not, closed
//! until its password is typed on this computer's own screen.
//!
//! On the disk it is `.alp-secret` in the archive's top folder: gocryptfs'
//! encrypted files in `data`, and its master key wrapped by the password
//! (`password.conf`), for the ALP-OS Password also by the recovery words
//! (`words.conf`). A folder with a password of its own has only the one
//! wrapper: nothing else opens it, and nothing here can bring it back.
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
use std::os::unix::fs::{DirBuilderExt, PermissionsExt, chown};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::fail::Fail;
use crate::vault::{self, Error};
use crate::{archive, export, importjob, index, pool, secret_move};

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
pub const MIN_PASSWORD: usize = 12;
/// The longest wait for readers when it must close now.
const LET_GO: Duration = Duration::from_secs(20);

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

    pub fn exists(&self) -> bool {
        self.conf().is_file() && self.data().is_dir()
    }

    fn data(&self) -> PathBuf {
        self.at.join("data")
    }

    fn conf(&self) -> PathBuf {
        self.at.join("password.conf")
    }

    fn words(&self) -> PathBuf {
        self.at.join("words.conf")
    }

    /// It has a password of its own.
    pub fn own_password(&self) -> bool {
        self.at.join("own-password").exists()
    }

    pub fn has_words(&self) -> bool {
        self.words().is_file()
    }

    /// Make it, locked with `password`. `words`: the recovery words' secret,
    /// a second way in. It gets its name only when it is whole, so a power
    /// cut leaves no half-made folder that looks like one.
    fn make(files: &Path, password: &str, words: Option<&str>, own: bool) -> Result<Self, Error> {
        let io = |e: std::io::Error| Error::Failed(format!("the Secret folder: {e}"));
        let new = Self {
            at: files.join(NEW),
        };
        let real = Self::in_archive(files);
        if fs::symlink_metadata(&real.at).is_ok() {
            return Err(Error::Failed("there is a Secret folder already".into()));
        }
        // Never held a file of the person's: those come after the rename.
        remove_all(&new.at).map_err(io)?;
        private_dir(&new.at).map_err(io)?;
        private_dir(&new.data()).map_err(io)?;
        vault::init_n(&new.data(), password, SCRYPTN)?;
        // Not beside the files it opens, and not under gocryptfs' own name.
        fs::rename(new.data().join("gocryptfs.conf"), new.conf()).map_err(io)?;
        if let Some(w) = words.filter(|_| !own) {
            vault::copy_rewrapped(&new.conf(), &new.words(), &new.data(), password, w)?;
        }
        if own {
            fs::write(new.at.join("own-password"), b"1\n").map_err(io)?;
        }
        for f in fs::read_dir(&new.at).map_err(io)?.flatten() {
            fs::File::open(f.path())
                .and_then(|f| f.sync_all())
                .map_err(io)?;
        }
        vault::sync_dir(&new.data()).map_err(Error::Failed)?;
        vault::sync_dir(&new.at).map_err(Error::Failed)?;
        fs::rename(&new.at, &real.at).map_err(io)?;
        vault::sync_dir(files).map_err(Error::Failed)?;
        Ok(real)
    }

    /// Does `secret` open it (`words`: by the recovery words' wrapper)? A
    /// copy of the wrapper in memory is wrapped again and thrown away.
    fn opens(&self, words: bool, secret: &str) -> Result<bool, Error> {
        let from = if words { self.words() } else { self.conf() };
        static ONE: AtomicU64 = AtomicU64::new(0);
        let dir = Path::new("/run/alp").join(format!(
            "secret-check-{}-{}",
            std::process::id(),
            ONE.fetch_add(1, Ordering::Relaxed)
        ));
        let io = |e: std::io::Error| Error::Failed(format!("the Secret folder: {e}"));
        remove_all(&dir).map_err(io)?;
        let _ = fs::create_dir_all("/run/alp");
        private_dir(&dir).map_err(io)?;
        // The new wrapper is thrown away, but it exists for a moment: with
        // the password it already had, it tells nobody anything new.
        let res = vault::copy_rewrapped(&from, &dir.join("conf"), &self.data(), secret, secret);
        let _ = fs::remove_dir_all(&dir);
        match res {
            Ok(()) => Ok(true),
            Err(Error::WrongPassword) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Its password is `new` from now on. `old`: the one before, or with
    /// `words` the recovery words' secret.
    fn rewrap(&self, words: bool, old: &str, new: &str) -> Result<(), Error> {
        let from = if words { self.words() } else { self.conf() };
        vault::copy_rewrapped_n(&from, &self.conf(), &self.data(), old, new, Some(SCRYPTN))
    }

    /// First the wrapped keys, so that nothing opens it from then on, then
    /// its name. The files themselves are for [`clear_gone`].
    fn forget(&self, files: &Path) -> std::io::Result<()> {
        for f in fs::read_dir(&self.at)?.flatten() {
            if !f.file_type()?.is_file() {
                continue;
            }
            // Written over in place where the file system does that (exFAT,
            // NTFS, ext4). Btrfs and SSDs keep old blocks: the screen makes
            // no promise about those.
            let _ = fs::set_permissions(f.path(), fs::Permissions::from_mode(0o600));
            let len = usize::try_from(f.metadata()?.len().min(1 << 20)).unwrap_or(0);
            if let Ok(mut o) = fs::OpenOptions::new().write(true).open(f.path()) {
                let _ = o.write_all(&vec![0u8; len]);
                let _ = o.sync_all();
            }
            fs::remove_file(f.path())?;
        }
        fs::File::open(&self.at)?.sync_all()?;
        let gone = free_gone(files);
        fs::rename(&self.at, gone)?;
        fs::File::open(files)?.sync_all()
    }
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
        let ours = f.file_name().to_str().is_some_and(|n| {
            n.strip_prefix(GONE)
                .is_some_and(|r| r.bytes().all(|b| b.is_ascii_digit()))
        });
        if ours
            && f.file_type().is_ok_and(|t| t.is_dir())
            && let Err(e) = fs::remove_dir_all(f.path())
        {
            eprintln!(
                "alpd: the deleted Secret folder is not gone yet: {}",
                e.kind()
            );
        }
    }
}

fn private_dir(at: &Path) -> std::io::Result<()> {
    fs::DirBuilder::new().mode(0o700).create(at)
}

fn remove_all(at: &Path) -> std::io::Result<()> {
    match fs::remove_dir_all(at) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

// ------------------------------------------------------------ open or not

/// Who may look into it: the console session that typed the password, for
/// as long as it uses it.
struct Access {
    by: Option<String>,
    used: Instant,
}

#[derive(Default)]
struct Now {
    access: Option<Access>,
    /// It is being opened, made or deleted.
    step: Option<&'static str>,
    /// Jobs and requests that are in it.
    holds: usize,
    /// It could not be unmounted at the last try.
    stuck: bool,
}

static NOW: Mutex<Now> = Mutex::new(Now {
    access: None,
    step: None,
    holds: 0,
    stuck: false,
});

fn now() -> std::sync::MutexGuard<'static, Now> {
    NOW.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Somebody is in the folder: it is not unmounted before this is dropped.
#[derive(Debug)]
pub struct Hold(());

impl Drop for Hold {
    fn drop(&mut self) {
        // This thread's last folder is kept open by the reader; one in here
        // would keep the folder from closing.
        crate::import::let_go();
        let mut n = now();
        n.holds = n.holds.saturating_sub(1);
    }
}

fn mounted() -> bool {
    vault::is_mounted(Path::new(MNT))
}

/// Into the folder, for the session `by`. `quiet`: not a use of it (a look
/// that the screen does by itself).
pub fn enter(by: Option<&str>, quiet: bool) -> Result<Hold, Fail> {
    let mut n = now();
    let ok = n
        .access
        .as_ref()
        .is_some_and(|a| a.by.as_deref() == by && a.used.elapsed() < IDLE);
    if !ok || n.step.is_some() || !mounted() {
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

pub fn catalog() -> PathBuf {
    notes().join("files.catalog")
}

fn folder() -> Folder {
    Folder::in_archive(Path::new(archive::FILES_MNT))
}

fn usable() -> Result<(), Fail> {
    if !index::is_open() || !archive::is_open() || pool::is_degraded() {
        return Err(Fail::new(
            "archive.not_open",
            "Your archive is not ready. Check that all its disks are plugged in.",
        ));
    }
    Ok(())
}

pub fn exists() -> bool {
    archive::is_open() && folder().exists()
}

/// `None`: there is none.
pub fn own_password() -> Option<bool> {
    exists().then(|| folder().own_password())
}

/// One of the slow steps at a time; ends when dropped.
struct Step;

impl Step {
    fn begin(name: &'static str) -> Result<Self, Fail> {
        let mut n = now();
        if n.step.is_some() {
            return Err(Fail::new(
                "secret.busy",
                "The Secret folder is busy. Try again in a moment.",
            ));
        }
        n.step = Some(name);
        Ok(Self)
    }
}

impl Drop for Step {
    fn drop(&mut self) {
        now().step = None;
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
fn mount(password: &str) -> Result<(), Error> {
    let f = folder();
    // After Encrypt later the copy belongs to the archive's user. The names
    // in it say nothing, but they are nobody's business either.
    let _ = chown(&f.at, Some(0), Some(0));
    let _ = fs::set_permissions(&f.at, fs::Permissions::from_mode(0o700));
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
    vault::secret_mount(&f.conf(), &f.data(), at, password)?;
    for d in [files(), notes()] {
        if !d.is_dir()
            && let Err(e) = private_dir(&d)
        {
            let _ = vault::secret_unmount(at);
            return Err(Error::Failed(format!("the Secret folder: {e}")));
        }
    }
    Ok(())
}

fn let_in(by: Option<String>) {
    let mut n = now();
    n.stuck = false;
    n.access = Some(Access {
        by,
        used: Instant::now(),
    });
}

/// Why this is no password for a folder of its own.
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

/// Make the folder and open it for `by`. The caller has checked the
/// password (the ALP-OS Password, or with `own` a new one) and the words.
pub fn create(
    password: &str,
    words: Option<&str>,
    own: bool,
    by: Option<String>,
) -> Result<(), Fail> {
    usable()?;
    if own {
        check_new(password)?;
    }
    let _step = Step::begin("creating")?;
    if exists() || mounted() {
        return Err(Fail::new(
            "secret.exists",
            "There is a Secret folder already.",
        ));
    }
    let not_made = |e: Error| {
        eprintln!("alpd: secret folder: not made: {e}");
        Fail::new("secret.not_made", "The Secret folder could not be made.")
    };
    let root = Path::new(archive::FILES_MNT);
    let f = Folder::make(root, password, words, own).map_err(not_made)?;
    // Opened with the password as the person typed it, before anything can
    // go in: a folder that does not open is no folder.
    if let Err(e) = mount(password) {
        let _ = f.forget(root);
        clear_gone(root);
        return Err(not_made(e));
    }
    let_in(by);
    Ok(())
}

/// Open it for `by`. `password.wrong` when that is not its password.
pub fn open(password: &str, by: Option<String>) -> Result<(), Fail> {
    usable()?;
    let _step = Step::begin("opening")?;
    if !exists() {
        return Err(none());
    }
    let ok = if mounted() {
        // Still open for a copy that is not finished: the password is asked
        // all the same.
        folder()
            .opens(false, password)
            .and_then(|ok| ok.then_some(()).ok_or(Error::WrongPassword))
    } else {
        mount(password)
    };
    ok.map_err(|e| say(&e, wrong()))?;
    let_in(by);
    Ok(())
}

fn none() -> Fail {
    Fail::new("secret.none", "There is no Secret folder.")
}

/// Is this the folder's password?
pub fn check(password: &str) -> Result<(), Fail> {
    usable()?;
    let _step = Step::begin("checking")?;
    if !exists() {
        return Err(none());
    }
    match folder().opens(false, password) {
        Ok(true) => Ok(()),
        Ok(false) => Err(wrong()),
        Err(e) => Err(say(&e, wrong())),
    }
}

/// How [`rewrap`] gets in.
pub enum Old<'a> {
    Password(&'a str),
    /// The recovery words' secret.
    Words(&'a str),
}

/// Give it the password `new`. For a folder that opens with the ALP-OS
/// Password after that was changed, or a folder with its own.
pub fn rewrap(old: &Old, new: &str) -> Result<(), Fail> {
    usable()?;
    let _step = Step::begin("checking")?;
    let f = folder();
    if !f.exists() {
        return Err(none());
    }
    if f.own_password() {
        check_new(new)?;
    }
    let (words, old) = match old {
        Old::Password(p) => (false, *p),
        Old::Words(_) if !f.has_words() => {
            return Err(Fail::new(
                "secret.no_words",
                "The 12 words do not open this Secret folder.",
            ));
        }
        Old::Words(w) => (true, *w),
    };
    let not_right = if words {
        Fail::new(
            "secret.words_wrong",
            "These words do not open the Secret folder.",
        )
    } else {
        wrong()
    };
    f.rewrap(words, old, new).map_err(|e| say(&e, not_right))
}

/// The ALP-OS Password changes from `old` to `new`: the folder follows, when
/// it is one that opens with it. For whoever changes that password, after
/// the change. `Ok(false)`: nothing to do, or it is not open now (then the
/// screen asks for the old password at the next opening).
pub fn password_changed(old: &str, new: &str) -> Result<bool, Fail> {
    if !exists() || folder().own_password() {
        return Ok(false);
    }
    rewrap(&Old::Password(old), new).map(|()| true)
}

/// Nobody may look into it any more; what is being copied ends at a safe
/// point (`stop`), or goes to its end first.
pub fn lock(stop: bool) {
    now().access = None;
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
    now().access = None;
    importjob::stop_secret();
    export::stop_secret();
    secret_move::ask_stop();
    let t = Instant::now();
    loop {
        let late = t.elapsed() > LET_GO;
        let (busy, holds) = {
            let mut n = now();
            n.access = None;
            (n.step.is_some_and(|s| Some(s) != mine), n.holds)
        };
        if late || (!busy && holds == 0) {
            if !mounted() {
                return Ok(());
            }
            let r = vault::secret_unmount(Path::new(MNT));
            if r.is_ok() {
                forget_jobs();
            }
            if r.is_ok() || late {
                return r;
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
    f.forget(root).map_err(|e| not(e.to_string()))?;
    std::thread::spawn(|| clear_gone(Path::new(archive::FILES_MNT)));
    Ok(())
}

/// Delete one file in the open folder, for good.
pub fn remove(_hold: &Hold, at: &Path) -> Result<(), Fail> {
    if secret_move::working() || (importjob::working() && importjob::for_secret()) {
        return Err(Fail::new(
            "secret.busy",
            "Files are being copied into the Secret folder. Wait until that is finished.",
        ));
    }
    let not = |e: std::io::Error| {
        eprintln!("alpd: secret folder: a file was not deleted: {}", e.kind());
        Fail::new("secret.not_removed", "This file could not be deleted.")
    };
    match crate::import::remove_file(&files(), at) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(not(e)),
        _ => {}
    }
    crate::import::Catalog::without(&catalog(), &|p| p == at).map_err(not)
}

/// Once the archive is open: go on deleting what was deleted, and drop a
/// folder that was never finished.
pub fn tidy() {
    let root = Path::new(archive::FILES_MNT);
    if now().step.is_none() {
        let _ = remove_all(&root.join(NEW));
    }
    clear_gone(root);
}

/// `state.secret`, for the signed-in session `by` only.
pub fn json(by: Option<&str>) -> Value {
    if !archive::is_open() {
        return json!({"phase": "none"});
    }
    let (open, step, stuck, holds) = {
        let n = now();
        let open = n
            .access
            .as_ref()
            .filter(|a| a.by.as_deref() == by)
            .map(|a| IDLE.saturating_sub(a.used.elapsed()).as_secs());
        (open, n.step, n.stuck, n.holds)
    };
    let is = mounted();
    let there = folder().exists();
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
        "own_password": there && folder().own_password(),
        "words": there && folder().has_words(),
        "min_password": MIN_PASSWORD,
        "closes_in": open.filter(|_| phase == "open"),
    });
    if phase == "open" {
        v["move"] = secret_move::json();
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    fn there(cmd: &str) -> bool {
        Command::new(cmd)
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok()
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("alp-secret-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    const PW: &str = "a long password";

    #[test]
    fn a_password_of_its_own_is_long() {
        assert!(check_new("elevenchars").is_err());
        assert!(check_new("twelve chars").is_ok());
        assert!(check_new("שתים עשרה אות").is_ok(), "letters, not bytes");
        assert!(check_new("twelve chars\nand a line").is_err());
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
        let f = Folder::make(&d, PW, Some("the words"), false).unwrap();
        assert!(f.exists() && f.has_words() && !f.own_password());
        assert!(!d.join(NEW).exists());
        // The key is not beside the files it opens.
        assert!(!f.data().join("gocryptfs.conf").exists());
        for at in [&f.at, &f.data()] {
            let mode = fs::metadata(at).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
        assert!(f.opens(false, PW).unwrap());
        assert!(!f.opens(false, "another password").unwrap());
        assert!(!f.opens(false, "the words").unwrap());
        assert!(f.opens(true, "the words").unwrap());
        // Never a second one over the first.
        assert!(Folder::make(&d, PW, None, false).is_err());
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn its_own_password_is_the_only_way_in() {
        if !there("gocryptfs") {
            return;
        }
        let d = dir("own");
        // Words are never written for it, even when given.
        let f = Folder::make(&d, PW, Some("the words"), true).unwrap();
        assert!(f.own_password() && !f.has_words());
        let names: Vec<_> = fs::read_dir(&f.at)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().into_string().unwrap())
            .collect();
        assert_eq!(names.len(), 3, "{names:?}");
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn a_new_password_replaces_the_old_one() {
        if !there("gocryptfs") {
            return;
        }
        let d = dir("rewrap");
        let f = Folder::make(&d, PW, Some("the words"), false).unwrap();
        assert_eq!(
            f.rewrap(false, "not the one", "new password"),
            Err(Error::WrongPassword)
        );
        assert!(f.opens(false, PW).unwrap(), "unchanged");
        f.rewrap(false, PW, "new password").unwrap();
        assert!(!f.opens(false, PW).unwrap());
        assert!(f.opens(false, "new password").unwrap());
        // The words still open it, and give it a password again.
        f.rewrap(true, "the words", "third password").unwrap();
        assert!(f.opens(false, "third password").unwrap());
        assert!(f.opens(true, "the words").unwrap());
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn deleting_takes_the_keys_first() {
        if !there("gocryptfs") {
            return;
        }
        let d = dir("forget");
        fs::create_dir_all(d.join("Cameras")).unwrap();
        fs::create_dir_all(d.join(".alp-secret.gone-not-ours")).unwrap();
        let f = Folder::make(&d, PW, Some("the words"), false).unwrap();
        fs::write(f.data().join("abc"), "encrypted").unwrap();
        f.forget(&d).unwrap();
        assert!(!f.exists());
        let gone = d.join(format!("{GONE}0"));
        assert!(gone.join("data/abc").exists());
        assert!(!gone.join("password.conf").exists() && !gone.join("words.conf").exists());
        // A new one can be made while the old files go.
        Folder::make(&d, PW, None, false).unwrap();
        clear_gone(&d);
        assert!(!gone.exists());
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
        let f = Folder::make(&d, PW, None, true).unwrap();
        let at = d.join("seen");
        private_dir(&at).unwrap();
        let args = vault::secret_mount_args(&f.conf(), &f.data(), &at);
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
