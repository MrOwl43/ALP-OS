// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Backup Disk > "Add a hard disk" (ADR 0058): an archive on one
//! disk gets a second one that keeps a full copy, while it is in use.
//!
//! 1. [`check`] looks: may this disk be used, is it big enough. Nothing is
//!    written.
//! 2. [`add`], after the person confirmed the disk and typed the password:
//!    the new disk is erased, locked like the first one, and joins the pool.
//!    A minute at most. Until it joins, the archive is not touched at all.
//! 3. [`tick`], from then on: files are copied in the background, for hours
//!    or days. btrfs keeps the place on the disks themselves, so a restart or
//!    a power cut costs nothing. Other work comes first.
//! 4. Everything is on both disks: the pool's record says `raid1`. Only then
//!    does any screen speak of a second copy.
//!
//! The first disk always holds everything ([`alp_storage::grow`]). So the
//! person can go back to one disk at any time ([`leave`]), and a new disk
//! that breaks or is pulled out takes nothing with it.

use std::fs;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub use alp_storage::grow::CODE;
use alp_storage::grow::{self, Balance, Facts, Step, Way};
use alp_storage::pool::{self as store, System};
use serde_json::{Value, json};

use crate::archive::{self, Part, PrepareRefusal};
use crate::events::{self, Event};
use crate::format;
use crate::job::{End, Meter, Progress, Update};
use crate::pool::{self, AddStep, Adding, Record, TOP_MNT, by_partuuid};
use crate::poolcheck::{Load, systemctl};
use crate::secret;
use crate::work::{self, Kind, Wait, Work};

/// How often [`tick`] is called.
pub const EVERY: Duration = Duration::from_secs(20);
const UNITS: &str = "alp-pool-copy@*.service";
/// What the last conversion said when it ended with an error.
const SAID: &str = "/run/alp/pool-copy.failed";
/// The new disk as plugged in when the pool was opened with it
/// ([`archive::disk_key`]); empty: opened without it. Another one now means
/// that it was away, and btrfs does not take it back by itself.
const OPENED_WITH: &str = "/run/alp/pool-copy.disk";

/// Busy this many looks in a row (a minute) and the copy rests; quiet this
/// many (two minutes) and it goes on.
const BUSY_LOOKS: u32 = 3;
const QUIET_LOOKS: u32 = 6;
/// It never rests longer than this for people using the computer, and then
/// works at least as long: until it is done there is one full copy.
const LONGEST_REST: Duration = Duration::from_secs(30 * 60);
/// The first minutes after a start belong to everything else.
const SETTLE_SECS: u64 = 4 * 60;
/// A conversion that failed is tried again after this; also how often one is
/// started only to be paused ([`Step::Hold`]) when that does not last.
const AGAIN: Duration = Duration::from_secs(3600);
const HOLD_AGAIN: Duration = Duration::from_secs(300);

/// Why copying stands still until something changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Trouble {
    /// The new disk did not take what was written to it.
    NewDisk,
    /// No room left on the first disk to work in.
    NoRoom,
    /// A file on the first disk cannot be read.
    Damaged,
    Other,
}

impl Trouble {
    fn key(self) -> &'static str {
        match self {
            Trouble::NewDisk => "new_disk",
            Trouble::NoRoom => "no_room",
            Trouble::Damaged => "damaged",
            Trouble::Other => "other",
        }
    }

    /// From what `btrfs balance` said, and whether the new disk made errors.
    fn read(said: &str, new_disk_errors: bool) -> Self {
        if new_disk_errors {
            Trouble::NewDisk
        } else if said.contains("No space left") {
            Trouble::NoRoom
        } else if said.contains("Input/output error") {
            Trouble::Damaged
        } else {
            Trouble::Other
        }
    }
}

/// When copying gives way to other work.
#[derive(Debug, Default)]
struct Pace {
    busy: u32,
    quiet: u32,
    resting: Option<Instant>,
    insist: Option<Instant>,
}

impl Pace {
    /// One look. True: copying may work now.
    fn look(&mut self, busy: bool, now: Instant) -> bool {
        (self.busy, self.quiet) = if busy {
            (self.busy.saturating_add(1), 0)
        } else {
            (0, self.quiet.saturating_add(1))
        };
        if let Some(t) = self.insist {
            if now.duration_since(t) < LONGEST_REST {
                return true;
            }
            self.insist = None;
        }
        match self.resting {
            None if self.busy >= BUSY_LOOKS => self.resting = Some(now),
            Some(_) if self.quiet >= QUIET_LOOKS => self.resting = None,
            Some(t) if now.duration_since(t) >= LONGEST_REST => {
                self.resting = None;
                self.insist = Some(now);
            }
            _ => {}
        }
        self.resting.is_none()
    }
}

struct Watch {
    /// Which adding this is about.
    part: String,
    step: AddStep,
    before: Option<(Load, Instant)>,
    pace: Pace,
    trouble: Option<(Trouble, Instant)>,
    /// A conversion was started and its end not looked at yet.
    started: bool,
    held: Option<Instant>,
    /// The new disk as plugged in when the archive was last opened again.
    reopened: Option<String>,
    /// btrfs' error count of the new disk when it was first looked at.
    errors: Option<u64>,
    /// Bytes on both disks over the time copying really worked.
    meter: Meter,
    worked: Duration,
    /// Its line on the live panel; `None` once it ended.
    line: Option<Work>,
}

/// What the state says. In a place of its own: [`tick`] may have to wait
/// for a disk, and the state never waits for `tick`.
#[derive(Debug, Clone, Default)]
struct Say {
    part: String,
    state: &'static str,
    why: Option<&'static str>,
    done: u64,
    total: u64,
    percent: u8,
    left: Option<u64>,
}

/// Held while something about the second disk is changed: by [`tick`],
/// [`add`] and [`leave`].
static WATCH: Mutex<Option<Watch>> = Mutex::new(None);
static SAY: Mutex<Option<Say>> = Mutex::new(None);
/// The person asked to try again ([`retry`]).
static RETRY: AtomicBool = AtomicBool::new(false);

fn lock<T>(m: &'static Mutex<T>) -> std::sync::MutexGuard<'static, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn set_say(s: Option<Say>) {
    *lock(&SAY) = s;
}

/// This adding is over, or another part of it begins.
fn forget(watch: &mut Option<Watch>, end: fn(Work)) {
    if let Some(w) = watch.take().and_then(|w| w.line) {
        end(w);
    }
    set_say(None);
}

impl Watch {
    fn new(a: &Adding) -> Self {
        Self {
            part: a.part.clone(),
            step: a.step,
            before: None,
            pace: Pace::default(),
            trouble: None,
            started: false,
            held: None,
            reopened: None,
            errors: None,
            meter: Meter::new(Duration::from_secs(20 * 60)),
            worked: Duration::ZERO,
            line: match a.step {
                AddStep::Copy => Some(work::begin(Kind::BackupDisk)),
                AddStep::Leave => Some(work::begin(Kind::OneDisk)),
                // The damage check has a line of its own.
                AddStep::Check => None,
            },
        }
    }
}

/// Why no second disk can be added now, as a key for the screen; `None`: it
/// can.
pub fn refusal(rec: Option<&Record>, open: bool, degraded: bool) -> Option<&'static str> {
    match rec {
        // A folder on a disk (ALP-OS Live): no pool to add a disk to.
        None => Some("folder"),
        // Open only to look, with a disk lost: nothing is ever written to it.
        Some(r) if r.lost > 0 => Some("look_only"),
        Some(r) if r.adding.is_some() => Some("adding"),
        Some(r) if r.members.len() != 1 => Some("two_disks"),
        Some(_) if !open || degraded => Some("not_open"),
        Some(_) => None,
    }
}

/// [`refusal`] as things are now.
pub fn refusal_now() -> Option<&'static str> {
    refusal(
        pool::record().as_ref(),
        archive::is_open(),
        pool::is_degraded(),
    )
}

/// What [`check`] found out about the archive and a disk for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fit {
    pub size_bytes: u64,
    /// The least a second disk has to have.
    pub needed_bytes: u64,
    /// The archive's room once both disks have everything: the smaller one's.
    pub room_after: u64,
    pub room_now: u64,
}

impl Fit {
    pub fn big_enough(&self) -> bool {
        self.size_bytes >= self.needed_bytes
    }
}

fn fit(size: u64, first: u64, used: u64) -> Fit {
    Fit {
        size_bytes: size,
        needed_bytes: grow::needed(used),
        room_after: size.min(first),
        room_now: first,
    }
}

/// What the archive needs of a second disk.
#[derive(Debug, Clone, Copy)]
pub struct Needs {
    pub needed_bytes: u64,
    pub used_bytes: u64,
    /// Room of the disk it is on now.
    pub room_bytes: u64,
}

pub fn needs() -> Result<Needs, String> {
    let (first, used) = archive_now()?;
    Ok(Needs {
        needed_bytes: grow::needed(used),
        used_bytes: used,
        room_bytes: first,
    })
}

/// Would the disk `disk_id` do? Reads only.
pub fn check(disk_id: &str, shown: &[String]) -> Result<Fit, PrepareRefusal> {
    let refused = |m: String| PrepareRefusal::Refused(m);
    let name = format::check(disk_id, shown)?;
    let size = crate::wipe::size_of(&Path::new("/dev").join(name))
        .map_err(|_| PrepareRefusal::NotFound)?;
    let (first, used) = archive_now().map_err(refused)?;
    Ok(fit(size, first, used))
}

/// The first disk's size, and the bytes the archive uses.
fn archive_now() -> Result<(u64, u64), String> {
    let kept = grow::kept(TOP_MNT, &mut System).map_err(|e| e.to_string())?;
    let first = grow::devices(TOP_MNT, &mut System)
        .map_err(|e| e.to_string())?
        .first()
        .map(|d| d.size)
        .ok_or("the archive's disk was not found")?;
    Ok((first, kept.all()))
}

/// What must open an encrypted archive's new disk by itself, as it opens the
/// first one: the ALP-OS Password, and the recovery words' secret when the
/// archive has words.
pub struct Secrets<'a> {
    pub password: &'a str,
    pub words: Option<&'a str>,
}

/// These are not the archive's recovery words (nothing was changed).
pub const WORDS_WRONG: &str = "the recovery words do not open this archive";

/// The words' key slot on the first disk; an error when they are needed and
/// missing or wrong. Asked before the new disk is erased.
fn words_slot(rec: &Record, words: Option<&str>) -> Result<Option<u8>, String> {
    if !rec.encrypted {
        return Ok(None);
    }
    if pool::recovery_pending() {
        return Err("new recovery words are being made; finish that first".into());
    }
    let dev = by_partuuid(&rec.members[0]).ok_or("the archive's disk was not found")?;
    // Not [`pool::recovery_has`], which counts slots it cannot read as none:
    // the new disk would then silently lack the words.
    let used = store::keyslots(&mut System, &dev).map_err(|e| e.to_string())?;
    if !store::RECOVERY_SLOTS.iter().any(|s| used.contains(s)) {
        return Ok(None);
    }
    let words = words.ok_or(WORDS_WRONG)?;
    match pool::recovery_slot_of(&dev, words)? {
        Some(slot) => Ok(Some(slot)),
        None => Err(WORDS_WRONG.into()),
    }
}

/// Erase the disk `disk_id` and make it the archive's second one. Copying
/// begins right after. `check` and `format::check` ran for the request; both
/// run again here.
pub fn add(disk_id: &str, shown: &[String], with: &Secrets, say: Progress) -> Result<(), End> {
    let stop = |step: &'static str, m: String| End::failed(CODE, step, m);
    let checking = |m: String| stop("checking", m);
    say(&Update::step("checking", "Checking both disks…", 3));
    if let Some(why) = refusal_now() {
        return Err(checking(format!("no disk can be added now ({why})")));
    }
    let rec = pool::record().ok_or_else(|| checking("no archive".into()))?;
    if grow::is_copy(&rec.fs_uuid) {
        return Err(checking(
            "restart ALP-OS once, then add the disk; nothing was changed".into(),
        ));
    }
    let fits = check(disk_id, shown).map_err(|_| {
        checking("the new disk changed since it was shown; nothing was changed".into())
    })?;
    if !fits.big_enough() {
        return Err(checking("the new disk is too small".into()));
    }
    // A mapping left from before would be taken for the new disk's.
    close_mapping();
    if Path::new(&mapping()).exists() {
        return Err(checking(
            "restart ALP-OS once, then add the disk; nothing was changed".into(),
        ));
    }
    let slot = words_slot(&rec, with.words).map_err(checking)?;
    let key = rec
        .encrypted
        .then(|| pool::pool_key(false))
        .transpose()
        .map_err(checking)?;
    // The damage check and this would only slow each other down.
    crate::poolcheck::give_way();
    make_room(say).map_err(checking)?;

    let part = format::make_member(disk_id, shown, say)?;
    let dev = format!("/dev/{}", part.name);
    let locking = |e: String| stop("locking", e);
    let member = match &key {
        None => dev.clone(),
        Some(key) => {
            say(&Update::step(
                "locking",
                "Locking the new disk like the first one…",
                40,
            ));
            let r = &mut System;
            let m = grow::lock_member(&dev, 1, key, r).map_err(|e| locking(e.to_string()))?;
            lock_like_first(&dev, key, with, slot, r).map_err(|e| {
                close_mapping();
                locking(e)
            })?;
            m
        }
    };

    say(&Update::step(
        "joining",
        "Adding the disk to your ALP-Archive…",
        80,
    ));
    let mut watch = lock(&WATCH);
    // From here on every start knows about the new disk, whether btrfs
    // counts it yet or not.
    let new = joining(&rec, &part, disk_name_of(&part));
    pool::save_record(&new).map_err(|e| {
        close_mapping();
        stop("joining", e)
    })?;
    write_opened_with(&part.partuuid);
    // What this disk counted in the years before says nothing about the copy,
    // which reads every file again. Not cleared: read twice at the end.
    if let Err(e) = grow::clear_errors(TOP_MNT, &mut System) {
        eprintln!("ALP-OS: disk.add: {e}");
    }
    if let Err(e) = grow::add(TOP_MNT, &member, &mut System) {
        let one = grow::devices(TOP_MNT, &mut System).is_ok_and(|d| d.len() == 1);
        if one && pool::save_record(&rec).is_ok() {
            close_mapping();
            return Err(stop(
                "joining",
                format!("{}; your archive is as it was", e.detail),
            ));
        }
        // It may have joined: go on, the next look says.
        eprintln!("ALP-OS: disk.add: {e}");
    }
    forget(&mut watch, Work::stopped);
    begin("both");
    drop(watch);
    // Both disks' password slots, looked at once more.
    if rec.encrypted {
        pool::password_changed();
        if let Err(e) = pool::password_sync(with.password, true) {
            eprintln!("ALP-OS: disk.add: the password's key slots: {e}");
        }
    }
    say(&Update::step(
        "done",
        "The new disk is part of your ALP-Archive.",
        100,
    ));
    Ok(())
}

/// The record while the disk `part` joins (pure).
fn joining(rec: &Record, part: &Part, name: String) -> Record {
    let id = part.partuuid.to_ascii_lowercase();
    let mut new = rec.clone();
    new.names = vec![rec.name(0), name.clone()];
    new.members.push(id.clone());
    new.adding = Some(Adding {
        part: id,
        name,
        step: AddStep::Copy,
        missed: false,
    });
    new
}

/// Password and words open the new disk `dev`, each tried before it counts.
fn lock_like_first(
    dev: &str,
    key: &alp_crypto::keys::PoolKey,
    with: &Secrets,
    slot: Option<u8>,
    r: &mut dyn store::Run,
) -> Result<(), String> {
    let e = |e: alp_hw::HwError| e.to_string();
    let pw = store::PASSWORD_SLOTS[0];
    store::add_password(r, dev, key, with.password, pw).map_err(e)?;
    if !store::test_password(r, dev, with.password, pw).map_err(e)? {
        return Err("the password does not open the new disk".into());
    }
    if let (Some(slot), Some(words)) = (slot, with.words) {
        store::add_recovery(r, dev, key, words, slot).map_err(e)?;
        if !store::test_recovery(r, dev, words, slot).map_err(e)? {
            return Err("the recovery words do not open the new disk".into());
        }
    }
    Ok(())
}

/// Where btrfs has member `i` of the record.
fn by_member(rec: &Record, i: usize) -> Option<String> {
    if rec.encrypted {
        Some(format!("/dev/mapper/{}{i}", store::MAPPER_PREFIX))
    } else {
        by_partuuid(rec.members.get(i)?)
    }
}

/// The new disk of an encrypted pool, opened.
fn mapping() -> String {
    format!("/dev/mapper/{}1", store::MAPPER_PREFIX)
}

/// The new disk did not become a member: its mapping goes.
fn close_mapping() {
    let name = format!("{}1", store::MAPPER_PREFIX);
    if Path::new(&mapping()).exists() {
        let _ = std::process::Command::new("cryptsetup")
            .args(["close", &name])
            .output();
    }
}

/// Copying moves whole pieces of the first disk and needs a few free ones.
/// A disk that was full once has none, though files were deleted since:
/// half empty pieces are packed first.
fn make_room(say: Progress) -> Result<(), String> {
    let room = || -> Result<bool, String> {
        let d = grow::devices(TOP_MNT, &mut System).map_err(|e| e.to_string())?;
        let first = d.first().ok_or("the archive's disk was not found")?;
        Ok(first.size.saturating_sub(first.taken) >= grow::room_to_work(first.size))
    };
    if room()? {
        return Ok(());
    }
    say(&Update::step(
        "checking",
        "Making room to work on your first disk…",
        8,
    ));
    // Best effort: what counts is the room afterwards.
    if let Err(e) = grow::pack(TOP_MNT, &mut System) {
        eprintln!("ALP-OS: disk.add: {e}");
    }
    if room()? {
        Ok(())
    } else {
        Err("your first disk is almost full: delete some files, then add the disk; nothing was changed".into())
    }
}

/// What to call the disk on screen, as the installer names one.
fn disk_name_of(p: &Part) -> String {
    let id = std::process::Command::new("lsblk")
        .args(["-dno", "ID-LINK", &format!("/dev/{}", p.disk)])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    let id = if id.is_empty() {
        archive::disk_model(&p.disk)
    } else {
        id
    };
    let size = crate::wipe::size_of(&Path::new("/dev").join(&p.disk)).unwrap_or(p.size_bytes);
    pool::disk_name(&id, size)
}

/// The kernel name of the disk the partition `part` is on now.
fn disk_of(part: &str) -> Option<String> {
    let dev = by_partuuid(part)?;
    let name = Path::new(&dev).file_name()?.to_string_lossy().into_owned();
    let up = fs::canonicalize(Path::new("/sys/class/block").join(name)).ok()?;
    Some(up.parent()?.file_name()?.to_string_lossy().into_owned())
}

/// The new disk as plugged in now; `None`: it is not connected.
fn key_now(part: &str) -> Option<String> {
    disk_of(part).map(|d| archive::disk_key(&d))
}

fn write_opened_with(part: &str) {
    let key = key_now(&part.to_ascii_lowercase()).unwrap_or_default();
    let _ = fs::create_dir_all("/run/alp");
    if let Err(e) = fs::write(OPENED_WITH, key) {
        eprintln!("ALP-OS: {OPENED_WITH}: {e}");
    }
}

/// The pool was opened while a disk joins or leaves (`pool::open`, another
/// process than alpd). `whole`: with the new disk.
pub(crate) fn opened(a: &Adding, whole: bool) {
    let _ = fs::remove_file(SAID);
    write_opened_with(if whole { &a.part } else { "" });
}

/// Start copying (or the way back) as a unit of its own: a restart of alpd
/// leaves it alone, and closing the archive ends it first.
fn begin(how: &str) {
    let _ = fs::remove_file(SAID);
    let unit = format!("alp-pool-copy@{how}.service");
    // A unit that failed before starts again only once that is forgotten.
    systemctl(&["reset-failed", &unit]);
    let ok = systemctl(&["start", "--no-block", &unit]);
    eprintln!(
        "alpd: second disk: {how}{}",
        if ok { "" } else { " did not start" }
    );
}

/// Pause copying and wait until it stands (one piece of 1 GiB at most):
/// before the pool closes, and for other work. btrfs keeps the place.
pub fn stop() {
    if pool::record().is_some_and(|r| r.adding.is_some()) && !systemctl(&["stop", UNITS]) {
        eprintln!("ALP-OS: copying to the second disk could not be paused");
    }
}

/// `alpctl live archive pool-copy <how>`, run by `alp-pool-copy@.service`:
/// `both`, `one`, or `resume`. Works until the end or until it is paused.
pub fn copy_cli(how: &str) -> Result<(), String> {
    let args: Vec<String> = match how {
        "both" => grow::start_args(Way::Both, false, TOP_MNT),
        "one" => grow::start_args(Way::One, false, TOP_MNT),
        "resume" => ["balance", "resume", TOP_MNT].map(String::from).to_vec(),
        _ => return Err("pool-copy both | one | resume".into()),
    };
    let out = store::Run::run(&mut System, "btrfs", &args, None);
    // "paused by user", "canceled by user": asked for, nothing went wrong.
    if out.ok || out.stderr.contains("by user") {
        return Ok(());
    }
    let said = crate::fail::display_safe(out.stderr.trim(), 400);
    let _ = fs::write(SAID, &said);
    Err(said)
}

/// Go back to one disk: the first one has everything. Takes effect when the
/// archive is opened again ([`reopen`]); the caller does that next, and
/// [`tick`] if it did not come to it.
pub fn leave() -> Result<(), String> {
    let mut watch = lock(&WATCH);
    let mut rec = pool::record().ok_or("no archive")?;
    let Some(a) = rec.adding.as_mut().filter(|a| a.step == AddStep::Copy) else {
        return Err("no disk is being added".into());
    };
    a.step = AddStep::Leave;
    let part = a.part.clone();
    let keep = rec.members.iter().position(|m| *m != part);
    let keep = keep.ok_or("the archive's first disk was not found")?;
    rec.names = vec![rec.name(keep)];
    rec.members = vec![rec.members[keep].clone()];
    pool::save_record(&rec)?;
    forget(&mut watch, Work::stopped);
    event(&rec, "stopped");
    Ok(())
}

/// "Try again" on the screen: forget what stood in the way.
pub fn retry() {
    RETRY.store(true, Ordering::Relaxed);
}

/// The recheck after a copy that missed something has ended
/// ([`crate::poolcheck`]). Damage without a good copy has its own alert.
pub(crate) fn checked() {
    if let Some(mut rec) = pool::record().filter(|r| at(r, AddStep::Check)) {
        rec.adding = None;
        // [`tick`] sees it; this may run under the check's own lock.
        if pool::save_record(&rec).is_ok() {
            event(&rec, "done");
        }
    }
}

fn at(r: &Record, step: AddStep) -> bool {
    r.adding.as_ref().is_some_and(|a| a.step == step)
}

/// `rec`: with the new disk's name still in it.
fn event(rec: &Record, result: &'static str) {
    let disk = rec
        .adding
        .as_ref()
        .map(|a| a.name.clone())
        .or_else(|| rec.names.last().cloned())
        .unwrap_or_default();
    events::record(Event {
        at: events::now(),
        kind: "disk.add",
        disk,
        size_bytes: 0,
        mode: None,
        fs: None,
        result,
        code: None,
    });
}

fn uptime_secs() -> u64 {
    fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|t| t.split(['.', ' ']).next()?.parse().ok())
        .unwrap_or(u64::MAX)
}

/// The disk that joined last has the highest number.
fn newest(list: &[grow::Device]) -> Option<&grow::Device> {
    (list.len() > 1).then(|| list.iter().max_by_key(|d| d.id))?
}

/// Called by alpd every [`EVERY`]. `working`: something of ours uses the
/// disks (a job, an import, switching off). Returns true when the archive
/// has to be opened again ([`reopen`]).
pub fn tick(working: bool) -> bool {
    let mut guard = lock(&WATCH);
    let Some((rec, a)) = pool::record().and_then(|r| r.adding.clone().map(|a| (r, a))) else {
        forget(&mut guard, Work::done);
        return false;
    };
    if guard
        .as_ref()
        .is_none_or(|w| w.part != a.part || w.step != a.step)
    {
        forget(&mut guard, Work::done);
        *guard = Some(Watch::new(&a));
    }
    let Some(w) = guard.as_mut() else {
        return false;
    };
    if RETRY.swap(false, Ordering::Relaxed) {
        (w.trouble, w.reopened, w.held) = (None, None, None);
        w.pace = Pace::default();
    }
    if a.step == AddStep::Check {
        set_say(Some(Say {
            part: a.part,
            state: "checking",
            // Stopped by the person: it waits a day, or for "Check now".
            why: crate::poolcheck::is_held().then_some("held"),
            percent: 100,
            ..Say::default()
        }));
        return false;
    }
    if !archive::is_open() {
        if let Some(s) = lock(&SAY).as_mut() {
            (s.state, s.why, s.left) = ("closed", None, None);
        }
        if let Some(l) = &w.line {
            l.waits(Wait::Disk);
        }
        return false;
    }
    let r = &mut System;
    let (Ok(list), Ok(kept), Some(balance)) = (
        grow::devices(TOP_MNT, r),
        grow::kept(TOP_MNT, r),
        grow::balance(TOP_MNT, r),
    ) else {
        return false;
    };

    let way = if a.step == AddStep::Leave {
        Way::One
    } else {
        Way::Both
    };
    let key = key_now(&a.part);
    let opened_with = fs::read_to_string(OPENED_WITH).unwrap_or_default();
    // The pool still has the new disk although it is to leave: it was not
    // opened again yet.
    let to_reopen = way == Way::One && newest(&list).is_some_and(|d| d.path.is_some()) && !working;
    let lost = way == Way::Both && key.as_deref() != Some(opened_with.trim());

    // Anything counted since the copy began, reading errors and the first
    // disk's too: both disks are read again at the end. After it a counter
    // that is not zero means that a mirror's disk dropped out.
    let ours: Vec<String> = [0, 1].iter().filter_map(|i| by_member(&rec, *i)).collect();
    let counted = way == Way::Both && grow::any_error(TOP_MNT, &ours, r).unwrap_or(false);
    // Did the new disk take everything?
    let errors = newest(&list)
        .and_then(|d| d.path.as_deref())
        .filter(|_| way == Way::Both)
        .and_then(|p| grow::errors(TOP_MNT, p, r));
    // Counted from the first look, and again after it was away.
    let new_errors = !lost && matches!((errors, w.errors), (Some(n), Some(first)) if n > first);
    if lost {
        w.errors = None;
    } else if w.errors.is_none() || new_errors {
        w.errors = errors;
    }
    let missed = a.missed || lost || counted;
    if missed && !a.missed && !note_missed(&rec) {
        return false;
    }
    if new_errors {
        w.trouble = Some((Trouble::NewDisk, Instant::now()));
    }

    // How the last conversion ended.
    let finished = match way {
        Way::Both => kept.mirrored(),
        Way::One => kept.single(),
    };
    if w.started && balance == Balance::None {
        w.started = false;
        if !finished && w.trouble.is_none() {
            let said = fs::read_to_string(SAID).unwrap_or_default();
            // Without words it was killed, or never began: just go on.
            if !said.is_empty() {
                eprintln!("alpd: second disk: stopped: {said}");
                w.trouble = Some((Trouble::read(&said, new_errors), Instant::now()));
            }
        }
    }
    if w.trouble.is_some_and(|(_, t)| t.elapsed() >= AGAIN) {
        w.trouble = None;
    }

    let read = |p: &str| fs::read_to_string(p).unwrap_or_default();
    let load = Load::read(&read("/proc/stat"), &read("/proc/net/dev"));
    let used = match (load, w.before) {
        (Some(n), Some((b, at))) => n.busy_since(&b, at.elapsed().as_secs()),
        _ => false,
    };
    let since = w.before.map_or(Duration::ZERO, |(_, at)| at.elapsed());
    w.before = load.map(|n| (n, Instant::now()));
    let calm = w
        .pace
        .look(used || uptime_secs() < SETTLE_SECS, Instant::now());

    let step = if to_reopen {
        Step::Reopen
    } else {
        grow::next(Facts {
            way,
            disks: list.len(),
            kept,
            balance,
            here: key.is_some(),
            lost,
            reopened: key.is_some() && w.reopened == key,
            may_work: calm && !working && w.trouble.is_none(),
            working,
        })
    };

    if balance == Balance::Running {
        w.worked += since;
        w.meter.add(w.worked, moved(way, &kept));
    }
    let words = say(
        &a,
        way,
        &kept,
        balance,
        step,
        key.is_some() && !lost,
        w,
        working,
    );
    if let Some(l) = &w.line {
        report(l, &words);
    }
    set_say(Some(words));

    match step {
        Step::Wait => {}
        Step::Join if w.trouble.is_some() => {}
        Step::Join => {
            if let Err(e) = join(&rec, &a) {
                eprintln!("alpd: second disk: {e}");
                w.trouble = Some((Trouble::NewDisk, Instant::now()));
            }
        }
        Step::Start => {
            // The way back begins only once the way there is forgotten.
            if way == Way::One && grow::forget_balance(TOP_MNT, r).is_err() {
                return false;
            }
            w.started = true;
            begin(if way == Way::One { "one" } else { "both" });
        }
        Step::Resume if way == Way::One => {
            // After a restart nobody can tell which way a paused conversion
            // goes. Starting again skips what is done.
            if grow::forget_balance(TOP_MNT, r).is_ok() {
                w.started = true;
                begin("one");
            }
        }
        Step::Resume => {
            w.started = true;
            begin("resume");
        }
        Step::Pause => {
            // Not waited for: the piece in hand is finished first.
            systemctl(&["stop", "--no-block", UNITS]);
            w.started = false;
        }
        Step::Hold => {
            if w.held.is_none_or(|t| t.elapsed() >= HOLD_AGAIN) {
                w.held = Some(Instant::now());
                if let Err(e) = grow::hold(TOP_MNT, r) {
                    eprintln!("alpd: second disk: {e}");
                }
            }
        }
        Step::Reopen => {
            w.reopened = key;
            return true;
        }
        Step::Finish => {
            if let Err(e) = finish(&rec, way, &list, missed) {
                eprintln!("alpd: second disk: {e}");
                w.trouble = Some((Trouble::Other, Instant::now()));
                return false;
            }
            forget(&mut guard, Work::done);
            // Back on one disk: mounted as one again.
            return way == Way::One;
        }
    }
    false
}

/// Bytes already where they belong.
fn moved(way: Way, k: &grow::Kept) -> u64 {
    match way {
        Way::Both => k.both,
        Way::One => k.one,
    }
}

/// The same on the live panel.
fn report(line: &Work, s: &Say) {
    line.goes_on();
    if s.total > 0 {
        line.bytes(s.done, s.total);
    }
    match (s.state, s.why) {
        ("away", _) => line.waits(Wait::Disk),
        ("reopening", _) | (_, Some("work")) => line.waits(Wait::OtherWork),
        (_, Some("busy")) => line.waits(Wait::Quiet),
        (_, Some("no_room")) => line.waits(Wait::Room),
        (_, Some(_)) => line.paused(),
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn say(
    a: &Adding,
    way: Way,
    kept: &grow::Kept,
    balance: Balance,
    step: Step,
    here: bool,
    w: &Watch,
    working: bool,
) -> Say {
    let done = moved(way, kept);
    let percent = match way {
        Way::Both => kept.percent(),
        Way::One => 100 - kept.percent().min(100),
    };
    let moves =
        balance == Balance::Running || matches!(step, Step::Start | Step::Resume | Step::Finish);
    let trouble = w.trouble.map(|(t, _)| t.key());
    let rests = (!moves).then_some(if working { "work" } else { "busy" });
    let (state, why) = if way == Way::One {
        ("leaving", trouble.or(rests))
    } else if step == Step::Reopen {
        ("reopening", None)
    } else if !here {
        ("away", None)
    } else if trouble.is_some() {
        ("trouble", trouble)
    } else if moves {
        ("copying", None)
    } else {
        ("paused", rests)
    };
    // A guess from less than some minutes of work is worth nothing.
    let speed = (w.worked >= Duration::from_secs(180))
        .then(|| w.meter.speed())
        .flatten()
        .filter(|s| *s > 0);
    Say {
        part: a.part.clone(),
        state,
        why,
        done,
        total: kept.all(),
        percent: percent.min(99),
        left: speed
            .filter(|_| state == "copying" || state == "leaving")
            .map(|s| kept.all().saturating_sub(done) / s),
    }
}

/// The new disk is in the record but btrfs does not count it: a power cut
/// came between the two. It is the partition this pool made for itself.
fn join(rec: &Record, a: &Adding) -> Result<(), String> {
    let part = by_partuuid(&a.part).ok_or("the new disk is not connected")?;
    let dev = if rec.encrypted {
        let dev = mapping();
        if !Path::new(&dev).exists() {
            return Err("the new disk is not open".into());
        }
        dev
    } else {
        grow::may_join(&part, &rec.fs_uuid, &mut System).map_err(|e| e.to_string())?;
        part
    };
    grow::add(TOP_MNT, &dev, &mut System).map_err(|e| e.to_string())
}

fn note_missed(rec: &Record) -> bool {
    let mut new = rec.clone();
    if let Some(a) = new.adding.as_mut() {
        a.missed = true;
    }
    match pool::save_record(&new) {
        Ok(()) => true,
        Err(e) => {
            eprintln!("alpd: second disk: the record was not written: {e}");
            false
        }
    }
}

/// Everything is where it belongs: say so in the record.
fn finish(rec: &Record, way: Way, list: &[grow::Device], missed: bool) -> Result<(), String> {
    let mut new = rec.clone();
    match way {
        Way::Both => {
            // A mirror from here on, and open: an unclean stop counts.
            crate::poolcheck::in_use();
            new.data_profile = "raid1".into();
            if let Some(a) = new.adding.as_mut().filter(|_| missed) {
                a.step = AddStep::Check;
                crate::poolcheck::start_over(&new.fs_uuid)?;
                // Counted while it was no second copy yet; the check that
                // follows reads everything. From here on an error means that
                // a mirror's disk dropped out (`repair`, ADR 0063). Without
                // one that is counted, nothing is cleared.
                if let Err(e) = grow::clear_errors(TOP_MNT, &mut System) {
                    eprintln!("alpd: second disk: {e}");
                }
            } else {
                new.adding = None;
            }
        }
        Way::One => {
            if let Some(d) = newest(list) {
                if d.path.is_some() {
                    return Err("the disk that leaves is still in use".into());
                }
                grow::remove(TOP_MNT, d.id, &mut System).map_err(|e| e.to_string())?;
            }
            new.data_profile = "single".into();
            new.adding = None;
        }
    }
    pool::save_record(&new)?;
    eprintln!("alpd: second disk: finished ({way:?}, read again: {missed})");
    if way == Way::Both && new.adding.is_none() {
        event(&new, "done");
    }
    Ok(())
}

/// Close the archive and open it again: btrfs takes a disk back only then.
/// The gallery is away for a minute.
pub fn reopen() {
    // The Secret folder keeps the archive open, and alpd is the one that is
    // in it: it closes here, and stays closed until the archive is back.
    // Whoever is still in there gets a minute.
    let _shut = secret::keep_shut();
    if !(0..3).any(|_| secret::shut().is_ok()) {
        eprintln!("alpd: second disk: the archive is in use; it opens again later");
        retry();
        return;
    }
    eprintln!("alpd: second disk: opening the archive again");
    systemctl(&["stop", crate::immich::UNIT]);
    // Its start brings the photo service back (Wants=).
    if !systemctl(&["restart", "alp-live-archive.service"]) {
        eprintln!("alpd: second disk: the archive did not open again");
    }
    systemctl(&["start", "--no-block", crate::immich::UNIT]);
}

/// For the state: `null` when no disk is being added or leaves.
pub fn json(rec: Option<&Record>) -> Value {
    let Some((rec, a)) = rec.and_then(|r| Some((r, r.adding.as_ref()?))) else {
        return Value::Null;
    };
    let s = lock(&SAY)
        .clone()
        .filter(|s| s.part == a.part)
        .unwrap_or(Say {
            state: "starting",
            ..Say::default()
        });
    json!({
        "state": s.state,
        "why": s.why,
        "percent": s.percent,
        "bytes_done": s.done,
        "bytes_total": s.total,
        "seconds_left": s.left,
        "disk": a.name,
        "first": rec.name(0),
        "can_leave": a.step == AddStep::Copy,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1 << 30;

    fn one_disk() -> Record {
        Record {
            fs_uuid: "f".into(),
            data_profile: "single".into(),
            members: vec!["aaaa".into()],
            names: vec!["Old disk, 1 TB".into()],
            encrypted: true,
            adding: None,
            lost: 0,
        }
    }

    fn part() -> Part {
        Part {
            partuuid: "BBBB".into(),
            ..crate::archive::Part::default()
        }
    }

    /// Says no from the `left`th call on, and remembers every command line.
    struct Lock {
        left: usize,
        lines: String,
        typed: Vec<Vec<u8>>,
    }

    impl store::Run for Lock {
        fn run(&mut self, program: &str, args: &[String], stdin: Option<&[u8]>) -> store::Out {
            self.lines += &format!("{program} {}\n", args.join(" "));
            self.typed.extend(stdin.map(<[u8]>::to_vec));
            let ok = self.left > 0;
            self.left = self.left.saturating_sub(1);
            store::Out {
                ok,
                code: Some(if ok { 0 } else { 2 }),
                stdout: String::new(),
                stderr: if ok { "" } else { "No key available" }.into(),
            }
        }
    }

    /// Neither the password nor the words are ever in a command line, or in
    /// what is said (and logged) when the new disk cannot be locked.
    #[test]
    fn what_opens_the_new_disk_is_never_said() {
        const PW: &str = "Tuba-93 Kiwi-41";
        const WORDS: &str = "zebra vivid quiz";
        let key = alp_crypto::keys::PoolKey::generate().unwrap();
        let with = Secrets {
            password: PW,
            words: Some(WORDS),
        };
        for left in 0..=4 {
            let mut r = Lock {
                left,
                lines: String::new(),
                typed: Vec::new(),
            };
            let said = lock_like_first("/dev/x1", &key, &with, Some(1), &mut r);
            assert_eq!(said.is_ok(), left == 4, "{left}");
            let shown = format!("{said:?}{}", r.lines);
            for w in PW.split(' ').chain(WORDS.split(' ')) {
                assert!(!shown.contains(w), "{left}: {shown}");
            }
            assert!(r.typed[0].windows(PW.len()).any(|t| t == PW.as_bytes()));
        }
    }

    #[test]
    fn a_disk_is_added_only_to_an_open_archive_on_one_disk() {
        let one = one_disk();
        assert_eq!(refusal(Some(&one), true, false), None);
        assert_eq!(refusal(None, true, false), Some("folder"));
        assert_eq!(refusal(Some(&one), false, false), Some("not_open"));
        assert_eq!(refusal(Some(&one), true, true), Some("not_open"));
        let adding = joining(&one, &part(), "New".into());
        assert_eq!(refusal(Some(&adding), true, false), Some("adding"));
        let two = Record {
            members: vec!["aaaa".into(), "bbbb".into()],
            ..one
        };
        assert_eq!(refusal(Some(&two), true, false), Some("two_disks"));
        // Of a pair whose other disk is lost, whatever the mount says.
        let mut left = one_disk();
        left.lost = 1;
        assert_eq!(refusal(Some(&left), true, false), Some("look_only"));
    }

    /// Until everything is on both disks, nothing may call it two copies;
    /// a restart in between reads the same record.
    #[test]
    fn the_record_knows_the_new_disk_and_still_says_one_copy() {
        let r = joining(&one_disk(), &part(), "New disk, 2 TB".into());
        assert_eq!(r.members, ["aaaa", "bbbb"]);
        assert_eq!(r.names, ["Old disk, 1 TB", "New disk, 2 TB"]);
        assert_eq!(r.data_profile, "single");
        assert_eq!(r.safety(), one_disk().safety());
        let again = Record::from_toml(&r.to_toml()).unwrap();
        assert_eq!(again, r);
        let a = again.adding.unwrap();
        assert_eq!(
            (a.part.as_str(), a.step, a.missed),
            ("bbbb", AddStep::Copy, false)
        );
    }

    #[test]
    fn a_smaller_disk_is_fine_when_everything_fits() {
        let f = fit(500 * GIB, 1000 * GIB, 100 * GIB);
        assert!(f.big_enough());
        assert_eq!((f.room_now, f.room_after), (1000 * GIB, 500 * GIB));
        assert!(!fit(500 * GIB, 1000 * GIB, 490 * GIB).big_enough());
        // A bigger one gives no more room.
        assert_eq!(fit(4000 * GIB, 1000 * GIB, 0).room_after, 1000 * GIB);
    }

    #[test]
    fn copying_rests_for_people_but_not_for_ever() {
        let mut p = Pace::default();
        let start = Instant::now();
        let at = |looks: u32| start + EVERY * looks;
        assert!(p.look(true, at(0)));
        assert!(p.look(true, at(1)));
        assert!(!p.look(true, at(2)), "busy for a minute");
        for n in 3..8 {
            assert!(!p.look(false, at(n)));
        }
        assert!(p.look(false, at(8)), "quiet for two minutes");
        // Always busy: it rests half an hour, then works half an hour.
        let mut p = Pace::default();
        let work = (0..=540).filter(|n| p.look(true, at(*n))).count();
        assert!((250..320).contains(&work), "{work} of 540 looks");
    }

    #[test]
    fn what_btrfs_said_becomes_a_reason() {
        let t = Trouble::read;
        assert_eq!(t("ERROR: No space left on device", false), Trouble::NoRoom);
        assert_eq!(t("ERROR: Input/output error", false), Trouble::Damaged);
        assert_eq!(t("ERROR: Input/output error", true), Trouble::NewDisk);
        assert_eq!(t("", false), Trouble::Other);
    }

    #[test]
    fn the_state_is_empty_without_a_second_disk_on_its_way() {
        assert!(json(None).is_null());
        assert!(json(Some(&one_disk())).is_null());
        let r = joining(&one_disk(), &part(), "New".into());
        let v = json(Some(&r));
        assert_eq!(v["state"], "starting");
        assert_eq!(
            (v["disk"].as_str(), v["first"].as_str()),
            (Some("New"), Some("Old disk, 1 TB"))
        );
        assert_eq!(v["can_leave"], true);
    }
}
