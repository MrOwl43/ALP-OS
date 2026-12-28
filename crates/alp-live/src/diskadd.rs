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
//! that breaks or is pulled out takes nothing with it. Should the first one
//! drop out for a while, only the new one has what was written then. Copying
//! waits until the first one has it too ([`behind`]), and until then nobody
//! can go back to it alone or choose another new disk.
//!
//! **A broken disk of a mirror is replaced** (ADR 0068) the same way, by a
//! disk chosen in the same place. The archive is open only to look then, so
//! it is opened again after the new disk was made ready, and that is where
//! the new disk joins ([`store::open_replacing`]); what was on the broken one
//! is copied to the new one in the background. The broken disk is never
//! opened or written to again.
//!
//! **Or the archive goes on with the good disk alone** ([`alone`]): the broken
//! one is out of the record for good, the archive is opened again without it,
//! and what was kept for two disks is turned into an archive on one. After
//! that a new disk is added like to any other.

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
use crate::repair::{self, Holds};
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
    /// Both disks as plugged in when it was opened again to repair the first
    /// one ([`behind`]), and when.
    mended: Option<(String, Instant)>,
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

/// [`tick`] asked to open the archive again, but it is needed for something
/// else now: ask once more at the next look.
pub fn put_off() {
    if let Some(w) = lock(&WATCH).as_mut() {
        w.put_off();
    }
}

impl Watch {
    fn put_off(&mut self) {
        (self.reopened, self.mended, self.held) = (None, None, None);
    }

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
            mended: None,
            errors: None,
            meter: Meter::new(Duration::from_secs(20 * 60)),
            worked: Duration::ZERO,
            line: match a.step {
                AddStep::Copy | AddStep::Replace => Some(work::begin(Kind::BackupDisk)),
                AddStep::Leave | AddStep::Alone => Some(work::begin(Kind::OneDisk)),
                // The damage check has a line of its own.
                AddStep::Check => None,
            },
        }
    }
}

/// Which member of a mirror a new disk would replace (its place in the
/// record), with the `missing` ones (partition UUIDs) as they are.
fn replaced(rec: &Record, missing: &[String]) -> Option<usize> {
    let mirror = rec.members.len() == 2 && rec.data_profile == "raid1" && rec.lost == 0;
    match (&rec.adding, missing) {
        _ if !mirror => None,
        // The first one has everything, whatever became of the other.
        (Some(a), _) if a.step == AddStep::Replace => Some(1),
        (Some(a), _) if a.step != AddStep::Check => None,
        (_, [one]) => rec.members.iter().position(|m| m == one),
        _ => None,
    }
}

/// May another disk be chosen while `a` replaces a broken one? When that is
/// away or does not take the copy.
fn can_choose(a: &Adding) -> bool {
    let failing = |s: &Say| {
        s.part == a.part && (s.state == "away" || (s.state == "trouble" && s.why == NEW_DISK))
    };
    a.step == AddStep::Replace
        && (by_partuuid(&a.part).is_none() || lock(&SAY).as_ref().is_some_and(failing))
}

const NEW_DISK: Option<&str> = Some("new_disk");

/// What [`refusal`] looks at.
pub struct Seen<'a> {
    pub open: bool,
    pub degraded: bool,
    /// Partition UUIDs of the members that cannot be used.
    pub missing: &'a [String],
    /// Does this member have the newest photos ([`repair::holds`])?
    pub holds: &'a dyn Fn(&str) -> Holds,
    /// [`can_choose`].
    pub again: bool,
}

/// Why no disk can be added, and none replaced, now: a key for the screen.
/// `None`: it can.
pub fn refusal(rec: Option<&Record>, s: &Seen) -> Option<&'static str> {
    let (open, degraded) = (s.open, s.degraded);
    match rec {
        // A folder on a disk (ALP-OS Live): no pool to add a disk to.
        None => Some("folder"),
        // Open only to look, with a disk lost: nothing is ever written to it.
        Some(r) if r.lost > 0 => Some("look_only"),
        Some(r) if r.replacing() && !s.again => Some("adding"),
        Some(r) if let Some(lost) = replaced(r, s.missing) => {
            if !open {
                return Some("not_open");
            }
            // Copied, but not read again yet: only the first one is sure.
            if r.adding.is_some() && lost == 0 {
                return Some("copy_unknown");
            }
            // While one is replaced too: the first one may have missed what
            // the new disk took ([`behind`]).
            match (s.holds)(&r.members[1 - lost]) {
                Holds::Newest => None,
                Holds::Older => Some("older_copy"),
                Holds::Unknown => Some("copy_unknown"),
            }
        }
        Some(r) if at(r, AddStep::Alone) => Some("alone"),
        Some(r) if r.adding.is_some() => Some("adding"),
        // Opened without a disk that is back: the next start takes it again.
        Some(r) if r.members.len() == 2 && open && degraded && s.missing.is_empty() => {
            Some("connected_again")
        }
        Some(r) if r.members.len() != 1 => Some("two_disks"),
        Some(_) if !open || degraded => Some("not_open"),
        Some(_) => None,
    }
}

/// [`refusal`] as things are now.
pub fn refusal_now() -> Option<&'static str> {
    let rec = pool::record();
    let seen = Seen {
        open: archive::is_open(),
        degraded: pool::is_degraded(),
        missing: &rec.as_ref().map(pool::missing_members).unwrap_or_default(),
        holds: &|uuid| {
            rec.as_ref()
                .map_or(Holds::Unknown, |r| repair::holds(r, uuid))
        },
        again: rec
            .as_ref()
            .and_then(|r| r.adding.as_ref())
            .is_some_and(can_choose),
    };
    refusal(rec.as_ref(), &seen)
}

/// The disk a new one would replace now, by name; `None`: a new one is a
/// second one, or none can be chosen.
pub fn replaces_now() -> Option<String> {
    lost_now().map(|(_, name)| name)
}

/// The same disk's partition: two disks of a kind have one name.
pub fn replaces_part_now() -> Option<String> {
    lost_now().map(|(part, _)| part)
}

fn lost_now() -> Option<(String, String)> {
    let rec = pool::record()?;
    let lost = lost_of(&rec, &pool::missing_members(&rec))?;
    refusal_now().is_none().then_some(lost)
}

/// Partition UUID and name of the member a new disk would replace.
fn lost_of(rec: &Record, missing: &[String]) -> Option<(String, String)> {
    let i = replaced(rec, missing)?;
    Some((rec.members[i].clone(), rec.name(i)))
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
    /// What is in it now.
    pub used_bytes: u64,
}

impl Fit {
    pub fn big_enough(&self) -> bool {
        self.size_bytes >= self.needed_bytes
    }
}

/// The archive's room.
#[derive(Debug, Clone, Copy)]
struct Room {
    /// Of the disk that has everything.
    first: u64,
    /// As it was until a disk broke: the smaller one's of the two.
    now: u64,
    used: u64,
}

fn fit(size: u64, room: Room) -> Fit {
    Fit {
        size_bytes: size,
        needed_bytes: grow::needed(room.used),
        room_after: size.min(room.first),
        room_now: room.now,
        used_bytes: room.used,
    }
}

/// What the archive needs of a second disk.
#[derive(Debug, Clone, Copy)]
pub struct Needs {
    pub needed_bytes: u64,
    pub used_bytes: u64,
    /// Its largest size now.
    pub room_bytes: u64,
    /// Room of the disk that has everything.
    first: u64,
}

impl Needs {
    pub fn of(needed_bytes: u64, first: u64) -> Self {
        Self {
            needed_bytes,
            used_bytes: 0,
            room_bytes: first,
            first,
        }
    }

    /// The archive's largest size with a new disk of `size` bytes.
    pub fn room_after(&self, size: u64) -> u64 {
        size.min(self.first)
    }
}

pub fn needs() -> Result<Needs, String> {
    let room = archive_now()?;
    Ok(Needs {
        needed_bytes: grow::needed(room.used),
        used_bytes: room.used,
        room_bytes: room.now,
        first: room.first,
    })
}

/// Would the disk `disk_id` do? Reads only.
pub fn check(disk_id: &str, shown: &[String]) -> Result<Fit, PrepareRefusal> {
    let refused = |m: String| PrepareRefusal::Refused(m);
    let name = format::check(disk_id, shown)?;
    let size = crate::wipe::size_of(&Path::new("/dev").join(name))
        .map_err(|_| PrepareRefusal::NotFound)?;
    Ok(fit(size, archive_now().map_err(refused)?))
}

fn archive_now() -> Result<Room, String> {
    let rec = pool::record().ok_or("no archive")?;
    let lost = replaced(&rec, &pool::missing_members(&rec));
    let good = by_member(&rec, lost.map_or(0, |l| 1 - l));
    let good = good.ok_or("the archive's disk was not found")?;
    let used = grow::kept(TOP_MNT, &mut System).map_err(|e| e.to_string())?;
    let list = grow::usage(TOP_MNT, &mut System).map_err(|e| e.to_string())?;
    let first = grow::at(&list, &good)
        .ok_or("the archive's disk was not found")?
        .size;
    // Of a disk that is gone btrfs still knows the size. The one that broke
    // first, not a new one that failed in its place.
    let other = grow::strays(&list, &[good])
        .iter()
        .min_by_key(|d| d.id)
        .map_or(first, |d| d.size);
    Ok(Room {
        first,
        now: first.min(other),
        used: used.all(),
    })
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

/// The words' key slot on the disk `good` (its place in the record); an error
/// when they are needed and missing or wrong. Asked before the new disk is
/// erased. New words that were begun and not confirmed need both disks: with
/// one broken they can never be, so only the words that count are asked for
/// (`replaces`). The others go when the archive is open with both again.
fn words_slot(
    rec: &Record,
    good: usize,
    replaces: bool,
    words: Option<&str>,
) -> Result<Option<u8>, String> {
    if !rec.encrypted {
        return Ok(None);
    }
    if pool::recovery_pending() && !replaces {
        return Err("new recovery words are being made; finish that first".into());
    }
    let dev = by_partuuid(&rec.members[good]).ok_or("the archive's disk was not found")?;
    // Not [`pool::recovery_has`], which counts slots it cannot read as none:
    // the new disk would then silently lack the words.
    if pool::committed_slots(&dev)?.is_empty() {
        return Ok(None);
    }
    let words = words.ok_or(WORDS_WRONG)?;
    match pool::recovery_slot_of(&dev, words)? {
        Some(slot) => Ok(Some(slot)),
        None => Err(WORDS_WRONG.into()),
    }
}

/// The new disk was made ready and is in the record, but the archive could not
/// be opened with it yet.
pub const JOINS_LATER: &str = "the archive did not open with the new disk yet";

/// Erase the disk `disk_id` and make it the archive's second one, or the one
/// that replaces a broken one. Copying begins right after. `check` and
/// `format::check` ran for the request; both run again here.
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
    let lost = replaced(&rec, &pool::missing_members(&rec));
    // The broken disk may still be open as number 1. Its place is taken only
    // when the archive is opened again.
    let at = if lost.is_some() { 2 } else { 1 };
    // A mapping left from before would be taken for the new disk's.
    close_mapping(at);
    if Path::new(&mapping(at)).exists() {
        return Err(checking(
            "restart ALP-OS once, then add the disk; nothing was changed".into(),
        ));
    }
    let good = lost.map_or(0, |l| 1 - l);
    let slot = words_slot(&rec, good, lost.is_some(), with.words).map_err(checking)?;
    let key = rec
        .encrypted
        .then(|| pool::pool_key(false))
        .transpose()
        .map_err(checking)?;
    // The damage check and this would only slow each other down.
    crate::poolcheck::give_way();
    // A mirror with a disk missing is open only to look: room is made, or
    // files are deleted, once it is writable again.
    if lost.is_none() {
        make_room(say).map_err(checking)?;
    }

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
            let m = grow::lock_member(&dev, at, key, r).map_err(|e| locking(e.to_string()))?;
            lock_like_first(&dev, key, with, slot, r).map_err(|e| {
                close_mapping(at);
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
    if let Some(lost) = lost {
        close_mapping(at);
        let new = replacing(&rec, lost, &part, disk_name_of(&part));
        // Held until it is open again: [`tick`] would take the new disk for
        // one that is away.
        let mut watch = lock(&WATCH);
        pool::save_record(&new).map_err(|e| stop("joining", e))?;
        // It joins where the archive is opened: before anything can be
        // written, and at every start from here on if this one is cut off.
        write_opened_with("");
        reopen();
        let joined = grow::devices(TOP_MNT, &mut System)
            .ok()
            .zip(by_member(&new, 1))
            .is_some_and(|(l, dev)| grow::at(&l, &dev).is_some());
        // It may still be open as before, when it could not be closed.
        if !archive::is_open() || !joined || !as_opened(&new) {
            return Err(stop("joining", JOINS_LATER.into()));
        }
        // What the good disk counted before says nothing about the copy,
        // which reads every file again. Not cleared: read twice at the end.
        // What it missed since it was opened does.
        if !repair::look() {
            eprintln!("ALP-OS: disk.add: {NOT_KNOWN}");
        } else if let Err(e) = grow::clear_errors(TOP_MNT, &mut System) {
            eprintln!("ALP-OS: disk.add: {e}");
        }
        // [`tick`] starts the copying.
        forget(&mut watch, Work::stopped);
        drop(watch);
        joined_too(&rec, with, say);
        return Ok(());
    }
    let mut watch = lock(&WATCH);
    // What this disk counted in the years before says nothing about the copy,
    // which reads every file again. Before the record: from then on a write it
    // missed counts ([`repair`]). Not cleared: read twice at the end.
    if let Err(e) = grow::clear_errors(TOP_MNT, &mut System) {
        eprintln!("ALP-OS: disk.add: {e}");
    }
    repair::forget().map_err(|e| {
        close_mapping(at);
        stop("joining", format!("{e}; your archive is as it was"))
    })?;
    // From here on every start knows about the new disk, whether btrfs
    // counts it yet or not.
    let new = joining(&rec, &part, disk_name_of(&part));
    pool::save_record(&new).map_err(|e| {
        close_mapping(at);
        stop("joining", e)
    })?;
    // An unclean stop counts from here on.
    crate::poolcheck::in_use();
    write_opened_with(&part.partuuid);
    if let Err(e) = grow::add(TOP_MNT, &member, &mut System) {
        let one = grow::devices(TOP_MNT, &mut System).is_ok_and(|d| d.len() == 1);
        if one && pool::save_record(&rec).is_ok() {
            close_mapping(at);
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
    joined_too(&rec, with, say);
    Ok(())
}

/// The end of [`add`].
fn joined_too(rec: &Record, with: &Secrets, say: Progress) {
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
}

/// The record while the disk `part` takes the place of member `lost` (pure).
fn replacing(rec: &Record, lost: usize, part: &Part, name: String) -> Record {
    let id = part.partuuid.to_ascii_lowercase();
    let good = 1 - lost;
    // Of a new disk that failed too: the first one that broke.
    let old = rec.adding.as_ref().and_then(|a| a.replaces.clone());
    Record {
        members: vec![rec.members[good].clone(), id.clone()],
        names: vec![rec.name(good), name.clone()],
        adding: Some(Adding {
            part: id,
            name,
            step: AddStep::Replace,
            missed: false,
            replaces: Some(old.unwrap_or_else(|| rec.name(lost))),
            out: false,
        }),
        ..rec.clone()
    }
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
        replaces: None,
        out: false,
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
pub(crate) fn by_member(rec: &Record, i: usize) -> Option<String> {
    if rec.encrypted {
        Some(mapping(i))
    } else {
        by_partuuid(rec.members.get(i)?)
    }
}

/// The new disk of an encrypted pool, opened as number `i`.
fn mapping(i: usize) -> String {
    format!("/dev/mapper/{}{i}", store::MAPPER_PREFIX)
}

/// The new disk did not become a member: its mapping goes.
fn close_mapping(i: usize) {
    let name = format!("{}{i}", store::MAPPER_PREFIX);
    if Path::new(&mapping(i)).exists() {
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

/// Is the new disk plugged in as it was when the pool was opened with it?
/// Another plug-in than that is not in use any more.
pub(crate) fn as_opened(rec: &Record) -> bool {
    let with = fs::read_to_string(OPENED_WITH).unwrap_or_default();
    let now = rec.adding.as_ref().and_then(|a| key_now(&a.part));
    same_plug(now.as_deref(), &with)
}

/// `with` is empty when it was not opened with the new disk.
fn same_plug(now: Option<&str>, with: &str) -> bool {
    let with = with.trim();
    !with.is_empty() && now == Some(with)
}

/// The pool was opened while a disk joins or leaves (`pool::open`, another
/// process than alpd). `whole`: with the new disk.
pub(crate) fn opened(a: &Adding, whole: bool) {
    let _ = fs::remove_file(SAID);
    write_opened_with(if whole { &a.part } else { "" });
}

/// Where [`copy_cli`] failed, for [`tick`].
fn said(why: &str) -> String {
    let said = crate::fail::display_safe(why.trim(), 400);
    let _ = fs::write(SAID, &said);
    said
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
/// `both`, `one`, `replace`, or `resume`. Works until the end or until it is
/// paused.
pub fn copy_cli(how: &str) -> Result<(), String> {
    if how == "replace" {
        return copy_replace().map_err(|e| said(&e));
    }
    if how == "one" {
        return copy_one().map_err(|e| said(&e));
    }
    let args: Vec<String> = match how {
        "both" => grow::start_args(false, TOP_MNT),
        "resume" => ["balance", "resume", TOP_MNT].map(String::from).to_vec(),
        _ => return Err("pool-copy both | one | replace | resume".into()),
    };
    let out = store::Run::run(&mut System, "btrfs", &args, None);
    if out.ok || grow::by_user(&out) {
        return Ok(());
    }
    Err(said(&out.stderr))
}

/// One copy of everything on the disk that stays ([`grow::to_one`]).
fn copy_one() -> Result<(), String> {
    let first = pool::record().and_then(|r| by_member(&r, 0));
    let first = first.ok_or("the archive's disk was not found")?;
    grow::to_one(TOP_MNT, &first, &mut System)
        .map(drop)
        .map_err(|e| e.to_string())
}

/// What was on the broken disk goes to the new one ([`grow::move_off`]).
fn copy_replace() -> Result<(), String> {
    let rec = pool::record().filter(Record::replacing);
    let ours = rec.as_ref().map(members).unwrap_or_default();
    let [first, _] = ours.as_slice() else {
        return Err("no disk is being replaced".into());
    };
    let r = &mut System;
    // Before every start: files are saved between two of them. Too full, a
    // move would take the last piece, and btrfs then stops all writing.
    if !grow::make_room(TOP_MNT, first, r).map_err(|e| e.to_string())? {
        return Err("No space left to work on the first disk".into());
    }
    let list = grow::usage(TOP_MNT, r).map_err(|e| e.to_string())?;
    let ids: Vec<u64> = grow::strays(&list, &ours).iter().map(|d| d.id).collect();
    grow::move_off(TOP_MNT, &ids, r)
        .map(drop)
        .map_err(|e| e.to_string())
}

/// Where btrfs has the record's members, those that are connected.
fn members(rec: &Record) -> Vec<String> {
    (0..rec.members.len())
        .filter_map(|i| by_member(rec, i))
        .collect()
}

/// The first disk missed something that only the new one has ([`behind`]).
pub const FIRST_BEHIND: &str = "the newest files are only on the new disk yet";

/// The counters could not be read, or what they say not be written down.
pub const NOT_KNOWN: &str = "it is not known whether the first hard disk has everything";

/// May the archive do without the new disk, or be called whole? Not when the
/// first one missed something. Asked of btrfs, not of the last look.
pub fn may_leave() -> Result<(), &'static str> {
    let known = repair::look();
    allowed(known, repair::noted())
}

fn allowed(known: bool, behind: bool) -> Result<(), &'static str> {
    match (behind, known) {
        (true, _) => Err(FIRST_BEHIND),
        (false, false) => Err(NOT_KNOWN),
        (false, true) => Ok(()),
    }
}

/// The record of an archive that goes back to one disk, once `ask`
/// ([`may_leave`]) allows it.
fn leaving(
    mut rec: Record,
    ask: impl FnOnce() -> Result<(), &'static str>,
) -> Result<Record, String> {
    ask()?;
    let Some(a) = rec.adding.as_mut().filter(|a| a.step == AddStep::Copy) else {
        return Err("no disk is being added".into());
    };
    a.step = AddStep::Leave;
    let part = a.part.clone();
    let keep = rec.members.iter().position(|m| *m != part);
    let keep = keep.ok_or("the archive's first disk was not found")?;
    rec.names = vec![rec.name(keep)];
    rec.members = vec![rec.members[keep].clone()];
    Ok(rec)
}

/// Nothing is finished while only the new disk has the newest files, or that
/// is not known. The copying itself goes on when it is not known.
fn sure(step: Step, there: bool, ask: impl FnOnce() -> Result<(), &'static str>) -> Step {
    if step == Step::Finish && there && ask().is_err() {
        return Step::Wait;
    }
    step
}

fn stands_still(there: bool, ask: impl FnOnce() -> Result<(), &'static str>) -> bool {
    there && ask() == Err(FIRST_BEHIND)
}

/// Go back to one disk: the first one has everything. Takes effect when the
/// archive is opened again ([`reopen`]); the caller does that next, and
/// [`tick`] if it did not come to it. That opening takes it back when the
/// first disk missed something until then ([`left`]).
pub fn leave() -> Result<(), String> {
    let mut watch = lock(&WATCH);
    let rec = leaving(pool::record().ok_or("no archive")?, may_leave)?;
    pool::save_record(&rec)?;
    forget(&mut watch, Work::stopped);
    event(&rec, "stopped");
    Ok(())
}

/// The record of an archive that goes on without its member `lost` (pure).
fn going_alone(rec: &Record, lost: usize) -> Record {
    let good = 1 - lost;
    // The new disk of a replacement may still have the newest files
    // ([`Record::still_two`]).
    let replaces = rec.adding.as_ref().filter(|_| rec.replacing());
    Record {
        members: vec![rec.members[good].clone()],
        names: vec![rec.name(good)],
        data_profile: "single".into(),
        adding: Some(Adding {
            part: rec.members[lost].clone(),
            name: rec.name(lost),
            step: AddStep::Alone,
            missed: false,
            replaces: replaces.map(|a| a.replaces.clone().unwrap_or_default()),
            out: false,
        }),
        ..rec.clone()
    }
}

/// Go on with one disk for now: the broken or missing disk `part` is out of
/// the archive for good, before anything is written without it. Takes effect
/// when the archive is opened again ([`reopen`]), as with [`leave`]; after a
/// replacement that opening may take it back, too ([`left`]).
pub fn alone(part: &str) -> Result<(), String> {
    let mut watch = lock(&WATCH);
    let rec = pool::record().ok_or("no archive")?;
    // Writable while one is replaced: the good one may have missed something.
    if !repair::look() && rec.replacing() {
        return Err(NOT_KNOWN.into());
    }
    if replaces_part_now().as_deref() != Some(part) {
        return Err("the hard disks changed; nothing was changed".into());
    }
    let lost = rec.members.iter().position(|m| m == part);
    let new = going_alone(&rec, lost.ok_or("the hard disk was not found")?);
    pool::save_record(&new)?;
    forget(&mut watch, Work::stopped);
    event(&new, "alone");
    Ok(())
}

/// The new disk, when it is gone and the newest files are, or may be, only on
/// it: the person may give those up and go on with the first one ([`lose`]).
pub fn lose_part_now() -> Option<String> {
    let rec = pool::record().filter(|_| archive::is_open())?;
    let first = repair::holds(&rec, rec.members.first()?);
    losing(&rec, &pool::missing_members(&rec), first)
}

/// `first`: what the first disk has; with everything on it, [`leave`] and
/// [`alone`] do it. Not while the new disk works: its files are copied to the
/// first one then.
fn losing(rec: &Record, missing: &[String], first: Holds) -> Option<String> {
    let new = rec.members.get(1).filter(|_| rec.only_first())?;
    (rec.lost == 0 && missing == [new.clone()] && first != Holds::Newest).then(|| new.clone())
}

/// The record without the new disk, which is never asked again: the person
/// gave up what only that one has (pure).
fn given_up(rec: &Record) -> Record {
    let mut one = going_alone(rec, 1);
    if let Some(a) = one.adding.as_mut() {
        a.out = true;
    }
    one
}

/// [`alone`] without the new disk `part`, though the first one may miss the
/// newest files. Those are lost, also when the new disk comes back. Returns
/// the record from before, for [`lost`].
pub fn lose(part: &str) -> Result<Record, String> {
    let mut watch = lock(&WATCH);
    let rec = pool::record().ok_or("no archive")?;
    if lose_part_now().as_deref() != Some(part) {
        return Err("the hard disks changed; nothing was changed".into());
    }
    pool::save_record(&given_up(&rec))?;
    forget(&mut watch, Work::stopped);
    Ok(rec)
}

/// After the opening that follows [`lose`] (`reopened`: there was one): did
/// the first disk open writable? What was mounted before says nothing.
/// A disk that missed writes may open only to look. Then the new one is still
/// needed, and `before` says so again: it is asked when it comes back.
pub fn lost(before: &Record, reopened: bool) -> Result<(), String> {
    if !reopened {
        pool::save_record(before)?;
        return Err("the archive is in use; nothing was changed".into());
    }
    // Its folders may be missing still: it was written to alone all the same.
    if pool::top_is_there() && !pool::is_degraded() {
        // Nothing to repair from any more. [`finish`] does it again.
        if let Err(e) = repair::forget() {
            eprintln!("alpd: second disk: {e}");
        }
        event(&given_up(before), "alone");
        return Ok(());
    }
    pool::save_record(before)?;
    reopen();
    Err(
        "the first hard disk cannot be written to without the new one. It is as it was before"
            .into(),
    )
}

/// Did the opening after [`leave`] or [`alone`] go on without the other disk?
pub fn left() -> Result<(), String> {
    match pool::record() {
        Some(r) if r.only_first() => Err(FIRST_BEHIND.into()),
        _ => Ok(()),
    }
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

/// Openings asked for while no disk joins or leaves.
#[derive(Default)]
struct Once {
    plug: Option<String>,
    owed: Option<Instant>,
}

static ONCE: Mutex<Once> = Mutex::new(Once {
    plug: None,
    owed: None,
});

impl Once {
    /// Once for each time the disk is plugged in.
    fn plug(&mut self, key: String) -> bool {
        if self.plug.as_ref() == Some(&key) {
            return false;
        }
        eprintln!("alpd: the archive's disk was away and is back ({key})");
        self.plug = Some(key);
        true
    }

    /// Once an hour.
    fn owed(&mut self, now: Instant) -> bool {
        if self.owed.is_some_and(|t| now.duration_since(t) < AGAIN) {
            return false;
        }
        self.owed = Some(now);
        true
    }
}

/// Called by alpd every [`EVERY`]. `working`: something of ours uses the
/// disks (a job, an import, switching off). Returns true when the archive
/// has to be opened again ([`reopen`]).
pub fn tick(working: bool) -> bool {
    let mut guard = lock(&WATCH);
    let Some(rec) = pool::record() else {
        forget(&mut guard, Work::done);
        return false;
    };
    let Some(a) = rec.adding.clone() else {
        forget(&mut guard, Work::done);
        let degraded = pool::top_is_there() && !pool::opened_full();
        if working {
            return false;
        }
        // Each at most once: what did not help then does not help 20 seconds
        // later, and every try stops the photo service.
        if let Some(key) = pool::plugged_anew() {
            return ONCE.lock().is_ok_and(|mut o| o.plug(key));
        }
        return owes_opening(&rec, degraded)
            && ONCE.lock().is_ok_and(|mut o| o.owed(Instant::now()));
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
        (w.trouble, w.reopened, w.held, w.mended) = (None, None, None, None);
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
    let way = match a.step {
        AddStep::Leave | AddStep::Alone => Way::One,
        AddStep::Replace => Way::Replace,
        _ => Way::Both,
    };
    let there = way != Way::One;
    if stands_still(there, may_leave) {
        return behind(w, &rec, &a, working);
    }
    let list = if way == Way::Replace {
        grow::usage(TOP_MNT, r)
    } else {
        grow::devices(TOP_MNT, r)
    };
    let (Ok(list), Ok(mut kept), Some(balance)) =
        (list, grow::kept(TOP_MNT, r), grow::balance(TOP_MNT, r))
    else {
        return false;
    };
    let ours = members(&rec);
    let mut disks = list.len();
    let (mut leaving, mut gone) = (None, Vec::new());
    if way == Way::Replace {
        let strays = grow::strays(&list, &ours);
        disks -= strays.len();
        gone = strays.iter().map(|d| d.id).collect();
        let left = strays.iter().map(|d| d.taken).sum();
        leaving = (!strays.is_empty()).then_some(left);
        if let Some(first) = ours.first().and_then(|p| grow::at(&list, p)) {
            kept = kept.without(left, first.taken);
        }
    }
    let key = key_now(&a.part);
    let opened_with = fs::read_to_string(OPENED_WITH).unwrap_or_default();
    // Opened with the disk that is to leave, or only to look: it has to be
    // opened again first. A disk that does not stay writable is not opened
    // again and again.
    let not_yet = way == Way::One
        && (rec.still_two().is_some() || pool::opened_full() || pool::is_degraded());
    let to_reopen = not_yet && !working && w.held.is_none_or(|t| t.elapsed() >= AGAIN);
    let lost = there && key.as_deref() != Some(opened_with.trim());

    // Anything counted since the copy began, reading errors and the first
    // disk's too: both disks are read again at the end. After it a counter
    // that is not zero means that a mirror's disk dropped out.
    let counted = there && grow::any_error(TOP_MNT, &ours, r).unwrap_or(false);
    // Did the new disk take everything?
    let errors = by_member(&rec, 1)
        .filter(|p| there && grow::at(&list, p).is_some())
        .and_then(|p| grow::errors(TOP_MNT, &p, r));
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
        Way::Replace => leaving.unwrap_or(0) == 0 && kept.mirrored(),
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
    } else if not_yet {
        Step::Wait
    } else {
        grow::next(Facts {
            way,
            disks,
            leaving,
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
    let mut words = say(
        &a,
        way,
        &kept,
        balance,
        step,
        key.is_some() && !lost,
        w,
        working,
    );
    if not_yet && !working && !to_reopen {
        words.why = Some(Trouble::Other.key());
    }
    if let Some(l) = &w.line {
        report(l, &words);
    }
    set_say(Some(words));

    // It may have dropped out since this look began.
    match sure(step, there, may_leave) {
        Step::Wait => {}
        Step::Join if w.trouble.is_some() => {}
        Step::Join => {
            if let Err(e) = join(&rec, &a) {
                eprintln!("alpd: second disk: {e}");
                w.trouble = Some((Trouble::NewDisk, Instant::now()));
            }
        }
        Step::Start => {
            // The way back begins only once the way there is forgotten; a move
            // that was paused begins anew.
            if way != Way::Both && grow::forget_balance(TOP_MNT, r).is_err() {
                return false;
            }
            w.started = true;
            begin(match way {
                Way::One => "one",
                Way::Replace if leaving.is_some() => "replace",
                // Then what was written before the new disk joined.
                Way::Both | Way::Replace => "both",
            });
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
        Step::Drop => {
            let dropped = grow::forget_balance(TOP_MNT, r)
                .and_then(|()| gone.iter().try_for_each(|id| grow::remove(TOP_MNT, *id, r)));
            if let Err(e) = dropped {
                eprintln!("alpd: second disk: {e}");
                w.trouble = Some((Trouble::Other, Instant::now()));
            }
        }
        Step::Reopen => {
            w.reopened = key;
            if way == Way::One {
                w.held = Some(Instant::now());
            }
            return true;
        }
        // Opened as an archive with a disk missing. Before the record says
        // that it has two whole ones, it is opened as that.
        Step::Finish if way == Way::Replace && !pool::opened_full() => {
            if !working && w.trouble.is_none() {
                w.trouble = Some((Trouble::Other, Instant::now()));
                return true;
            }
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

/// Everything is on one disk and the record says so, but the archive is still
/// open as one with a disk missing (`degraded`), which phones do not back up to:
/// the last opening did not come (pure). One that fails leaves nothing open.
fn owes_opening(rec: &Record, degraded: bool) -> bool {
    degraded && rec.adding.is_none() && rec.members.len() == 1 && rec.lost == 0
}

/// The first disk missed something, and only the new one has it (ADR 0058,
/// 0068). Copying stands still until the first one has everything again:
/// btrfs takes it back only when the archive is opened anew, and then the
/// damage check copies to it what it missed ([`crate::repair`]). True: open
/// the archive again now. Once for each time a disk is plugged in, then every
/// hour ([`AGAIN`]) or when the person asks.
fn behind(w: &mut Watch, rec: &Record, a: &Adding, working: bool) -> bool {
    // Everything is read once more at the end.
    if !a.missed && !note_missed(rec) {
        return false;
    }
    if grow::balance(TOP_MNT, &mut System) == Some(Balance::Running) {
        systemctl(&["stop", "--no-block", UNITS]);
    }
    // Counted anew afterwards.
    (w.started, w.errors) = (false, None);
    let keys: Option<Vec<String>> = rec.members.iter().map(|m| key_now(m)).collect();
    let keys = keys.map(|k| k.join(" "));
    let (reopen, why) = mend(
        keys.as_deref(),
        w.mended.as_ref().map(|(k, t)| (k.as_str(), t.elapsed())),
        repair::turn() && as_opened(rec),
        repair::state() == Some(repair::Repair::Failed),
        working,
    );
    if let Some(l) = &w.line {
        match why {
            Some("away") => l.waits(Wait::Disk),
            _ => l.waits(Wait::OtherWork),
        }
    }
    set_say(Some(Say {
        part: a.part.clone(),
        state: "repairing",
        why,
        ..Say::default()
    }));
    if let Some(k) = keys.filter(|_| reopen) {
        eprintln!("alpd: second disk: the first disk missed something; it is repaired first");
        w.mended = Some((k, Instant::now()));
    }
    reopen
}

/// Open the archive again to repair the first disk, and what stands in the
/// way (pure). `keys`: both disks as plugged in; `None`: one is away. `last`:
/// the same when it was opened again for this, and how long ago. `works`: the
/// repair can work as things are.
fn mend(
    keys: Option<&str>,
    last: Option<(&str, Duration)>,
    works: bool,
    failed: bool,
    working: bool,
) -> (bool, Option<&'static str>) {
    let Some(keys) = keys else {
        return (false, Some("away"));
    };
    if works {
        return (false, None);
    }
    let due = last.is_none_or(|(k, ago)| k != keys || ago >= AGAIN);
    if due && !working {
        return (true, None);
    }
    (false, (failed && !due).then_some("failed"))
}

/// Bytes already where they belong.
fn moved(way: Way, k: &grow::Kept) -> u64 {
    match way {
        Way::Both | Way::Replace => k.both,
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
        Way::Both | Way::Replace => kept.percent(),
        Way::One => 100 - kept.percent().min(100),
    };
    let moves = balance == Balance::Running
        || matches!(step, Step::Start | Step::Resume | Step::Drop | Step::Finish);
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
        let dev = mapping(1);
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

/// The members that go when the archive is on `ours` alone (pure). Never one
/// that is `in_use`, and none when the disk that stays is not found. Listed is
/// not used: btrfs names an old disk as soon as it is plugged in again.
fn to_drop(
    list: &[grow::Device],
    ours: &[String],
    in_use: &dyn Fn(&str) -> bool,
) -> Result<Vec<u64>, String> {
    if !ours.first().is_some_and(|p| grow::at(list, p).is_some()) {
        return Err("the archive's disk was not found".into());
    }
    let gone = grow::strays(list, ours);
    if gone.iter().any(|d| d.path.as_deref().is_some_and(in_use)) {
        return Err("the disk that leaves is still in use".into());
    }
    Ok(gone.iter().map(|d| d.id).collect())
}

/// Everything is where it belongs: say so in the record.
fn finish(rec: &Record, way: Way, list: &[grow::Device], missed: bool) -> Result<(), String> {
    let mut new = rec.clone();
    match way {
        Way::Both | Way::Replace => {
            // A mirror from here on, and open: an unclean stop counts.
            crate::poolcheck::in_use();
            // It was about the disk that is gone: one about the first disk
            // is repaired before it comes to this ([`behind`]).
            repair::forget()?;
            new.data_profile = "raid1".into();
            if let Some(a) = new.adding.as_mut().filter(|_| missed) {
                a.step = AddStep::Check;
                a.replaces = None;
                crate::poolcheck::start_over(&new.fs_uuid)?;
                // Counted while it was no second copy yet; the check that
                // follows reads everything. From here on an error means that
                // a mirror's disk dropped out (`repair`, ADR 0067). Without
                // one that is counted, nothing is cleared.
                if let Err(e) = grow::clear_errors(TOP_MNT, &mut System) {
                    eprintln!("alpd: second disk: {e}");
                }
            } else {
                new.adding = None;
            }
        }
        Way::One => {
            let ours = members(rec);
            for id in to_drop(list, &ours, &store::in_use)? {
                grow::remove(TOP_MNT, id, &mut System).map_err(|e| e.to_string())?;
            }
            new.data_profile = "single".into();
            new.adding = None;
            // Nothing is left to compare or to repair from.
            repair::forget()?;
            crate::poolcheck::forget_marks();
        }
    }
    pool::save_record(&new)?;
    eprintln!("alpd: second disk: finished ({way:?}, read again: {missed})");
    if way != Way::One && new.adding.is_none() {
        event(&new, "done");
    }
    Ok(())
}

/// Close the archive and open it again: btrfs takes a disk back only then.
/// The gallery is away for a minute. `false`: it was in use and is as it was.
pub fn reopen() -> bool {
    // The Secret folder keeps the archive open, and alpd is the one that is
    // in it: it closes here, and stays closed until the archive is back.
    // Whoever is still in there gets a minute.
    let _shut = secret::keep_shut();
    if !(0..3).any(|_| secret::shut().is_ok()) {
        eprintln!("alpd: second disk: the archive is in use; it opens again later");
        retry();
        return false;
    }
    eprintln!("alpd: second disk: opening the archive again");
    systemctl(&["stop", crate::immich::UNIT]);
    // Its start brings the photo service back (Wants=).
    if !systemctl(&["restart", "alp-live-archive.service"]) {
        eprintln!("alpd: second disk: the archive did not open again");
    }
    systemctl(&["start", "--no-block", crate::immich::UNIT]);
    true
}

/// For the state: `null` when no disk is being added or leaves.
pub fn json(rec: Option<&Record>) -> Value {
    let Some((rec, a)) = rec.and_then(|r| Some((r, r.adding.as_ref()?))) else {
        return Value::Null;
    };
    // Only the new disk has the newest files. The last look may not know yet.
    let behind = repair::noted();
    let s = lock(&SAY)
        .clone()
        .filter(|s| s.part == a.part && (!behind || s.state == "repairing"))
        .unwrap_or(Say {
            state: if behind { "repairing" } else { "starting" },
            ..Say::default()
        });
    // Nothing is copied to another disk then: words of its own.
    let (state, why) = match (a.step, s.state) {
        (AddStep::Alone, "closed") => ("alone", Some("closed")),
        (AddStep::Alone, _) => ("alone", s.why),
        (_, state) => (state, s.why),
    };
    let lose = lose_part_now();
    json!({
        "state": state,
        "why": why,
        "percent": s.percent,
        "bytes_done": s.done,
        "bytes_total": s.total,
        "seconds_left": s.left,
        "disk": a.name,
        "first": rec.name(0),
        "can_leave": a.step == AddStep::Copy && !behind && lose.is_none(),
        // The new disk's partition, when the person may go on without it and
        // lose what only it has.
        "lose": lose,
        // The broken disk this one takes the place of, and whether another
        // one can be chosen instead of it.
        "replaces": a.replaces.as_ref().filter(|_| a.step == AddStep::Replace),
        "can_choose": can_choose(a) && !behind,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1 << 30;

    /// The first disk missed something, or nobody knows: the new one stays,
    /// and the copy is not called whole.
    #[test]
    fn an_archive_is_opened_again_once_for_each_reason() {
        let mut o = Once::default();
        assert!(o.plug("sdc-9".into()));
        assert!(!o.plug("sdc-9".into()));
        assert!(o.plug("sdc-11".into()));
        let t = Instant::now();
        assert!(o.owed(t));
        assert!(!o.owed(t + Duration::from_secs(20)));
        assert!(o.owed(t + AGAIN));
    }

    #[test]
    fn nothing_ends_before_the_first_disk_has_everything() {
        assert_eq!(allowed(true, false), Ok(()));
        assert_eq!(allowed(true, true), Err(FIRST_BEHIND));
        assert_eq!(allowed(false, true), Err(FIRST_BEHIND));
        assert_eq!(allowed(false, false), Err(NOT_KNOWN));

        let mut rec = one_disk();
        rec.members.push("new".into());
        rec.names = vec!["Old".into(), "New".into()];
        rec.adding = Some(Adding {
            part: "new".into(),
            name: "New".into(),
            step: AddStep::Copy,
            missed: false,
            replaces: None,
            out: false,
        });
        let one = leaving(rec.clone(), || Ok(())).unwrap();
        assert_eq!((one.members.len(), at(&one, AddStep::Leave)), (1, true));
        assert_eq!(one.names, ["Old"]);
        for why in [FIRST_BEHIND, NOT_KNOWN] {
            assert_eq!(leaving(rec.clone(), || Err(why)), Err(why.to_string()));
            assert_eq!(sure(Step::Finish, true, || Err(why)), Step::Wait);
            // Back to one disk: asked before that began.
            assert_eq!(sure(Step::Finish, false, || Err(why)), Step::Finish);
            assert_eq!(sure(Step::Start, true, || Err(why)), Step::Start);
        }
        assert_eq!(sure(Step::Finish, true, || Ok(())), Step::Finish);
        assert!(stands_still(true, || Err(FIRST_BEHIND)));
        assert!(!stands_still(true, || Err(NOT_KNOWN)));
        assert!(!stands_still(false, || Err(FIRST_BEHIND)));
    }

    /// Going on without the newest files: only when the disk that has them is
    /// gone, and then that disk is never asked again.
    #[test]
    fn the_newest_files_are_given_up_only_with_the_disk_that_is_gone() {
        for (step, replaces) in [
            (AddStep::Copy, None),
            (AddStep::Replace, Some("Broken".to_string())),
        ] {
            let mut rec = one_disk();
            let first = rec.members[0].clone();
            rec.members.push("new".into());
            rec.names = vec!["Old".into(), "New".into()];
            rec.adding = Some(Adding {
                part: "new".into(),
                name: "New".into(),
                step,
                missed: false,
                replaces,
                out: false,
            });
            let new = ["new".to_string()];
            for lacks in [Holds::Older, Holds::Unknown] {
                assert_eq!(losing(&rec, &new, lacks).as_deref(), Some("new"));
                // Connected, or it is the first one that is gone.
                assert_eq!(losing(&rec, &[], lacks), None);
                assert_eq!(losing(&rec, std::slice::from_ref(&first), lacks), None);
                let both = [first.clone(), "new".into()];
                assert_eq!(losing(&rec, &both, lacks), None);
            }
            assert_eq!(losing(&rec, &new, Holds::Newest), None);
            let mut look_only = rec.clone();
            look_only.lost = 1;
            assert_eq!(losing(&look_only, &new, Holds::Older), None);
            let mut checking = rec.clone();
            checking.adding.as_mut().unwrap().step = AddStep::Check;
            assert_eq!(losing(&checking, &new, Holds::Older), None);

            let one = given_up(&rec);
            assert_eq!(one.members, [first]);
            assert!(at(&one, AddStep::Alone) && one.still_two().is_none());
            let read = Record::from_toml(&one.to_toml()).unwrap();
            assert_eq!(read, one);
            assert!(read.still_two().is_none());
        }
    }

    /// Either disk of a mirror can be the lost one, or the new disk of a
    /// replacement: only the good one stays, and it is never removed.
    #[test]
    fn going_on_alone_keeps_the_good_disk() {
        for lost in [0, 1] {
            let rec = mirror();
            let new = going_alone(&rec, lost);
            assert_eq!(new.members, [rec.members[1 - lost].clone()]);
            assert_eq!(new.names, [rec.name(1 - lost)]);
            let a = new.adding.as_ref().unwrap();
            assert_eq!((&a.part, &a.name), (&rec.members[lost], &rec.name(lost)));
            assert_eq!((new.can_lose(), new.data_profile.as_str()), (0, "single"));
            // A mirror's lost disk is not asked for anything.
            assert_eq!((a.replaces.as_ref(), new.still_two()), (None, None));
            // No other disk can be added until it is a normal archive again.
            let seen = Seen {
                open: true,
                degraded: false,
                missing: &[],
                holds: &|_| Holds::Newest,
                again: false,
            };
            assert_eq!(refusal(Some(&new), &seen), Some("alone"));
            let v = json(Some(&new));
            assert_eq!(
                (&v["state"], &v["can_leave"]),
                (&json!("alone"), &json!(false))
            );
        }

        let d = |id: u64, path: Option<&str>| grow::Device {
            id,
            size: 1,
            taken: 1,
            path: path.map(str::to_string),
        };
        let ours = ["/dev/good".to_string()];
        let list = [d(1, None), d(2, Some("/dev/good")), d(3, None)];
        let free = |_: &str| false;
        assert_eq!(to_drop(&list, &ours, &free), Ok(vec![1, 3]));
        assert_eq!(to_drop(&list[1..2], &ours, &free), Ok(vec![]));
        assert!(to_drop(&list, &[], &free).is_err());
        assert!(to_drop(&list, &["/dev/other".to_string()], &free).is_err());
        // The old disk is plugged in again: only listed, or really in use.
        let again = [d(1, Some("/dev/old")), d(2, Some("/dev/good"))];
        assert_eq!(to_drop(&again, &ours, &free), Ok(vec![1]));
        assert!(to_drop(&again, &ours, &|p| p == "/dev/old").is_err());
    }

    /// A job or an open file was in the way of the last opening: it is still
    /// asked for, and only then.
    #[test]
    fn the_last_opening_is_not_forgotten() {
        let one = Record {
            adding: None,
            ..one_disk()
        };
        assert!(owes_opening(&one, true));
        assert!(!owes_opening(&one, false));
        assert!(!owes_opening(&going_alone(&mirror(), 0), true));
        // A mirror with a disk missing, and an archive only to look at.
        assert!(!owes_opening(&mirror(), true));
        assert!(!owes_opening(&Record { lost: 1, ..one }, true));
    }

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
        let refusal = |rec, open, degraded| {
            let seen = Seen {
                open,
                degraded,
                missing: &[],
                holds: &|_| Holds::Newest,
                again: false,
            };
            super::refusal(rec, &seen)
        };
        assert_eq!(refusal(Some(&one), true, false), None);
        assert_eq!(refusal(None, true, false), Some("folder"));
        assert_eq!(refusal(Some(&one), false, false), Some("not_open"));
        assert_eq!(refusal(Some(&one), true, true), Some("not_open"));
        let adding = joining(&one, &part(), "New".into());
        assert_eq!(refusal(Some(&adding), true, false), Some("adding"));
        let two = Record {
            members: vec!["aaaa".into(), "bbbb".into()],
            ..one.clone()
        };
        assert_eq!(refusal(Some(&two), true, false), Some("two_disks"));
        // Of a pair whose other disk is lost, whatever the mount says.
        let mut left = one_disk();
        left.lost = 1;
        assert_eq!(refusal(Some(&left), true, false), Some("look_only"));
    }

    fn mirror() -> Record {
        Record {
            data_profile: "raid1".into(),
            members: vec!["aaaa".into(), "bbbb".into()],
            names: vec!["Disk A".into(), "Disk B".into()],
            ..one_disk()
        }
    }

    /// Only from a disk that surely has the newest photos.
    #[test]
    fn a_broken_disk_is_replaced_only_from_a_whole_copy() {
        let rec = mirror();
        let ask = |rec: &Record, missing: &[&str], degraded, holds: Holds, again| {
            let missing: Vec<String> = missing.iter().map(|m| m.to_string()).collect();
            let seen = Seen {
                open: true,
                degraded,
                missing: &missing,
                holds: &|_| holds,
                again,
            };
            refusal(Some(rec), &seen)
        };
        let new = Holds::Newest;
        // Missing at the start, or gone while it was open; either one.
        for (gone, lost) in [("aaaa", 0), ("bbbb", 1)] {
            for degraded in [true, false] {
                assert_eq!(ask(&rec, &[gone], degraded, new, false), None);
            }
            assert_eq!(replaced(&rec, &[gone.into()]), Some(lost));
        }
        assert_eq!(
            ask(&rec, &["aaaa"], true, Holds::Older, false),
            Some("older_copy")
        );
        assert_eq!(
            ask(&rec, &["aaaa"], true, Holds::Unknown, false),
            Some("copy_unknown")
        );
        assert_eq!(ask(&rec, &[], true, new, false), Some("connected_again"));
        assert_eq!(ask(&rec, &[], false, new, false), Some("two_disks"));
        assert_eq!(
            ask(&rec, &["aaaa", "bbbb"], true, new, false),
            Some("two_disks")
        );
        let mut lost = rec.clone();
        lost.lost = 1;
        assert_eq!(ask(&lost, &["aaaa"], true, new, false), Some("look_only"));
        // Two disks used as one large space have one copy.
        let mut space = rec.clone();
        space.data_profile = "single".into();
        assert_eq!(ask(&space, &["aaaa"], true, new, false), Some("two_disks"));
        // Joined, copied and not read again yet: only the first one is sure.
        let mut check = joining(&one_disk(), &part(), "New".into());
        check.data_profile = "raid1".into();
        check.adding.as_mut().unwrap().step = AddStep::Check;
        assert_eq!(ask(&check, &["bbbb"], true, new, false), None);
        assert_eq!(
            ask(&check, &["aaaa"], true, new, false),
            Some("copy_unknown")
        );
        // One is being replaced: another one only when that one fails.
        let on = replacing(&rec, 0, &part(), "New".into());
        assert_eq!(ask(&on, &[], false, new, false), Some("adding"));
        assert_eq!(ask(&on, &["cccc"], true, new, true), None);
        // The good one missed what the new one took: that is not let go.
        for (holds, why) in [
            (Holds::Older, "older_copy"),
            (Holds::Unknown, "copy_unknown"),
        ] {
            assert_eq!(ask(&on, &["cccc"], true, holds, true), Some(why));
        }
    }

    #[test]
    fn two_disks_with_one_name_are_told_apart() {
        let mut rec = one_disk();
        rec.members = vec!["aaaa".into(), "bbbb".into()];
        rec.names = vec!["Twin 4 TB".into(), "Twin 4 TB".into()];
        rec.data_profile = "raid1".into();
        let a = lost_of(&rec, &["aaaa".into()]).unwrap();
        let b = lost_of(&rec, &["bbbb".into()]).unwrap();
        assert_eq!((a.0.as_str(), b.0.as_str()), ("aaaa", "bbbb"));
        assert_eq!(a.1, b.1);
    }

    #[test]
    fn a_new_disk_joined_only_when_the_archive_was_opened_with_it() {
        assert!(same_plug(Some("sdb 3"), "sdb 3\n"));
        // Not opened again at all, or plugged in anew since.
        for with in ["", "sdb 2"] {
            assert!(!same_plug(Some("sdb 3"), with));
            assert!(!same_plug(None, with));
        }
        assert!(!same_plug(Some(""), ""));
    }

    #[test]
    fn an_opening_put_off_is_asked_for_again() {
        let a = joining(&one_disk(), &part(), "New".into()).adding.unwrap();
        let mut w = Watch::new(&a);
        w.reopened = Some("a1".into());
        w.mended = Some(("a1 b1".into(), Instant::now()));
        w.put_off();
        assert!(w.reopened.is_none() && w.mended.is_none());
    }

    #[test]
    fn the_first_disk_is_repaired_before_copying_goes_on() {
        let min = |m: u64| Duration::from_secs(60 * m);
        // One is away: nothing can be done but connect it.
        assert_eq!(mend(None, None, false, false, false), (false, Some("away")));
        let k = Some("a1 b1");
        // Both here: opened again at once, but not under other work.
        assert_eq!(mend(k, None, false, false, false), (true, None));
        assert_eq!(mend(k, None, false, false, true), (false, None));
        // It is being repaired: left alone.
        assert_eq!(mend(k, None, true, false, false), (false, None));
        let last = |ago| Some(("a1 b1", min(ago)));
        assert_eq!(mend(k, last(300), true, false, false), (false, None));
        // It did not work: again in an hour, or once a disk was plugged in.
        assert_eq!(
            mend(k, last(5), false, true, false),
            (false, Some("failed"))
        );
        assert_eq!(mend(k, last(61), false, true, false), (true, None));
        assert_eq!(
            mend(Some("a2 b1"), last(5), false, true, false),
            (true, None)
        );
    }

    #[test]
    fn the_record_of_a_replacement_begins_with_the_whole_copy() {
        let new = Part {
            partuuid: "CCCC".into(),
            ..part()
        };
        let r = replacing(&mirror(), 0, &new, "New".into());
        assert_eq!(r.members, ["bbbb", "cccc"]);
        assert_eq!(r.names, ["Disk B", "New"]);
        assert_eq!(r.safety(), ("one_disk", false));
        let v = json(Some(&r));
        assert_eq!(
            (&v["replaces"], &v["can_leave"]),
            (&json!("Disk A"), &json!(false))
        );
        // Not connected here.
        assert_eq!(v["can_choose"], true);
        // On with one disk instead: the new one stays until it is known to
        // have nothing that the good one does not have.
        let one = going_alone(&r, 1);
        assert_eq!(one.members, ["bbbb"]);
        let two = one.still_two().unwrap();
        assert_eq!((&two.members, &two.names), (&r.members, &r.names));
        assert!(two.replacing());
        let v = json(Some(&one));
        assert_eq!(
            (&v["state"], &v["replaces"]),
            (&json!("alone"), &Value::Null)
        );
        // The new one fails too: the good one stays the first.
        let newer = Part {
            partuuid: "DDDD".into(),
            ..part()
        };
        let r = replacing(&r, 1, &newer, "Newer".into());
        assert_eq!(r.members, ["bbbb", "dddd"]);
        assert_eq!(r.adding.unwrap().replaces.as_deref(), Some("Disk A"));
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
        let room = |first: u64, now: u64, used: u64| Room {
            first: first * GIB,
            now: now * GIB,
            used: used * GIB,
        };
        let f = fit(500 * GIB, room(1000, 1000, 100));
        assert!(f.big_enough());
        assert_eq!((f.room_now, f.room_after), (1000 * GIB, 500 * GIB));
        assert_eq!(f.used_bytes, 100 * GIB);
        assert!(!fit(500 * GIB, room(1000, 1000, 490)).big_enough());
        // A bigger one gives no more room.
        assert_eq!(fit(4000 * GIB, room(1000, 1000, 0)).room_after, 1000 * GIB);
        // One that replaces the smaller of two can.
        let f = fit(4000 * GIB, room(1000, 500, 0));
        assert_eq!((f.room_now, f.room_after), (500 * GIB, 1000 * GIB));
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
