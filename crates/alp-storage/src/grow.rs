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
//!
//! **Replacing a broken disk of a mirror** (ADR 0068, [`Way::Replace`]) is
//! the same with other pieces: the disk that is left holds everything, the
//! new one joins it, and what was on the lost one is moved to the two
//! ([`move_off`]). A piece that was on the lost disk has room left, so a new
//! file can still go there and be kept once until the piece is moved.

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
    /// Room for metadata that is not kept twice on one disk: as `raid1`, or
    /// once (a mirror that is written to with a disk missing sets that
    /// aside).
    pub meta_left: u64,
}

impl Kept {
    pub fn all(&self) -> u64 {
        self.both + self.one
    }

    /// Everything is on both disks, and so is every place for new files.
    pub fn mirrored(&self) -> bool {
        self.one_room == 0 && self.both_room > 0
    }

    /// Nothing is kept as `raid1` any more, and the metadata twice.
    pub fn single(&self) -> bool {
        self.both_room == 0 && self.one_room > 0 && self.meta_left == 0
    }

    /// `df` calls everything `raid1` while a disk is replaced. Of `taken`
    /// bytes on the disk that is left, the second copy of `left` was on a
    /// disk that is gone.
    pub fn without(&self, left: u64, taken: u64) -> Self {
        let all = u128::from(self.all());
        let one = all * u128::from(left.min(taken)) / u128::from(taken.max(1));
        let one = u64::try_from(one).unwrap_or(u64::MAX);
        Self {
            both: self.all() - one,
            one,
            one_room: self.one_room + left,
            ..*self
        }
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
        if kind != "Data" && !profile.eq_ignore_ascii_case("dup") {
            k.meta_left += total;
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

/// `btrfs device usage --raw`. Unlike [`parse_devices`] it knows the size of
/// a disk that is missing, and what is still kept on it. `None`: not that.
pub fn parse_usage(text: &str) -> Option<Vec<Device>> {
    let mut list: Vec<Device> = Vec::new();
    for line in text.lines() {
        if let Some((path, id)) = line.split_once(", ID: ") {
            list.push(Device {
                id: id.trim().parse().ok()?,
                size: 0,
                taken: 0,
                path: path.starts_with('/').then(|| path.to_string()),
            });
            continue;
        }
        let Some((what, n)) = line.trim().split_once(':') else {
            continue;
        };
        let d = list.last_mut()?;
        // "Data,RAID1", "Unallocated"; "Device size" is 0 for a missing one.
        if what.contains(',') || what == "Unallocated" {
            let n: u64 = n.trim().parse().ok()?;
            d.size += n;
            if what != "Unallocated" {
                d.taken += n;
            }
        }
    }
    (!list.is_empty()).then_some(list)
}

pub fn usage(mnt: &str, r: &mut dyn Run) -> Result<Vec<Device>> {
    let out = btrfs(r, &["device", "usage", "--raw", mnt])?;
    parse_usage(&out).ok_or_else(|| HwError {
        code: CODE,
        detail: "btrfs device usage said something else than expected".into(),
    })
}

/// Do both names stand for one device (`/dev/mapper/x`, `/dev/dm-1`)?
pub fn same_dev(a: &str, b: &str) -> bool {
    let real = |p: &str| std::fs::canonicalize(p).unwrap_or_else(|_| p.into());
    a == b || real(a) == real(b)
}

/// The disk of the pool at `dev`.
pub fn at<'a>(list: &'a [Device], dev: &str) -> Option<&'a Device> {
    list.iter()
        .find(|d| d.path.as_deref().is_some_and(|p| same_dev(p, dev)))
}

/// The disks of the pool that are none of `ours`: the lost one, a new one
/// that broke before it had everything. Not by "missing": btrfs takes that
/// back when a disk is plugged in again, and still does not use it.
pub fn strays<'a>(list: &'a [Device], ours: &[String]) -> Vec<&'a Device> {
    list.iter()
        .filter(|d| {
            !ours
                .iter()
                .any(|o| d.path.as_deref().is_some_and(|p| same_dev(p, o)))
        })
        .collect()
}

/// Errors btrfs counted on the disk at `path` while writing to it (kept on
/// the disks over a restart): it may lack what the other disk has.
pub fn errors_of(stats: &str, path: &str) -> Option<u64> {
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
    (out.ok || out.code == Some(64))
        .then(|| errors_of(&out.stdout, path))
        .flatten()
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

/// Set the error counters of every disk to zero, one that is gone apart, for
/// good: by itself btrfs keeps the zeros in memory until something else is
/// written, and after a close without that the old counts are back.
pub fn clear_errors(mnt: &str, r: &mut dyn Run) -> Result<()> {
    for dev in devices(mnt, r)?.iter().filter_map(|d| d.path.as_deref()) {
        btrfs(r, &["device", "stats", "-z", dev])?;
    }
    let out = r.run("touch", &owned(&[mnt]), None);
    if !out.ok {
        return Err(failed("touch", &out));
    }
    btrfs(r, &["filesystem", "sync", mnt]).map(drop)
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
    /// Back to one disk ([`to_one`]).
    One,
    /// From a disk that is gone to a new one ([`move_off`]).
    Replace,
}

/// `btrfs balance` with what is not on both disks yet (`soft` skips what is
/// done, so it can be started again at any time).
pub fn start_args(background: bool, mnt: &str) -> Vec<String> {
    let mut a = owned(&["balance", "start"]);
    if background {
        a.push("--bg".into());
    }
    a.extend(owned(&["-dconvert=raid1,soft", "-mconvert=raid1,soft"]));
    a.push(mnt.into());
    a
}

/// `btrfs balance` that moves the pieces of one kind (`d`ata or `m`etadata)
/// off the disk `id`, only those that begin before `below` when it is given.
fn move_args(kind: &str, id: u64, below: Option<u64>, mnt: &str) -> Vec<String> {
    let only = below.map_or_else(String::new, |n| format!(",vrange=0..{n}"));
    let mut a = owned(&["balance", "start"]);
    a.push(format!("-{kind}devid={id}{only}"));
    a.push(mnt.into());
    a
}

/// `btrfs inspect-internal list-chunks --raw`: where the last piece of the
/// kind begins that is on the disk `id`, before `below`. A balance works
/// from the last piece to the first, so that is the one it stopped at.
fn last_piece(text: &str, id: u64, kind: &str, below: Option<u64>) -> Option<u64> {
    let of = |t: &str| match t.split('/').next() {
        Some("Data") => "d",
        Some("Metadata" | "System") => "m",
        _ => "",
    };
    text.lines()
        .filter_map(|l| {
            // Devid PNumber Type/profile PStart Length PEnd LNumber LStart Usage%
            let w: Vec<&str> = l.split_whitespace().collect();
            let mine = w.first()?.parse() == Ok(id) && of(w.get(2)?) == kind;
            mine.then(|| w.get(7)?.parse().ok())?
        })
        .filter(|at| below.is_none_or(|b| *at < b))
        .max()
}

/// Paused or canceled because somebody asked for it: nothing went wrong.
pub fn by_user(out: &Out) -> bool {
    out.stderr.contains("by user") || out.stdout.contains("by user")
}

/// Move everything that was kept on the disks `ids` too, to the disks the
/// pool has now. Each piece is on both of those before the old place is let
/// go, so the disk that is left has everything at any moment.
///
/// The metadata first: with little room, files moved before it took the last
/// piece, btrfs then had none for the metadata and made the pool read-only
/// (kernel 7.0, 800 MB disks, three times of three).
///
/// A piece that cannot be read is left behind and the rest goes on; the
/// error comes at the end. `Ok(false)`: paused.
pub fn move_off(mnt: &str, ids: &[u64], r: &mut dyn Run) -> Result<bool> {
    let mut unreadable = None;
    for kind in ["m", "d"] {
        for id in ids {
            let mut below = None;
            loop {
                let out = r.run("btrfs", &move_args(kind, *id, below, mnt), None);
                if by_user(&out) {
                    return Ok(false);
                }
                if out.ok {
                    break;
                }
                let why = failed("btrfs balance start", &out);
                if !out.stderr.contains("Input/output error") {
                    return Err(why);
                }
                unreadable = Some(why);
                let list = btrfs(r, &["inspect-internal", "list-chunks", "--raw", mnt])?;
                below = last_piece(&list, *id, kind, below);
                if below.is_none_or(|b| b == 0) {
                    break;
                }
            }
        }
    }
    unreadable.map_or(Ok(true), Err)
}

/// Back to one disk: one copy of the files, two of the metadata (ADR 0055),
/// as a new archive on one disk has it. Can be started again at any time.
///
/// The metadata first and alone, and only with room for its second copy: in
/// one go, the files took the last piece on an almost full disk, the metadata
/// found none, and btrfs made the pool read-only (kernel 7.0, 1 and 3 GB
/// disks, twelve times of twelve).
///
/// `Ok(false)`: paused.
pub fn to_one(mnt: &str, first: &str, r: &mut dyn Run) -> Result<bool> {
    for step in ["-mconvert=dup,soft", "-dconvert=single,soft"] {
        let left = kept(mnt, r)?.meta_left;
        let want = |size: u64| match left {
            0 => room_to_work(size),
            // On a small disk a piece is a tenth of it, twice for metadata.
            n => (3 * GIB).min(size / 10 * 3) + n,
        };
        if !room_for(mnt, first, want, r)? {
            return Err(HwError {
                code: CODE,
                detail: "No space left to work on the first disk".into(),
            });
        }
        // `-f`: fewer copies than now, btrfs wants to hear that it is meant.
        let out = r.run(
            "btrfs",
            &owned(&["balance", "start", "-f", step, mnt]),
            None,
        );
        if by_user(&out) {
            return Ok(false);
        }
        if !out.ok {
            return Err(failed("btrfs balance start", &out));
        }
    }
    Ok(true)
}

/// Is there room to work in on the disk that holds everything? A disk that
/// was full once has none, though files were deleted since: half empty
/// pieces are packed first.
pub fn make_room(mnt: &str, first: &str, r: &mut dyn Run) -> Result<bool> {
    room_for(mnt, first, room_to_work, r)
}

fn room_for(mnt: &str, first: &str, want: impl Fn(u64) -> u64, r: &mut dyn Run) -> Result<bool> {
    let room = |r: &mut dyn Run| -> Result<bool> {
        let list = usage(mnt, r)?;
        let d = at(&list, first).ok_or_else(|| HwError {
            code: CODE,
            detail: "the archive's disk was not found".into(),
        })?;
        Ok(d.size - d.taken >= want(d.size))
    };
    if room(r)? {
        return Ok(true);
    }
    // Best effort: what counts is the room afterwards.
    if let Err(e) = pack(mnt, r) {
        eprintln!("ALP-OS: {e}");
    }
    room(r)
}

/// Start the conversion and pause it at once: from here on every new file
/// goes to both disks, and the copying itself waits.
pub fn hold(mnt: &str, r: &mut dyn Run) -> Result<()> {
    let out = r.run("btrfs", &start_args(true, mnt), None);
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
///
/// Only pieces with files: on a full disk, moving the metadata made btrfs
/// stop all writing (kernel 7.0). `..10`, not `10`: the kernel reads that as
/// "at least 10" too, and does nothing on an archive with fewer pieces.
pub fn pack(mnt: &str, r: &mut dyn Run) -> Result<()> {
    btrfs(r, &["balance", "start", "-dusage=60,limit=..10", mnt]).map(drop)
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
    /// Nothing is kept on the lost disk any more: out of the pool with it.
    Drop,
    /// Everything is on both disks (or back on one): write it down.
    Finish,
}

/// The facts [`next`] decides from.
#[derive(Debug, Clone, Copy)]
pub struct Facts {
    pub way: Way,
    /// Disks in the pool now, missing ones too. While one is replaced: how
    /// many of the two that stay.
    pub disks: usize,
    /// Bytes still kept on a disk that is gone ([`strays`]); `None`: there is
    /// no such disk in the pool.
    pub leaving: Option<u64>,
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
        Way::Replace => next_replace(f),
    }
}

/// The new disk is away, or was: copying onto a disk that is not there would
/// only look finished.
fn next_away(f: Facts) -> Step {
    if f.balance == Balance::Running {
        Step::Pause
    } else if f.here && !f.working && !f.reopened {
        Step::Reopen
    } else {
        Step::Wait
    }
}

/// Never [`Step::Resume`]: btrfs goes on with a filter of its own then
/// (`usage=90`) and leaves full pieces behind without a word. Starting again
/// skips what is moved. Never [`Step::Hold`] either: with both disks there,
/// the kernel sets new pieces aside on both without a conversion.
fn next_replace(f: Facts) -> Step {
    // It joins where the pool is opened, before anything else can write.
    if !f.here || f.lost || f.disks < 2 {
        return next_away(f);
    }
    match (f.balance, f.leaving) {
        (Balance::Running, _) if f.may_work => Step::Wait,
        (Balance::Running, _) => Step::Pause,
        (_, Some(0)) if !f.working => Step::Drop,
        (Balance::None, None) if f.kept.mirrored() => Step::Finish,
        _ if f.may_work => Step::Start,
        _ => Step::Wait,
    }
}

fn next_both(f: Facts) -> Step {
    if !f.here || f.lost {
        return next_away(f);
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
        // Written while a disk was missing: some of the metadata once.
        let once = format!("{one}Metadata, single: total=1, used=1\n");
        assert!(!parse_kept(&once).unwrap().single());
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
            meta_left: 0,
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
        assert_eq!(errors_of(stats, "/dev/b"), Some(3));
        assert_eq!(errors_of(stats, "/dev/c"), None);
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
            leaving: None,
            kept: Kept {
                both: 1,
                one: 1,
                one_room: 1,
                both_room: 1,
                meta_left: 0,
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
        meta_left: 0,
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

    fn replacing(balance: Balance, leaving: Option<u64>) -> Facts {
        Facts {
            way: Way::Replace,
            leaving,
            kept: if leaving.is_some() {
                both(balance).kept
            } else {
                MIRROR
            },
            ..both(balance)
        }
    }

    #[test]
    fn a_replacement_moves_drops_the_lost_disk_and_ends() {
        let f = |b, l| next(replacing(b, l));
        assert_eq!(f(Balance::None, Some(9)), Step::Start);
        assert_eq!(f(Balance::Paused, Some(9)), Step::Start);
        assert_eq!(f(Balance::Running, Some(9)), Step::Wait);
        assert_eq!(f(Balance::None, Some(0)), Step::Drop);
        assert_eq!(f(Balance::Paused, Some(0)), Step::Drop);
        assert_eq!(f(Balance::None, None), Step::Finish);
        // Pieces written before the new disk joined.
        let single = Facts {
            kept: both(Balance::None).kept,
            ..replacing(Balance::None, None)
        };
        assert_eq!(next(single), Step::Start);
        // Not in the pool although the archive is open.
        let out = Facts {
            disks: 1,
            ..replacing(Balance::None, Some(9))
        };
        assert_eq!(next(out), Step::Reopen);
    }

    /// Over every state: it never goes on by `resume` (btrfs would skip full
    /// pieces), never works while it should not, and never ends early.
    #[test]
    fn a_replacement_in_any_state() {
        for b in ALL {
            for leaving in [None, Some(0), Some(9)] {
                for n in 0..64u8 {
                    let on = |i: u8| n & (1 << i) != 0;
                    let f = Facts {
                        here: on(0),
                        lost: on(1),
                        reopened: on(2),
                        may_work: on(3),
                        working: on(4),
                        disks: if on(5) { 2 } else { 1 },
                        ..replacing(b, leaving)
                    };
                    let s = next(f);
                    assert!(
                        !matches!(s, Step::Resume | Step::Hold | Step::Join),
                        "{f:?}"
                    );
                    if !(f.here && !f.lost && f.disks == 2) {
                        assert!(matches!(s, Step::Pause | Step::Wait | Step::Reopen));
                    }
                    if s == Step::Start {
                        assert!(f.may_work && b != Balance::Running, "{f:?}");
                    }
                    if s == Step::Drop {
                        assert!(leaving == Some(0) && !f.working, "{f:?}");
                    }
                    if s == Step::Finish {
                        assert!(leaving.is_none() && b == Balance::None, "{f:?}");
                    }
                    if b == Balance::Running && !f.may_work {
                        assert_eq!(s, Step::Pause, "{f:?}");
                    }
                }
            }
        }
    }

    const USAGE: &str = "missing, ID: 1\n   Device size:                   0\n\
        \x20  Device slack:                  0\n   Data,RAID1:            100\n\
        \x20  Metadata,RAID1:        20\n   System,RAID1:            3\n   Unallocated:          877\n\n\
        /dev/loop1, ID: 3\n   Device size:          500\n   Data,single:            7\n   Unallocated:           493\n\n";

    #[test]
    fn the_size_and_the_rest_on_a_lost_disk_are_known() {
        let l = parse_usage(USAGE).unwrap();
        assert_eq!((l[0].id, l[0].size, l[0].taken), (1, 1000, 123));
        assert_eq!(l[0].path, None);
        assert_eq!((l[1].id, l[1].size, l[1].taken), (3, 500, 7));
        assert_eq!(parse_usage(""), None);
        assert_eq!(parse_usage(&USAGE.replace("877", "much")), None);
        // The lost one is not ours, plugged in again or not.
        let ours = ["/dev/loop1".to_string()];
        let ids = |l: &[Device]| strays(l, &ours).iter().map(|d| d.id).collect::<Vec<_>>();
        assert_eq!(ids(&l), [1]);
        let back = parse_usage(&USAGE.replace("missing, ID", "/dev/loop0, ID")).unwrap();
        assert_eq!(ids(&back), [1]);
        assert_eq!(at(&l, "/dev/loop1").unwrap().id, 3);
        let k = Kept {
            both: 1000,
            ..MIRROR
        };
        assert_eq!(k.without(25, 100).percent(), 75);
        assert_eq!(k.without(0, 0).one, 0);
    }

    /// `btrfs balance` that fails at the pieces in `bad`.
    #[derive(Default)]
    struct Moves {
        /// Kind, disk, where it begins.
        pieces: Vec<(char, u64, u64)>,
        bad: Vec<u64>,
        no_room: bool,
        pause: bool,
        seen: Vec<String>,
    }

    impl Run for Moves {
        fn run(&mut self, _: &str, args: &[String], _: Option<&[u8]>) -> Out {
            let out = |ok, stdout: String, stderr: &str| Out {
                ok,
                code: Some(i32::from(!ok)),
                stdout,
                stderr: stderr.into(),
            };
            if args[1] == "list-chunks" {
                let line = |(k, id, at): &(char, u64, u64)| {
                    let k = if *k == 'd' { "Data" } else { "Metadata" };
                    format!("{id} 1 {k}/RAID1 1 1 1 1 {at} 9.0\n")
                };
                return out(true, self.pieces.iter().map(line).collect(), "");
            }
            let what = args[2].clone();
            self.seen.push(what.clone());
            if self.pause {
                // Its exit code says nothing about it.
                return out(true, String::new(), "balance paused by user");
            }
            if self.no_room {
                return out(false, String::new(), "ERROR: No space left on device");
            }
            let kind = what.chars().nth(1).unwrap();
            let (id, below): (u64, u64) = match what[8..].split_once(",vrange=0..") {
                Some((id, b)) => (id.parse().unwrap(), b.parse().unwrap()),
                None => (what[8..].parse().unwrap(), u64::MAX),
            };
            self.pieces.sort_by_key(|p| std::cmp::Reverse(p.2));
            while let Some(i) = self
                .pieces
                .iter()
                .position(|p| p.0 == kind && p.1 == id && p.2 < below)
            {
                if self.bad.contains(&self.pieces[i].2) {
                    return out(false, String::new(), "ERROR: x: Input/output error");
                }
                self.pieces.remove(i);
            }
            out(true, String::new(), "")
        }
    }

    #[test]
    fn metadata_moves_first_and_one_bad_piece_does_not_stop_the_rest() {
        let pieces = vec![
            ('d', 1, 10),
            ('m', 1, 20),
            ('d', 1, 30),
            ('d', 1, 40),
            ('d', 2, 50),
        ];
        let mut r = Moves {
            pieces: pieces.clone(),
            ..Moves::default()
        };
        assert!(move_off("/m", &[1, 2], &mut r).unwrap());
        assert_eq!(r.seen, ["-mdevid=1", "-mdevid=2", "-ddevid=1", "-ddevid=2"]);
        assert!(r.pieces.is_empty());

        let mut r = Moves {
            pieces: pieces.clone(),
            bad: vec![40, 10],
            ..Moves::default()
        };
        let e = move_off("/m", &[1], &mut r).unwrap_err();
        assert!(e.detail.contains("Input/output error"), "{e}");
        assert_eq!(r.pieces, [('d', 2, 50), ('d', 1, 40), ('d', 1, 10)]);
        let ways = [
            "-mdevid=1",
            "-ddevid=1",
            "-ddevid=1,vrange=0..40",
            "-ddevid=1,vrange=0..10",
        ];
        assert_eq!(r.seen, ways);

        // No room, or paused: nothing more is begun.
        for (no_room, pause) in [(true, false), (false, true)] {
            let mut r = Moves {
                pieces: pieces.clone(),
                no_room,
                pause,
                ..Moves::default()
            };
            assert_eq!(move_off("/m", &[1], &mut r).ok(), pause.then_some(false));
            assert_eq!(r.seen, ["-mdevid=1"]);
        }
    }

    /// A disk of 100 GiB, half converted: `free` GiB untouched, 4 GiB of
    /// metadata as `raid1` until it is converted.
    struct Back {
        free: u64,
        pause: bool,
        seen: Vec<String>,
    }

    impl Run for Back {
        fn run(&mut self, _: &str, args: &[String], _: Option<&[u8]>) -> Out {
            let meta = !self.seen.iter().any(|s| s.starts_with("-m"));
            let mut stderr = "";
            let stdout = match args[1].as_str() {
                "df" => format!(
                    "Data, RAID1: total={GIB}, used=1\nMetadata, {}: total={}, used=1\n",
                    if meta { "RAID1" } else { "DUP" },
                    4 * GIB
                ),
                "usage" => format!(
                    "/dev/a, ID: 1\n   Device size: {}\n   Data,RAID1: {}\n   Unallocated: {}\n",
                    100 * GIB,
                    (100 - self.free) * GIB,
                    self.free * GIB
                ),
                _ => {
                    self.seen.push(args[args.len() - 2].clone());
                    stderr = if self.pause { "paused by user" } else { "" };
                    String::new()
                }
            };
            Out {
                ok: true,
                code: Some(0),
                stdout,
                stderr: stderr.into(),
            }
        }
    }

    #[test]
    fn back_to_one_disk_the_metadata_goes_first_and_only_with_room_for_it() {
        let go = |free, pause| {
            let mut r = Back {
                free,
                pause,
                seen: Vec::new(),
            };
            let how = to_one("/m", "/dev/a", &mut r).map_err(|e| e.detail);
            (how, r.seen)
        };
        let (meta, data) = ("-mconvert=dup,soft", "-dconvert=single,soft");
        assert_eq!(go(7, false), (Ok(true), vec![meta.into(), data.into()]));
        assert_eq!(go(7, true), (Ok(false), vec![meta.into()]));
        // 3 to work in is not enough: the metadata needs 4 more.
        let (how, seen) = go(6, false);
        assert!(how.unwrap_err().contains("No space left"));
        assert_eq!(seen, ["-dusage=60,limit=..10"]);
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
            meta_left: 0,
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
