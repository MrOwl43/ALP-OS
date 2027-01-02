// SPDX-License-Identifier: AGPL-3.0-or-later
//! The gallery comes back when a backup disk is opened with a new stick
//! (alpha 0.2.7, ADR 0025).
//!
//! The photos are on the backup disk; the gallery's database (which photo
//! is which, albums, the phone's "already saved" list) is in the index on
//! the stick. A stick that was written again has an empty index: the
//! photos were all there, but the gallery was empty and the phone sent
//! everything again. Immich keeps backups of its database beside the
//! photos (`backups/immich-db-backup-….sql.gz`) and can put one back
//! itself; this module only asks it to, with Immich's own calls:
//!
//! 1. [`mark_if_backup`] (at the photo service's start, new index only):
//!    a backup exists on the archive, so a restore is pending;
//! 2. [`tick`] (alpd, once the photo service answers): start Immich's
//!    restore flow, restore the newest backup, wait for it;
//! 3. the restored gallery has an owner whose key was on the old stick:
//!    Immich's own `immich-admin reset-admin-password` gives it a new
//!    random password, with which alpd makes its key as on a first start.
//!
//! While a restore is pending the photo service counts as starting, and
//! [`crate::immich::admin_key`] refuses: nobody may set up the empty
//! gallery in between. A restore that fails is tried again (three times);
//! then the gallery starts empty, as before this module. The backup it
//! started from is kept aside (`backups/alp-kept/`), where Immich's own
//! rotation of old backups cannot remove it. The photos are never touched.
//!
//! [`backup_tick`] and [`backup_now`] ask Immich for a new backup after
//! photos came in and before the computer turns off (Immich's own timer
//! runs at night, when a Live computer is usually off).

use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::fail::Fail;
use crate::immich::{self, SECRETS, UID};

/// The cookie Immich's restore flow signs its caller in with.
const COOKIE: &str = "immich_maintenance_token";
/// Longest wait for the photo service to change mode (it restarts itself).
const MODE_WAIT: Duration = Duration::from_secs(300);
/// A restore runs as long as it needs (a gallery of terabytes takes hours);
/// it is given up only after this long without any sign of work: no change
/// in Immich's own answer and nothing written where the database lives.
/// Long on purpose: building the search index says nothing for a while.
const RESTORE_STALL: Duration = Duration::from_secs(2 * 60 * 60);
/// Where Immich's database is; the restore writes here.
const DATABASE: &str = "/var/lib/immich/postgres";
/// A new backup is asked for at most this often; less often when the last
/// one took long ([`gap_after`]).
const BACKUP_EVERY: Duration = Duration::from_secs(10 * 60);
/// The longest gap [`gap_after`] gives.
const BACKUP_EVERY_MAX: Duration = Duration::from_secs(12 * 60 * 60);
/// A backup asked for that has not arrived by then is counted as lost (the
/// photo service was restarted, or the disk was full) and asked for again.
const BACKUP_LIMIT: Duration = Duration::from_secs(6 * 60 * 60);

fn mark_path() -> PathBuf {
    Path::new(SECRETS).join("restore-pending")
}

/// Beside the marker while the archive's disk already has the small pictures
/// of the gallery that comes back.
fn pictures_path() -> PathBuf {
    Path::new(SECRETS).join("restore-has-pictures")
}

/// Does `data` (Immich's `/data`) hold small pictures? Immich's own marker
/// file does not count.
fn has_pictures(data: &Path) -> bool {
    fs::read_dir(data.join("thumbs")).is_ok_and(|d| {
        d.flatten().any(|e| {
            e.file_type().is_ok_and(|t| t.is_dir())
                && fs::read_dir(e.path()).is_ok_and(|mut i| i.next().is_some())
        })
    })
}

/// The photos that have their small picture below `dir` (`thumbs`).
fn small_pictures(dir: &Path) -> u64 {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => small_pictures(&e.path()),
            Ok(t) if t.is_file() => {
                let name = e.file_name();
                let name = name.to_string_lossy();
                u64::from(name.contains("thumbnail") && !name.contains("edited"))
            }
            _ => 0,
        })
        .sum()
}

/// Immich makes only those again that its database does not know, never one
/// whose file is gone. So when more than one in a hundred is gone (a few
/// photos never get one: a damaged file), all are made again (pure).
fn many_gone(photos: u64, small: u64) -> bool {
    small + photos / 100 < photos
}

/// Noted before the photo service starts, so that pictures it makes later do
/// not count. In a folder archive they were in the lost index.
fn note_pictures() -> Result<(), Fail> {
    if crate::pool::record().is_some() && has_pictures(&Path::new(immich::DATA).join("data")) {
        return immich::write_secret(&pictures_path(), "1\n");
    }
    match fs::remove_file(pictures_path()) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(immich::failed(format!("the gallery's pictures: {e}")))
        }
        _ => Ok(()),
    }
}

/// The number of photos and videos at the last backup that is on the disk.
fn count_path() -> PathBuf {
    Path::new(SECRETS).join("backup-count")
}

fn backups_dir() -> PathBuf {
    Path::new(immich::ORIGINALS).join("backups")
}

/// The backup a restore starts from is copied here first. Immich keeps
/// only its newest backups in `backups/`; a gallery that came up empty
/// after a failed restore would push the real one out within hours. This
/// folder is not Immich's, so nothing rotates it.
fn kept_dir() -> PathBuf {
    backups_dir().join(KEPT)
}
const KEPT: &str = "alp-kept";

/// A real folder (not a link someone put on the disk), made if missing.
fn real_dir(dir: &Path) -> bool {
    match fs::symlink_metadata(dir) {
        Ok(m) => m.file_type().is_dir(),
        Err(_) => fs::create_dir(dir).is_ok(),
    }
}

/// A real, non-empty file (not a link).
fn real_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_file() && m.len() > 0)
}

/// Is all of this file on the disk now?
fn synced(path: &Path) -> bool {
    fs::File::open(path).and_then(|f| f.sync_all()).is_ok()
}

/// `open(2)` flags (x86-64).
const O_NOFOLLOW: i32 = 0o400_000;
const O_NONBLOCK: i32 = 0o4_000;

/// Copy `name` from one folder to the other, through a temporary name.
fn copy_backup(from: &Path, to: &Path, name: &str) -> bool {
    // Neither folder may be a link someone put on the disk, and the file is
    // read through what was checked, not by its name again (K034-07).
    let real = fs::symlink_metadata(from).is_ok_and(|m| m.is_dir());
    if !real || !backup_name_ok(name) || !real_dir(to) {
        return false;
    }
    let src = fs::OpenOptions::new()
        .read(true)
        .custom_flags(O_NOFOLLOW | O_NONBLOCK)
        .open(from.join(name));
    let Ok(mut src) = src else { return false };
    if !src.metadata().is_ok_and(|m| m.is_file() && m.len() > 0) {
        return false;
    }
    let tmp = to.join(format!(".{name}.alp-tmp"));
    let _ = fs::remove_file(&tmp);
    // On the disk before it gets its name: a power cut must not leave half
    // a backup that counts as kept.
    let ok = fs::File::create_new(&tmp)
        .and_then(|mut f| {
            std::io::copy(&mut src, &mut f)?;
            f.sync_all()
        })
        .is_ok()
        && fs::rename(&tmp, to.join(name)).is_ok()
        && synced(to);
    if ok {
        // The photo service reads its backups as its own user. A disk
        // without owners (exFAT) refuses this and does not need it.
        let _ = std::os::unix::fs::chown(to.join(name), Some(UID), Some(UID));
    } else {
        let _ = fs::remove_file(&tmp);
    }
    ok
}

/// Keep `name` outside Immich's rotation. Older kept copies stay: after a
/// restore that failed, one of them may be the only backup of the real
/// gallery (one file per new stick, so they do not pile up). `false`: it is
/// not kept (a full disk); tried again before the restore is given up.
fn keep_copy(backups: &Path, name: &str) -> bool {
    let kept = backups.join(KEPT);
    let ok = real_dir(&kept) && real_file(&kept.join(name)) || copy_backup(backups, &kept, name);
    // A second name for the same file needs neither room nor that it can be
    // read. Not on every disk (exFAT).
    let ok = ok || real_dir(&kept) && linked(backups, &kept, name);
    if !ok {
        eprintln!("ALP-OS Live: gallery: the backup could not be kept aside");
    }
    ok
}

fn linked(from: &Path, to: &Path, name: &str) -> bool {
    backup_name_ok(name)
        && real_file(&from.join(name))
        && fs::hard_link(from.join(name), to.join(name)).is_ok()
        && synced(to)
}

/// Is this backup known to be damaged? Unpacked to its end: one that was cut
/// off reads without an error too. Only gzip's own "no" counts: a very big
/// one that takes too long is not a bad one.
fn damaged(path: &Path) -> bool {
    let code = Command::new("timeout")
        .args(["600", "gzip", "-t", "--"])
        .arg(path)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .status();
    says_damaged(code.ok().and_then(|s| s.code()))
}

/// gzip(1): 1 is an error, 2 only a warning; timeout(1) says 124.
fn says_damaged(code: Option<i32>) -> bool {
    code == Some(1)
}

/// The restore is over (or not wanted): not pending any more, also after a
/// power cut, or the next start would throw the database away (ADR 0072).
fn unmark() -> Result<(), String> {
    fs::remove_file(mark_path()).map_err(|e| e.to_string())?;
    crate::pool::sync_parent(&mark_path())
}

/// The backup named in the marker.
fn marker_name(marker: &str) -> Option<String> {
    let name = marker.lines().next()?.trim();
    backup_name_ok(name).then(|| name.to_string())
}

/// The backup the pending restore is for (noted in the marker), in
/// `backups/` again if Immich rotated it away since.
fn marked_backup() -> Option<String> {
    let marker = fs::read_to_string(mark_path()).ok()?;
    // This read decides, not the one of the look before it.
    if marker_asks(&marker) {
        return None;
    }
    let name = marker_name(&marker)?;
    if !real_file(&backups_dir().join(&name)) && !copy_backup(&kept_dir(), &backups_dir(), &name) {
        return None;
    }
    Some(name)
}

/// A restore waits: is the backup it was noted for on this archive? `None`:
/// no restore waits.
pub fn noted() -> Option<bool> {
    pending().then(|| {
        let marker = fs::read_to_string(mark_path()).unwrap_or_default();
        on_archive(&marker, &backups_dir())
    })
}

/// Is the marker's backup in `backups`, or kept aside there? Only looks: one
/// that is there but cannot be copied back now (a full disk) is still the
/// one to restore, never a newer one of an empty gallery.
fn on_archive(marker: &str, backups: &Path) -> bool {
    marker_name(marker)
        .is_some_and(|n| real_file(&backups.join(&n)) || real_file(&backups.join(KEPT).join(&n)))
}

/// Is a restore waiting or running?
pub fn pending() -> bool {
    mark_path().exists()
}

/// Is the restore waiting for the person's answer? An archive that is not
/// encrypted could carry a backup file someone else put there, and a
/// backup is read as the database's administrator: the person is asked
/// first (owner's decision, 2026-11-16).
pub fn asking() -> bool {
    asks(fs::read_to_string(mark_path()))
}

/// A marker that is there but cannot be read now may hold the question: no
/// restore starts on it (K034-05).
fn asks(marker: std::io::Result<String>) -> bool {
    match marker {
        Ok(m) => marker_asks(&m),
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    }
}

/// The marker: the backup's name, and a second line `ask` while the
/// person has not answered.
fn marker_asks(marker: &str) -> bool {
    marker.lines().nth(1).is_some_and(|l| l.trim() == "ask")
}

/// The person's answer. `true`: put the gallery back from the backup.
/// `false`: start with an empty gallery (the backup stays on the disk, in
/// `backups/alp-kept/`).
pub fn answer(restore: bool) -> Result<(), Fail> {
    let marker = fs::read_to_string(mark_path()).unwrap_or_default();
    if !marker_asks(&marker) {
        return Err(Fail::new(
            "restore.not_asked",
            "There is no gallery waiting to be brought back.",
        ));
    }
    if restore {
        let name = marker.lines().next().unwrap_or("").trim().to_string();
        immich::write_secret(&mark_path(), &format!("{name}\n"))
    } else {
        eprintln!("alpd: gallery: not brought back (the person's choice); starting empty");
        unmark().map_err(|e| immich::failed(format!("the choice could not be kept: {e}")))
    }
}

/// A database backup's name as Immich writes it
/// (`immich-db-backup-20261115T020000-v3.3.3-pg14.19.sql.gz`,
/// server/src/utils/database-backups.ts), and nothing that could leave the
/// folder or break a JSON string.
pub fn backup_name_ok(name: &str) -> bool {
    let Some(rest) = name
        .strip_prefix("immich-db-backup-")
        .and_then(|r| r.strip_suffix(".sql.gz"))
    else {
        return false;
    };
    let b = rest.as_bytes();
    name.len() <= 128
        && b.len() > 16
        && b[..8].iter().all(u8::is_ascii_digit)
        && b[8] == b'T'
        && b[9..15].iter().all(u8::is_ascii_digit)
        && rest[15..].starts_with("-v")
        && rest.contains("-pg")
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
}

/// The newest backup in `dir`: the name carries its time. Empty files and
/// other names (unfinished `.tmp`, uploads) do not count. One made while the
/// clock was far ahead counts only when there is no other: it would hide
/// every later backup until that date.
pub fn newest_backup(dir: &Path) -> Option<String> {
    all_backups(dir)
        .into_iter()
        .max_by_key(|n| (age_of(&dir.join(n)).is_some(), n.clone()))
}

/// How old a backup file is, or `None`: its date is more than a day ahead.
fn age_of(file: &Path) -> Option<Duration> {
    let at = fs::metadata(file).and_then(|m| m.modified()).ok()?;
    match at.elapsed() {
        Ok(age) => Some(age),
        Err(ahead) => {
            (ahead.duration() <= Duration::from_secs(24 * 3600)).then_some(Duration::ZERO)
        }
    }
}

fn all_backups(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|e| e.metadata().is_ok_and(|m| m.is_file() && m.len() > 0))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| backup_name_ok(n))
        .collect()
}

/// At the photo service's start with a new index: a backup on the archive
/// means there is a gallery to bring back. An error: it could not be noted,
/// and without the note the photo service must not start.
pub fn mark_if_backup() -> Result<(), Fail> {
    let Some(name) = newest_backup(&backups_dir()) else {
        return Ok(());
    };
    keep_copy(&backups_dir(), &name);
    let ask = if crate::archive::open_is_plain() {
        "ask\n"
    } else {
        ""
    };
    note_pictures()?;
    immich::write_secret(&mark_path(), &format!("{name}\n{ask}"))?;
    eprintln!("ALP-OS Live: gallery: a backup is on the disk; it will be put back");
    Ok(())
}

static RUNNING: AtomicBool = AtomicBool::new(false);
/// Tries that failed since alpd started, and when the last one ended.
static TRIES: Mutex<Tries> = Mutex::new(Tries {
    failed: 0,
    ended: None,
    of: None,
    over: None,
    sound: None,
});

struct Tries {
    failed: u8,
    ended: Option<Instant>,
    /// The backup they were for: another one starts anew.
    of: Option<String>,
    /// The backup that is back, while its marker could not be taken away.
    over: Option<String>,
    /// The backup that was read whole and is not damaged. Reading it takes
    /// minutes, and [`give_up`] comes back while its marker cannot be taken
    /// away.
    sound: Option<String>,
}

fn tries() -> std::sync::MutexGuard<'static, Tries> {
    TRIES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
/// A restore that failed is tried again, this often at most.
const MAX_TRIES: u8 = 3;
const TRY_AGAIN_AFTER: Duration = Duration::from_secs(60);

/// Called by alpd every few seconds: run the pending restore as soon as
/// the photo service answers. A restore that failed is tried again, up to
/// [`MAX_TRIES`] times; then the gallery starts empty, and the backup it
/// would have come from stays in [`kept_dir`].
pub fn tick() {
    if !pending()
        || asking()
        || !crate::index::is_open()
        || !crate::archive::is_open()
        || RUNNING.load(Ordering::SeqCst)
        || tries().ended.is_some_and(|t| t.elapsed() < TRY_AGAIN_AFTER)
        || !immich::ping()
        || immich::database_works()
            .inspect_err(|e| eprintln!("alpd: gallery: the restore waits: {}", e.message))
            .is_err()
        || RUNNING.swap(true, Ordering::SeqCst)
    {
        return;
    }
    std::thread::spawn(|| {
        let name = marker_now();
        {
            let mut t = tries();
            if t.of != name {
                (t.of, t.failed) = (name, 0);
            }
        }
        if tries().over.is_some() && tries().over == marker_now() {
            // It is back: only the marker has to go, not all of it again.
            tries().ended = Some(Instant::now());
            match unmark() {
                Ok(()) => tries().over = None,
                Err(e) => eprintln!("alpd: gallery: the end of the restore was not noted: {e}"),
            }
            RUNNING.store(false, Ordering::SeqCst);
            return;
        }
        if given_up() {
            give_up();
            RUNNING.store(false, Ordering::SeqCst);
            return;
        }
        eprintln!("alpd: gallery: bringing it back from the backup disk");
        match run() {
            Ok(name) => {
                eprintln!("alpd: gallery: back ({name})");
                tries().failed = 0;
                if let Err(e) = unmark() {
                    eprintln!("alpd: gallery: the end of the restore was not noted: {e}");
                    let mut t = tries();
                    (t.over, t.ended) = (Some(name), Some(Instant::now()));
                }
            }
            Err(e) => {
                let mut t = tries();
                t.failed = t.failed.saturating_add(1);
                t.ended = Some(Instant::now());
                eprintln!(
                    "alpd: gallery: not brought back (try {} of {MAX_TRIES}): {}",
                    t.failed, e.message
                );
                drop(t);
                if given_up() {
                    give_up();
                }
            }
        }
        RUNNING.store(false, Ordering::SeqCst);
    });
}

fn marker_now() -> Option<String> {
    marker_name(&fs::read_to_string(mark_path()).ok()?)
}

fn given_up() -> bool {
    tries().failed >= MAX_TRIES
}

/// Not for ever: an older backup when this one is damaged, else the
/// gallery starts empty. The backup stays on the disk, outside Immich's
/// rotation, or the empty gallery's own backups would push out the only one
/// of the real gallery (K034-04). What cannot even get a second or another
/// name there is on a disk that takes no change: Immich cannot delete it
/// either, and waiting for ever would only close the gallery and refuse a
/// new disk.
fn give_up() {
    tries().ended = Some(Instant::now());
    if let Some(n) = marker_now() {
        let (all, kept) = (backups_dir(), kept_dir());
        if !keep_copy(&all, &n) && real_file(&all.join(&n)) && real_dir(&kept) {
            let _ = fs::rename(all.join(&n), kept.join(&n));
        }
        let sound = tries().sound.as_ref() == Some(&n) || !damaged(&kept.join(&n));
        if sound {
            tries().sound = Some(n);
        } else if let Some(older) = older_backup(all_backups(&all), &n) {
            eprintln!("alpd: gallery: the backup is damaged; an older one is tried ({older})");
            keep_copy(&all, &older);
            match immich::write_secret(&mark_path(), &format!("{older}\n")) {
                Ok(()) => return,
                Err(e) => eprintln!("alpd: gallery: it was not noted: {}", e.message),
            }
        }
    }
    match unmark() {
        // Noted again by a new start of the database, it gets its own tries.
        Ok(()) => tries().failed = 0,
        Err(e) => eprintln!("alpd: gallery: the end of the restore was not noted: {e}"),
    }
}

/// The newest backup before `than` (their names carry their time).
fn older_backup(all: Vec<String>, than: &str) -> Option<String> {
    all.into_iter().filter(|n| n.as_str() < than).max()
}

/// Does the photo service say it has an owner? `None`: no clear answer.
pub(crate) fn has_owner() -> Option<bool> {
    immich::call("GET", "/server/config", "", None)
        .ok()
        .filter(|r| r.status == 200)?
        .json()?["isInitialized"]
        .as_bool()
}

fn status(auth: &str) -> Option<Value> {
    immich::call("GET", "/admin/maintenance/status", auth, None)
        .ok()
        .filter(|r| r.status == 200)?
        .json()
}

fn wait_for(limit: Duration, mut f: impl FnMut() -> bool) -> bool {
    let t = Instant::now();
    while t.elapsed() < limit {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_secs(3));
    }
    false
}

/// What a status answer of the restore means.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Running,
    Done,
    Failed,
}

/// `active` false: Immich left its maintenance mode, which it does by
/// itself only after a restore that worked. An `error`, or the task
/// `error`: it stays in maintenance mode and waits to be told to end it.
pub fn step_of(status: &Value) -> Step {
    if status["error"].as_str().is_some_and(|e| !e.is_empty()) || status["task"] == "error" {
        Step::Failed
    } else if status["active"] == json!(false) {
        Step::Done
    } else {
        Step::Running
    }
}

/// Is the restore still at work? Fed with every look at it; see
/// [`RESTORE_STALL`].
#[derive(Debug)]
pub struct Watch {
    /// Immich's last answer, as far as it says anything about the work.
    said: (Value, Value, Value),
    /// Free bytes where the database is written, at the last sign of work.
    free: Option<u64>,
    since: Instant,
}

impl Watch {
    pub fn new(now: Instant) -> Self {
        Self {
            said: (Value::Null, Value::Null, Value::Null),
            free: None,
            since: now,
        }
    }

    /// One look: `status` is Immich's answer (`None`: it gave none, it is
    /// busy or restarting), `free` the free bytes beside the database.
    /// `false`: nothing has moved for [`RESTORE_STALL`].
    pub fn alive(&mut self, status: Option<&Value>, free: Option<u64>, now: Instant) -> bool {
        // A few blocks come and go by themselves; a restore writes more.
        const MOVED: u64 = 1 << 20;
        let mut work = false;
        if let Some(s) = status {
            let said = (
                s["action"].clone(),
                s["task"].clone(),
                s["progress"].clone(),
            );
            work |= said != self.said;
            self.said = said;
        }
        match (self.free, free) {
            (Some(a), Some(b)) if a.abs_diff(b) < MOVED => {}
            (_, Some(b)) => {
                work = true;
                self.free = Some(b);
            }
            (_, None) => {}
        }
        if work {
            self.since = now;
        }
        now.saturating_duration_since(self.since) < RESTORE_STALL
    }
}

fn run() -> Result<String, Fail> {
    // The database that comes back knows other items than the bin noted.
    crate::bin_files::clear();
    let name =
        marked_backup().ok_or_else(|| immich::failed("no backup of the gallery on the disk"))?;
    let r = immich::call(
        "POST",
        "/admin/database-backups/start-restore",
        "",
        Some(&json!({})),
    )?;
    if !(200..300).contains(&r.status) {
        // Immich allows this only while nobody set it up. Only when it
        // says itself that it has an owner (an earlier restore was cut off
        // after the database was back) is the gallery taken over; any
        // other refusal (still starting, an error) is tried again.
        if has_owner() != Some(true) {
            // Left in its maintenance mode by an alpd that ended in the
            // middle: only that one had the sign-in. Started again, the
            // photo service gets a new database (`immich::prepare`).
            if status("").is_some_and(|s| s["active"] == json!(true)) {
                eprintln!("alpd: gallery: a cut-off restore; starting the photo service again");
                let _ = crate::pool::run("systemctl", &["restart", immich::UNIT]);
            }
            return Err(immich::failed(format!(
                "the photo service did not start the restore (answer {})",
                r.status
            )));
        }
        eprintln!(
            "alpd: gallery: the photo service is set up already (answer {}); taking it over",
            r.status
        );
        adopt()?;
        return Ok(name);
    }
    let token = r
        .cookie(COOKIE)
        .filter(|t| {
            !t.is_empty()
                && t.len() <= 2048
                && t.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
        })
        .map(|t| Zeroizing::new(format!("Cookie: {COOKIE}={t}")))
        .ok_or_else(|| immich::failed("the photo service gave no restore sign-in"))?;
    let auth = token.as_str();
    if !wait_for(MODE_WAIT, || {
        status(auth).is_some_and(|s| s["active"] == json!(true))
    }) {
        end(auth);
        return Err(immich::failed(
            "the photo service did not get ready for the restore",
        ));
    }
    let r = immich::call(
        "POST",
        "/admin/maintenance",
        auth,
        Some(&json!({"action": "restore_database", "restoreBackupFilename": name})),
    );
    // No answer to this: it may have begun, which the watch below sees.
    if let Ok(r) = r
        && !(200..300).contains(&r.status)
    {
        end(auth);
        return Err(immich::failed(format!(
            "the photo service refused the restore (answer {})",
            r.status
        )));
    }
    // No answer: it is restarting, or busy; ask again. Never cut off while
    // it works: ending a restore half way leaves an empty gallery.
    let mut watch = Watch::new(Instant::now());
    let last = loop {
        let s = status(auth);
        let step = s.as_ref().map_or(Step::Running, step_of);
        let free = crate::index::usage(DATABASE).map(|(_, free)| free);
        if step != Step::Running || !watch.alive(s.as_ref(), free, Instant::now()) {
            break step;
        }
        std::thread::sleep(Duration::from_secs(3));
    };
    if last != Step::Done {
        end(auth);
        return Err(immich::failed(if last == Step::Failed {
            "the photo service could not read the backup"
        } else {
            "the restore stopped moving"
        }));
    }
    if !wait_for(MODE_WAIT, immich::ping) {
        return Err(immich::failed(
            "the photo service did not come back after the restore",
        ));
    }
    adopt()?;
    Ok(name)
}

/// Leave Immich's maintenance mode after a restore that did not work. One
/// that does not leave it is started again: the restore still waits, so it
/// gets a new database (`immich::prepare`).
fn end(auth: &str) {
    let _ = immich::call(
        "POST",
        "/admin/maintenance",
        auth,
        Some(&json!({"action": "end"})),
    );
    if !wait_for(MODE_WAIT, || {
        status("").is_some_and(|s| s["active"] == json!(false))
    }) {
        eprintln!("alpd: gallery: still in its maintenance mode; starting the photo service again");
        let _ = crate::pool::run("systemctl", &["restart", immich::UNIT]);
    }
}

/// The restored gallery's owner gets a new random password, alpd its key;
/// then the small pictures are made again: all of them when they were in the
/// old index, only the missing ones when they are on the archive's own disk
/// (ADR 0081: all of them keep a computer busy for hours).
fn adopt() -> Result<(), Fail> {
    let password = immich::admin_password()?;
    reset_admin_password(&password)?;
    let mut key = immich::key_as_admin(&password);
    for _ in 0..20 {
        if key.is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_secs(6));
        key = immich::key_as_admin(&password);
    }
    let auth = immich::api_key_header(&key?);
    // The brought back database may know fewer imports than the folders hold.
    immich::note_imports();
    let all = !pictures_path().exists()
        || count(&auth).is_none_or(|n| {
            many_gone(
                n,
                small_pictures(&Path::new(immich::DATA).join("data/thumbs")),
            )
        });
    for queue in ["thumbnailGeneration", "videoConversion"] {
        let start = || {
            immich::call(
                "PUT",
                // `PUT /queues/<name>` only pauses a queue; this one runs it
                // (job.controller.ts, v3.3.3).
                &format!("/jobs/{queue}"),
                &auth,
                // All of them: the database still lists the old files.
                Some(&json!({"command": "start", "force": all})),
            )
            .is_ok_and(|r| (200..300).contains(&r.status))
        };
        // The service came up a moment ago; and a home computer is off at
        // night, when it would do it by itself.
        if !wait_for(Duration::from_secs(60), start) {
            eprintln!("alpd: gallery: {queue} not started; Immich does it at night");
        }
    }
    Ok(())
}

/// `immich-admin reset-admin-password` in the server's container, as the
/// immich user (its own podman). The command asks two questions on its
/// input: the new password, and whether to sign the owner's sessions out.
/// The password goes through the pipe only, never an argument; the output
/// (which repeats it) is dropped.
pub(crate) fn reset_admin_password(password: &str) -> Result<(), Fail> {
    let uid = UID.to_string();
    let no = |what: &str| immich::failed(format!("the gallery's owner could not be reset: {what}"));
    let mut child = Command::new("timeout")
        .args(["180", "setpriv", "--reuid", &uid, "--regid", &uid])
        .args(["--clear-groups", "--"])
        .args(["env", &format!("XDG_RUNTIME_DIR=/run/user/{uid}")])
        .arg(format!("HOME={}", immich::HOME))
        .args(["podman", "exec", "-i", "immich-server"])
        .args(["immich-admin", "reset-admin-password"])
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| no(&e.to_string()))?;
    let mut stdin = child.stdin.take().ok_or_else(|| no("no input"))?;
    let mut stdout = child.stdout.take().ok_or_else(|| no("no output"))?;
    let seen = Arc::new(Mutex::new(Zeroizing::new(Vec::<u8>::new())));
    let sink = Arc::clone(&seen);
    let reader = std::thread::spawn(move || {
        let mut buf = Zeroizing::new([0u8; 1024]);
        while let Ok(n) = stdout.read(&mut buf[..]) {
            if n == 0 {
                break;
            }
            // Read to its end, kept only as far as the questions reach.
            let mut s = sink
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let room = (64usize << 10).saturating_sub(s.len());
            s.extend_from_slice(&buf[..n.min(room)]);
        }
    });
    let has = |word: &str| {
        let g = seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        g.windows(word.len()).any(|w| w == word.as_bytes())
    };
    let wait_word = |word: &str, secs: u64| {
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(secs) {
            // Asked before the look: what came last is seen too.
            let ended = reader.is_finished();
            if has(word) {
                return true;
            }
            if ended {
                return false;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        false
    };
    // Each answer only after its question: a line sent early is lost.
    let mut asked = wait_word("new password", 120);
    if asked {
        let line = Zeroizing::new(format!("{password}\n"));
        asked = stdin.write_all(line.as_bytes()).is_ok() && stdin.flush().is_ok();
    }
    if asked && wait_word("Invalidate", 60) {
        let _ = stdin.write_all(b"y\n").and_then(|()| stdin.flush());
    }
    let done = wait_word("has been updated", 60);
    drop(stdin);
    let _ = child.wait();
    let _ = reader.join();
    if done {
        Ok(())
    } else if !asked {
        Err(no("the tool did not ask for a password"))
    } else {
        Err(no("the tool did not finish"))
    }
}

/// alpd's admin key as kept in the index; never makes one.
fn kept_key() -> Option<Zeroizing<String>> {
    let k = Zeroizing::new(
        fs::read_to_string(Path::new(SECRETS).join("admin-api-key"))
            .ok()?
            .trim()
            .to_string(),
    );
    (!k.is_empty()).then_some(k)
}

/// Photos and videos in the gallery, all accounts.
fn count(auth: &str) -> Option<u64> {
    let v = immich::call("GET", "/server/statistics", auth, None)
        .ok()
        .filter(|r| r.status == 200)?
        .json()?;
    Some(v["photos"].as_u64()? + v["videos"].as_u64().unwrap_or(0))
}

fn kept_count() -> Option<u64> {
    fs::read_to_string(count_path()).ok()?.trim().parse().ok()
}

/// Is a new backup due: the gallery holds something, and not what it held
/// at the last backup? Albums, names and favourites change no number, so
/// also once a day: a computer that is off at night never makes the photo
/// service's own backup of 02:00.
pub fn backup_due(now: u64, kept: Option<u64>, age: Option<Duration>) -> bool {
    now > 0 && (kept != Some(now) || age.is_none_or(|a| a > BACKUP_AGE))
}

/// Older than this the newest backup is made anew.
const BACKUP_AGE: Duration = Duration::from_secs(25 * 3600);

/// How old the newest backup in `dir` is; `None`: there is none, or only
/// ones from a clock that was wrong ([`newest_backup`]).
fn backup_age(dir: &Path) -> Option<Duration> {
    age_of(&dir.join(newest_backup(dir)?))
}

/// How long to wait after a backup that took `took`: at least
/// [`BACKUP_EVERY`], and ten times as long as it ran, so a large gallery's
/// database is not copied again and again while photos come in.
pub fn gap_after(took: Duration) -> Duration {
    took.saturating_mul(10)
        .clamp(BACKUP_EVERY, BACKUP_EVERY_MAX)
}

/// A backup asked for whose file is not there yet.
#[derive(Debug, Clone)]
struct Ask {
    at: Instant,
    /// Photos and videos in the gallery when it was asked for.
    n: u64,
    /// The backups that were there before, or already being written: such a
    /// one does not hold what came in since it began.
    before: Vec<String>,
}

impl Ask {
    /// Is there a new backup in `dir`, all of it on the disk? Immich gives a
    /// backup its name only when it is complete (`.tmp` until then).
    fn arrived(&self, dir: &Path) -> bool {
        all_backups(dir)
            .iter()
            .any(|n| !self.before.contains(n) && synced(&dir.join(n)))
    }

    /// No other backup is due until the gallery changes.
    fn note_done(&self) {
        if AGAIN.load(Ordering::SeqCst) {
            return;
        }
        if let Err(e) = immich::write_secret(&count_path(), &format!("{}\n", self.n)) {
            eprintln!(
                "alpd: gallery: that the backup is made was not noted: {}",
                e.message
            );
        }
    }
}

/// Access was taken away since the last backup was asked for.
static AGAIN: AtomicBool = AtomicBool::new(false);

/// A phone was signed out: the database's backup is made anew soon, so a
/// gallery that comes back from it does not let that phone in again.
pub fn backup_again() {
    AGAIN.store(true, Ordering::SeqCst);
    let _ = fs::remove_file(count_path());
}

/// The names of the backups in `dir`, also of those Immich is writing now.
/// An error is not "none": every old one would count as new later.
fn names_taken(dir: &Path) -> std::io::Result<Vec<String>> {
    let all = match fs::read_dir(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        r => r?,
    };
    let mut names = Vec::new();
    for e in all {
        if let Ok(n) = e?.file_name().into_string() {
            let n = n.strip_suffix(".tmp").map_or(n.clone(), str::to_string);
            if backup_name_ok(&n) {
                names.push(n);
            }
        }
    }
    Ok(names)
}

/// Ask Immich for a database backup now (its own job, as from its
/// administration page). It counts as made only when its file is there
/// ([`Ask::arrived`]): one that is cut off (the computer turned off, the
/// disk full) must be asked for again.
fn ask_backup(auth: &str, n: u64) -> Option<Ask> {
    let before = names_taken(&backups_dir())
        .inspect_err(|e| eprintln!("alpd: gallery: the backups cannot be listed: {e}"))
        .ok()?;
    AGAIN.store(false, Ordering::SeqCst);
    immich::call(
        "POST",
        "/jobs",
        auth,
        Some(&json!({"name": "backup-database"})),
    )
    .is_ok_and(|r| (200..300).contains(&r.status))
    .then(|| Ask {
        at: Instant::now(),
        n,
        before,
    })
}

struct Asked {
    checked: Option<Instant>,
    waiting: Option<Ask>,
    /// When the last one ended, and how long to leave it at that.
    last: Option<(Instant, Duration)>,
    /// The count at the look before this one.
    seen: Option<u64>,
}

static ASKED: Mutex<Asked> = Mutex::new(Asked {
    checked: None,
    waiting: None,
    last: None,
    seen: None,
});

fn asked() -> std::sync::MutexGuard<'static, Asked> {
    ASKED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A restore runs or a database backup is on its way: work that is not
/// done only because the computer is idle has the disks. A restore that
/// waits for the person's answer is no work: it could wait for weeks.
pub fn working() -> bool {
    (pending() && !asking()) || RUNNING.load(Ordering::SeqCst) || asked().waiting.is_some()
}

/// A backup of the gallery's database was asked for and is not there yet.
pub fn backing_up() -> bool {
    asked().waiting.is_some()
}

/// Called by alpd every few seconds; looks once a minute. After photos or
/// videos came in (or went) and the count stood still for a minute (not in
/// the middle of a phone's backup), ask for a new backup, one at a time and
/// not too often ([`gap_after`]).
pub fn backup_tick() {
    {
        let mut a = asked();
        if a.checked
            .is_some_and(|t| t.elapsed() < Duration::from_secs(60))
        {
            return;
        }
        a.checked = Some(Instant::now());
    }
    if pending() || !crate::index::is_open() || !crate::archive::is_open() {
        return;
    }
    // The disk is asked without the lock: the state answer takes it too.
    let waiting = asked().waiting.clone();
    if let Some(w) = waiting {
        let arrived = w.arrived(&backups_dir());
        if arrived {
            w.note_done();
        } else if w.at.elapsed() < BACKUP_LIMIT {
            return;
        } else {
            eprintln!("alpd: gallery: the database backup did not arrive; asking again");
        }
        let mut a = asked();
        // Turning off may have asked for another one meanwhile.
        if a.waiting.as_ref().is_some_and(|o| o.at == w.at) {
            a.waiting = None;
            if arrived {
                a.last = Some((Instant::now(), gap_after(w.at.elapsed())));
            }
        }
    }
    {
        let a = asked();
        if a.waiting.is_some() {
            return;
        }
        if a.last.is_some_and(|(t, gap)| t.elapsed() < gap) {
            return;
        }
    }
    let Some(key) = kept_key() else { return };
    let auth = immich::api_key_header(&key);
    let Some(n) = count(&auth) else { return };
    let still = asked().seen.replace(n) == Some(n);
    if still
        && backup_due(n, kept_count(), backup_age(&backups_dir()))
        && let Some(ask) = ask_backup(&auth, n)
    {
        eprintln!("alpd: gallery: backup of the gallery's database asked for");
        asked().waiting = Some(ask);
    }
}

/// Before the photo service is stopped for turning off: if the gallery
/// changed since the last backup, ask for one and wait up to `wait` for
/// its file. `true`: nothing to do, or the new backup is there; never when
/// it could not be found out. A backup
/// that needs longer is cut off and asked for again after the next start.
pub fn backup_now(wait: Duration) -> bool {
    if pending() || !crate::index::is_open() || !crate::archive::is_open() {
        return true;
    }
    let Some(key) = kept_key() else {
        return never_set_up();
    };
    let auth = immich::api_key_header(&key);
    let Some(n) = count(&auth) else { return false };
    // Turning off waits only for what is new, not for the daily one.
    if !backup_due(n, kept_count(), Some(Duration::ZERO)) {
        return true;
    }
    let t = Instant::now();
    backup(&auth, n, false, &mut || t.elapsed() < wait)
}

/// Before the archive goes to another system, which brings the gallery back
/// from its last backup: a new one in any case, because names and albums can
/// have changed without a new photo. Phone uploads are paused already; a
/// photo that still came in while the backup was made needs another one.
/// `false`: there is none that holds everything, so the archive stays.
pub fn backup_to_move() -> bool {
    // Nothing came back from the archive's own backup yet: that one goes on.
    if pending() {
        return true;
    }
    if !crate::index::is_open() || !crate::archive::is_open() {
        return false;
    }
    let Some(key) = kept_key() else {
        return never_set_up();
    };
    let auth = immich::api_key_header(&key);
    let Some(mut n) = count_soon(&auth) else {
        eprintln!("alpd: gallery: it does not answer, so it cannot be backed up");
        return false;
    };
    for _ in 0..MOVE_TRIES {
        let mut file = Growing::new();
        let made = backup(&auth, n, true, &mut || {
            file.goes_on(written(&backups_dir()), Instant::now())
        });
        // Nobody waits for it any more; the next try asks for its own.
        asked().waiting = None;
        if !made {
            eprintln!("alpd: gallery: the backup of its database stopped growing");
            return false;
        }
        match count_soon(&auth) {
            Some(now) if now == n => return true,
            Some(now) => n = now,
            None => return false,
        }
    }
    eprintln!("alpd: gallery: photos kept coming in during its backup");
    false
}

/// How often a backup is made again because photos came in meanwhile.
const MOVE_TRIES: usize = 3;
/// How long a gallery may be too busy to answer.
const ANSWERS_WITHIN: Duration = Duration::from_secs(5 * 60);

/// No key was ever made: there is no gallery to back up.
fn never_set_up() -> bool {
    !Path::new(SECRETS).join("admin-api-key").exists()
}

/// [`count`], asked again while the photo service runs and is only busy.
fn count_soon(auth: &str) -> Option<u64> {
    let t = Instant::now();
    loop {
        if let Some(n) = count(auth) {
            return Some(n);
        }
        if !immich::unit_running() || t.elapsed() > ANSWERS_WITHIN {
            return None;
        }
        std::thread::sleep(Duration::from_secs(5));
    }
}

/// A backup is waited for as long as its file grows.
struct Growing {
    size: u64,
    since: Instant,
}

impl Growing {
    /// Longer without a byte, and it counts as stopped.
    const STILL: Duration = Duration::from_secs(5 * 60);

    fn new() -> Self {
        Growing {
            size: 0,
            since: Instant::now(),
        }
    }

    fn goes_on(&mut self, size: u64, now: Instant) -> bool {
        if size != self.size {
            (self.size, self.since) = (size, now);
        }
        now.saturating_duration_since(self.since) < Self::STILL
    }
}

/// How much of the backups Immich is writing now is there.
fn written(dir: &Path) -> u64 {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|e| e.path().extension().is_some_and(|x| x == "tmp"))
        .filter_map(|e| e.metadata().ok())
        .map(|m| m.len())
        .sum()
}

/// A new backup of the gallery with `n` photos and videos, waited for while
/// `go_on` says so. `always`: also when one that is on its way holds as many.
fn backup(auth: &str, n: u64, always: bool, go_on: &mut dyn FnMut() -> bool) -> bool {
    let mut arrives = |ask: &Ask| {
        while go_on() {
            if ask.arrived(&backups_dir()) {
                ask.note_done();
                return true;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        false
    };
    // One that is on its way is waited for first: asked for a second one,
    // its file would be taken for the new one's (K034-01).
    let running = asked().waiting.clone();
    if let Some(w) = running {
        if !arrives(&w) {
            return false;
        }
        asked().waiting = None;
        if w.n == n && !always {
            return true;
        }
    }
    let Some(ask) = ask_backup(auth, n) else {
        return false;
    };
    asked().waiting = Some(ask.clone());
    arrives(&ask)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_backup_is_waited_for_while_its_file_grows() {
        let mut f = Growing::new();
        let t = f.since;
        let at = |secs| t + Duration::from_secs(secs);
        // Hours, as long as something is written.
        for (size, secs) in [(0, 200), (10, 290), (20, 580), (21, 9_000), (21, 9_299)] {
            assert!(f.goes_on(size, at(secs)), "{size} at {secs}");
        }
        assert!(!f.goes_on(21, at(9_300)), "nothing for five minutes");
    }

    #[test]
    fn only_a_backup_being_written_counts_as_growing() {
        let d = std::env::temp_dir().join(format!("alp-growing-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        assert_eq!(written(&d), 0, "no folder yet");
        fs::create_dir_all(&d).unwrap();
        let name = "immich-db-backup-20270102T020000-v3.3.3-pg14.19.sql.gz";
        fs::write(d.join(name), b"whole").unwrap();
        fs::write(d.join(format!("{name}.tmp")), b"half").unwrap();
        assert_eq!(written(&d), 4);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_backup_is_kept_aside_without_room_or_reading_it() {
        let d = std::env::temp_dir().join(format!("alp-keep-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join(KEPT)).unwrap();
        let n = "immich-db-backup-20261115T020000-v3.3.3-pg14.19.sql.gz";
        let old = "immich-db-backup-20261114T020000-v3.3.3-pg14.19.sql.gz";
        fs::write(d.join(n), b"x").unwrap();
        fs::write(d.join(old), b"y").unwrap();
        assert!(linked(&d, &d.join(KEPT), n));
        // The photo service's rotation takes only its own name.
        fs::remove_file(d.join(n)).unwrap();
        assert!(real_file(&d.join(KEPT).join(n)));
        assert_eq!(older_backup(all_backups(&d), n).as_deref(), Some(old));
        assert_eq!(older_backup(all_backups(&d), old), None);
        let _ = fs::remove_dir_all(&d);
    }

    /// A backup cut off half way reads without an error, and is no backup.
    #[test]
    fn a_cut_off_backup_counts_as_damaged() {
        let d = std::env::temp_dir().join(format!("alp-cut-backup-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let (sql, good) = (d.join("x.sql"), d.join("x.sql.gz"));
        fs::write(&sql, "create table asset (id uuid);\n".repeat(999)).unwrap();
        assert!(Command::new("gzip").arg(&sql).status().unwrap().success());
        assert!(!damaged(&good));
        let all = fs::read(&good).unwrap();
        fs::write(&good, &all[..all.len() / 2]).unwrap();
        assert!(damaged(&good), "cut off");
        fs::write(&good, b"").unwrap();
        assert!(damaged(&good), "empty");
        assert!(damaged(&d.join("nothing")));
        // It took too long, was ended, or gzip only warned: not known to be bad.
        for code in [None, Some(0), Some(2), Some(124), Some(127), Some(137)] {
            assert!(!says_damaged(code), "{code:?}");
        }
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn backup_names_are_immichs_and_nothing_else() {
        for ok in [
            "immich-db-backup-20261115T020000-v3.3.3-pg14.19.sql.gz",
            "immich-db-backup-20250729T114018-v1.136.0-pg14.17.sql.gz",
        ] {
            assert!(backup_name_ok(ok), "{ok}");
        }
        for bad in [
            "",
            "immich-db-backup-1700000000000.sql.gz",
            "immich-db-backup-20261115T020000-v3.3.3-pg14.19.sql.gz.tmp",
            "uploaded-immich-db-backup-20261115T020000-v3.3.3-pg14.19.sql.gz",
            "immich-db-backup-20261115T020000-v3/../x-pg14.sql.gz",
            "immich-db-backup-20261115T020000-v3\"-pg14.sql.gz",
            "immich-db-backup-2026111XT020000-v3.3.3-pg14.19.sql.gz",
            "immich-db-backup-20261115T020000-v3.3.3.sql.gz",
        ] {
            assert!(!backup_name_ok(bad), "{bad}");
        }
        let long = format!(
            "immich-db-backup-20261115T020000-v{}-pg14.sql.gz",
            "1".repeat(120)
        );
        assert!(!backup_name_ok(&long));
    }

    #[test]
    fn a_marker_that_cannot_be_read_never_starts_a_restore() {
        use std::io::{Error, ErrorKind};
        assert!(asks(Ok("x\nask\n".into())));
        assert!(!asks(Ok("x\n".into())));
        assert!(!asks(Err(Error::from(ErrorKind::NotFound))));
        assert!(asks(Err(Error::other("input/output error"))));
    }

    #[test]
    fn a_kept_folder_that_is_a_link_gives_no_backup() {
        let d = std::env::temp_dir().join(format!("alp-kept-link-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        for x in ["away", "backups"] {
            fs::create_dir_all(d.join(x)).unwrap();
        }
        let name = "immich-db-backup-20261115T020000-v3.3.3-pg14.19.sql.gz";
        fs::write(d.join("away").join(name), "x").unwrap();
        let (kept, backups) = (d.join("backups").join(KEPT), d.join("backups"));
        std::os::unix::fs::symlink(d.join("away"), &kept).unwrap();
        assert!(!copy_backup(&kept, &backups, name));
        assert!(!keep_copy(&backups, name));
        fs::remove_file(&kept).unwrap();
        std::os::unix::fs::symlink(d.join("away").join(name), backups.join(name)).unwrap();
        assert!(!keep_copy(&backups, name), "a file that is a link");
        fs::remove_file(backups.join(name)).unwrap();
        fs::write(backups.join(name), "real").unwrap();
        assert!(keep_copy(&backups, name));
        assert_eq!(fs::read_to_string(kept.join(name)).unwrap(), "real");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_newest_backup_is_picked_by_its_name() {
        let dir = std::env::temp_dir().join(format!("alp-restore-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        assert_eq!(newest_backup(&dir), None);
        let old = "immich-db-backup-20261114T020000-v3.3.3-pg14.19.sql.gz";
        let new = "immich-db-backup-20261115T101500-v3.3.3-pg14.19.sql.gz";
        fs::write(dir.join(old), b"x").unwrap();
        fs::write(dir.join(new), b"x").unwrap();
        // Not finished, empty, or not Immich's: never picked.
        fs::write(
            dir.join("immich-db-backup-20261116T020000-v3.3.3-pg14.19.sql.gz.tmp"),
            b"x",
        )
        .unwrap();
        fs::write(
            dir.join("immich-db-backup-20261117T020000-v3.3.3-pg14.19.sql.gz"),
            b"",
        )
        .unwrap();
        fs::write(dir.join("zzz.sql.gz"), b"x").unwrap();
        fs::create_dir(dir.join("immich-db-backup-20261118T020000-v3.3.3-pg14.19.sql.gz")).unwrap();
        assert_eq!(newest_backup(&dir).as_deref(), Some(new));
        // Made while the clock was years ahead: only when nothing else is there.
        let ahead = "immich-db-backup-20391115T101500-v3.3.3-pg14.19.sql.gz";
        fs::write(dir.join(ahead), b"x").unwrap();
        let then = std::time::SystemTime::now() + Duration::from_secs(400 * 24 * 3600);
        fs::File::options()
            .write(true)
            .open(dir.join(ahead))
            .and_then(|f| f.set_modified(then))
            .unwrap();
        assert_eq!(newest_backup(&dir).as_deref(), Some(new));
        assert!(backup_age(&dir).is_some());
        fs::remove_file(dir.join(old)).unwrap();
        fs::remove_file(dir.join(new)).unwrap();
        assert_eq!(newest_backup(&dir).as_deref(), Some(ahead));
        assert_eq!(backup_age(&dir), None);
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(newest_backup(&dir), None);
    }

    #[test]
    fn the_marker_says_when_the_person_is_asked_first() {
        let name = "immich-db-backup-20261115T101500-v3.3.3-pg14.19.sql.gz";
        assert!(marker_asks(&format!("{name}\nask\n")));
        assert!(!marker_asks(&format!("{name}\n")));
        assert!(!marker_asks("ask\n"));
        assert!(!marker_asks(""));
    }

    #[test]
    fn a_backup_is_kept_aside_and_links_are_refused() {
        let dir = std::env::temp_dir().join(format!("alp-restore-keep-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let name = "immich-db-backup-20261115T101500-v3.3.3-pg14.19.sql.gz";
        fs::write(dir.join(name), b"backup").unwrap();
        let kept = dir.join("alp-kept");
        assert!(copy_backup(&dir, &kept, name));
        assert_eq!(fs::read(kept.join(name)).unwrap(), b"backup");
        // And back, after Immich rotated it away.
        fs::remove_file(dir.join(name)).unwrap();
        assert!(copy_backup(&kept, &dir, name));
        assert_eq!(fs::read(dir.join(name)).unwrap(), b"backup");
        // A folder that is a link, a file that is a link, another name: no.
        let elsewhere = dir.join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        let link = dir.join("link");
        std::os::unix::fs::symlink(&elsewhere, &link).unwrap();
        assert!(!copy_backup(&dir, &link, name));
        assert!(fs::read_dir(&elsewhere).unwrap().next().is_none());
        let linked = "immich-db-backup-20261116T101500-v3.3.3-pg14.19.sql.gz";
        std::os::unix::fs::symlink(dir.join(name), dir.join(linked)).unwrap();
        assert!(!copy_backup(&dir, &kept, linked));
        assert!(!copy_backup(&dir, &kept, "../x"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_real_small_pictures_count() {
        let dir = std::env::temp_dir().join(format!("alp-restore-pics-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert!(!has_pictures(&dir));
        fs::create_dir_all(dir.join("thumbs/owner")).unwrap();
        fs::write(dir.join("thumbs/.immich"), "1").unwrap();
        assert!(!has_pictures(&dir), "no picture in it");
        fs::create_dir_all(dir.join("thumbs/owner/ab")).unwrap();
        assert!(has_pictures(&dir));
        for f in [
            "a_thumbnail.webp",
            "a_thumbnail_edited.webp",
            "a_preview.jpeg",
        ] {
            fs::write(dir.join("thumbs/owner/ab").join(f), "").unwrap();
        }
        assert_eq!(small_pictures(&dir.join("thumbs")), 1);
        assert!(many_gone(1, 0) && !many_gone(1, 1) && !many_gone(0, 0));
        assert!(many_gone(1000, 980) && !many_gone(1000, 995));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_marker_of_another_archive_is_told_from_a_kept_backup() {
        let dir = std::env::temp_dir().join(format!("alp-restore-here-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(KEPT)).unwrap();
        let name = "immich-db-backup-20261115T101500-v3.3.3-pg14.19.sql.gz";
        let marker = format!("{name}\nask\n");
        // This archive's own newest does not count for it.
        let own = "immich-db-backup-20261220T101500-v3.3.3-pg14.19.sql.gz";
        fs::write(dir.join(own), b"x").unwrap();
        assert!(!on_archive(&marker, &dir));
        assert!(!on_archive("", &dir), "a marker that says nothing");
        // Rotated away by Immich, still kept aside.
        fs::write(dir.join(KEPT).join(name), b"x").unwrap();
        assert!(on_archive(&marker, &dir));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_older_kept_backup_is_never_removed() {
        let dir = std::env::temp_dir().join(format!("alp-restore-old-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let old = "immich-db-backup-20261115T101500-v3.3.3-pg14.19.sql.gz";
        let new = "immich-db-backup-20261120T101500-v3.3.3-pg14.19.sql.gz";
        fs::write(dir.join(old), b"the real gallery").unwrap();
        keep_copy(&dir, old);
        // Its restore failed, Immich rotated it away, and an almost empty
        // gallery made the next backup.
        fs::remove_file(dir.join(old)).unwrap();
        fs::write(dir.join(new), b"almost empty").unwrap();
        keep_copy(&dir, new);
        let kept = dir.join(KEPT);
        assert_eq!(fs::read(kept.join(old)).unwrap(), b"the real gallery");
        assert_eq!(fs::read(kept.join(new)).unwrap(), b"almost empty");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_backup_counts_only_when_its_file_is_there() {
        let dir = std::env::temp_dir().join(format!("alp-restore-new-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let old = "immich-db-backup-20261115T101500-v3.3.3-pg14.19.sql.gz";
        // Named by a clock that was wrong before: still the new one.
        let new = "immich-db-backup-20250101T000100-v3.3.3-pg14.19.sql.gz";
        let none = Ask {
            at: Instant::now(),
            n: 5,
            before: names_taken(&dir).unwrap(),
        };
        assert!(!none.arrived(&dir), "no backup at all");
        fs::write(dir.join(old), b"x").unwrap();
        assert!(none.arrived(&dir), "the first one");
        // Being written already when the new one is asked for.
        let earlier = "immich-db-backup-20261121T020000-v3.3.3-pg14.19.sql.gz";
        fs::write(dir.join(format!("{earlier}.tmp")), b"half").unwrap();
        let w = Ask {
            at: Instant::now(),
            n: 5,
            before: names_taken(&dir).unwrap(),
        };
        assert!(!w.arrived(&dir), "only asked for");
        fs::rename(dir.join(format!("{earlier}.tmp")), dir.join(earlier)).unwrap();
        assert!(!w.arrived(&dir), "that one is without the newest photos");
        fs::write(dir.join(format!("{new}.tmp")), b"half").unwrap();
        fs::write(dir.join(new), b"").unwrap();
        assert!(!w.arrived(&dir), "being written, or empty");
        fs::write(dir.join(new), b"x").unwrap();
        assert!(w.arrived(&dir));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_restore_ends_when_immich_leaves_maintenance_or_reports_an_error() {
        assert_eq!(
            step_of(
                &json!({"active": true, "action": "restore_database", "progress": 40, "task": "restore"})
            ),
            Step::Running
        );
        assert_eq!(
            step_of(&json!({"active": false, "action": "end"})),
            Step::Done
        );
        assert_eq!(
            step_of(
                &json!({"active": true, "action": "restore_database", "task": "error", "error": "Error: x"})
            ),
            Step::Failed
        );
        // Without the sign-in Immich hides the text but not the task.
        assert_eq!(
            step_of(&json!({"active": true, "action": "restore_database", "task": "error"})),
            Step::Failed
        );
    }

    #[test]
    fn a_restore_goes_on_while_anything_moves() {
        let t0 = Instant::now();
        let at = |mins: u64| t0 + Duration::from_secs(mins * 60);
        let s = |p: u64| json!({"active": true, "action": "restore_database", "task": "restore", "progress": p});
        let gb = 1u64 << 30;
        let mut w = Watch::new(t0);
        // Ten hours, far past any fixed limit: progress keeps it alive.
        for h in 0..10 {
            assert!(w.alive(Some(&s(h)), Some(100 * gb), at(h * 60)));
        }
        // The same answer for hours, but the database still grows.
        for h in 10..20 {
            assert!(w.alive(Some(&s(9)), Some((100 - h) * gb), at(h * 60)));
        }
        // No answer at all while it writes: busy, not stuck.
        assert!(w.alive(None, Some(50 * gb), at(20 * 60)));
        // Nothing moves (a few blocks do not count): given up after the
        // stall time, not before.
        assert!(w.alive(Some(&s(9)), Some(50 * gb + 4096), at(20 * 60 + 119)));
        assert!(!w.alive(Some(&s(9)), Some(50 * gb + 4096), at(22 * 60)));
        // Room unknown: Immich's answer alone decides.
        let mut w = Watch::new(t0);
        assert!(w.alive(Some(&s(1)), None, at(60)));
        assert!(!w.alive(Some(&s(1)), None, at(181)));
    }

    #[test]
    fn a_long_backup_is_asked_for_less_often() {
        let m = |n: u64| Duration::from_secs(n * 60);
        assert_eq!(gap_after(m(0)), m(10));
        assert_eq!(gap_after(m(1)), m(10));
        assert_eq!(gap_after(m(30)), m(300));
        assert_eq!(gap_after(m(600)), m(720));
    }

    #[test]
    fn a_backup_is_due_only_after_the_gallery_changed() {
        assert!(!backup_due(0, None, Some(Duration::ZERO)));
        assert!(backup_due(5, None, Some(Duration::ZERO)));
        assert!(backup_due(5, Some(4), Some(Duration::ZERO)));
        assert!(!backup_due(5, Some(5), Some(Duration::ZERO)));
        // Nothing counted, but the backup is of yesterday, or gone.
        assert!(backup_due(5, Some(5), Some(Duration::from_secs(26 * 3600))));
        assert!(backup_due(5, Some(5), None));
        assert!(!backup_due(0, Some(0), None));
    }

    #[test]
    fn immich_restore_pure_edges() {
        use std::fs::{self, File};
        use std::io::Write;
        use std::path::Path;
        use std::time::Instant;

        // Helper to create a temporary directory that will be cleaned up.
        fn temp_dir(name: &str) -> std::path::PathBuf {
            let mut path = std::env::temp_dir();
            path.push(name);
            if path.exists() {
                // Ensure uniqueness if the name already exists.
                let uniq = format!("{}_{}", name, Instant::now().elapsed().as_nanos());
                let mut new = std::env::temp_dir();
                new.push(uniq);
                new
            } else {
                path
            }
        }

        // --------------------------------------------------------------------
        // backup_name_ok
        let valid = "immich-db-backup-20261115T020000-v3.3.3-pg14.19.sql.gz";
        assert!(super::backup_name_ok(valid), "valid name should pass");

        // Too long: 129 chars
        let too_long = format!("immich-db-backup-{}-v1.0.0-pg1.0.sql.gz", "9".repeat(120));
        assert!(
            !super::backup_name_ok(&too_long),
            "name longer than 128 chars should fail"
        );

        // Wrong prefix
        let wrong_prefix = "wrongprefix-20261115T020000-v3.3.3-pg14.19.sql.gz";
        assert!(
            !super::backup_name_ok(wrong_prefix),
            "name without correct prefix should fail"
        );

        // Wrong suffix
        let wrong_suffix = "immich-db-backup-20261115T020000-v3.3.3-pg14.19.sql";
        assert!(
            !super::backup_name_ok(wrong_suffix),
            "name without .sql.gz suffix should fail"
        );

        // Contains invalid character (underscore)
        let invalid_char = "immich-db-backup-20261115T020000-v3.3_3-pg14.19.sql.gz";
        assert!(
            !super::backup_name_ok(invalid_char),
            "name with underscore should fail"
        );

        // Contains space
        let with_space = "immich-db-backup-20261115T020000-v3.3.3-pg14.19 .sql.gz";
        assert!(
            !super::backup_name_ok(with_space),
            "name with space should fail"
        );

        // Newline in name
        let with_newline = "immich-db-backup-20261115T020000-v3.3.3-pg14.19.sql.gz\n";
        assert!(
            !super::backup_name_ok(with_newline),
            "name with newline should fail"
        );

        // --------------------------------------------------------------------
        // marker_asks
        assert!(
            super::marker_asks("foo\nask"),
            "marker with second line 'ask' should be true"
        );
        assert!(
            super::marker_asks("foo\n  ask  "),
            "marker with second line '  ask  ' should be true"
        );
        assert!(
            !super::marker_asks("onlyone"),
            "marker with only one line should be false"
        );
        assert!(
            !super::marker_asks("foo\nnotask"),
            "marker with second line 'notask' should be false"
        );

        // --------------------------------------------------------------------
        // step_of
        use serde_json::Value;
        use serde_json::json;

        // Failed: non-empty error string
        let mut s: Value = json!({});
        s["error"] = json!("some error");
        assert!(
            super::step_of(&s) == super::Step::Failed,
            "non-empty error should be Failed"
        );

        // Failed: task is 'error'
        let mut s: Value = json!({});
        s["task"] = json!("error");
        assert!(
            super::step_of(&s) == super::Step::Failed,
            "task 'error' should be Failed"
        );

        // Done: active false
        let mut s: Value = json!({});
        s["active"] = json!(false);
        assert!(
            super::step_of(&s) == super::Step::Done,
            "active false should be Done"
        );

        // Running: default
        let s: Value = json!({});
        assert!(
            super::step_of(&s) == super::Step::Running,
            "default should be Running"
        );

        // --------------------------------------------------------------------
        // backup_due
        assert!(
            !super::backup_due(0, None, Some(Duration::ZERO)),
            "now 0 should be false"
        );
        assert!(
            super::backup_due(5, None, Some(Duration::ZERO)),
            "now >0 and kept None should be true"
        );
        assert!(
            super::backup_due(10, Some(5), Some(Duration::ZERO)),
            "kept different from now should be true"
        );
        assert!(
            !super::backup_due(7, Some(7), Some(Duration::ZERO)),
            "kept equal to now should be false"
        );

        // --------------------------------------------------------------------
        // copy_backup
        // Prepare temporary directories
        let src_dir = temp_dir("immich_restore_src");
        let dst_dir = temp_dir("immich_restore_dst");
        fs::create_dir_all(&src_dir).expect("create src dir");
        fs::create_dir_all(&dst_dir).expect("create dst dir");
        let backup_name = "immich-db-backup-20260101T000000-v1.0.0-pg10.0.sql.gz";
        let src_file = src_dir.join(backup_name);
        let mut f = File::create(&src_file).expect("create source file");
        f.write_all(b"content").expect("write source");

        // Successful copy
        assert!(
            super::copy_backup(&src_dir, &dst_dir, backup_name),
            "copy_backup should succeed with valid data"
        );
        assert!(
            Path::new(&dst_dir).join(backup_name).exists(),
            "destination file should exist after copy"
        );

        // Cleanup after copy
        fs::remove_file(Path::new(&dst_dir).join(backup_name)).expect("remove copied file");

        // Fail when name not a valid backup
        let invalid_name = "invalid.sql.gz";
        assert!(
            !super::copy_backup(&src_dir, &dst_dir, invalid_name),
            "copy_backup should fail with invalid name"
        );
        assert!(
            !Path::new(&dst_dir).join(invalid_name).exists(),
            "no file should be created for invalid name"
        );

        // Fail when source file missing
        let missing_name = "immich-db-backup-20260102T000000-v1.0.0-pg10.0.sql.gz";
        assert!(
            !super::copy_backup(&src_dir, &dst_dir, missing_name),
            "copy_backup should fail when source file is missing"
        );

        // Fail when source file empty
        let empty_name = "immich-db-backup-20260103T000000-v1.0.0-pg10.0.sql.gz";
        let empty_file = src_dir.join(empty_name);
        File::create(&empty_file).expect("create empty file");
        assert!(
            !super::copy_backup(&src_dir, &dst_dir, empty_name),
            "copy_backup should fail when source file is empty"
        );
        assert!(
            !Path::new(&dst_dir).join(empty_name).exists(),
            "empty source should not create destination file"
        );

        // Clean up temporary directories
        fs::remove_dir_all(&src_dir).expect("remove src dir");
        fs::remove_dir_all(&dst_dir).expect("remove dst dir");
    }
}
