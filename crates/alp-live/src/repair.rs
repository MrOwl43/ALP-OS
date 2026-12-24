// SPDX-License-Identifier: AGPL-3.0-or-later
//! A mirror's disk that dropped out while the pool was written to (ADR
//! 0067). Btrfs goes on with the other disk and never copies by itself what
//! the first one missed, also not after it is back. So the drop is noted in
//! a file beside the pool record ([`look`], every few seconds and at each
//! open), and after the next start with every disk ([`turn`]) the damage
//! check ([`crate::poolcheck`]) reads the pool from the beginning, at once
//! and before anything else it has to do. It goes on after a restart where it
//! stood. The note goes only when both copies are whole ([`finish`]).
//! Checked on kernel 7.0 with btrfs-progs 6.17.1.
//!
//! While a second disk joins, or a broken one is replaced (ADR 0058, 0068),
//! one disk has everything and what the new one misses is copied anyway. But
//! the first one can miss writes then too, and the new one alone has them. It
//! is noted in the same way; [`crate::diskadd`] stops copying until the first
//! one has everything again.
//!
//! What btrfs counts per disk comes from its own program, **never from
//! `/sys/fs/btrfs/<uuid>/devinfo`**: after a lost disk is removed from the
//! pool the kernel leaves its folder there, and reading a file in it reads
//! freed memory and can crash the kernel (fixed by upstream commit
//! 9383a7fdcb27, in 6.12 from 6.12.121 on).

use std::fs;
use std::path::Path;
use std::sync::Mutex;

use alp_storage::grow;
use alp_storage::pool::{Run, System};
use serde_json::Value;

use crate::pool::{self, Record, TOP_MNT};

/// The note ([`Note`]).
pub const MARK: &str = "/var/lib/alp/pool-repair";
/// There from a drop, or a repair that did not work, until the pool is opened
/// again: btrfs takes a disk back only then. In RAM.
const LATER: &str = "/run/alp/pool-repair.later";

/// What the screen says about a noted drop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Repair {
    /// Repaired after the next start with every disk.
    Needed,
    /// Being repaired, or about to be; it may wait for other work.
    Running,
    Failed,
}

/// Only errors while reading were counted: every disk has everything.
const NOBODY: &str = "none";
/// A disk missed something and it could not be told which one.
const UNKNOWN: &str = "unknown";

/// What the file says: `needed`, or `failed` after a repair that did not
/// work, then the partition UUIDs of the disks that missed writes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Note {
    failed: bool,
    /// Empty in a note from before the names (0.2.95).
    who: Vec<String>,
}

impl Note {
    fn parse(text: &str) -> Self {
        let mut w = text.split_whitespace();
        Self {
            failed: w.next() == Some("failed"),
            who: w.map(str::to_string).collect(),
        }
    }

    fn read() -> Option<Self> {
        match fs::read_to_string(MARK) {
            Ok(t) => Some(Self::parse(&t)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            // There, but it says nothing.
            Err(_) => Some(Self::default()),
        }
    }

    fn write(&self) -> Result<(), String> {
        let word = if self.failed { "failed" } else { "needed" };
        let text = format!("{word} {}\n", self.who.join(" "));
        pool::write_atomic(Path::new(MARK), text.as_bytes(), 0o644)
    }

    /// With `who` in it as well; `None`: it says so already. One without a
    /// name was about a disk nobody wrote down: that stays so.
    fn with(old: Option<Self>, who: Vec<String>) -> Option<Self> {
        let mut new = old.clone().unwrap_or_default();
        if old.is_some() && new.who.is_empty() && !who.is_empty() {
            new.who.push(UNKNOWN.into());
        }
        new.who.extend(who);
        new.who.sort();
        new.who.dedup();
        if new.who.len() > 1 {
            new.who.retain(|w| w != NOBODY);
        }
        (old.as_ref() != Some(&new)).then_some(new)
    }
}

fn state_of(note: Option<&Note>, running: bool) -> Option<Repair> {
    let note = note?;
    Some(if running {
        Repair::Running
    } else if note.failed {
        Repair::Failed
    } else {
        Repair::Needed
    })
}

/// Does one disk of a mirror have the newest files?
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Holds {
    Newest,
    /// It missed writes that the other one got.
    Older,
    Unknown,
}

fn holds_of(note: Option<&Note>, member: &str, stale: bool) -> Holds {
    match note {
        Some(n) if n.who.iter().any(|w| w == member) => Holds::Older,
        Some(n) if n.who.is_empty() || n.who.iter().any(|w| w == UNKNOWN) => Holds::Unknown,
        _ if stale => Holds::Unknown,
        _ => Holds::Newest,
    }
}

/// Does the member `uuid` hold the newest files, with the other disk gone
/// (ADR 0068)? Its counters are asked too: a drop right before a power cut
/// leaves no note, but old blocks where new ones should be.
pub fn holds(rec: &Record, uuid: &str) -> Holds {
    let stale = seen(rec).is_none_or(|all| {
        let old = |d: &Disk| d.errors.write + d.errors.old > 0;
        match all.iter().find(|d| d.member.as_deref() == Some(uuid)) {
            Some(d) => old(d),
            None => all.iter().any(|d| d.here && old(d)),
        }
    });
    holds_of(Note::read().as_ref(), uuid, stale)
}

/// The pool's record, with the disk that leaves the pool in it for as long as
/// it is still written to.
fn record() -> Option<Record> {
    let rec = pool::record()?;
    Some(rec.still_two().unwrap_or(rec))
}

/// Do the disks that are left have the newest files, whatever is missing?
pub fn left_is_newest() -> bool {
    record().is_some_and(|rec| {
        let gone = pool::missing_members(&rec);
        let mut left = rec.members.iter().filter(|m| !gone.contains(m));
        left.all(|m| holds(&rec, m) == Holds::Newest)
    })
}

/// The disks that may not miss anything. Not the new one while files are
/// copied to it; none when nothing has a second copy, or none can be repaired
/// because a disk is lost for good.
fn watched(rec: &Record) -> &[String] {
    if rec.only_first() {
        rec.members.get(..1).unwrap_or_default()
    } else if rec.can_lose() > 0 && rec.lost == 0 {
        &rec.members
    } else {
        &[]
    }
}

/// Does one of the disks that may not miss anything wait for its repair?
/// Without such a disk the note is a leftover and says nothing. While a
/// broken disk is replaced it also names that one, which says nothing either.
pub fn noted() -> bool {
    record().is_some_and(|r| waits(&r, Note::read().as_ref()))
}

fn waits(rec: &Record, note: Option<&Note>) -> bool {
    let Some(first) = watched(rec).first() else {
        return false;
    };
    note.is_some() && !(rec.only_first() && holds_of(note, first, false) == Holds::Newest)
}

/// The disk the note is about was replaced, or the note is a leftover.
pub(crate) fn forget() -> Result<(), String> {
    match fs::remove_file(MARK) {
        Ok(()) => pool::sync_parent(Path::new(MARK)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("{MARK}: {e}")),
    }
}

pub fn state() -> Option<Repair> {
    if !noted() {
        return None;
    }
    state_of(Note::read().as_ref(), turn())
}

/// Do writes go on when one of the disks drops out? A pool opened with a disk
/// missing is read-only: nothing to miss. One whose broken disk is replaced
/// is open without that one on purpose.
pub(crate) fn written_to(rec: &Record) -> bool {
    pool::opened_full() || (rec.replacing() && pool::top_is_there() && !pool::is_degraded())
}

/// May the repair work now: every disk was there when the pool was opened,
/// and none dropped out since?
pub fn turn() -> bool {
    noted()
        && !Path::new(LATER).exists()
        && record().is_some_and(|r| written_to(&r))
        && !pool::is_degraded()
        && pool::missing_disks().is_empty()
}

/// Not before the next opening, and then from the beginning: a repair that
/// goes on would not see what was missed behind it.
fn later() {
    if Path::new(LATER).exists() {
        return;
    }
    crate::poolcheck::owe();
    let _ = fs::create_dir_all("/run/alp");
    if let Err(e) = fs::write(LATER, "") {
        eprintln!("alp-live: {LATER}: {e}");
    }
}

/// The disk `first` alone was to have everything, and the new one says that it
/// has more (`alp_storage::pool::first_is_older`). Written down when it returns.
pub(crate) fn note_older(first: &str) -> Result<(), String> {
    let _one = lock(&ONE);
    if let Some(note) = Note::with(Note::read(), vec![first.to_string()]) {
        note.write()?;
        eprintln!("alp-live: the first disk missed something; repair noted");
    }
    crate::poolcheck::owe();
    Ok(())
}

/// The pool is about to be mounted anew.
pub(crate) fn opening() {
    let _ = fs::remove_file(LATER);
}

/// Btrfs' error counters of a disk, or summed over the pool's disks. They
/// are kept in the file system, so they survive a restart.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Errors {
    /// Writes that did not reach a disk.
    write: u64,
    /// Blocks from before a write it missed.
    old: u64,
    /// Contents that do not fit their checksum: old ones, or damage.
    bad: u64,
    all: u64,
}

/// One of the pool's disks as btrfs counts it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Disk {
    /// The member it is; `None`: not known, or no member (the lost disk
    /// while another one takes its place).
    member: Option<String>,
    /// Btrfs has a device for it.
    here: bool,
    errors: Errors,
}

/// What `btrfs --format json device stats` says, with the device of each
/// disk; a missing one has none (`devid:2`).
fn stats(json: &str) -> Option<Vec<(Option<String>, Errors)>> {
    let v: Value = serde_json::from_str(json).ok()?;
    let one = |d: &Value| {
        let n = |k: &str| d[k].as_u64();
        let e = Errors {
            write: n("write_io_errs")? + n("flush_io_errs")?,
            old: n("generation_errs")?,
            bad: n("corruption_errs")?,
            all: 0,
        };
        let at = d["device"].as_str()?;
        let all = e.write + e.old + e.bad + n("read_io_errs")?;
        let at = at.starts_with('/').then(|| at.to_string());
        Some((at, Errors { all, ..e }))
    };
    v["device-stats"].as_array()?.iter().map(one).collect()
}

/// Whose counters these are. `at`: which member (its place in `members`) has
/// this device. A disk that vanished is the one left over; when a lost disk
/// is still listed too, the one btrfs still knows a device of.
fn owned(
    list: Vec<(Option<String>, Errors)>,
    members: &[String],
    at: impl Fn(&str) -> Option<usize>,
) -> Vec<Disk> {
    let mut of: Vec<Option<usize>> = list.iter().map(|(p, _)| at(p.as_deref()?)).collect();
    let left: Vec<usize> = (0..members.len())
        .filter(|m| !of.contains(&Some(*m)))
        .collect();
    let mut open: Vec<usize> = (0..of.len()).filter(|i| of[*i].is_none()).collect();
    if open.len() > 1 {
        open.retain(|i| list[*i].0.is_some());
    }
    if let ([m], [i]) = (left.as_slice(), open.as_slice()) {
        of[*i] = Some(*m);
    }
    let member = |i: Option<usize>| i.map(|i| members[i].clone());
    list.into_iter()
        .zip(of)
        .map(|((path, errors), i)| Disk {
            member: member(i),
            here: path.is_some(),
            errors,
        })
        .collect()
}

/// Two that note could each forget what the other one noted.
static ONE: Mutex<()> = Mutex::new(());

/// The pool (its UUID) and its disks as counted last.
type Seen = (String, Option<Vec<Disk>>);
static SEEN: Mutex<Option<Seen>> = Mutex::new(None);

fn lock<T>(m: &'static Mutex<T>) -> std::sync::MutexGuard<'static, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The open pool's disks as counted now. No disk is woken.
fn disks(rec: &Record) -> Option<Vec<Disk>> {
    let args = ["--format", "json", "device", "stats", TOP_MNT].map(String::from);
    let out = System.run("btrfs", &args, None);
    let all = stats(&out.stdout)
        .filter(|_| out.ok)
        .map(|l| owned(l, &rec.members, |p| pool::member_at(rec, p)));
    *lock(&SEEN) = Some((rec.fs_uuid.clone(), all.clone()));
    all
}

/// [`disks`] as [`look`] saw them last, some seconds ago: what the screen asks
/// for never waits for a disk that does not answer.
fn seen(rec: &Record) -> Option<Vec<Disk>> {
    let last = lock(&SEEN).clone();
    match last {
        Some((pool, all)) if pool == rec.fs_uuid => all,
        _ => disks(rec),
    }
}

fn sum(all: &[Disk]) -> Errors {
    all.iter().fold(Errors::default(), |s, d| Errors {
        write: s.write + d.errors.write,
        old: s.old + d.errors.old,
        bad: s.bad + d.errors.bad,
        all: s.all + d.errors.all,
    })
}

/// The disks that missed writes: those gone now, and those with errors that
/// say so.
fn who(missing: Vec<String>, disks: &[Disk], checked: bool) -> Vec<String> {
    let mut who = missing;
    let stale = |e: &Errors| e.write > 0 || (!checked && e.old + e.bad > 0);
    let stale = disks.iter().filter(|d| stale(&d.errors));
    who.extend(stale.map(|d| d.member.clone().unwrap_or_else(|| UNKNOWN.into())));
    if who.is_empty() {
        who.push(NOBODY.into());
    }
    who
}

/// Did a disk miss something? `mirror`: one that may not ([`watched`]).
/// `written`: [`written_to`]. `checked`: the damage check reads everything now
/// or is owed (`poolcheck`, ADR 0058). It counts what it puts right, so only
/// a write that did not arrive says more then.
fn dropped(
    mirror: bool,
    written: bool,
    missing: bool,
    errors: Option<Errors>,
    checked: bool,
) -> bool {
    let counted = errors.is_some_and(|e| if checked { e.write > 0 } else { e.all > 0 });
    mirror && written && (missing || counted)
}

/// [`note_drop`], every few seconds. False: what the disks missed is not
/// known, or could not be written down.
pub fn look() -> bool {
    let (drop, known) = note_drop();
    if drop {
        later();
    }
    known
}

/// [`note_drop`] right after the pool was opened: what is found now happened
/// before, and every disk is back in use.
pub(crate) fn opened() {
    if note_drop().0 {
        crate::poolcheck::owe();
    }
}

/// Note a disk that dropped out, and which one. The counters also show a
/// drop shorter than the time between two looks. A note that is there gets
/// the names of others that drop out before the repair is done, and its own
/// if it has none: only a disk that is not named holds everything. First
/// answer: a disk is gone now, or something new was noted. Second: the
/// counters were read, and what they say is written down.
fn note_drop() -> (bool, bool) {
    let _one = lock(&ONE);
    let Some(rec) = record() else {
        return (false, false);
    };
    let old = Note::read();
    let mut missing = pool::missing_members(&rec);
    missing.retain(|m| watched(&rec).contains(m));
    let mut counted = disks(&rec);
    // A repair counts what it puts right, as the damage check does.
    let mut checked =
        old.is_some() || rec.adding.is_some() || crate::poolcheck::unfinished(&rec.fs_uuid);
    if rec.only_first() {
        let repairing = waits(&rec, old.as_ref());
        counted = counted.and_then(|all| first_missed(all, &rec, repairing));
        checked = false;
    }
    if !dropped(
        !watched(&rec).is_empty(),
        written_to(&rec),
        !missing.is_empty(),
        counted.as_deref().map(sum),
        checked,
    ) {
        return (false, counted.is_some());
    }
    let (gone, known) = (!missing.is_empty(), counted.is_some());
    let who = who(missing, &counted.unwrap_or_default(), checked);
    let Some(note) = Note::with(old, who) else {
        return (gone, known);
    };
    let written = note.write();
    match &written {
        Ok(()) => eprintln!("alp-live: a disk of the mirror dropped out; repair noted {note:?}"),
        Err(e) => eprintln!("alp-live: a mirror repair could not be noted: {e}"),
    }
    (true, known && written.is_ok())
}

/// While files are copied to a new disk: of the first one, only what says
/// that it missed a write. Other errors have to do with reading, and the copy
/// reads every file. `repairing`: old blocks are being put right and counted.
fn first_missed(all: Vec<Disk>, rec: &Record, repairing: bool) -> Option<Vec<Disk>> {
    let first = rec.members.first();
    let mut d = all.into_iter().find(|d| d.member.as_ref() == first)?;
    let e = &mut d.errors;
    (e.old, e.bad) = (if repairing { 0 } else { e.old }, 0);
    e.all = e.write + e.old;
    Some(vec![d])
}

/// Writes the pool's disks missed, as counted now; `None`: not known. While
/// files are copied to a new disk, only the first one's.
pub(crate) fn writes() -> Option<u64> {
    let rec = record()?;
    let all = disks(&rec)?;
    if rec.only_first() {
        return Some(first_missed(all, &rec, true)?.first()?.errors.write);
    }
    Some(sum(&all).write)
}

/// The device of the disk that is repaired while files are copied to a new
/// one; `None`: every disk of the pool is.
pub(crate) fn only() -> Option<String> {
    only_of(&record()?)
}

fn only_of(rec: &Record) -> Option<String> {
    let first = rec.only_first().then_some(0)?;
    crate::diskadd::by_member(rec, first)
}

/// While files are copied to a new disk, a place without a good copy is one
/// the first disk alone ever had, when the new one gave everything it was
/// asked for: damage, which has its own alert, and nothing to repair.
fn still_missing(lost: u64, new_disk_whole: bool) -> u64 {
    if new_disk_whole { 0 } else { lost }
}

fn new_disk_whole(rec: &Record) -> bool {
    let new = rec.members.get(1);
    crate::diskadd::as_opened(rec)
        && disks(rec).is_some_and(|all| {
            all.iter()
                .any(|d| d.member.as_ref() == new && d.here && d.errors.all == 0)
        })
}

/// Did the check make every copy whole? `lost`: places without a good copy.
/// "Corrected" alone does not say it: btrfs says so also when none of the
/// corrections could be written to the disk (seen with a disk that refuses
/// writes). Less than `before`: the counters were cleared, and then the power
/// went off before the note was gone.
fn repaired(lost: u64, before: u64, after: Option<u64>) -> bool {
    lost == 0 && after.is_some_and(|a| a <= before)
}

/// The damage check read both disks from the beginning to the end. True: the
/// note is gone. `before`: [`writes`] when it began.
pub(crate) fn finish(lost: u64, before: u64) -> bool {
    let copying = record().filter(Record::only_first);
    let lost = copying.map_or(lost, |r| still_missing(lost, new_disk_whole(&r)));
    let done = || -> Result<(), String> {
        // The counters first: cut off between the two, it is only noted twice.
        grow::clear_errors(TOP_MNT, &mut System).map_err(|e| e.to_string())?;
        forget()
    };
    let failed = match writes() {
        after if repaired(lost, before, after) => match done() {
            Ok(()) => {
                eprintln!("alp-live: mirror repair done");
                return true;
            }
            Err(e) => e,
        },
        after => format!("{lost} without a good copy, missed writes {before}, now {after:?}"),
    };
    eprintln!("alp-live: mirror repair failed ({failed})");
    let note = Note {
        failed: true,
        ..Note::read().unwrap_or_default()
    };
    if let Err(e) = note.write() {
        eprintln!("alp-live: {MARK}: {e}");
    }
    later();
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drop_is_noted_only_on_a_mirror_that_is_written_to() {
        let none = Some(Errors::default());
        let some = Some(Errors {
            all: 1,
            ..Errors::default()
        });
        assert!(!dropped(true, true, false, none, false));
        assert!(dropped(true, true, true, none, false), "gone now");
        assert!(dropped(true, true, false, some, false), "back already");
        assert!(dropped(true, true, true, None, false));
        assert!(!dropped(true, false, true, some, false), "opened read-only");
        assert!(
            !dropped(false, true, true, some, false),
            "one disk: no copy"
        );
        // The damage check put something right; that is no drop, but a write
        // that did not arrive meanwhile, or a disk that is gone, is.
        let lost = Some(Errors {
            write: 1,
            all: 1,
            ..Errors::default()
        });
        assert!(!dropped(true, true, false, some, true));
        assert!(dropped(true, true, false, lost, true));
        assert!(dropped(true, true, true, none, true));
    }

    #[test]
    fn a_repair_counts_only_when_its_writes_arrived() {
        assert!(repaired(0, 36, Some(36)));
        assert!(!repaired(1, 36, Some(36)));
        assert!(!repaired(0, 36, None));
        assert!(!repaired(0, 36, Some(13694)));
        // Cut off after the counters were cleared.
        assert!(repaired(0, 36, Some(0)));
    }

    #[test]
    fn the_note_stays_until_repaired() {
        let is = |t: &str, running| state_of(Some(&Note::parse(t)), running);
        assert_eq!(state_of(None, true), None);
        assert_eq!(is("needed\n", false), Some(Repair::Needed));
        assert_eq!(is("needed aa bb\n", false), Some(Repair::Needed));
        assert_eq!(is("failed aa\n", false), Some(Repair::Failed));
        assert_eq!(is("failed\n", true), Some(Repair::Running));
        // A file cut short is still a note.
        assert_eq!(is("", false), Some(Repair::Needed));
    }

    fn d(member: Option<&str>, write: u64, bad: u64) -> Disk {
        Disk {
            member: member.map(String::from),
            here: true,
            errors: Errors {
                write,
                bad,
                all: write + bad + 1,
                ..Errors::default()
            },
        }
    }

    /// Only the disk that was there all the time may replace the other one.
    #[test]
    fn the_note_names_the_disk_that_missed_writes() {
        let two = |a, b| [d(Some("aa"), 0, a), d(Some("bb"), b, 0)];
        assert_eq!(who(vec!["bb".into()], &two(0, 0), false), ["bb"]);
        assert_eq!(who(vec![], &two(0, 4), true), ["bb"]);
        // Old contents say it too, unless a check is putting them right.
        assert_eq!(who(vec![], &two(7, 0), false), ["aa"]);
        assert_eq!(who(vec![], &two(7, 0), true), [NOBODY]);
        // Weak sectors only: nobody missed anything.
        assert_eq!(who(vec![], &two(0, 0), false), [NOBODY]);
        assert_eq!(who(vec![], &[d(None, 1, 0)], false), [UNKNOWN]);

        let is = |t: &str| holds_of(Some(&Note::parse(t)), "aa", false);
        assert_eq!(is("needed bb"), Holds::Newest);
        assert_eq!(is("failed aa"), Holds::Older);
        assert_eq!(is("needed aa bb"), Holds::Older);
        assert_eq!(is("needed none"), Holds::Newest);
        assert_eq!(is("needed unknown"), Holds::Unknown);
        assert_eq!(is("needed bb unknown"), Holds::Unknown);
        // From before the names.
        assert_eq!(is("needed"), Holds::Unknown);
        assert_eq!(holds_of(None, "aa", false), Holds::Newest);
        assert_eq!(holds_of(None, "aa", true), Holds::Unknown);
    }

    #[test]
    fn a_note_gets_every_name_and_loses_none() {
        let n = |t: &str| Some(Note::parse(t));
        let with = |old, who: &str| Note::with(old, vec![who.to_string()]);
        assert_eq!(with(None, "bb"), n("needed bb"));
        // From before the names: it may have been either disk.
        let old = with(n("needed"), "bb");
        assert_eq!(old, n("needed bb unknown"));
        assert_eq!(holds_of(old.as_ref(), "aa", false), Holds::Unknown);
        assert_eq!(holds_of(old.as_ref(), "bb", false), Holds::Older);
        assert_eq!(with(n("failed bb"), "aa"), n("failed aa bb"));
        assert_eq!(with(n("needed none"), "aa"), n("needed aa"));
        for same in ["needed bb", "failed aa bb"] {
            assert_eq!(with(n(same), "bb"), None);
        }
        assert_eq!(with(n("needed bb"), NOBODY), None);
    }

    fn rec(step: Option<pool::AddStep>, profile: &str) -> Record {
        Record {
            fs_uuid: "f".into(),
            data_profile: profile.into(),
            members: vec!["aa".into(), "bb".into()],
            names: vec!["Good".into(), "New".into()],
            encrypted: false,
            lost: 0,
            adding: step.map(|step| pool::Adding {
                part: "bb".into(),
                name: "New".into(),
                step,
                missed: false,
                replaces: None,
                out: false,
            }),
        }
    }

    /// While files are copied to a new disk, one disk has everything: only it
    /// may not miss anything, and what it missed is not let go.
    #[test]
    fn the_disk_that_has_everything_is_watched_while_files_are_copied() {
        use pool::AddStep::{Alone, Check, Copy, Leave, Replace};
        let n = |t: &str| Some(Note::parse(t));
        for r in [rec(Some(Copy), "single"), rec(Some(Replace), "raid1")] {
            assert_eq!(watched(&r), ["aa"]);
            assert!(!waits(&r, None));
            for noted in ["needed aa", "failed aa", "needed unknown", ""] {
                assert!(waits(&r, n(noted).as_ref()), "{noted}");
            }
            // The new disk, or the one it replaces: the copy brings that.
            for other in ["needed bb", "needed old", "needed none"] {
                assert!(!waits(&r, n(other).as_ref()), "{other}");
            }
            let two = |a, b| vec![d(Some("aa"), a, 9), d(Some("bb"), b, 9)];
            // What could not be read, and the new disk's errors, are not it.
            let got = first_missed(two(0, 7), &r, false).unwrap();
            assert!(!dropped(true, true, false, Some(sum(&got)), false));
            let got = first_missed(two(3, 0), &r, false).unwrap();
            assert!(dropped(true, true, false, Some(sum(&got)), false));
            assert_eq!(who(vec![], &got, false), ["aa"]);
            // Old blocks are old until a repair is at work on them.
            let mut old = two(0, 0);
            old[0].errors.old = 2;
            let is = |repairing| sum(&first_missed(old.clone(), &r, repairing).unwrap()).all;
            assert_eq!((is(false), is(true)), (2, 0));
        }
        let whole = rec(Some(Check), "raid1");
        assert_eq!(watched(&whole), ["aa", "bb"]);
        assert!(waits(&whole, n("needed bb").as_ref()));
        // Going back to one disk: the same, until it is open without the other.
        let mut leaves = rec(Some(Leave), "single");
        leaves.members.pop();
        leaves.names.pop();
        let two = leaves.still_two().unwrap();
        assert_eq!((&two.members, &two.names), (&whole.members, &whole.names));
        assert_eq!(watched(&two), ["aa"]);
        assert!(two.only_first() && waits(&two, n("needed aa").as_ref()));
        // It closes for that: only an answer lets the other one go.
        let stays = |written, known| pool::keep_both(&leaves, written, known);
        assert_eq!(stays(true, false), Some(two));
        assert_eq!((stays(true, true), stays(false, false)), (None, None));
        leaves.adding.as_mut().unwrap().out = true;
        assert_eq!(pool::keep_both(&leaves, true, false), None);
        assert_eq!(leaves.still_two(), None);
        // On with one disk after a replacement that failed: the same.
        let mut alone = rec(Some(Alone), "single");
        alone.members.pop();
        alone.names.pop();
        assert_eq!(alone.still_two(), None, "a mirror's broken disk");
        alone.adding.as_mut().unwrap().replaces = Some("Old".into());
        let two = alone.still_two().unwrap();
        assert_eq!((&two.members, &two.names), (&whole.members, &whole.names));
        assert_eq!(watched(&two), ["aa"]);
        assert!(two.replacing() && two.only_first());
        assert_eq!(Record::from_toml(&two.to_toml()), Some(two.clone()));
        assert_eq!(pool::keep_both(&alone, true, false), Some(two));
        assert_eq!(pool::keep_both(&alone, true, true), None);
        alone.adding.as_mut().unwrap().out = true;
        assert_eq!(alone.still_two(), None);
        // The new disk has no second copy yet: it is not read as one.
        let mut locked = rec(Some(Copy), "single");
        locked.encrypted = true;
        let first = format!("/dev/mapper/{}0", alp_storage::pool::MAPPER_PREFIX);
        assert_eq!(only_of(&locked), Some(first));
        locked.adding = None;
        assert_eq!(only_of(&locked), None);
        assert!(watched(&leaves).is_empty());
        assert_eq!(Record::from_toml(&leaves.to_toml()), Some(leaves));
        // Places without a good copy: only a whole new disk makes them old
        // damage of the first one.
        assert_eq!((still_missing(3, true), still_missing(3, false)), (0, 3));
    }

    /// As btrfs-progs 6.14 says it, a pool with a missing disk.
    #[test]
    fn the_counters_are_read_from_what_btrfs_says() {
        let one = |dev: &str, id: u8, write: u8| {
            format!(
                r#"{{"device": "{dev}", "devid": {id}, "write_io_errs": {write},
                "read_io_errs": 2, "flush_io_errs": 1, "corruption_errs": 5, "generation_errs": 7}}"#
            )
        };
        let all = [one("/dev/mapper/alp-pool-0", 1, 35), one("devid:2", 2, 0)].join(",");
        let got = stats(&format!(
            r#"{{"__header": {{"version": "1"}}, "device-stats": [{all}]}}"#
        ));
        let got = got.unwrap();
        assert_eq!(got[0].0.as_deref(), Some("/dev/mapper/alp-pool-0"));
        let e = Errors {
            write: 36,
            old: 7,
            bad: 5,
            all: 50,
        };
        assert_eq!(got[0].1, e);
        assert_eq!((&got[1].0, got[1].1.write), (&None, 1));
        for bad in ["", "ERROR: not a mounted btrfs", "{}"] {
            assert_eq!(stats(bad), None);
        }
    }

    #[test]
    fn a_vanished_disk_is_the_one_left_over() {
        let members = ["aa".to_string(), "bb".to_string()];
        let at = |p: &str| (p == "/dev/m0").then_some(0);
        let of = |paths: &[Option<&str>]| -> Vec<Option<String>> {
            let e = Errors::default();
            let list = paths.iter().map(|p| (p.map(String::from), e)).collect();
            let got = owned(list, &members, at);
            got.into_iter().map(|d| d.member).collect()
        };
        let (aa, bb) = (Some("aa".to_string()), Some("bb".to_string()));
        assert_eq!(of(&[None, Some("/dev/m0")]), [bb.clone(), aa.clone()]);
        // A lost disk is still listed beside the one that replaces it.
        let m0 = Some("/dev/m0");
        assert_eq!(
            of(&[None, m0, Some("/dev/gone")]),
            [None, aa.clone(), bb.clone()]
        );
        assert_eq!(of(&[None, m0, None]), [None, aa, None]);
        assert_eq!(of(&[None, None]), [None, None]);
    }
}
