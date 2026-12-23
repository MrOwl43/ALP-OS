// SPDX-License-Identifier: AGPL-3.0-or-later
//! Adding a second disk to a one-disk pool, and going back to one disk
//! (ADR 0058): what `btrfs` says about it, the commands, and the decision
//! what to do next. It starts nothing by itself; `alp_live::diskadd` does.
//!
//! What everything here rests on: **the first disk always holds all of the
//! archive.** `btrfs device add` moves nothing. The conversion to `raid1`
//! writes each piece to both disks before it lets go of the old one, and
//! while a conversion is running or paused every new file goes to both. So
//! the new disk can be pulled out, break or lose power at any moment.
//!
//! That holds only while a conversion exists: one that ended with an error
//! (or was killed) is forgotten by btrfs, and new files could then go to the
//! new disk alone. [`next`] therefore never leaves the pool without one
//! ([`Step::Hold`]: started and paused at once).

use alp_crypto::keys::PoolKey;
use alp_hw::{HwError, Result};

use crate::pool::{self, Out, Run};

/// Something of adding or taking away the second disk failed.
pub const CODE: &str = "ALP-STO-128";

const GIB: u64 = 1 << 30;

fn owned(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| a.to_string()).collect()
}

fn failed(what: &str, out: &Out) -> HwError {
    let said = out
        .stderr
        .lines()
        .rfind(|l| l.starts_with("ERROR"))
        .unwrap_or(out.stderr.trim());
    HwError {
        code: CODE,
        detail: format!("{what}: {said}"),
    }
}

fn btrfs(r: &mut dyn Run, args: &[&str]) -> Result<String> {
    let out = r.run("btrfs", &owned(args), None);
    if out.ok {
        Ok(out.stdout)
    } else {
        Err(failed(&format!("btrfs {} {}", args[0], args[1]), &out))
    }
}

/// How many bytes of files and of metadata are kept in which way
/// (`btrfs filesystem df --raw`: sizes as the files have them, whatever
/// number of copies).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Kept {
    /// Files and metadata on both disks.
    pub both: u64,
    /// Files and metadata not on both disks yet.
    pub one: u64,
    /// Room set aside in some other way than `raid1`, used or not: while it
    /// is there, the conversion is not finished.
    pub one_room: u64,
    /// Room set aside as `raid1`.
    pub both_room: u64,
}

impl Kept {
    pub fn all(&self) -> u64 {
        self.both + self.one
    }

    /// Everything is on both disks, and so is every place for new files.
    pub fn mirrored(&self) -> bool {
        self.one_room == 0 && self.both_room > 0
    }

    /// Nothing is kept as `raid1` any more.
    pub fn single(&self) -> bool {
        self.both_room == 0 && self.one_room > 0
    }

    /// 0 to 99 of the way to both disks (100 only once it is finished).
    pub fn percent(&self) -> u8 {
        if self.mirrored() {
            return 100;
        }
        share(self.both, self.all())
    }
}

/// Never 100: that word belongs to "finished".
fn share(part: u64, all: u64) -> u8 {
    if all == 0 {
        return 0;
    }
    u8::try_from((u128::from(part) * 100 / u128::from(all)).min(99)).unwrap_or(99)
}

/// `None`: not the output of `btrfs filesystem df --raw`.
pub fn parse_kept(text: &str) -> Option<Kept> {
    let mut k = Kept::default();
    let mut kinds = 0;
    for line in text.lines() {
        let Some((what, sizes)) = line.trim().split_once(": ") else {
            continue;
        };
        let Some((kind, profile)) = what.split_once(", ") else {
            continue;
        };
        if !matches!(kind, "Data" | "Metadata" | "System") {
            continue;
        }
        let number = |name: &str| {
            sizes
                .split(", ")
                .find_map(|p| p.strip_prefix(name)?.strip_prefix('='))
                .and_then(|v| v.trim().parse::<u64>().ok())
        };
        let (total, used) = (number("total")?, number("used")?);
        kinds += 1;
        if profile.eq_ignore_ascii_case("raid1") {
            k.both += used;
            k.both_room += total;
        } else {
            k.one += used;
            k.one_room += total;
        }
    }
    (kinds >= 2).then_some(k)
}

pub fn kept(mnt: &str, r: &mut dyn Run) -> Result<Kept> {
    let out = btrfs(r, &["filesystem", "df", "--raw", mnt])?;
    parse_kept(&out).ok_or_else(|| HwError {
        code: CODE,
        detail: "btrfs filesystem df said something else than expected".into(),
    })
}

/// One disk of the pool, as `btrfs filesystem show --raw` lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub id: u64,
    pub size: u64,
    /// Bytes given to files or metadata; the rest is untouched.
    pub taken: u64,
    /// `None`: this disk is missing.
    pub path: Option<String>,
}

/// `None`: not the output of `btrfs filesystem show`, or it lists another
/// number of disks than it says there are.
pub fn parse_devices(text: &str) -> Option<Vec<Device>> {
    let total: usize = text
        .split("Total devices")
        .nth(1)?
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    let mut list = Vec::new();
    for line in text.lines().map(str::trim) {
        let Some(rest) = line.strip_prefix("devid") else {
            continue;
        };
        let w: Vec<&str> = rest.split_whitespace().collect();
        // devid N size S used U path P
        if w.len() < 7 || w[1] != "size" || w[3] != "used" || w[5] != "path" {
            return None;
        }
        list.push(Device {
            id: w[0].parse().ok()?,
            size: w[2].parse().ok()?,
            taken: w[4].parse().ok()?,
            path: (w[6] != "MISSING" && w.last() != Some(&"MISSING")).then(|| w[6].to_string()),
        });
    }
    (list.len() == total).then_some(list)
}

pub fn devices(mnt: &str, r: &mut dyn Run) -> Result<Vec<Device>> {
    let out = btrfs(r, &["filesystem", "show", "--raw", mnt])?;
    parse_devices(&out).ok_or_else(|| HwError {
        code: CODE,
        detail: "btrfs filesystem show said something else than expected".into(),
    })
}

/// Errors btrfs counted on the disk at `path` while writing to it (kept on
/// the disks over a restart): it may lack what the other disk has.
pub fn errors_of(stats: &str, path: &str) -> u64 {
    let own = format!("[{path}].");
    let mine: Vec<&str> = stats
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with(&own))
        .collect();
    crate::scrub::missed_writes(&mine.join("\n"))
}

pub fn errors(mnt: &str, path: &str, r: &mut dyn Run) -> Option<u64> {
    let out = r.run("btrfs", &owned(&["device", "stats", mnt]), None);
    // Bit 6 of the exit code (64) says that a counter is not zero.
    (out.ok || out.code == Some(64)).then(|| errors_of(&out.stdout, path))
}

/// Is any counter of the disks `devs` not zero, reading ones too?
pub fn any_error(mnt: &str, devs: &[String], r: &mut dyn Run) -> Option<bool> {
    let out = r.run("btrfs", &owned(&["device", "stats", mnt]), None);
    (out.ok || out.code == Some(64)).then(|| any_error_of(&out.stdout, devs))
}

fn any_error_of(stats: &str, devs: &[String]) -> bool {
    stats.lines().any(|l| {
        let mut w = l.split_whitespace();
        let ours = w.next().is_some_and(|name| {
            devs.iter().any(|d| {
                name.strip_prefix('[')
                    .is_some_and(|n| n.starts_with(&format!("{d}].")))
            })
        });
        ours && w.next() != Some("0")
    })
}

/// Set the error counters of every disk to zero, one that is gone apart.
pub fn clear_errors(mnt: &str, r: &mut dyn Run) -> Result<()> {
    for dev in devices(mnt, r)?.iter().filter_map(|d| d.path.as_deref()) {
        btrfs(r, &["device", "stats", "-z", dev])?;
    }
    Ok(())
}

/// The conversion, as `btrfs balance status` has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Balance {
    None,
    Running,
    Paused,
}

/// `None`: not the output of `btrfs balance status`; nothing is decided.
pub fn parse_balance(text: &str) -> Option<Balance> {
    let first = text.lines().find(|l| !l.trim().is_empty())?.trim();
    if first.starts_with("No balance found") {
        Some(Balance::None)
    } else if !first.starts_with("Balance on ") {
        None
    } else if first.contains(" is running") {
        // Also "is running, pause requested": it still works.
        Some(Balance::Running)
    } else if first.ends_with(" is paused") {
        Some(Balance::Paused)
    } else {
        None
    }
}

pub fn balance(mnt: &str, r: &mut dyn Run) -> Option<Balance> {
    // Its exit code is 1 while there is one: the words say it.
    let out = r.run("btrfs", &owned(&["balance", "status", mnt]), None);
    parse_balance(&out.stdout)
}

/// Which way a conversion goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// One disk to two copies on two disks.
    Both,
    /// Back to one disk: one copy of the files, two of the metadata
    /// (ADR 0055), as a new archive on one disk has it.
    One,
}

/// `btrfs balance` with what is left to convert (`soft` skips what is done,
/// so it can be started again at any time).
pub fn start_args(way: Way, background: bool, mnt: &str) -> Vec<String> {
    let mut a = owned(&["balance", "start"]);
    if background {
        a.push("--bg".into());
    }
    a.extend(match way {
        Way::Both => owned(&["-dconvert=raid1,soft", "-mconvert=raid1,soft"]),
        // Fewer copies than now: btrfs wants to hear that it is meant.
        Way::One => owned(&["-f", "-dconvert=single,soft", "-mconvert=dup,soft"]),
    });
    a.push(mnt.into());
    a
}

/// Start the conversion and pause it at once: from here on every new file
/// goes to both disks, and the copying itself waits.
pub fn hold(mnt: &str, r: &mut dyn Run) -> Result<()> {
    let out = r.run("btrfs", &start_args(Way::Both, true, mnt), None);
    if !out.ok {
        return Err(failed("btrfs balance start", &out));
    }
    // It begins in the background: ask until it is there.
    for _ in 0..50 {
        if balance(mnt, r) == Some(Balance::Running) {
            break;
        }
        r.run("sleep", &owned(&["0.1"]), None);
    }
    let out = r.run("btrfs", &owned(&["balance", "pause", mnt]), None);
    match (out.ok, balance(mnt, r)) {
        // Finished before the pause came: nothing was left to copy.
        (true, _) | (_, Some(Balance::Paused | Balance::None)) => Ok(()),
        _ => Err(failed("btrfs balance pause", &out)),
    }
}

/// Forget a conversion (before the way back). None there: nothing to do.
pub fn forget_balance(mnt: &str, r: &mut dyn Run) -> Result<()> {
    if balance(mnt, r) == Some(Balance::None) {
        return Ok(());
    }
    btrfs(r, &["balance", "cancel", mnt]).map(drop)
}

/// Make the empty partition `dev` a member of an encrypted pool: LUKS2 with
/// the pool key, opened as member `index`. Refused when it holds anything.
/// Returns the opened device.
pub fn lock_member(dev: &str, index: usize, key: &PoolKey, r: &mut dyn Run) -> Result<String> {
    pool::make_member(dev, index, key, r)
}

/// Add the member device `dev` (an open LUKS mapping, or the partition of an
/// unencrypted pool) to the pool at `mnt`. Nothing is copied yet. `-f`: a
/// try that a power cut ended may have left our own mark on it; the caller
/// has made sure that it is the partition made for this pool.
pub fn add(mnt: &str, dev: &str, r: &mut dyn Run) -> Result<()> {
    btrfs(r, &["device", "add", "-K", "-f", dev, mnt]).map(drop)
}

/// May the bare partition `dev` of an unencrypted pool still be taken into
/// the pool `fs_uuid`? A power cut came between preparing it and adding it,
/// and it may have been used elsewhere since: only an empty one, or one with
/// this pool's own mark, is ([`add`] writes over what is there).
pub fn may_join(dev: &str, fs_uuid: &str, r: &mut dyn Run) -> Result<()> {
    let ours = match pool::holds(r, dev, "TYPE", CODE)?.as_deref() {
        None => true,
        Some("btrfs") => {
            pool::holds(r, dev, "UUID", CODE)?.is_some_and(|u| u.eq_ignore_ascii_case(fs_uuid))
        }
        Some(_) => false,
    };
    ours.then_some(()).ok_or_else(|| HwError {
        code: CODE,
        detail: format!("{dev} holds something else now; it was not touched"),
    })
}

/// The pool is mounted as a copy under an id of its own ([`pool`]'s
/// `mount` says when): no disk can be added until it is opened again.
pub fn is_copy(fs_uuid: &str) -> bool {
    std::fs::read_to_string(format!("/sys/fs/btrfs/{fs_uuid}/temp_fsid"))
        .is_ok_and(|v| v.trim() != "0")
        || !std::path::Path::new(&format!("/sys/fs/btrfs/{fs_uuid}")).is_dir()
}

/// Take the disk `id` out of the pool. Only once nothing is kept twice:
/// btrfs refuses before that.
pub fn remove(mnt: &str, id: u64, r: &mut dyn Run) -> Result<()> {
    btrfs(r, &["device", "remove", &id.to_string(), mnt]).map(drop)
}

/// Free whole pieces of the first disk by packing half empty ones, so that
/// the conversion has a place to work (at most `limit` pieces of 1 GiB).
pub fn pack(mnt: &str, r: &mut dyn Run) -> Result<()> {
    btrfs(
        r,
        &[
            "balance",
            "start",
            "-dusage=60,limit=10",
            "-musage=30,limit=2",
            mnt,
        ],
    )
    .map(drop)
}

/// Take our file system's mark off a partition that left the pool, so it is
/// never taken for a part of it again. Its contents stay.
pub fn unmark(dev: &str, r: &mut dyn Run) -> Result<()> {
    let out = r.run("wipefs", &owned(&["-a", "-t", "btrfs", dev]), None);
    if out.ok {
        Ok(())
    } else {
        Err(failed("wipefs", &out))
    }
}

/// Untouched room the first disk needs for the conversion to work in: one
/// piece of files, one of metadata and one spare. Small disks have small
/// pieces.
pub fn room_to_work(first_size: u64) -> u64 {
    (3 * GIB).min(first_size / 10)
}

/// What the new disk must hold at least: everything there is now, and some
/// room, or the archive would be full the moment it is done.
pub fn needed(used: u64) -> u64 {
    used + used / 20 + GIB.max(used / 100)
}

/// What to do now with a disk being added or taken away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Wait,
    /// The new disk is not in the pool yet (a restart in between): add it.
    Join,
    /// Begin the conversion, or go on with it.
    Start,
    Resume,
    /// Other work first, or the new disk is away: pause, keep the place.
    Pause,
    /// No conversion exists and none may work now: start and pause one, so
    /// that new files go to both disks ([`hold`]).
    Hold,
    /// Close and open the archive: the new disk was away and is back, or
    /// the pool was opened without it.
    Reopen,
    /// Everything is on both disks (or back on one): write it down.
    Finish,
}

/// The facts [`next`] decides from.
#[derive(Debug, Clone, Copy)]
pub struct Facts {
    pub way: Way,
    /// Disks in the pool now, missing ones too.
    pub disks: usize,
    pub kept: Kept,
    pub balance: Balance,
    /// The new disk is connected.
    pub here: bool,
    /// It was away since the pool was opened, or the pool was opened
    /// without it: btrfs does not take it back by itself.
    pub lost: bool,
    /// It was opened again already since it came back, and is still lost.
    pub reopened: bool,
    /// Copying may work now: nothing else does, and no trouble waits for
    /// the person.
    pub may_work: bool,
    /// Something of ours uses the archive (a job, switching off): never
    /// close it now.
    pub working: bool,
}

pub fn next(f: Facts) -> Step {
    match f.way {
        Way::Both => next_both(f),
        Way::One => next_one(f),
    }
}

fn next_both(f: Facts) -> Step {
    if !f.here || f.lost {
        // Copying onto a disk that is not there would only look finished.
        return if f.balance == Balance::Running {
            Step::Pause
        } else if f.here && !f.working && !f.reopened {
            Step::Reopen
        } else {
            Step::Wait
        };
    }
    if f.disks < 2 {
        return if f.working { Step::Wait } else { Step::Join };
    }
    match f.balance {
        Balance::Running if f.may_work => Step::Wait,
        Balance::Running => Step::Pause,
        Balance::None if f.kept.mirrored() => Step::Finish,
        Balance::None if f.may_work => Step::Start,
        Balance::None => Step::Hold,
        Balance::Paused if f.may_work => Step::Resume,
        Balance::Paused => Step::Wait,
    }
}

/// Going back: the new disk is left out from the start, so nothing depends
/// on it. Any conversion still there is the old one to both disks; it is
/// forgotten before (`diskadd`).
fn next_one(f: Facts) -> Step {
    if f.disks < 2 {
        return Step::Finish;
    }
    match f.balance {
        Balance::Running if f.may_work => Step::Wait,
        Balance::Running => Step::Pause,
        Balance::None if f.kept.single() => Step::Finish,
        Balance::None if f.may_work => Step::Start,
        Balance::Paused if f.may_work => Step::Resume,
        _ => Step::Wait,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1 << 30;

    #[test]
    fn what_is_on_both_disks_is_read_from_btrfs() {
        let half = "Data, single: total=8388608, used=3000\n\
                    Data, RAID1: total=1073741824, used=1000\n\
                    System, RAID1: total=8388608, used=16384\n\
                    Metadata, DUP: total=1073741824, used=0\n\
                    GlobalReserve, single: total=3407872, used=0\n";
        let k = parse_kept(half).unwrap();
        assert_eq!((k.both, k.one), (17384, 3000));
        assert!(!k.mirrored() && !k.single());
        assert_eq!(k.percent(), 85);

        let done = "Data, RAID1: total=1, used=1\nSystem, RAID1: total=1, used=1\n\
                    Metadata, RAID1: total=1, used=1\nGlobalReserve, single: total=9, used=0\n";
        let k = parse_kept(done).unwrap();
        assert!(k.mirrored());
        assert_eq!(k.percent(), 100);
        let one = "Data, single: total=1, used=1\nSystem, DUP: total=1, used=1\n\
                   Metadata, DUP: total=1, used=1\n";
        assert!(parse_kept(one).unwrap().single());
        // Words nobody expected decide nothing.
        assert_eq!(parse_kept(""), None);
        assert_eq!(parse_kept("Data, single: total=x, used=1"), None);
        assert_eq!(parse_kept("Data, RAID1: total=1, used=1\n"), None);
    }

    /// An empty single piece still open for new files is not "finished".
    #[test]
    fn it_is_a_mirror_only_without_any_single_piece() {
        let k = Kept {
            both: 10,
            one: 0,
            one_room: GIB,
            both_room: GIB,
        };
        assert!(!k.mirrored());
        assert_eq!(k.percent(), 99);
        assert!(!Kept::default().mirrored() && !Kept::default().single());
    }

    #[test]
    fn the_disks_and_a_missing_one_are_read() {
        let two = "Label: 'alp-pool'  uuid: x\n\
                   \tTotal devices 2 FS bytes used 147456\n\
                   \tdevid    1 size 3000 used 2000 path /dev/loop0\n\
                   \tdevid    2 size 4000 used 100 path /dev/loop1\n";
        let d = parse_devices(two).unwrap();
        assert_eq!(d[1].id, 2);
        assert_eq!(d[0].taken, 2000);
        assert_eq!(d[1].path.as_deref(), Some("/dev/loop1"));
        let gone = two.replace("path /dev/loop1", "path /dev/loop1 MISSING");
        assert_eq!(parse_devices(&gone).unwrap()[1].path, None);
        let gone = two.replace(
            "size 4000 used 100 path /dev/loop1",
            "size 0 used 0 path  MISSING",
        );
        assert_eq!(parse_devices(&gone).unwrap()[1].path, None);
        // One line short: never half an answer.
        assert_eq!(
            parse_devices(&two.replace("devid    2", "other    2")),
            None
        );
    }

    #[test]
    fn the_conversion_is_read() {
        let is = parse_balance;
        assert_eq!(
            is("No balance found on '/run/alp/pool'\n"),
            Some(Balance::None)
        );
        assert_eq!(
            is("Balance on '/run/alp/pool' is running\n0 out of about 3 chunks"),
            Some(Balance::Running)
        );
        assert_eq!(
            is("Balance on '/run/alp/pool' is running, pause requested\n"),
            Some(Balance::Running)
        );
        assert_eq!(
            is("Balance on '/run/alp/pool' is paused\n1 out of"),
            Some(Balance::Paused)
        );
        assert_eq!(is(""), None);
        assert_eq!(is("ERROR: something"), None);
    }

    #[test]
    fn only_the_new_disks_errors_count() {
        let devs = |d: &[&str]| d.iter().map(|d| d.to_string()).collect::<Vec<_>>();
        let read =
            "[/dev/a].read_io_errs    0\n[/dev/a].corruption_errs  0\n[/dev/ab].read_io_errs  7\n";
        assert!(!any_error_of(read, &devs(&["/dev/a"])));
        assert!(any_error_of(read, &devs(&["/dev/a", "/dev/ab"])));
        let stats = "[/dev/a].write_io_errs    3\n[/dev/a].flush_io_errs    0\n\
                     [/dev/b].write_io_errs    2\n[/dev/b].flush_io_errs    1\n";
        assert_eq!(errors_of(stats, "/dev/b"), 3);
        assert_eq!(errors_of(stats, "/dev/c"), 0);
    }

    #[test]
    fn a_disk_must_hold_what_is_there_and_some_more() {
        assert_eq!(needed(0), GIB);
        assert_eq!(needed(100 * GIB), 106 * GIB);
        assert_eq!(room_to_work(4000 * GIB), 3 * GIB);
        assert_eq!(room_to_work(10 * GIB), GIB);
    }

    fn both(balance: Balance) -> Facts {
        Facts {
            way: Way::Both,
            disks: 2,
            kept: Kept {
                both: 1,
                one: 1,
                one_room: 1,
                both_room: 1,
            },
            balance,
            here: true,
            lost: false,
            reopened: false,
            may_work: true,
            working: false,
        }
    }

    const ALL: [Balance; 3] = [Balance::None, Balance::Running, Balance::Paused];
    const MIRROR: Kept = Kept {
        both: 1,
        one: 0,
        one_room: 0,
        both_room: 1,
    };

    #[test]
    fn copying_starts_goes_on_and_ends() {
        let f = |b| next(both(b));
        assert_eq!(f(Balance::None), Step::Start);
        assert_eq!(f(Balance::Running), Step::Wait);
        assert_eq!(f(Balance::Paused), Step::Resume);
        let done = |b| Facts {
            kept: MIRROR,
            ..both(b)
        };
        assert_eq!(next(done(Balance::None)), Step::Finish);
        assert_eq!(next(done(Balance::Running)), Step::Wait);
    }

    /// New files go to both disks only while a conversion is there: without
    /// one the pool is never left alone, whatever keeps copying from working.
    #[test]
    fn a_conversion_is_always_there() {
        for working in [false, true] {
            let f = Facts {
                may_work: false,
                working,
                ..both(Balance::None)
            };
            assert_eq!(next(f), Step::Hold);
            let f = Facts {
                balance: Balance::Running,
                ..f
            };
            assert_eq!(next(f), Step::Pause);
        }
    }

    /// A disk that is away, or was, gets nothing and is never called done.
    #[test]
    fn a_disk_that_was_away_is_never_finished() {
        for b in ALL {
            for (here, lost) in [(false, true), (false, false), (true, true)] {
                for working in [false, true] {
                    for reopened in [false, true] {
                        let s = next(Facts {
                            kept: MIRROR,
                            here,
                            lost,
                            working,
                            reopened,
                            ..both(b)
                        });
                        assert!(matches!(s, Step::Pause | Step::Wait | Step::Reopen));
                        if working || reopened || !here {
                            assert_ne!(s, Step::Reopen);
                        }
                    }
                }
            }
        }
        let back = Facts {
            lost: true,
            ..both(Balance::Paused)
        };
        assert_eq!(next(back), Step::Reopen);
    }

    #[test]
    fn a_disk_that_btrfs_does_not_count_yet_joins() {
        let f = Facts {
            disks: 1,
            ..both(Balance::None)
        };
        assert_eq!(next(f), Step::Join);
        assert_eq!(next(Facts { working: true, ..f }), Step::Wait);
    }

    /// `blkid` with these answers for TYPE and UUID; exit 8 for "bad".
    struct Probe(&'static str, &'static str);

    impl Run for Probe {
        fn run(&mut self, program: &str, args: &[String], _: Option<&[u8]>) -> Out {
            if program == "dd" {
                // The empty one is read too: "" can, "sick" cannot.
                return Out {
                    ok: self.1 != "sick",
                    code: Some(i32::from(self.1 == "sick")),
                    stdout: String::new(),
                    stderr: String::new(),
                };
            }
            assert_eq!(program, "blkid", "nothing else may run");
            let said = if args.iter().any(|a| a == "TYPE") {
                self.0
            } else {
                self.1
            };
            Out {
                ok: !said.is_empty() && said != "bad",
                code: Some(if said == "bad" { 8 } else { 2 }),
                stdout: if said == "bad" { "" } else { said }.into(),
                stderr: if said == "bad" { "ambivalent" } else { "" }.into(),
            }
        }
    }

    /// Used on another computer between a power cut and the next start:
    /// somebody's files, never written over.
    #[test]
    fn a_disk_with_something_else_on_it_does_not_join() {
        let may = |t, u| may_join("/dev/x1", "AB-12", &mut Probe(t, u)).is_ok();
        assert!(may("", ""));
        assert!(!may("", "sick"));
        assert!(may("btrfs", "ab-12"));
        assert!(!may("btrfs", "cd-34"));
        assert!(!may("exfat", "ab-12"));
        assert!(!may("bad", ""));
        assert!(!may("btrfs", "bad"));
    }

    #[test]
    fn the_way_back_ends_with_one_disk() {
        let f = Facts {
            way: Way::One,
            here: false,
            ..both(Balance::None)
        };
        assert_eq!(next(f), Step::Start);
        let single = Kept {
            both: 0,
            one: 1,
            one_room: 1,
            both_room: 0,
        };
        assert_eq!(next(Facts { kept: single, ..f }), Step::Finish);
        assert_eq!(
            next(Facts {
                may_work: false,
                ..f
            }),
            Step::Wait
        );
        // The disk is out already, only the record was not written.
        assert_eq!(next(Facts { disks: 1, ..f }), Step::Finish);
    }
}
