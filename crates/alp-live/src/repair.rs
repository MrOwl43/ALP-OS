// SPDX-License-Identifier: AGPL-3.0-or-later
//! A mirror's disk that dropped out while the pool was written to (ADR
//! 0063). Btrfs goes on with the other disk and never copies by itself what
//! the first one missed, also not after it is back. So the drop is noted in
//! a file beside the pool record ([`look`], every few seconds and at each
//! open), and after the next start with every disk ([`turn`]) the damage
//! check ([`crate::poolcheck`]) reads the pool from the beginning, at once
//! and before anything else it has to do. It goes on after a restart where it
//! stood. The note goes only when both copies are whole ([`finish`]).
//! Checked on kernel 7.0 with btrfs-progs 6.17.1.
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
        Some(Self::parse(&fs::read_to_string(MARK).ok()?))
    }

    fn write(&self) -> Result<(), String> {
        let word = if self.failed { "failed" } else { "needed" };
        let text = format!("{word} {}\n", self.who.join(" "));
        pool::write_atomic(Path::new(MARK), text.as_bytes(), 0o644)
    }

    /// With `who` in it as well; `None`: it says so already.
    fn with(old: Option<Self>, who: Vec<String>) -> Option<Self> {
        let mut new = old.clone().unwrap_or_default();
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
        Some(_) => Holds::Newest,
        None if stale => Holds::Unknown,
        None => Holds::Newest,
    }
}

/// Does the member `uuid` hold the newest files, with the other disk gone
/// (ADR 0068)? Without a note the counters of what is left are asked: a drop
/// right before a power cut leaves no note, but old blocks where new ones
/// should be.
pub fn holds(rec: &Record, uuid: &str) -> Holds {
    let stale = seen(rec).is_none_or(|all| {
        let all = all.iter().filter(|d| d.here);
        all.map(|d| d.errors).any(|e| e.write + e.old > 0)
    });
    holds_of(Note::read().as_ref(), uuid, stale)
}

/// Do the disks that are left have the newest files, whatever is missing?
pub fn left_is_newest() -> bool {
    pool::record().is_some_and(|rec| {
        let gone = pool::missing_members(&rec);
        let mut left = rec.members.iter().filter(|m| !gone.contains(m));
        left.all(|m| holds(&rec, m) == Holds::Newest)
    })
}

/// Does a mirror wait for its repair? Without a mirror the note is a
/// leftover and says nothing; without a disk that is lost for good, nothing
/// can be repaired. While a disk is replaced (ADR 0068) the note is about the
/// one that is gone.
pub fn noted() -> bool {
    Path::new(MARK).exists()
        && pool::record().is_some_and(|r| r.can_lose() > 0 && r.lost == 0 && !r.replacing())
}

/// The disk the note is about was replaced.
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

/// May the repair work now: every disk was there when the pool was opened,
/// and none dropped out since?
pub fn turn() -> bool {
    noted()
        && !Path::new(LATER).exists()
        && pool::opened_full()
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

/// Did a disk of a mirror miss something? `opened_full`: opened with every
/// disk, so writes go on without the one that dropped out (a pool opened
/// with a disk missing is read-only: nothing to miss). `checked`: the damage
/// check reads everything now or is owed (`poolcheck`, ADR 0058). It counts
/// what it puts right, so only a write that did not arrive says more then.
fn dropped(
    mirror: bool,
    opened_full: bool,
    missing: bool,
    errors: Option<Errors>,
    checked: bool,
) -> bool {
    let counted = errors.is_some_and(|e| if checked { e.write > 0 } else { e.all > 0 });
    mirror && opened_full && (missing || counted)
}

/// [`note_drop`], every few seconds.
pub fn look() {
    if note_drop() {
        later();
    }
}

/// [`note_drop`] right after the pool was opened: what is found now happened
/// before, and every disk is back in use.
pub(crate) fn opened() {
    if note_drop() {
        crate::poolcheck::owe();
    }
}

/// Note a disk that dropped out, and which one. The counters also show a
/// drop shorter than the time between two looks. A note that is there gets
/// the names of others that drop out before the repair is done, and its own
/// if it has none: only a disk that is not named holds everything. True: a
/// disk is gone now, or something new was noted.
fn note_drop() -> bool {
    let Some(rec) = pool::record() else {
        return false;
    };
    let old = Note::read();
    let missing = pool::missing_members(&rec);
    let counted = disks(&rec);
    // A repair counts what it puts right, as the damage check does.
    let checked =
        old.is_some() || rec.adding.is_some() || crate::poolcheck::unfinished(&rec.fs_uuid);
    if !dropped(
        rec.can_lose() > 0 && !rec.replacing(),
        pool::opened_full(),
        !missing.is_empty(),
        counted.as_deref().map(sum),
        checked,
    ) {
        return false;
    }
    let gone = !missing.is_empty();
    let who = who(missing, &counted.unwrap_or_default(), checked);
    let Some(note) = Note::with(old, who) else {
        return gone;
    };
    match note.write() {
        Ok(()) => eprintln!("alp-live: a disk of the mirror dropped out; repair noted {note:?}"),
        Err(e) => eprintln!("alp-live: a mirror repair could not be noted: {e}"),
    }
    true
}

/// Writes the pool's disks missed, as counted now; `None`: not known.
pub(crate) fn writes() -> Option<u64> {
    Some(sum(&disks(&pool::record()?)?).write)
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
    let done = || -> Result<(), String> {
        // The counters first: cut off between the two, it is only noted twice.
        grow::clear_errors(TOP_MNT, &mut System).map_err(|e| e.to_string())?;
        fs::remove_file(MARK).map_err(|e| e.to_string())?;
        pool::sync_parent(Path::new(MARK))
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
        assert_eq!(with(n("needed"), "bb"), n("needed bb"));
        assert_eq!(with(n("failed bb"), "aa"), n("failed aa bb"));
        assert_eq!(with(n("needed none"), "aa"), n("needed aa"));
        for same in ["needed bb", "failed aa bb"] {
            assert_eq!(with(n(same), "bb"), None);
        }
        assert_eq!(with(n("needed bb"), NOBODY), None);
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
