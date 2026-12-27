// SPDX-License-Identifier: AGPL-3.0-or-later
//! The data pool: one LUKS2 container per member, Btrfs across them
//! (spec block 4; plan `docs/plans/0.2.8-first-start.md`).
//!
//! `create` is resumable: every step first looks whether it already
//! happened (LUKS header with our label, open mapping, Btrfs with our
//! label, subvolume), so a restart in the middle continues instead of
//! starting over, and nothing that exists is ever formatted again.
//! `open` never mounts a pool with a missing member read-write.
//!
//! The pool key reaches `cryptsetup` only on stdin (`--key-file=-`), from a
//! buffer that is wiped after use; never in argv, a file or a log.

use alp_crypto::hide::{HIDDEN, hide_bytes};
use alp_crypto::keys::PoolKey;
use alp_hw::{HwError, PoolId, PoolPlan, Result};
use zeroize::Zeroizing;

use crate::{grow, whole};

/// Mapper names: `/dev/mapper/alp-pool-<n>`, n = member index.
pub const MAPPER_PREFIX: &str = "alp-pool-";
/// LUKS2 label and Btrfs label of every pool.
pub const LABEL: &str = "alp-pool";
/// Subvolumes made at creation (`@immich`: Immich's database and
/// thumbnails, which outgrow any fixed partition on tens of TB).
pub const SUBVOLUMES: [&str; 3] = ["@archive", "@immich", "@snapshots"];

pub const CODE_CREATE: &str = "ALP-STO-008";
pub const CODE_OPEN: &str = "ALP-STO-005";

/// What a command returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Out {
    pub ok: bool,
    /// The exit code (None: no code, e.g. it did not start or a mock).
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// Runs one program. The real one is [`System`]; tests use a mock.
pub trait Run {
    fn run(&mut self, program: &str, args: &[String], stdin: Option<&[u8]>) -> Out;
}

fn owned(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| a.to_string()).collect()
}

fn err(code: &'static str, what: &str, out: &Out) -> HwError {
    HwError {
        code,
        detail: format!("{what}: {}", out.stderr.trim()),
    }
}

fn key_bytes(key: &PoolKey) -> Zeroizing<Vec<u8>> {
    let mut buf = Zeroizing::new(Vec::with_capacity(64));
    // Writing to a Vec cannot fail.
    let _ = key.write_key_file(&mut *buf);
    buf
}

fn mapper(i: usize) -> String {
    format!("{MAPPER_PREFIX}{i}")
}

/// One value of `blkid -p` (probes the device itself, not the cache).
fn probe(r: &mut dyn Run, dev: &str, tag: &str) -> Option<String> {
    let out = r.run(
        "blkid",
        &owned(&["-p", "-o", "value", "-s", tag, dev]),
        None,
    );
    let v = out.stdout.trim();
    (out.ok && !v.is_empty()).then(|| v.to_string())
}

/// Like [`probe`], but only "nothing found" counts as empty: `blkid -p`
/// says so with exit 2 and no output. Any other failure (two signatures,
/// exit 8) is an error, never "empty", so it can never lead to formatting.
/// A disk that only answers with I/O errors gives exit 2 without a word too
/// (tried 2026-12-23, ADR 0072), so an "empty" one must also be readable.
fn probe_sure(r: &mut dyn Run, dev: &str, tag: &str, code: &'static str) -> Result<Option<String>> {
    let out = r.run(
        "blkid",
        &owned(&["-p", "-o", "value", "-s", tag, dev]),
        None,
    );
    let v = out.stdout.trim();
    if out.ok && !v.is_empty() {
        return Ok(Some(v.to_string()));
    }
    // On a partition, blkid -p succeeds with only PART_ENTRY_* values when
    // it holds nothing: the TYPE filter then prints nothing (exit 0). With
    // nothing found at all it exits 2, silently.
    if v.is_empty() && (out.ok || (out.code == Some(2) && out.stderr.trim().is_empty())) {
        // Where a file system or LUKS header would be.
        let read = r.run(
            "dd",
            &owned(&[&format!("if={dev}"), "of=/dev/null", "bs=1M", "count=1"]),
            None,
        );
        if !read.ok {
            return Err(err(code, &format!("read {dev}"), &read));
        }
        return Ok(None);
    }
    Err(err(code, &format!("blkid {dev}"), &out))
}

/// [`probe_sure`] for [`crate::grow`].
pub(crate) fn holds(
    r: &mut dyn Run,
    dev: &str,
    tag: &str,
    code: &'static str,
) -> Result<Option<String>> {
    probe_sure(r, dev, tag, code)
}

/// Is a mapping of this name open already?
fn mapped(r: &mut dyn Run, name: &str) -> bool {
    r.run(
        "test",
        &owned(&["-e", &format!("/dev/mapper/{name}")]),
        None,
    )
    .ok
}

/// Is `name` open on another partition than `dev`? The names go by the
/// member's place: one left open by an open that failed could be another
/// disk's (K092-05). Only a clear answer counts.
fn mapped_elsewhere(r: &mut dyn Run, name: &str, dev: &str) -> bool {
    let out = r.run("cryptsetup", &owned(&["status", name]), None);
    backing(&out.stdout).is_some_and(|d| !grow::same_dev(d, dev))
}

/// The `device:` line of `cryptsetup status` ("(null)": it is gone).
fn backing(status: &str) -> Option<&str> {
    status
        .lines()
        .find_map(|l| l.trim().strip_prefix("device:"))
        .map(str::trim)
}

fn luks_open(r: &mut dyn Run, dev: &str, name: &str, key: &[u8]) -> Out {
    r.run(
        "cryptsetup",
        &owned(&["open", "--type", "luks2", "--key-file=-", dev, name]),
        Some(key),
    )
}

/// Creation only: make member `dev` a LUKS2 container (unless it already
/// is ours) and open it as `name`.
fn format_and_unlock(r: &mut dyn Run, dev: &str, name: &str, key: &[u8]) -> Result<()> {
    if mapped(r, name) {
        if !mapped_elsewhere(r, name, dev) {
            return Ok(());
        }
        close_name(r, name)?;
    }
    let code = CODE_CREATE;
    let kind = probe_sure(r, dev, "TYPE", code)?;
    let is_ours =
        kind.as_deref() == Some("crypto_LUKS") && probe(r, dev, "LABEL").as_deref() == Some(LABEL);
    // A power cut during luksFormat leaves our header (with the label)
    // before the key slot exists: no key opens it. The partition is still
    // empty then, so it is formatted again (only on the first start).
    let unfinished = is_ours && keyslots(r, dev)?.is_empty();
    if !is_ours || unfinished {
        if !unfinished && kind.is_some() {
            // Never format over something: the installer made this
            // partition empty, so anything here was not put there by us.
            return Err(HwError {
                code,
                detail: format!("{dev} holds data that is not ours; not formatted"),
            });
        }
        // cryptsetup defaults (LUKS2, argon2id, aes-xts-plain64) as on Live.
        let out = r.run(
            "cryptsetup",
            &owned(&[
                "luksFormat",
                "--type",
                "luks2",
                "--batch-mode",
                "--label",
                LABEL,
                "--key-file=-",
                dev,
            ]),
            Some(key),
        );
        if !out.ok {
            return Err(err(code, &format!("luksFormat {dev}"), &out));
        }
    }
    let out = luks_open(r, dev, name, key);
    if !out.ok {
        return Err(err(code, &format!("open {dev}"), &out));
    }
    Ok(())
}

/// Make the empty partition `dev` member `index` of an encrypted pool
/// ([`crate::grow`]): the same container and key as [`create`] gives each
/// member. Anything on it but a container of ours that a power cut left
/// without a key is refused. Returns the opened device.
pub(crate) fn make_member(
    dev: &str,
    index: usize,
    key: &PoolKey,
    r: &mut dyn Run,
) -> Result<String> {
    let name = mapper(index);
    format_and_unlock(r, dev, &name, &key_bytes(key))?;
    Ok(format!("/dev/mapper/{name}"))
}

/// Does `dev` hold `kind` with our label? A disk that cannot be read says
/// the same as an empty one here (`blkid -p` exits 2 without a word), so a
/// "no" is never a reason to write to it.
fn holds_ours(r: &mut dyn Run, dev: &str, kind: &str) -> bool {
    probe(r, dev, "TYPE").as_deref() == Some(kind)
        && probe(r, dev, "LABEL").as_deref() == Some(LABEL)
}

fn not_ours(dev: &str) -> HwError {
    HwError {
        code: CODE_OPEN,
        detail: format!("{dev} cannot be read, or is not an ALP-OS pool member"),
    }
}

/// Open member `dev` of an existing pool as `name`; never writes to it.
/// `Some`: this disk itself is at fault (its header is gone, or it answers
/// with I/O errors), so a mirror may go on without it. An error is about
/// the key or this computer, and never a reason to go on without a disk.
fn unlock(r: &mut dyn Run, dev: &str, name: &str, key: &[u8]) -> Result<Option<HwError>> {
    if mapped(r, name) {
        // One that cannot be closed is in use: the archive is open on it.
        if !mapped_elsewhere(r, name, dev) || close_name(r, name).is_err() {
            return Ok(None);
        }
        eprintln!("ALP-OS: {name} was still open on another disk; opened anew");
    }
    if !holds_ours(r, dev, "crypto_LUKS") {
        return Ok(Some(not_ours(dev)));
    }
    let out = luks_open(r, dev, name, key);
    let why = err(CODE_OPEN, &format!("open {dev}"), &out);
    // cryptsetup(8) "RETURN CODES": 2 is a wrong key, 3 out of memory, 5 a
    // device in use, 4 no such device. 1 is every other failure: a header or
    // key slot that cannot be read (tried on 2.7.5, ADR 0072), but also a
    // fault of this computer. That one meets every disk, so none is left
    // and the open is refused.
    match out.code {
        _ if out.ok => Ok(None),
        Some(1 | 4) => Ok(Some(why)),
        _ => Err(why),
    }
}

/// Create the pool of a checked first-boot plan on the member partitions
/// `devs` (`/dev/<name>`, the plan's order) and mount it at `mnt`.
/// Returns the Btrfs filesystem UUID.
pub fn create(
    plan: &PoolPlan,
    devs: &[String],
    key: &PoolKey,
    mnt: &str,
    r: &mut dyn Run,
) -> Result<PoolId> {
    if devs.is_empty() || devs.len() != plan.members.len() {
        return Err(HwError {
            code: CODE_CREATE,
            detail: "members and devices differ".into(),
        });
    }
    let key = key_bytes(key);
    for (i, dev) in devs.iter().enumerate() {
        format_and_unlock(r, dev, &mapper(i), &key)?;
    }
    let maps: Vec<String> = (0..devs.len())
        .map(|i| format!("/dev/mapper/{}", mapper(i)))
        .collect();
    make_fs(plan, &maps, mnt, r)
}

/// Create an unencrypted pool (owner decision 2026-11-29: "no
/// encryption" means the files are never locked): Btrfs directly on the
/// member partitions `devs`, the same profiles, label and subvolumes as
/// [`create`], no LUKS. Resumable the same way; a member holding anything
/// but our own Btrfs is never formatted.
pub fn create_plain(
    plan: &PoolPlan,
    devs: &[String],
    mnt: &str,
    r: &mut dyn Run,
) -> Result<PoolId> {
    if devs.is_empty() || devs.len() != plan.members.len() {
        return Err(HwError {
            code: CODE_CREATE,
            detail: "members and devices differ".into(),
        });
    }
    for dev in devs {
        match probe_sure(r, dev, "TYPE", CODE_CREATE)?.as_deref() {
            None => {}
            Some("btrfs") if probe(r, dev, "LABEL").as_deref() == Some(LABEL) => {}
            Some(_) => {
                return Err(HwError {
                    code: CODE_CREATE,
                    detail: format!("{dev} holds data that is not ours; not formatted"),
                });
            }
        }
    }
    make_fs(plan, devs, mnt, r)
}

/// Btrfs with our label on `maps` (unless already there), mounted at
/// `mnt`, with every subvolume. Returns the filesystem UUID.
fn make_fs(plan: &PoolPlan, maps: &[String], mnt: &str, r: &mut dyn Run) -> Result<PoolId> {
    if existing_fs(maps, r)?.is_none() {
        // Fresh LUKS containers read as noise; without -f, mkfs.btrfs
        // still refuses anything it recognises.
        let mut args = owned(&[
            "-L",
            LABEL,
            // Opening reads one place instead of one per GB of photos: a full
            // disk of 20 TB took minutes at every start (kernel 6.1 or later).
            "-O",
            "block-group-tree",
            "-d",
            plan.data_profile.name(),
            "-m",
            plan.metadata_profile.name(),
        ]);
        args.extend(maps.iter().cloned());
        let out = r.run("mkfs.btrfs", &args, None);
        if !out.ok {
            return Err(err(CODE_CREATE, "mkfs.btrfs", &out));
        }
    }
    mount(r, maps, mnt, false, CODE_CREATE)?;
    for sv in SUBVOLUMES {
        let path = format!("{mnt}/{sv}");
        if r.run("test", &owned(&["-e", &path]), None).ok {
            // A plain folder of that name cannot be a snapshot's source.
            let out = r.run("btrfs", &owned(&["subvolume", "show", &path]), None);
            if !out.ok {
                return Err(err(CODE_CREATE, &format!("{sv} is not a subvolume"), &out));
            }
        } else {
            let out = r.run("btrfs", &owned(&["subvolume", "create", &path]), None);
            if !out.ok {
                return Err(err(CODE_CREATE, &format!("subvolume {sv}"), &out));
            }
        }
    }
    probe(r, &maps[0], "UUID")
        .map(PoolId)
        .ok_or_else(|| HwError {
            code: CODE_CREATE,
            detail: "no filesystem UUID".into(),
        })
}

/// Our Btrfs already on the members (a resumed run): `Some(uuid)` only
/// when every member holds the same one and `btrfs filesystem show`
/// counts exactly these members; `None` when no member holds a Btrfs of
/// ours. Anything in between (a stale pool on one member, members of two
/// pools, a pool with more or fewer devices) is an error: never formatted,
/// never mounted as the new pool (review of the unencrypted pool).
fn existing_fs(maps: &[String], r: &mut dyn Run) -> Result<Option<String>> {
    let mut uuids = Vec::with_capacity(maps.len());
    for m in maps {
        let ours = probe_sure(r, m, "TYPE", CODE_CREATE)?.as_deref() == Some("btrfs")
            && probe(r, m, "LABEL").as_deref() == Some(LABEL);
        if !ours {
            uuids.push(None);
            continue;
        }
        let uuid = probe(r, m, "UUID").ok_or_else(|| HwError {
            code: CODE_CREATE,
            detail: format!("{m}: our filesystem without a UUID; not formatted"),
        })?;
        uuids.push(Some(uuid));
    }
    if uuids.iter().all(Option::is_none) {
        return Ok(None);
    }
    let first = uuids[0].clone();
    let Some(uuid) = first.filter(|u| uuids.iter().all(|x| x.as_deref() == Some(u.as_str())))
    else {
        return Err(HwError {
            code: CODE_CREATE,
            detail: "the disks do not hold one pool (an older pool on some of them); \
                     nothing was formatted"
                .into(),
        });
    };
    let out = r.run("btrfs", &owned(&["filesystem", "show", &uuid]), None);
    if !out.ok {
        return Err(err(CODE_CREATE, "btrfs filesystem show", &out));
    }
    if !whole_fs(&out.stdout, maps.len()) {
        return Err(HwError {
            code: CODE_CREATE,
            detail: format!(
                "the pool on these disks does not have exactly {} disks; nothing was formatted",
                maps.len()
            ),
        });
    }
    Ok(Some(uuid))
}

/// `btrfs filesystem show <uuid>` describes a filesystem of exactly `n`
/// devices, all of them present: "Total devices n", `n` devid lines and no
/// "missing" line.
fn whole_fs(show: &str, n: usize) -> bool {
    let total = show
        .split("Total devices")
        .nth(1)
        .and_then(|r| r.split_whitespace().next())
        .and_then(|t| t.parse::<usize>().ok());
    let devids = show
        .lines()
        .filter(|l| l.trim_start().starts_with("devid "))
        .count();
    total == Some(n) && devids == n && !show.to_ascii_lowercase().contains("missing")
}

fn mount(
    r: &mut dyn Run,
    maps: &[String],
    mnt: &str,
    degraded: bool,
    code: &'static str,
) -> Result<()> {
    if r.run("mountpoint", &owned(&["-q", mnt]), None).ok {
        if degraded || !stray_in_use(r, maps, mnt) {
            return Ok(());
        }
        // Left like that by an unmount that did not work ([`mount_only`]).
        unmount(r, mnt)?;
    }
    let opts = if degraded { WITHOUT_A_DISK } else { RW_OPTS };
    mount_only(r, maps, mnt, &[opts], code)
}

/// Mount the pool from the disks `ours` and no other, with the first of the
/// options `with` that works. A disk that was replaced still says that it is
/// one of the pool's, and used on another computer it looks newer than the
/// good ones: mounted with it, old and new contents would mix (ADR 0068).
fn mount_only(
    r: &mut dyn Run,
    ours: &[String],
    mnt: &str,
    with: &[&str],
    code: &'static str,
) -> Result<()> {
    for _ in 0..3 {
        // Nobody else can use these meanwhile: udev may tell the kernel
        // about them at any moment, but btrfs cannot open them.
        let held = hold_others(r, ours);
        // The kernel also remembers disks that are no longer there. A pool on
        // a disk that came back under another name would then be mounted as a
        // copy with an id of its own, and no disk can be added to that. Only
        // disks not in use are forgotten.
        r.run("btrfs", &owned(&["device", "scan", "--forget"]), None);
        for dev in ours {
            // One that is not the pool's yet says so; one that should be is
            // missed by the mount.
            r.run("btrfs", &owned(&["device", "scan", dev]), None);
        }
        let mut done = Ok(());
        for opts in with {
            done = mount_at(r, &ours[0], mnt, opts, code);
            if done.is_ok() {
                break;
            }
        }
        done?;
        drop(held);
        // Not a byte is written then, whatever is listed.
        if with == [WITHOUT_A_DISK] {
            return Ok(());
        }
        // Plugged in just now.
        if !stray_in_use(r, ours, mnt) {
            return Ok(());
        }
        if let Err(e) = unmount(r, mnt) {
            // Nothing more is written to that one.
            r.run("mount", &owned(&["-o", "remount,ro", mnt]), None);
            return Err(e);
        }
    }
    Err(HwError {
        code,
        detail: "a disk that was replaced keeps coming back".into(),
    })
}

/// Is the pool at `mnt` mounted with a disk that is none of `ours`? Listed is
/// not used: the kernel also names one that it could not open. No list:
/// nothing says that it is so.
fn stray_in_use(r: &mut dyn Run, ours: &[String], mnt: &str) -> bool {
    grow::devices(mnt, r).is_ok_and(|l| {
        let mut paths = grow::strays(&l, ours)
            .into_iter()
            .filter_map(|d| d.path.as_deref());
        paths.any(in_use)
    })
}

/// Does a file system, or anything else that wants it alone, use this disk?
pub fn in_use(dev: &str) -> bool {
    alone(dev).is_err_and(|e| e.raw_os_error() == Some(EBUSY))
}

/// Linux: on a disk, "for me alone". A file system in use has that too.
const O_EXCL: i32 = 0o200;
const EBUSY: i32 = 16;

fn alone(dev: &str) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(O_EXCL)
        .open(dev)
}

/// Keep every other partition with the same file system id as `ours` for
/// ourselves until the result is dropped. Only without encryption: a disk
/// that is not opened shows none.
fn hold_others(r: &mut dyn Run, ours: &[String]) -> Vec<std::fs::File> {
    if ours[0].starts_with("/dev/mapper/") {
        return vec![];
    }
    // A disk plugged in just now is not in udev's list yet.
    r.run("udevadm", &owned(&["settle", "--timeout=10"]), None);
    let list = r.run("lsblk", &owned(&["-nrpo", "NAME,UUID"]), None).stdout;
    others(&list, ours)
        .into_iter()
        .filter_map(|dev| alone(dev).ok())
        .collect()
}

/// The disks in `lsblk`'s list (name and file system id) that say they are
/// of the same file system as `ours`, but are none of them.
fn others<'a>(list: &'a str, ours: &[String]) -> Vec<&'a str> {
    let is_ours = |dev: &str| ours.iter().any(|o| grow::same_dev(o, dev));
    let all: Vec<(&str, &str)> = list.lines().filter_map(|l| l.split_once(' ')).collect();
    let ids: Vec<&str> = all
        .iter()
        .filter(|(dev, id)| !id.is_empty() && is_ours(dev))
        .map(|(_, id)| *id)
        .collect();
    all.into_iter()
        .filter(|(dev, id)| ids.contains(id) && !is_ours(dev))
        .map(|(dev, _)| dev)
        .collect()
}

/// Mount what the kernel knows of the pool on `dev`.
fn mount_at(r: &mut dyn Run, dev: &str, mnt: &str, opts: &str, code: &'static str) -> Result<()> {
    let out = r.run("mkdir", &owned(&["-p", mnt]), None);
    if !out.ok {
        return Err(err(code, &format!("mkdir {mnt}"), &out));
    }
    let out = r.run(
        "mount",
        &owned(&["-t", "btrfs", "-o", opts, dev, mnt]),
        None,
    );
    if !out.ok {
        return Err(err(code, "mount", &out));
    }
    Ok(())
}

/// Read-write. `skip_balance`: a conversion that a restart interrupted
/// (ADR 0058) stays paused, and goes on when alpd says so, not while
/// everything else starts. Without one it changes nothing.
const RW_OPTS: &str = "noatime,skip_balance";

/// Mount options of a pool with a disk missing or broken. After a power cut
/// Btrfs replays its log at a read-only mount too: that would commit to this
/// disk alone, and nothing copies it to the other one later (ADR 0072).
/// `nologreplay`: not one byte is written.
const WITHOUT_A_DISK: &str = "noatime,degraded,ro,rescue=nologreplay";

/// Read-write without a disk that is leaving the pool for good.
const WRITABLE_WITHOUT: &str = "noatime,skip_balance,degraded";

/// Mappings a pool ever has at once: its members', and one for a disk that is
/// made ready to replace one of them.
pub const MAPPINGS: usize = 3;

/// How an opened pool is mounted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Opened {
    /// Every member is there; read-write.
    Full,
    /// Members missing, or connected but not readable (`broken`), by device
    /// path: read-only, `degraded`, without the last seconds before a power
    /// cut ([`WITHOUT_A_DISK`]). Never read-write by itself: writing to
    /// a degraded RAID1 can leave chunks with one copy, and the user must
    /// decide (replace or reconnect).
    Degraded {
        missing: Vec<String>,
        broken: Vec<String>,
    },
}

/// Words in the error of an open refused because member disks are not
/// connected (a disk that shows up later cures it; alp-live retries then).
pub const DISKS_MISSING: &str = "disks missing";

/// A present member: its partition and where its file system is (the
/// partition itself, or its LUKS mapping).
type Found = (String, String);

/// The members present and those missing; refused when too many are
/// missing already.
fn present(members: &[(String, bool)], can_lose: usize) -> Result<(Vec<String>, Vec<String>)> {
    let (here, gone): (Vec<_>, Vec<_>) = members.iter().cloned().partition(|(_, p)| *p);
    if here.is_empty() || gone.len() > can_lose {
        return Err(HwError {
            code: CODE_OPEN,
            detail: format!("{} of {} {DISKS_MISSING}", gone.len(), members.len()),
        });
    }
    let names = |v: Vec<(String, bool)>| v.into_iter().map(|(d, _)| d).collect();
    Ok((names(here), names(gone)))
}

/// Open an existing pool: `members` are the member partitions as
/// `(device, present)`, `can_lose` how many disks may be lost (1 for
/// RAID1, 0 for one disk). A disk that is connected but cannot be read
/// counts as lost; a key that a disk refuses never does. Never formats
/// anything.
pub fn open(
    members: &[(String, bool)],
    can_lose: usize,
    key: &PoolKey,
    mnt: &str,
    r: &mut dyn Run,
) -> Result<Opened> {
    let (_, missing) = present(members, can_lose)?;
    let key = key_bytes(key);
    let (mut good, mut broken) = (Vec::new(), Vec::new());
    for (i, (dev, _)) in members.iter().enumerate().filter(|(_, (_, here))| *here) {
        match unlock(r, dev, &mapper(i), &key)? {
            None => good.push((dev.clone(), format!("/dev/mapper/{}", mapper(i)))),
            Some(why) => broken.push((dev.clone(), why)),
        }
    }
    mount_left(good, broken, missing, can_lose, mnt, r)
}

/// Open an existing unencrypted pool ([`create_plain`]): the same rules
/// as [`open`], without keys. Nothing is ever formatted.
pub fn open_plain(
    members: &[(String, bool)],
    can_lose: usize,
    mnt: &str,
    r: &mut dyn Run,
) -> Result<Opened> {
    let (here, missing) = present(members, can_lose)?;
    let (mut good, mut broken) = (Vec::new(), Vec::new());
    for dev in here {
        if holds_ours(r, &dev, "btrfs") {
            good.push((dev.clone(), dev));
        } else {
            let why = not_ours(&dev);
            broken.push((dev, why));
        }
    }
    mount_left(good, broken, missing, can_lose, mnt, r)
}

/// Mount the pool from its `good` members: whole, or read-only when any
/// is missing or `broken` (at most `can_lose` together).
fn mount_left(
    mut good: Vec<Found>,
    mut broken: Vec<(String, HwError)>,
    missing: Vec<String>,
    can_lose: usize,
    mnt: &str,
    r: &mut dyn Run,
) -> Result<Opened> {
    loop {
        if let Some((_, why)) = broken.first()
            && (good.is_empty() || missing.len() + broken.len() > can_lose)
        {
            // The words that make alp-live try again only while a disk is
            // not connected: a broken one is not cured by waiting.
            let n = good.len() + broken.len() + missing.len();
            return Err(if missing.is_empty() {
                why.clone()
            } else {
                HwError {
                    code: CODE_OPEN,
                    detail: format!("{} of {n} {DISKS_MISSING}; {}", missing.len(), why.detail),
                }
            });
        }
        let whole = missing.is_empty() && broken.is_empty();
        let devs: Vec<String> = good.iter().map(|(_, fs)| fs.clone()).collect();
        let Err(why) = mount(r, &devs, mnt, !whole, CODE_OPEN) else {
            return Ok(if whole {
                Opened::Full
            } else {
                Opened::Degraded {
                    missing,
                    broken: broken.into_iter().map(|(d, _)| d).collect(),
                }
            });
        };
        // A disk whose key slot could be read, but not what is behind it.
        let (left, bad): (Vec<Found>, Vec<Found>) = good
            .into_iter()
            .partition(|(_, fs)| holds_ours(r, fs, "btrfs"));
        if bad.is_empty() {
            return Err(why);
        }
        good = left;
        broken.extend(bad.into_iter().map(|(dev, _)| (dev, why.clone())));
    }
}

/// Open a pool that a second disk is joining (ADR 0058). `first` holds
/// everything; `new` is the joining partition when it is connected, whether
/// btrfs counts it already or not (a power cut can end between the two).
/// Anything wrong with the new disk never keeps the archive closed: it is
/// then opened as a mirror with a disk missing or broken is, read-only.
pub fn open_joining(
    first: &str,
    new: Option<&str>,
    key: Option<&PoolKey>,
    mnt: &str,
    r: &mut dyn Run,
) -> Result<Opened> {
    // btrfs refuses to mount when it counts the new disk and does not have it.
    let whole = open_first(first, key, r).and_then(|dev| {
        let mut disks = vec![dev];
        match (new, key) {
            (Some(new), Some(key)) => match unlock(r, new, &mapper(1), &key_bytes(key)) {
                Ok(None) => disks.push(format!("/dev/mapper/{}", mapper(1))),
                Ok(Some(e)) | Err(e) => eprintln!("ALP-OS: the new disk does not open: {e}"),
            },
            (Some(new), None) => disks.push(new.to_string()),
            (None, _) => {}
        }
        mount(r, &disks, mnt, false, CODE_OPEN)
    });
    let Err(why) = whole else {
        return Ok(Opened::Full);
    };
    let gone = new.map_or_else(|| "the new disk".to_string(), str::to_string);
    eprintln!("ALP-OS: opening without {gone}: {why}");
    if new.is_some() {
        close_mapping(r, 1)?;
    }
    let without = [(first.to_string(), true), (gone.clone(), false)];
    match key {
        Some(key) => open(&without, 1, key, mnt, r)?,
        None => open_plain(&without, 1, mnt, r)?,
    };
    // Connected, so not "missing": broken, as in a finished mirror.
    let (missing, broken) = match new {
        Some(_) => (vec![], vec![gone]),
        None => (vec![gone], vec![]),
    };
    Ok(Opened::Degraded { missing, broken })
}

/// While only `first` is to have everything (ADR 0058, 0068): did it miss
/// something that `new` got? Asked of what both disks say themselves, before
/// the pool is mounted: mounted together they say the same again. `None`: not
/// known, or `new` is not in the pool (yet). Nothing is written.
pub fn first_is_older(
    first: &str,
    new: &str,
    key: Option<&PoolKey>,
    mnt: &str,
    r: &mut dyn Run,
) -> Option<bool> {
    let mut ask = || -> Result<bool> {
        if r.run("mountpoint", &owned(&["-q", mnt]), None).ok {
            return Err(HwError {
                code: CODE_OPEN,
                detail: "the archive is open".into(),
            });
        }
        // Which disks are under these names is not known.
        for i in 0..MAPPINGS {
            close_mapping(r, i)?;
        }
        let dev = open_first(first, key, r)?;
        let Some(key) = key else {
            return whole::is_older(r, &dev, new);
        };
        if let Some(why) = unlock(r, new, &mapper(1), &key_bytes(key))? {
            return Err(why);
        }
        let older = whole::is_older(r, &dev, &format!("/dev/mapper/{}", mapper(1)));
        close_mapping(r, 1)?;
        older
    };
    match ask() {
        Ok(older) => Some(older),
        Err(e) => {
            eprintln!("ALP-OS: the two disks were not compared: {e}");
            None
        }
    }
}

/// Open the pool without its second member, which is leaving it (ADR 0058) or
/// lost for good (ADR 0068): read-write on `first` alone. btrfs allows that
/// when `first` has a piece of everything, and does not see that it missed
/// something: that is asked before ([`first_is_older`]).
pub fn open_without(first: &str, key: Option<&PoolKey>, mnt: &str, r: &mut dyn Run) -> Result<()> {
    let mounted = r.run("mountpoint", &owned(&["-q", mnt]), None).ok;
    if !mounted {
        // `first` may still be open under the other member's name.
        for i in 0..MAPPINGS {
            close_mapping(r, i)?;
        }
    }
    let ours = [open_first(first, key, r)?];
    if mounted {
        if !stray_in_use(r, &ours, mnt) {
            return Ok(());
        }
        // Not mounted anew at once: nobody compared the two yet.
        unmount(r, mnt)?;
        return Err(HwError {
            code: CODE_OPEN,
            detail: "the disk that leaves the archive was still part of it; try again".into(),
        });
    }
    mount_only(r, &ours, mnt, &[WRITABLE_WITHOUT], CODE_OPEN)
}

/// The disk that holds everything, as member 0: where its file system is.
fn open_first(first: &str, key: Option<&PoolKey>, r: &mut dyn Run) -> Result<String> {
    let Some(key) = key else {
        return if holds_ours(r, first, "btrfs") {
            Ok(first.to_string())
        } else {
            Err(not_ours(first))
        };
    };
    match unlock(r, first, &mapper(0), &key_bytes(key))? {
        Some(why) => Err(why),
        None => Ok(format!("/dev/mapper/{}", mapper(0))),
    }
}

/// Open a mirror whose lost disk is being replaced (ADR 0068): writable on
/// `good`, which holds everything, together with `new`, which joins here when
/// btrfs does not count it yet, before anything else can write. The lost disk
/// is neither opened nor asked for. Without the new disk, or when anything
/// about it does not work, only to look, as a mirror with a disk missing is.
pub fn open_replacing(
    good: &str,
    new: Option<&str>,
    key: Option<&PoolKey>,
    fs_uuid: &str,
    mnt: &str,
    r: &mut dyn Run,
) -> Result<Opened> {
    let without = |why: &HwError| {
        eprintln!("ALP-OS: opening without the new disk: {why}");
        match new {
            Some(new) => Opened::Degraded {
                missing: vec![],
                broken: vec![new.to_string()],
            },
            None => Opened::Degraded {
                missing: vec!["the new disk".into()],
                broken: vec![],
            },
        }
    };
    let error = |detail: &str| HwError {
        code: CODE_OPEN,
        detail: detail.into(),
    };
    // Still open from before the replacement (a close that did not work):
    // which disks are under these names is not known then.
    if r.run("mountpoint", &owned(&["-q", mnt]), None).ok {
        return Ok(without(&error("the archive was not closed")));
    }
    // The names stand for other disks now: a mapping left open under one of
    // them could be the lost disk's.
    for i in 0..MAPPINGS {
        close_mapping(r, i)?;
    }
    let dev = open_first(good, key, r)?;
    let joined = match new {
        Some(new) => open_with_new(&dev, new, key, fs_uuid, mnt, r),
        None => Err(error("it is not connected")),
    };
    let Err(why) = joined else {
        return Ok(Opened::Full);
    };
    if r.run("mountpoint", &owned(&["-q", mnt]), None).ok {
        unmount(r, mnt)?;
    }
    close_mapping(r, 1)?;
    mount(r, &[dev], mnt, true, CODE_OPEN)?;
    Ok(without(&why))
}

/// The writable part of [`open_replacing`]; on an error the pool may still
/// be mounted.
fn open_with_new(
    dev: &str,
    new: &str,
    key: Option<&PoolKey>,
    fs_uuid: &str,
    mnt: &str,
    r: &mut dyn Run,
) -> Result<()> {
    let new = match key {
        Some(key) => {
            if let Some(why) = unlock(r, new, &mapper(1), &key_bytes(key))? {
                return Err(why);
            }
            format!("/dev/mapper/{}", mapper(1))
        }
        None => {
            grow::may_join(new, fs_uuid, r)?;
            new.to_string()
        }
    };
    let ours = [dev.to_string(), new.clone()];
    // Once the lost disk is out of the pool it opens as a whole one, and only
    // that tells that nothing is missing any more.
    mount_only(r, &ours, mnt, &[RW_OPTS, WRITABLE_WITHOUT], CODE_OPEN)?;
    match grow::at(&grow::devices(mnt, r)?, &new) {
        Some(_) => Ok(()),
        // Not one of the pool's yet.
        None => grow::add(mnt, &new, r),
    }
}

fn unmount(r: &mut dyn Run, mnt: &str) -> Result<()> {
    let out = r.run("umount", &owned(&[mnt]), None);
    if out.ok {
        Ok(())
    } else {
        Err(err(CODE_OPEN, "umount", &out))
    }
}

/// Whether a question (`mountpoint`, `test`) was answered with yes. One that
/// could not even be asked is an error, never a no.
fn asked(out: &Out, what: &str) -> Result<bool> {
    if !out.ok && out.code.is_none() && !out.stderr.is_empty() {
        return Err(err(CODE_OPEN, what, out));
    }
    Ok(out.ok)
}

/// Close the pool mounted at `mnt` with `members` containers: unmount,
/// then close every mapping that exists. Stops at the first failure, so
/// a container is never closed under a mounted filesystem.
pub fn close(members: usize, mnt: &str, r: &mut dyn Run) -> Result<()> {
    if asked(
        &r.run("mountpoint", &owned(&["-q", mnt]), None),
        "mountpoint",
    )? {
        unmount(r, mnt)?;
    }
    for i in 0..members {
        close_mapping(r, i)?;
    }
    Ok(())
}

/// Close the mapping of member `i` if it is open.
fn close_mapping(r: &mut dyn Run, i: usize) -> Result<()> {
    let name = mapper(i);
    let there = r.run(
        "test",
        &owned(&["-e", &format!("/dev/mapper/{name}")]),
        None,
    );
    if asked(&there, "test")? {
        close_name(r, &name)?;
    }
    Ok(())
}

fn close_name(r: &mut dyn Run, name: &str) -> Result<()> {
    let out = r.run("cryptsetup", &owned(&["close", name]), None);
    if out.ok {
        Ok(())
    } else {
        Err(err(CODE_OPEN, &format!("close {name}"), &out))
    }
}

/// LUKS2 key slots that hold a recovery code (ADR 0013 on the pool): two,
/// so a new code is added beside the current one and the old one is
/// removed only after the user typed words back (T42). Slot 0 is the pool
/// key (luksFormat); these functions refuse any other slot.
pub const RECOVERY_SLOTS: [u8; 2] = [1, 2];

/// The ALP-OS Password's key slots on every member of an encrypted pool
/// (ADR 0041, owner 2026-12-22): the password alone opens the archive
/// after the system disk is lost, as the words do. Two slots so that a
/// new password is added and tested before the old one is removed.
pub const PASSWORD_SLOTS: [u8; 2] = [3, 4];

/// Argon2id memory of the words' and the password's slots, KiB: the same
/// as the index's password slot (ADR 0012), not cryptsetup's measured
/// default (up to 1 GiB, or less on a small computer).
pub const SLOT_PBKDF_MEMORY_KIB: &str = "262144";

fn recovery_slot(slot: u8) -> Result<String> {
    if RECOVERY_SLOTS.contains(&slot) {
        Ok(slot.to_string())
    } else {
        Err(HwError {
            code: CODE_OPEN,
            detail: format!("key slot {slot} is not a recovery slot"),
        })
    }
}

fn password_slot(slot: u8) -> Result<String> {
    if PASSWORD_SLOTS.contains(&slot) {
        Ok(slot.to_string())
    } else {
        Err(HwError {
            code: CODE_OPEN,
            detail: format!("key slot {slot} is not a password slot"),
        })
    }
}

/// The LUKS2 key slots in use on `dev` (`cryptsetup luksDump`, section
/// "Keyslots").
pub fn keyslots(r: &mut dyn Run, dev: &str) -> Result<Vec<u8>> {
    let out = r.run("cryptsetup", &owned(&["luksDump", dev]), None);
    if !out.ok {
        return Err(err(CODE_OPEN, &format!("luksDump {dev}"), &out));
    }
    if !out.stdout.lines().any(|l| l.trim_end() == "Keyslots:") {
        // Never "no key slots": that reads as a container without a key,
        // which is made again.
        return Err(HwError {
            code: CODE_OPEN,
            detail: format!("luksDump {dev}: no list of key slots in the answer"),
        });
    }
    Ok(parse_keyslots(&out.stdout))
}

fn parse_keyslots(dump: &str) -> Vec<u8> {
    let mut inside = false;
    let mut slots = Vec::new();
    for line in dump.lines() {
        if !line.starts_with(char::is_whitespace) {
            inside = line.trim_end() == "Keyslots:";
            continue;
        }
        // "  1: luks2" opens a slot; its details are indented further.
        if inside
            && let Some((n, kind)) = line.trim().split_once(':')
            && kind.trim() == "luks2"
            && let Ok(n) = n.parse::<u8>()
        {
            slots.push(n);
        }
    }
    slots
}

/// Add `secret` (the recovery code's unlock secret, one line) to member
/// `dev` in recovery `slot`, unlocking with the pool key. Both reach
/// cryptsetup on stdin: the 64-byte key first (`--keyfile-size=64`),
/// then the secret up to its newline; never argv or a file.
pub fn add_recovery(
    r: &mut dyn Run,
    dev: &str,
    key: &PoolKey,
    secret: &str,
    slot: u8,
) -> Result<()> {
    let n = recovery_slot(slot)?;
    add_secret(r, dev, key, secret, &n)
}

/// Add the ALP-OS `password` to member `dev` in password `slot` (3 or 4),
/// unlocking with the pool key; as [`add_recovery`], both on stdin.
pub fn add_password(
    r: &mut dyn Run,
    dev: &str,
    key: &PoolKey,
    password: &str,
    slot: u8,
) -> Result<()> {
    let n = password_slot(slot)?;
    add_secret(r, dev, key, password, &n)
}

fn add_secret(r: &mut dyn Run, dev: &str, key: &PoolKey, secret: &str, n: &str) -> Result<()> {
    if secret.is_empty() || secret.contains('\n') {
        return Err(HwError {
            code: CODE_OPEN,
            detail: "the secret must be one non-empty line".into(),
        });
    }
    let key = key_bytes(key);
    if key.len() != 64 {
        return Err(HwError {
            code: CODE_OPEN,
            detail: "the pool key file is not 64 bytes".into(),
        });
    }
    // Room for all of it at once: growing the buffer would leave an
    // unwiped copy of the key in freed memory.
    let mut input = Zeroizing::new(Vec::with_capacity(64 + secret.len() + 1));
    input.extend_from_slice(&key);
    input.extend_from_slice(secret.as_bytes());
    input.push(b'\n');
    let out = r.run(
        "cryptsetup",
        &owned(&[
            "luksAddKey",
            "--batch-mode",
            "--force-password",
            "--key-file=-",
            "--keyfile-size=64",
            // The index's cost (alp-live index.rs): the same strength
            // against guessing offline, and it opens on a small computer
            // during a restore (security review 2026-12-22).
            "--pbkdf",
            "argon2id",
            "--pbkdf-memory",
            SLOT_PBKDF_MEMORY_KIB,
            &format!("--new-key-slot={n}"),
            dev,
        ]),
        Some(&input),
    );
    if !out.ok {
        return Err(err(CODE_OPEN, &format!("luksAddKey {dev}"), &out));
    }
    Ok(())
}

/// Remove recovery `slot` from `dev` if it is in use (batch mode: no
/// passphrase; only slots 1 and 2 can be named here). With stdin empty
/// cryptsetup 2.7 skips the passphrase check in batch mode
/// (action_luksKillSlot ignores "Nothing to read on input").
pub fn remove_recovery(r: &mut dyn Run, dev: &str, slot: u8) -> Result<()> {
    let n = recovery_slot(slot)?;
    kill_slot(r, dev, slot, &n)
}

/// Remove password `slot` (3 or 4) from `dev` if it is in use. Slot 0 and
/// the recovery slots stay, so the member always keeps a way in.
pub fn remove_password(r: &mut dyn Run, dev: &str, slot: u8) -> Result<()> {
    let n = password_slot(slot)?;
    kill_slot(r, dev, slot, &n)
}

fn kill_slot(r: &mut dyn Run, dev: &str, slot: u8, n: &str) -> Result<()> {
    if !keyslots(r, dev)?.contains(&slot) {
        return Ok(());
    }
    let out = r.run(
        "cryptsetup",
        &owned(&["luksKillSlot", "--batch-mode", dev, n]),
        None,
    );
    if !out.ok {
        return Err(err(CODE_OPEN, &format!("luksKillSlot {dev} {n}"), &out));
    }
    Ok(())
}

/// Does `secret` open recovery `slot` of `dev`? Nothing is opened
/// (`--test-passphrase`); the secret goes on stdin up to its newline.
pub fn test_recovery(r: &mut dyn Run, dev: &str, secret: &str, slot: u8) -> Result<bool> {
    let n = recovery_slot(slot)?;
    test_slot(r, dev, secret, &n)
}

/// Does `password` open password `slot` (3 or 4) of `dev`? Nothing opened.
pub fn test_password(r: &mut dyn Run, dev: &str, password: &str, slot: u8) -> Result<bool> {
    let n = password_slot(slot)?;
    test_slot(r, dev, password, &n)
}

/// The password slot of `dev` that `password` opens, if any.
pub fn password_slot_of(r: &mut dyn Run, dev: &str, password: &str) -> Result<Option<u8>> {
    if password.is_empty() || password.contains('\n') {
        return Ok(None);
    }
    let used = keyslots(r, dev)?;
    for slot in PASSWORD_SLOTS {
        if used.contains(&slot) && test_password(r, dev, password, slot)? {
            return Ok(Some(slot));
        }
    }
    Ok(None)
}

/// Did cryptsetup say "No key available with this passphrase"? With exit code
/// 2 also when a word of that sentence was hidden, because the secret has it
/// ("key" is a recovery word).
fn wrong_secret(out: &Out) -> bool {
    out.stderr.contains("No key available") || (out.code == Some(2) && out.stderr.contains(HIDDEN))
}

/// `secret` and a newline, in a buffer that never grows: growing would leave
/// an unwiped copy in freed memory.
fn one_line(secret: &str) -> Zeroizing<Vec<u8>> {
    let mut b = Zeroizing::new(Vec::with_capacity(secret.len() + 1));
    b.extend_from_slice(secret.as_bytes());
    b.push(b'\n');
    b
}

fn test_slot(r: &mut dyn Run, dev: &str, secret: &str, n: &str) -> Result<bool> {
    // cryptsetup reads up to the first newline: "ab\ncd" would be tested
    // as "ab". Such a secret opens nothing.
    if secret.is_empty() || secret.contains('\n') {
        return Ok(false);
    }
    let input = one_line(secret);
    let out = r.run(
        "cryptsetup",
        &owned(&["open", "--test-passphrase", &format!("--key-slot={n}"), dev]),
        Some(&input),
    );
    // Wrong words: cryptsetup says "No key available with this
    // passphrase" (tools_passphrase_msg, -EPERM). Anything else (out of
    // memory for Argon2, an I/O error) is a failure, not "wrong words".
    if out.ok {
        Ok(true)
    } else if wrong_secret(&out) {
        Ok(false)
    } else {
        Err(err(CODE_OPEN, &format!("test {dev}"), &out))
    }
}

/// Does `secret` open one of the recovery slots (1 or 2) of `dev`? Only
/// those count before a reopen clears slot 0: words that opened slot 0
/// alone would leave the member with no way in after the clear.
pub fn recovery_slot_opens(r: &mut dyn Run, dev: &str, secret: &str) -> Result<bool> {
    let used = keyslots(r, dev)?;
    for slot in RECOVERY_SLOTS {
        if used.contains(&slot) && test_recovery(r, dev, secret, slot)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Does the pool key open slot 0 of `dev`?
fn opens_with_key(r: &mut dyn Run, dev: &str, key: &[u8]) -> Result<bool> {
    let out = r.run(
        "cryptsetup",
        &owned(&[
            "open",
            "--test-passphrase",
            "--key-slot=0",
            "--key-file=-",
            "--keyfile-size=64",
            dev,
        ]),
        Some(key),
    );
    // An empty slot 0 (power cut after luksKillSlot): cryptsetup 2.7 says
    // "No usable keyslot is available." instead (review 2026-11-25).
    if out.ok {
        Ok(true)
    } else if wrong_secret(&out) || out.stderr.contains("No usable keyslot") {
        Ok(false)
    } else {
        Err(err(CODE_OPEN, &format!("test {dev}"), &out))
    }
}

/// Reopen after losing the system disk (docs/plans/0.2.8-reopen-archive.md):
/// give member `dev` the new pool `key` in slot 0, authorised by `secret`
/// (the caller has checked that `secret` opens a recovery slot of every
/// member first; checked again here before slot 0 is cleared). The
/// old slot 0 key went with the lost index, so slot 0 is cleared first;
/// the recovery slots stay, so after a power cut between the two steps the
/// words still open the member and a new try finishes it. Already done
/// (slot 0 opens with `key`): nothing to do.
///
/// The new key is binary (a newline byte would end it on stdin after the
/// secret), so it goes in a 0600 file under `tmp_dir` (tmpfs `/run/alp`,
/// never a disk), removed right after (`--new-keyfile`, cryptsetup 2.7).
pub fn rekey_with_recovery(
    r: &mut dyn Run,
    dev: &str,
    secret: &str,
    key: &PoolKey,
    tmp_dir: &std::path::Path,
) -> Result<()> {
    rekey_with(r, dev, secret, key, tmp_dir, Auth::Words)
}

/// As [`rekey_with_recovery`], authorised by the ALP-OS Password's slot
/// (ADR 0041: restore with the old password). The password and recovery
/// slots stay, so the person keeps the same password and words; only the
/// pool key in slot 0 (which went with the lost index) is new.
pub fn rekey_with_password(
    r: &mut dyn Run,
    dev: &str,
    password: &str,
    key: &PoolKey,
    tmp_dir: &std::path::Path,
) -> Result<()> {
    rekey_with(r, dev, password, key, tmp_dir, Auth::Password)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Auth {
    Words,
    Password,
}

fn rekey_with(
    r: &mut dyn Run,
    dev: &str,
    secret: &str,
    key: &PoolKey,
    tmp_dir: &std::path::Path,
    auth: Auth,
) -> Result<()> {
    if secret.is_empty() || secret.contains('\n') {
        return Err(HwError {
            code: CODE_OPEN,
            detail: "the recovery secret must be one non-empty line".into(),
        });
    }
    let key = key_bytes(key);
    if key.len() != 64 {
        return Err(HwError {
            code: CODE_OPEN,
            detail: "the pool key file is not 64 bytes".into(),
        });
    }
    // A key file left by a run killed during luksAddKey (tmpfs, 0600).
    if let Ok(dir) = std::fs::read_dir(tmp_dir) {
        for e in dir.flatten() {
            if e.file_name().to_string_lossy().starts_with(".new-key-") {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    let used = keyslots(r, dev)?;
    if used.contains(&0) && opens_with_key(r, dev, &key)? {
        return Ok(());
    }
    // Only the slots that stay count: a secret that opened slot 0 alone
    // would leave the member with no way in after slot 0 is cleared.
    let opens = match auth {
        Auth::Words => recovery_slot_opens(r, dev, secret)?,
        Auth::Password => password_slot_of(r, dev, secret)?.is_some(),
    };
    if !opens {
        return Err(HwError {
            code: CODE_OPEN,
            detail: format!("the secret opens no recovery or password slot of {dev}"),
        });
    }
    if used.contains(&0) {
        let out = r.run(
            "cryptsetup",
            &owned(&["luksKillSlot", "--batch-mode", dev, "0"]),
            None,
        );
        if !out.ok {
            return Err(err(CODE_OPEN, &format!("luksKillSlot {dev} 0"), &out));
        }
    }
    let file = tmp_dir.join(format!(".new-key-{}", std::process::id()));
    let written = {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let _ = std::fs::remove_file(&file);
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&file)
            .and_then(|mut f| f.write_all(&key).and_then(|_| f.sync_all()))
    };
    let out = written.map(|_| {
        let input = one_line(secret);
        r.run(
            "cryptsetup",
            &owned(&[
                "luksAddKey",
                "--batch-mode",
                "--new-key-slot=0",
                &format!("--new-keyfile={}", file.display()),
                "--new-keyfile-size=64",
                dev,
            ]),
            Some(&input),
        )
    });
    let _ = std::fs::remove_file(&file);
    match out {
        Err(e) => Err(HwError {
            code: CODE_OPEN,
            detail: format!("the new key file: {e}"),
        }),
        Ok(out) if !out.ok => Err(err(CODE_OPEN, &format!("luksAddKey {dev}"), &out)),
        Ok(_) => Ok(()),
    }
}

/// The real runner: the program with these arguments, stdin piped when
/// given (and then closed), output captured.
#[derive(Debug, Default)]
pub struct System;

impl Run for System {
    fn run(&mut self, program: &str, args: &[String], stdin: Option<&[u8]>) -> Out {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let child = Command::new(program)
            .args(args)
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(e) => {
                return Out {
                    ok: false,
                    code: None,
                    stdout: String::new(),
                    stderr: format!("{program}: {e}"),
                };
            }
        };
        if let (Some(bytes), Some(mut pipe)) = (stdin, child.stdin.take()) {
            let _ = pipe.write_all(bytes);
        }
        match child.wait_with_output() {
            Ok(o) => Out {
                ok: o.status.success(),
                code: o.status.code(),
                stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
                stderr: hide_bytes(&o.stderr, stdin.unwrap_or_default()),
            },
            Err(e) => Out {
                ok: false,
                code: None,
                stdout: String::new(),
                stderr: format!("{program}: {e}"),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alp_hw::{DiskId, PoolMember, Protection, RaidProfile};
    use std::collections::{HashMap, HashSet};

    /// A tiny model of the machine: what `blkid -p` reports per device,
    /// which mappings and directories exist, what is mounted.
    #[derive(Default)]
    struct Mock {
        probes: HashMap<(String, String), String>,
        exists: HashSet<String>,
        mounted: HashSet<String>,
        calls: Vec<(String, Vec<String>, bool)>,
        fail: Option<&'static str>,
        key_seen: Vec<Vec<u8>>,
        /// LUKS headers without a key slot (power cut during luksFormat).
        no_slots: HashSet<String>,
        /// `--test-passphrase` with the pool key fails on these.
        key_wrong: HashSet<String>,
        /// `--test-passphrase` with the recovery words fails on these.
        words_wrong: HashSet<String>,
        /// `luksDump` key slot lines for these (default: slot 0 only).
        dump: HashMap<String, String>,
        /// `cryptsetup open` of these fails with this exit code.
        open_code: HashMap<String, i32>,
        /// A disk is lost to Btrfs: only a `degraded` mount works.
        lost: bool,
    }

    #[test]
    fn a_replaced_disk_is_known_by_the_id_it_still_has() {
        let list = "/dev/loop-a \n/dev/loop-a1 AB\n/dev/loop-b1 AB\n/dev/loop-c1 CD\n\
                    /dev/loop-d1 AB\n/dev/loop-e \n";
        let ours = |d: &[&str]| d.iter().map(|d| (*d).to_string()).collect::<Vec<_>>();
        let of = |d: &[&str]| others(list, &ours(d));
        assert_eq!(of(&["/dev/loop-a1", "/dev/loop-d1"]), ["/dev/loop-b1"]);
        // One without an id yet is no reason to hold every empty disk.
        assert!(of(&["/dev/loop-c1", "/dev/loop-e"]).is_empty());
        assert!(others("", &ours(&["/dev/loop-a1"])).is_empty());
    }

    #[test]
    fn wrong_words_are_wrong_words_also_when_one_is_in_the_sentence() {
        let said = "echo 'No key available with this passphrase.' >&2; exit 2";
        let args = ["-c".to_string(), said.to_string()];
        let out = System.run("sh", &args, Some(b"abandon-key-able\n"));
        assert!(!out.stderr.contains("No key available"), "{out:?}");
        assert!(wrong_secret(&out));
        let out = System.run("sh", &["-c".into(), "exit 2".into()], Some(b"abandon"));
        assert!(!wrong_secret(&out));
    }

    #[test]
    fn a_program_that_repeats_the_key_does_not_reach_the_log() {
        let args = ["-c".to_string(), "cat >&2; exit 1".to_string()];
        let key: Vec<u8> = (0..64u8).map(|i| i.wrapping_mul(151) ^ 0x5a).collect();
        let out = System.run("sh", &args, Some(&key));
        assert_eq!(
            (out.code, out.stderr.as_str()),
            (Some(1), "<hidden>"),
            "{out:?}"
        );
    }

    impl Mock {
        fn set(&mut self, dev: &str, tag: &str, v: &str) {
            self.probes.insert((dev.into(), tag.into()), v.into());
        }
        fn ran(&self, program: &str) -> Vec<&Vec<String>> {
            self.calls
                .iter()
                .filter(|c| c.0 == program)
                .map(|c| &c.1)
                .collect()
        }
    }

    fn ok(stdout: &str) -> Out {
        Out {
            ok: true,
            code: None,
            stdout: stdout.into(),
            stderr: String::new(),
        }
    }
    fn no() -> Out {
        Out {
            ok: false,
            code: None,
            stdout: String::new(),
            stderr: "failed".into(),
        }
    }

    impl Run for Mock {
        fn run(&mut self, program: &str, args: &[String], stdin: Option<&[u8]>) -> Out {
            self.calls
                .push((program.into(), args.to_vec(), stdin.is_some()));
            if let Some(b) = stdin {
                self.key_seen.push(b.to_vec());
            }
            if self.fail == Some(program) {
                return no();
            }
            let a = |i: usize| args[i].as_str();
            match program {
                // Nothing found: exit 2 without output (blkid -p).
                "blkid" => match self.probes.get(&(a(5).into(), a(4).into())) {
                    Some(v) => ok(v),
                    None => Out {
                        ok: false,
                        code: Some(2),
                        stdout: String::new(),
                        stderr: String::new(),
                    },
                },
                "cryptsetup" if a(0) == "luksDump" => {
                    if let Some(d) = self.dump.get(a(1)) {
                        ok(&format!("Keyslots:\n{d}Tokens:\n"))
                    } else if self.no_slots.contains(a(1)) {
                        ok("Keyslots:\nTokens:\n")
                    } else {
                        ok("Keyslots:\n  0: luks2\n")
                    }
                }
                "test" => {
                    if self.exists.contains(a(1)) {
                        ok("")
                    } else {
                        no()
                    }
                }
                "mountpoint" => {
                    if self.mounted.contains(a(1)) {
                        ok("")
                    } else {
                        no()
                    }
                }
                "cryptsetup" if a(0) == "luksFormat" => {
                    let dev = args.last().unwrap().clone();
                    self.no_slots.remove(&dev);
                    self.set(&dev, "TYPE", "crypto_LUKS");
                    self.set(&dev, "LABEL", LABEL);
                    ok("")
                }
                "cryptsetup" if a(0) == "open" && a(1) == "--test-passphrase" => {
                    let dev = args.last().unwrap().clone();
                    let by_key = args.iter().any(|x| x == "--key-file=-");
                    let slot0 = args.iter().any(|x| x == "--key-slot=0");
                    if slot0 && self.dump.get(&dev).is_some_and(|d| !d.contains("  0: ")) {
                        return Out {
                            ok: false,
                            code: None,
                            stdout: String::new(),
                            stderr: "No usable keyslot is available.".into(),
                        };
                    }
                    let wrong = if by_key {
                        self.key_wrong.contains(&dev)
                    } else {
                        self.words_wrong.contains(&dev)
                    };
                    if wrong {
                        Out {
                            ok: false,
                            code: None,
                            stdout: String::new(),
                            stderr: "No key available with this passphrase.".into(),
                        }
                    } else {
                        ok("")
                    }
                }
                "cryptsetup"
                    if a(0) == "open" && self.open_code.contains_key(&args[args.len() - 2]) =>
                {
                    Out {
                        code: self.open_code.get(&args[args.len() - 2]).copied(),
                        ..no()
                    }
                }
                "cryptsetup" if a(0) == "open" => {
                    let name = args.last().unwrap();
                    self.exists.insert(format!("/dev/mapper/{name}"));
                    ok("")
                }
                "mkfs.btrfs" => {
                    for dev in &args[8..] {
                        self.set(dev, "TYPE", "btrfs");
                        self.set(dev, "LABEL", LABEL);
                        self.set(dev, "UUID", "f00d-uuid");
                    }
                    ok("")
                }
                // Every probed device with this UUID (what the scan finds).
                "btrfs" if a(0) == "filesystem" && a(1) == "show" => {
                    let devs: Vec<String> = self
                        .probes
                        .iter()
                        .filter(|((_, t), v)| t == "UUID" && *v == a(2))
                        .map(|((d, _), _)| d.clone())
                        .collect();
                    let mut s = format!(
                        "Label: 'alp-pool'  uuid: {}\n\tTotal devices {} FS bytes used 1.00MiB\n",
                        a(2),
                        devs.len()
                    );
                    for (i, d) in devs.iter().enumerate() {
                        s += &format!("\tdevid    {} size 1.00GiB used 0.00B path {d}\n", i + 1);
                    }
                    ok(&s)
                }
                "mount" if self.lost && !a(3).contains("degraded") => no(),
                "mount" => {
                    self.mounted.insert(args.last().unwrap().clone());
                    ok("")
                }
                "btrfs" if a(0) == "subvolume" => {
                    self.exists.insert(a(2).into());
                    ok("")
                }
                _ => ok(""),
            }
        }
    }

    fn plan(n: usize) -> PoolPlan {
        let (data, metadata) = if n == 1 {
            (RaidProfile::Single, RaidProfile::Dup)
        } else {
            (RaidProfile::Raid1, RaidProfile::Raid1)
        };
        PoolPlan {
            members: (0..n)
                .map(|i| PoolMember::ExistingPartition {
                    disk: DiskId(format!("d{i}")),
                    partition_uuid: format!("u{i}"),
                })
                .collect(),
            data_profile: data,
            metadata_profile: metadata,
            usable_bytes: 1,
            protection: Protection::DiskFailure,
        }
    }

    fn key() -> PoolKey {
        let mut b: &[u8] = &[5u8; 64];
        PoolKey::read_from(&mut b).unwrap()
    }

    fn devs(n: usize) -> Vec<String> {
        (0..n)
            .map(|i| format!("/dev/vd{}1", (b'b' + i as u8) as char))
            .collect()
    }

    const MNT: &str = "/var/lib/alp-pool";
    /// Written out: without `nologreplay` the good disk is written to.
    const NO_WRITE: &str = "noatime,degraded,ro,rescue=nologreplay";

    #[test]
    fn two_disks_make_a_raid1_pool() {
        let mut m = Mock::default();
        let id = create(&plan(2), &devs(2), &key(), MNT, &mut m).unwrap();
        assert_eq!(id, PoolId("f00d-uuid".into()));
        let formats = m
            .ran("cryptsetup")
            .into_iter()
            .filter(|a| a[0] == "luksFormat")
            .count();
        assert_eq!(formats, 2);
        let mkfs = m.ran("mkfs.btrfs");
        assert_eq!(
            mkfs[0],
            &owned(&[
                "-L",
                "alp-pool",
                "-O",
                "block-group-tree",
                "-d",
                "raid1",
                "-m",
                "raid1",
                "/dev/mapper/alp-pool-0",
                "/dev/mapper/alp-pool-1"
            ])
        );
        let subs: Vec<_> = m
            .ran("btrfs")
            .into_iter()
            .filter(|a| a[0] == "subvolume")
            .map(|a| a[2].clone())
            .collect();
        assert_eq!(
            subs,
            ["@archive", "@immich", "@snapshots"].map(|s| format!("{MNT}/{s}"))
        );
    }

    #[test]
    fn one_disk_keeps_one_copy_and_two_of_the_metadata() {
        let mut m = Mock::default();
        create(&plan(1), &devs(1), &key(), MNT, &mut m).unwrap();
        let mkfs = m.ran("mkfs.btrfs");
        assert_eq!(&mkfs[0][4..8], &owned(&["-d", "single", "-m", "dup"])[..]);
    }

    #[test]
    fn the_key_goes_only_to_stdin() {
        let mut m = Mock::default();
        create(&plan(2), &devs(2), &key(), MNT, &mut m).unwrap();
        for (prog, args, stdin) in &m.calls {
            assert!(!args.iter().any(|a| a.contains('\u{5}')), "{prog} argv");
            if prog == "cryptsetup" {
                assert!(*stdin && args.contains(&"--key-file=-".to_string()));
            }
        }
        assert!(m.key_seen.iter().all(|k| k == &[5u8; 64]));
    }

    #[test]
    fn a_second_run_resumes_without_formatting_again() {
        let mut m = Mock {
            fail: Some("mount"),
            ..Mock::default()
        };
        assert_eq!(
            create(&plan(2), &devs(2), &key(), MNT, &mut m)
                .unwrap_err()
                .code,
            CODE_CREATE
        );
        m.fail = None;
        m.calls.clear();
        // The mappings were closed by the restart; the headers stay.
        m.exists.clear();
        create(&plan(2), &devs(2), &key(), MNT, &mut m).unwrap();
        assert!(
            m.ran("cryptsetup")
                .iter()
                .all(|a| a[0] == "open" || a[0] == "luksDump")
        );
        assert!(m.ran("mkfs.btrfs").is_empty());
    }

    #[test]
    fn a_header_without_a_key_slot_is_formatted_again() {
        // Power cut between the LUKS2 header and its first key slot.
        let mut m = Mock::default();
        for d in devs(2) {
            m.set(&d, "TYPE", "crypto_LUKS");
            m.set(&d, "LABEL", LABEL);
        }
        m.no_slots.insert("/dev/vdb1".into());
        create(&plan(2), &devs(2), &key(), MNT, &mut m).unwrap();
        let formatted: Vec<_> = m
            .ran("cryptsetup")
            .into_iter()
            .filter(|a| a[0] == "luksFormat")
            .map(|a| a.last().unwrap().clone())
            .collect();
        assert_eq!(formatted, ["/dev/vdb1"]);
    }

    #[test]
    fn a_failed_probe_never_formats() {
        // blkid -p exit 8 (two signatures) or an I/O error: not "empty".
        struct Bad(Mock);
        impl Run for Bad {
            fn run(&mut self, p: &str, a: &[String], i: Option<&[u8]>) -> Out {
                if p == "blkid" && a.last().map(String::as_str) == Some("/dev/vdc1") {
                    return Out {
                        ok: false,
                        code: None,
                        stdout: String::new(),
                        stderr: "ambivalent result".into(),
                    };
                }
                self.0.run(p, a, i)
            }
        }
        let mut b = Bad(Mock::default());
        let e = create(&plan(2), &devs(2), &key(), MNT, &mut b).unwrap_err();
        assert_eq!(e.code, CODE_CREATE);
        assert!(
            !b.0.ran("cryptsetup")
                .iter()
                .any(|a| a[0] == "luksFormat" && a.last().unwrap() == "/dev/vdc1")
        );
    }

    /// `blkid` says "nothing found" for it as well (ADR 0072).
    #[test]
    fn a_disk_that_cannot_be_read_is_not_empty() {
        for plain in [false, true] {
            let mut m = Mock {
                fail: Some("dd"),
                ..Mock::default()
            };
            let made = if plain {
                create_plain(&plan(2), &devs(2), MNT, &mut m)
            } else {
                create(&plan(2), &devs(2), &key(), MNT, &mut m)
            };
            assert_eq!(made.unwrap_err().code, CODE_CREATE);
            assert!(m.ran("mkfs.btrfs").is_empty());
            assert!(!m.ran("cryptsetup").iter().any(|a| a[0] == "luksFormat"));
        }
    }

    #[test]
    fn an_empty_partition_is_formatted() {
        // blkid -p on an empty GPT partition: exit 0, only PART_ENTRY_*
        // values, so the TYPE filter prints nothing.
        struct PartOnly(Mock);
        impl Run for PartOnly {
            fn run(&mut self, p: &str, a: &[String], i: Option<&[u8]>) -> Out {
                if p == "blkid" && a.contains(&"TYPE".to_string()) {
                    let _ = self.0.run(p, a, i);
                    return Out {
                        ok: true,
                        code: None,
                        stdout: String::new(),
                        stderr: String::new(),
                    };
                }
                self.0.run(p, a, i)
            }
        }
        let mut b = PartOnly(Mock::default());
        create(&plan(2), &devs(2), &key(), MNT, &mut b).unwrap();
        let formatted =
            b.0.ran("cryptsetup")
                .iter()
                .filter(|a| a[0] == "luksFormat")
                .count();
        assert_eq!(formatted, 2);
    }

    #[test]
    fn something_foreign_is_never_formatted() {
        let mut m = Mock::default();
        m.set("/dev/vdc1", "TYPE", "ntfs");
        let e = create(&plan(2), &devs(2), &key(), MNT, &mut m).unwrap_err();
        assert_eq!(e.code, CODE_CREATE);
        assert!(m.ran("mkfs.btrfs").is_empty());
        assert!(
            !m.ran("cryptsetup")
                .iter()
                .any(|a| a[0] == "luksFormat" && a.last().unwrap() == "/dev/vdc1")
        );
    }

    #[test]
    fn open_full_and_degraded() {
        let mut m = Mock::default();
        create(&plan(2), &devs(2), &key(), MNT, &mut m).unwrap();
        let d = devs(2);
        let mut m2 = Mock {
            probes: m.probes.clone(),
            ..Mock::default()
        };
        let all = vec![(d[0].clone(), true), (d[1].clone(), true)];
        assert_eq!(open(&all, 1, &key(), MNT, &mut m2).unwrap(), Opened::Full);
        assert!(m2.ran("mount")[0].contains(&RW_OPTS.to_string()));

        let mut m3 = Mock {
            probes: m.probes.clone(),
            ..Mock::default()
        };
        let one = vec![(d[0].clone(), true), (d[1].clone(), false)];
        assert_eq!(
            open(&one, 1, &key(), MNT, &mut m3).unwrap(),
            Opened::Degraded {
                missing: vec![d[1].clone()],
                broken: vec![],
            }
        );
        assert!(m3.ran("mount")[0].contains(&NO_WRITE.to_string()));
        assert!(m3.ran("cryptsetup").iter().all(|a| a[0] == "open"));
    }

    #[test]
    fn close_unmounts_before_closing() {
        let mut m = Mock::default();
        create(&plan(2), &devs(2), &key(), MNT, &mut m).unwrap();
        m.calls.clear();
        close(2, MNT, &mut m).unwrap();
        let order: Vec<_> = m
            .calls
            .iter()
            .filter(|c| c.0 == "umount" || c.0 == "cryptsetup")
            .map(|c| format!("{} {}", c.0, c.1.join(" ")))
            .collect();
        assert_eq!(
            order,
            [
                format!("umount {MNT}"),
                "cryptsetup close alp-pool-0".into(),
                "cryptsetup close alp-pool-1".into()
            ]
        );
        let mut m = Mock {
            fail: Some("umount"),
            ..Mock::default()
        };
        m.mounted.insert(MNT.into());
        m.exists.insert("/dev/mapper/alp-pool-0".into());
        assert!(close(1, MNT, &mut m).is_err());
        assert!(m.ran("cryptsetup").is_empty());
    }

    #[test]
    fn open_refuses_too_many_missing_and_foreign_disks() {
        let d = devs(2);
        let mut m = Mock::default();
        let none = vec![(d[0].clone(), true), (d[1].clone(), false)];
        assert_eq!(
            open(&none, 0, &key(), MNT, &mut m).unwrap_err().code,
            CODE_OPEN
        );
        // Present but not ours: never formatted on open.
        let both = vec![(d[0].clone(), true), (d[1].clone(), true)];
        assert_eq!(
            open(&both, 1, &key(), MNT, &mut m).unwrap_err().code,
            CODE_OPEN
        );
        assert!(m.ran("cryptsetup").iter().all(|a| a[0] != "luksFormat"));
    }

    /// A made two-disk pool, encrypted or not, after a restart.
    fn made(encrypted: bool) -> Mock {
        let mut m = Mock::default();
        if encrypted {
            create(&plan(2), &devs(2), &key(), MNT, &mut m).unwrap();
        } else {
            create_plain(&plan(2), &devs(2), MNT, &mut m).unwrap();
        }
        Mock {
            probes: m.probes,
            ..Mock::default()
        }
    }

    fn open_both(encrypted: bool, can_lose: usize, m: &mut Mock) -> Result<Opened> {
        let all: Vec<_> = devs(2).into_iter().map(|d| (d, true)).collect();
        let r = if encrypted {
            open(&all, can_lose, &key(), MNT, m)
        } else {
            open_plain(&all, can_lose, MNT, m)
        };
        // Whatever happens: no disk is written to by opening.
        assert!(m.ran("mkfs.btrfs").is_empty());
        assert!(
            m.ran("cryptsetup")
                .iter()
                .all(|a| ["open", "status"].contains(&a[0].as_str()))
        );
        r
    }

    #[test]
    fn a_mirror_opens_read_only_without_a_disk_that_cannot_be_read() {
        for (bad, good) in [(0, 1), (1, 0)] {
            let d = devs(2);
            let left = Opened::Degraded {
                missing: vec![],
                broken: vec![d[bad].clone()],
            };
            // The header is gone or unreadable (blkid finds nothing).
            for encrypted in [true, false] {
                let mut m = made(encrypted);
                m.probes.retain(|(dev, _), _| *dev != d[bad]);
                assert_eq!(open_both(encrypted, 1, &mut m).unwrap(), left);
                let mounts = m.ran("mount");
                assert_eq!(mounts.len(), 1);
                assert_eq!(mounts[0][3], NO_WRITE);
                let from = if encrypted {
                    format!("/dev/mapper/alp-pool-{good}")
                } else {
                    d[good].clone()
                };
                assert_eq!(mounts[0][4], from);
                // One disk, or a pool without a second copy: refused, and
                // not as "missing" (alp-live would try again for ever).
                m.mounted.clear();
                let e = open_both(encrypted, 0, &mut m).unwrap_err();
                assert!(!e.detail.contains(DISKS_MISSING), "{}", e.detail);
            }
            // The header is fine, the key slot gives I/O errors (exit 1).
            let mut m = made(true);
            m.open_code.insert(d[bad].clone(), 1);
            assert_eq!(open_both(true, 1, &mut m).unwrap(), left);
            // It opens, but nothing behind it can be read.
            let mut m = made(true);
            m.lost = true;
            let map = format!("/dev/mapper/alp-pool-{bad}");
            m.probes.retain(|(dev, _), _| *dev != map);
            assert_eq!(open_both(true, 1, &mut m).unwrap(), left);
            assert_eq!(
                m.ran("mount").last().unwrap()[4],
                format!("/dev/mapper/alp-pool-{good}")
            );
        }
    }

    #[test]
    fn a_wrong_key_is_never_taken_for_a_broken_disk() {
        let d = devs(2);
        // 2: no key slot opens; 3: out of memory; 5: in use. On one disk or
        // on both, also beside a disk that really is broken.
        for code in [2, 3, 5] {
            for refused in [&d[..1], &d[1..], &d[..]] {
                let mut m = made(true);
                m.open_code = refused.iter().map(|x| (x.clone(), code)).collect();
                assert!(open_both(true, 1, &mut m).is_err());
                assert!(m.ran("mount").is_empty());
            }
            let mut m = made(true);
            m.probes.retain(|(dev, _), _| *dev != d[0]);
            m.open_code.insert(d[1].clone(), code);
            assert!(open_both(true, 1, &mut m).is_err());
            assert!(m.ran("mount").is_empty());
        }
    }

    #[test]
    fn a_mirror_with_no_disk_left_is_refused() {
        let d = devs(2);
        for encrypted in [true, false] {
            // Both cannot be read.
            let mut m = made(encrypted);
            m.probes.clear();
            let e = open_both(encrypted, 1, &mut m).unwrap_err();
            assert!(!e.detail.contains(DISKS_MISSING), "{}", e.detail);
            // One missing, the other broken: once the missing one is
            // connected, opening is tried again.
            let one = [(d[0].clone(), false), (d[1].clone(), true)];
            let e = if encrypted {
                open(&one, 1, &key(), MNT, &mut m)
            } else {
                open_plain(&one, 1, MNT, &mut m)
            }
            .unwrap_err();
            assert!(e.detail.contains(DISKS_MISSING), "{}", e.detail);
            assert!(m.ran("mount").is_empty());
        }
        // Both can be read and the mount still fails: that error, no guess.
        let mut m = made(true);
        m.lost = true;
        assert!(open_both(true, 1, &mut m).is_err());
        assert_eq!(m.ran("mount").len(), 1);
    }

    #[test]
    fn plain_pool_has_no_luks_and_the_same_layout() {
        let mut m = Mock::default();
        let id = create_plain(&plan(2), &devs(2), MNT, &mut m).unwrap();
        assert_eq!(id, PoolId("f00d-uuid".into()));
        assert!(m.ran("cryptsetup").is_empty());
        assert!(m.key_seen.is_empty());
        assert_eq!(
            m.ran("mkfs.btrfs")[0],
            &owned(&[
                "-L",
                "alp-pool",
                "-O",
                "block-group-tree",
                "-d",
                "raid1",
                "-m",
                "raid1",
                "/dev/vdb1",
                "/dev/vdc1"
            ])
        );
        let subs = m
            .ran("btrfs")
            .into_iter()
            .filter(|a| a[0] == "subvolume")
            .count();
        assert_eq!(subs, 3);
        // A second run (resume) does not format again.
        m.calls.clear();
        m.mounted.clear();
        create_plain(&plan(2), &devs(2), MNT, &mut m).unwrap();
        assert!(m.ran("mkfs.btrfs").is_empty());
        // Open: mounted from the partitions themselves, no keys.
        let d = devs(2);
        let mut m2 = Mock {
            probes: m.probes.clone(),
            ..Mock::default()
        };
        m2.set(&d[1], "TYPE", "btrfs");
        m2.set(&d[1], "LABEL", LABEL);
        let all = vec![(d[0].clone(), true), (d[1].clone(), true)];
        assert_eq!(open_plain(&all, 1, MNT, &mut m2).unwrap(), Opened::Full);
        assert!(m2.ran("cryptsetup").is_empty());
        assert_eq!(m2.ran("mount")[0][4], d[0]);
        let one = vec![(d[0].clone(), true), (d[1].clone(), false)];
        let mut m3 = Mock {
            probes: m2.probes.clone(),
            ..Mock::default()
        };
        assert!(matches!(
            open_plain(&one, 1, MNT, &mut m3).unwrap(),
            Opened::Degraded { .. }
        ));
        assert!(m3.ran("mount")[0].contains(&NO_WRITE.to_string()));
        assert_eq!(
            open_plain(&one, 0, MNT, &mut Mock::default())
                .unwrap_err()
                .code,
            CODE_OPEN
        );
    }

    #[test]
    fn plain_pool_never_formats_or_mounts_something_foreign() {
        let mut m = Mock::default();
        m.set("/dev/vdc1", "TYPE", "crypto_LUKS");
        assert_eq!(
            create_plain(&plan(2), &devs(2), MNT, &mut m)
                .unwrap_err()
                .code,
            CODE_CREATE
        );
        assert!(m.ran("mkfs.btrfs").is_empty());
        let mut m = Mock::default();
        m.set("/dev/vdb1", "TYPE", "ntfs");
        let all = vec![("/dev/vdb1".to_string(), true)];
        assert_eq!(
            open_plain(&all, 0, MNT, &mut m).unwrap_err().code,
            CODE_OPEN
        );
        assert!(m.ran("mount").is_empty());
    }

    #[test]
    fn a_resume_needs_one_whole_pool_on_every_member() {
        let stale = |m: &mut Mock, dev: &str, uuid: &str| {
            m.set(dev, "TYPE", "btrfs");
            m.set(dev, "LABEL", LABEL);
            m.set(dev, "UUID", uuid);
        };
        // An older pool on the first member only: the second would never
        // join, so nothing is formatted or mounted.
        let mut m = Mock::default();
        stale(&mut m, "/dev/vdb1", "old-1");
        let e = create_plain(&plan(2), &devs(2), MNT, &mut m).unwrap_err();
        assert_eq!(e.code, CODE_CREATE);
        assert!(m.ran("mkfs.btrfs").is_empty());
        assert!(m.ran("mount").is_empty());
        // The same on the second member only.
        let mut m = Mock::default();
        stale(&mut m, "/dev/vdc1", "old-1");
        assert!(create_plain(&plan(2), &devs(2), MNT, &mut m).is_err());
        assert!(m.ran("mkfs.btrfs").is_empty());
        // Two different pools.
        let mut m = Mock::default();
        stale(&mut m, "/dev/vdb1", "old-1");
        stale(&mut m, "/dev/vdc1", "old-2");
        assert!(create_plain(&plan(2), &devs(2), MNT, &mut m).is_err());
        assert!(m.ran("mkfs.btrfs").is_empty());
        // One pool, but with a third disk that is not in the plan.
        let mut m = Mock::default();
        stale(&mut m, "/dev/vdb1", "old-1");
        stale(&mut m, "/dev/vdc1", "old-1");
        stale(&mut m, "/dev/vdd1", "old-1");
        assert!(create_plain(&plan(2), &devs(2), MNT, &mut m).is_err());
        assert!(m.ran("mount").is_empty());
        // Exactly these two disks: a resumed run, not formatted again.
        let mut m = Mock::default();
        stale(&mut m, "/dev/vdb1", "old-1");
        stale(&mut m, "/dev/vdc1", "old-1");
        let id = create_plain(&plan(2), &devs(2), MNT, &mut m).unwrap();
        assert_eq!(id, PoolId("old-1".into()));
        assert!(m.ran("mkfs.btrfs").is_empty());
    }

    #[test]
    fn whole_fs_counts_devices() {
        let two = "Label: 'alp-pool'  uuid: u\n\tTotal devices 2 FS bytes used 1MiB\n\tdevid    1 size 1GiB used 0 path /dev/vdb1\n\tdevid    2 size 1GiB used 0 path /dev/vdc1\n";
        assert!(whole_fs(two, 2));
        assert!(!whole_fs(two, 1));
        let gone = "Label: 'alp-pool'  uuid: u\n\tTotal devices 2 FS bytes used 1MiB\n\tdevid    1 size 1GiB used 0 path /dev/vdb1\n\t*** Some devices missing\n";
        assert!(!whole_fs(gone, 2));
        assert!(!whole_fs("", 2));
    }

    #[test]
    fn what_a_mapping_is_open_on() {
        let s = "/dev/mapper/alp-pool-0 is active and is in use.\n  type:    LUKS2\n  \
                 cipher:  aes-xts-plain64\n  device:  /dev/sdb1\n  mode:    read/write\n";
        assert_eq!(backing(s), Some("/dev/sdb1"));
        assert_eq!(backing("/dev/mapper/alp-pool-0 is inactive.\n"), None);
    }

    const DUMP: &str = "LUKS header information\nVersion:       \t2\n\nData segments:\n  0: crypt\n\toffset: 16777216 [bytes]\nKeyslots:\n  0: luks2\n\tKey:        512 bits\n  2: luks2\n\tKey:        512 bits\nTokens:\n  0: systemd-tpm2\n\tKeyslot:    3\nDigests:\n  0: pbkdf2\n";

    #[test]
    fn reopen_moves_slot_0_to_the_new_key_with_the_words() {
        let tmp = std::env::temp_dir().join(format!("alp-rekey-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        let key = PoolKey::generate().unwrap();
        let both = "  0: luks2\n  1: luks2\n";
        let ops = |m: &Mock| -> Vec<String> {
            m.ran("cryptsetup")
                .into_iter()
                .map(|a| a[0].clone())
                .collect()
        };
        let mut m = Mock::default();
        m.dump.insert("/dev/vdb1".into(), both.into());
        m.dump.insert("/dev/vdc1".into(), both.into());
        m.words_wrong.insert("/dev/vdc1".into());
        assert!(recovery_slot_opens(&mut m, "/dev/vdb1", "s3cret").unwrap());
        assert!(!recovery_slot_opens(&mut m, "/dev/vdc1", "s3cret").unwrap());
        // Only a recovery slot counts: words never tested on slot 0.
        assert!(
            !m.ran("cryptsetup")
                .iter()
                .any(|a| a.contains(&"--key-slot=0".to_string()))
        );
        // Words that open no recovery slot: slot 0 is never cleared.
        m.key_wrong.insert("/dev/vdc1".into());
        m.calls.clear();
        assert!(rekey_with_recovery(&mut m, "/dev/vdc1", "s3cret", &key, &tmp).is_err());
        assert!(!ops(&m).contains(&"luksKillSlot".to_string()));
        // Slot 0 holds the lost index's key: cleared, then the new key
        // added; a key file left by a killed run is removed first.
        std::fs::write(tmp.join(".new-key-1"), b"old").unwrap();
        m.key_wrong.insert("/dev/vdb1".into());
        m.calls.clear();
        m.key_seen.clear();
        rekey_with_recovery(&mut m, "/dev/vdb1", "s3cret", &key, &tmp).unwrap();
        assert_eq!(
            ops(&m),
            [
                "luksDump",
                "open",
                "luksDump",
                "open",
                "luksKillSlot",
                "luksAddKey"
            ]
        );
        let add = m.ran("cryptsetup")[5].clone();
        assert!(add.contains(&"--new-key-slot=0".to_string()), "{add:?}");
        assert!(add.iter().any(|a| a.starts_with("--new-keyfile=")));
        // The secret only on stdin; the key file is gone afterwards.
        assert!(!add.iter().any(|a| a.contains("s3cret")));
        assert_eq!(m.key_seen.last().unwrap(), b"s3cret\n");
        assert_eq!(std::fs::read_dir(&tmp).unwrap().count(), 0);
        // Done before (a resumed start): nothing changes.
        m.key_wrong.clear();
        m.calls.clear();
        rekey_with_recovery(&mut m, "/dev/vdb1", "s3cret", &key, &tmp).unwrap();
        assert_eq!(ops(&m), ["luksDump", "open"], "only the checks");
        // Cut after the kill: slot 0 empty ("No usable keyslot" from the
        // key test is "does not open"), the add still happens.
        let mut m = Mock::default();
        m.dump.insert("/dev/vdb1".into(), "  1: luks2\n".into());
        assert!(!opens_with_key(&mut m, "/dev/vdb1", &key_bytes(&key)).unwrap());
        m.calls.clear();
        rekey_with_recovery(&mut m, "/dev/vdb1", "s3cret", &key, &tmp).unwrap();
        assert_eq!(ops(&m), ["luksDump", "luksDump", "open", "luksAddKey"]);
        assert!(rekey_with_recovery(&mut m, "/dev/vdb1", "a\nb", &key, &tmp).is_err());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn keyslots_only_from_their_section() {
        assert_eq!(parse_keyslots(DUMP), [0, 2]);
        assert!(parse_keyslots("").is_empty());
    }

    #[test]
    fn recovery_slots_only_and_secrets_on_stdin() {
        let key = PoolKey::generate().unwrap();
        let mut m = Mock::default();
        // Slot 0 (the pool key) or any other slot is never touched.
        for bad in [0u8, 3, 31] {
            assert!(add_recovery(&mut m, "/dev/vdb1", &key, "abc", bad).is_err());
            assert!(remove_recovery(&mut m, "/dev/vdb1", bad).is_err());
            assert!(test_recovery(&mut m, "/dev/vdb1", "abc", bad).is_err());
        }
        assert!(m.calls.is_empty());
        assert!(add_recovery(&mut m, "/dev/vdb1", &key, "two\nlines", 1).is_err());
        assert!(add_recovery(&mut m, "/dev/vdb1", &key, "", 1).is_err());
        add_recovery(&mut m, "/dev/vdb1", &key, "s3cret-hex", 2).unwrap();
        let args = m.ran("cryptsetup")[0].clone();
        assert!(args.contains(&"--new-key-slot=2".to_string()), "{args:?}");
        assert!(args.contains(&"--keyfile-size=64".to_string()));
        // Neither the key nor the secret is in argv.
        assert!(!args.iter().any(|a| a.contains("s3cret")));
        let sent = m.key_seen.last().unwrap();
        assert_eq!(sent.len(), 64 + "s3cret-hex".len() + 1);
        assert_eq!(&sent[..64], key_bytes(&key).as_slice());
        assert_eq!(&sent[64..], b"s3cret-hex\n");
    }

    #[test]
    fn password_slots_only_and_on_stdin() {
        let key = PoolKey::generate().unwrap();
        let mut m = Mock::default();
        // The pool key's slot and the words' slots are never touched.
        for bad in [0u8, 1, 2, 5] {
            assert!(add_password(&mut m, "/dev/vdb1", &key, "pw", bad).is_err());
            assert!(remove_password(&mut m, "/dev/vdb1", bad).is_err());
            assert!(test_password(&mut m, "/dev/vdb1", "pw", bad).is_err());
        }
        assert!(m.calls.is_empty());
        assert!(add_password(&mut m, "/dev/vdb1", &key, "a\nb", 3).is_err());
        assert!(add_password(&mut m, "/dev/vdb1", &key, "", 3).is_err());
        // A password with a newline opens nothing (cryptsetup would test
        // only its first line).
        assert!(!test_password(&mut m, "/dev/vdb1", "a\nb", 3).unwrap());
        assert_eq!(password_slot_of(&mut m, "/dev/vdb1", "a\nb").unwrap(), None);
        assert!(m.calls.is_empty());
        add_password(&mut m, "/dev/vdb1", &key, "Pw-Secret1", 4).unwrap();
        let args = m.ran("cryptsetup")[0].clone();
        assert!(args.contains(&"--new-key-slot=4".to_string()), "{args:?}");
        let pos = args.iter().position(|a| a == "--pbkdf-memory").unwrap();
        assert_eq!(args[pos + 1], SLOT_PBKDF_MEMORY_KIB);
        assert!(
            args.windows(2)
                .any(|w| w[0] == "--pbkdf" && w[1] == "argon2id")
        );
        assert!(!args.iter().any(|a| a.contains("Pw-Secret1")));
        let sent = m.key_seen.last().unwrap();
        assert_eq!(&sent[..64], key_bytes(&key).as_slice());
        assert_eq!(&sent[64..], b"Pw-Secret1\n");
    }

    #[test]
    fn password_slot_found_only_among_slots_three_and_four() {
        let mut m = Mock::default();
        m.dump.insert(
            "/dev/vdb1".into(),
            "  0: luks2\n  1: luks2\n  4: luks2\n".into(),
        );
        assert_eq!(
            password_slot_of(&mut m, "/dev/vdb1", "pw").unwrap(),
            Some(4)
        );
        let tested: Vec<_> = m
            .ran("cryptsetup")
            .into_iter()
            .filter(|a| a[0] == "open")
            .collect();
        assert_eq!(tested.len(), 1);
        assert!(tested[0].contains(&"--key-slot=4".to_string()));
        m.words_wrong.insert("/dev/vdb1".into());
        assert_eq!(password_slot_of(&mut m, "/dev/vdb1", "pw").unwrap(), None);
        // No password slot at all: nothing is tested.
        let mut m = Mock::default();
        m.dump
            .insert("/dev/vdb1".into(), "  0: luks2\n  1: luks2\n".into());
        assert_eq!(password_slot_of(&mut m, "/dev/vdb1", "pw").unwrap(), None);
        assert!(!m.ran("cryptsetup").iter().any(|a| a[0] == "open"));
    }

    #[test]
    fn rekey_with_the_password_keeps_its_slot_and_the_words() {
        let tmp = std::env::temp_dir().join(format!("alp-rekey-pw-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        let key = PoolKey::generate().unwrap();
        let ops = |m: &Mock| -> Vec<String> {
            m.ran("cryptsetup")
                .into_iter()
                .map(|a| a[0].clone())
                .collect()
        };
        // No password slot (an archive made before 0.3): slot 0 stays.
        let mut m = Mock::default();
        m.dump
            .insert("/dev/vdb1".into(), "  0: luks2\n  1: luks2\n".into());
        m.key_wrong.insert("/dev/vdb1".into());
        assert!(rekey_with_password(&mut m, "/dev/vdb1", "pw", &key, &tmp).is_err());
        assert!(!ops(&m).contains(&"luksKillSlot".to_string()));
        // A password slot that opens: slot 0 cleared and re-added; only
        // slot 0 is ever killed.
        let mut m = Mock::default();
        m.dump.insert(
            "/dev/vdb1".into(),
            "  0: luks2\n  1: luks2\n  3: luks2\n".into(),
        );
        m.key_wrong.insert("/dev/vdb1".into());
        rekey_with_password(&mut m, "/dev/vdb1", "pw", &key, &tmp).unwrap();
        let kills: Vec<_> = m
            .ran("cryptsetup")
            .into_iter()
            .filter(|a| a[0] == "luksKillSlot")
            .collect();
        assert_eq!(kills.len(), 1);
        assert_eq!(kills[0].last().unwrap(), "0");
        assert_eq!(ops(&m).last().unwrap(), "luksAddKey");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn remove_recovery_only_when_in_use() {
        struct Dump(Vec<String>);
        impl Run for Dump {
            fn run(&mut self, program: &str, args: &[String], _: Option<&[u8]>) -> Out {
                self.0.push(format!("{program} {}", args.join(" ")));
                ok(DUMP)
            }
        }
        let mut d = Dump(vec![]);
        remove_recovery(&mut d, "/dev/vdb1", 1).unwrap();
        assert_eq!(d.0, ["cryptsetup luksDump /dev/vdb1"]);
        remove_recovery(&mut d, "/dev/vdb1", 2).unwrap();
        assert_eq!(d.0[2], "cryptsetup luksKillSlot --batch-mode /dev/vdb1 2");
    }
}
