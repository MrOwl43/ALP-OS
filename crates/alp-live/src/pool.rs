// SPDX-License-Identifier: AGPL-3.0-or-later
//! The archive of the installed system: the Btrfs pool on the
//! `alp-data` partitions the user confirmed in the installer
//! (`docs/plans/0.2.8-first-start.md`). Live's archive on a backup disk
//! ([`crate::archive`]) stays as it is; this is a second kind beside it.
//!
//! First start: once the index is open (password chosen), [`create`] checks
//! the first-boot seed against the disks found now
//! (`alp_storage::seed_check`), makes the pool (`alp_storage::pool`) with a
//! random pool key kept in the index, writes the pool record and only then
//! deletes the seed. Every later start: [`open`]. The decrypted `@archive`
//! subvolume is bind-mounted at [`crate::archive::FILES_MNT`], so the rest
//! of the system sees the same place as on Live.
//!
//! "No encryption" (protection `none` or `console`, owner decision
//! 2026-11-29): the pool is made without LUKS (Btrfs directly on the
//! partitions, same profiles and subvolumes), the record says
//! `encrypted = false`, no key is made and there is no recovery code.

use std::fs;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use alp_hw::firstboot::FirstbootSeed;
use alp_hw::{HwError, inspect};
use alp_storage::look;
use alp_storage::pool::{self, Opened, System};
use alp_storage::seed_check;
use alp_storage::whole;
pub use alp_storage::whole::COPIES as OLD_COPIES;

use crate::archive::{ARCHIVE_UID, FILES_MNT, KeepCheck, POOL_MNT, STATE_DIR};
use crate::wipe::Mode;

/// The first-boot seed (`alp_core::state::paths().firstboot_seed`).
pub const SEED: &str = "/var/lib/alp/firstboot-seed.toml";
/// What the pool is made of; no secret (readable before unlocking).
pub const RECORD: &str = "/var/lib/alp/pool.toml";
/// Btrfs top level (all subvolumes), not shown to anyone.
pub const TOP_MNT: &str = "/run/alp/pool";
/// Pool key file inside the unlocked index.
pub const KEY_REL: &str = "keys/pool.key";

/// The pool as recorded at creation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// Btrfs filesystem UUID (`alp_hw::PoolId`).
    pub fs_uuid: String,
    /// Member partition UUIDs, lower case, in member order.
    pub members: Vec<String>,
    /// Data profile name (`dup`, `raid1`, ...).
    pub data_profile: String,
    /// What to call each member disk on screen (same order as `members`),
    /// from the installer's disk names; empty in records without them.
    pub names: Vec<String>,
    /// LUKS2 under the Btrfs (every pool before 2026-11-29). `false`: an
    /// unencrypted pool, Btrfs directly on the partitions (protection
    /// `none` or `console`; owner decision 2026-11-29). Written to the
    /// record only when `false`, so an encrypted record is unchanged.
    pub encrypted: bool,
    /// Disks lost for good: the archive is open only to look and to copy
    /// out ([`look`]), and `members` are the disks that are left. Written
    /// only when there are any.
    pub lost: usize,
    /// A second disk is joining, or leaving again (ADR 0058). An ALP-OS
    /// from before that does not know this and opens the same members.
    pub adding: Option<Adding>,
}

/// Where adding a second disk stands. Written before the pool changes, so
/// every start knows what it may find.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Adding {
    /// The new disk's partition UUID, lower case.
    pub part: String,
    /// What to call the new disk on screen.
    pub name: String,
    pub step: AddStep,
    /// The new disk was away, or did not take a write, while files were
    /// copied: everything is read again before it counts as a second copy.
    pub missed: bool,
    /// What to call the broken disk this one replaces ([`AddStep::Replace`]),
    /// or was to replace when it failed too ([`AddStep::Alone`]).
    pub replaces: Option<String>,
    /// [`AddStep::Leave`], and [`AddStep::Alone`] after a replacement: the
    /// archive was opened without it. From then on nothing on it counts,
    /// whatever it says of itself.
    pub out: bool,
}

/// In the file, the second member while it is replaced. An ALP-OS from
/// before ADR 0068 reads a mirror with a disk missing then, and opens the one
/// that has everything, only to look.
const REPLACED: &str = "replaced";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddStep {
    /// In the pool (or about to be), and not everything is on it yet.
    Copy,
    /// Everything was copied; it is read again ([`Adding::missed`]).
    Check,
    /// The person went back to one disk. The new one is no member any more.
    Leave,
    /// It takes the place of a mirror's broken disk (ADR 0068): in the pool
    /// (or about to be), and not everything is on it yet. The members are the
    /// disk that has everything and this one.
    Replace,
    /// The person goes on with one disk (ADR 0068): this one, a mirror's
    /// broken or missing disk, is out for good. It is never opened again; only
    /// the new disk of a replacement is asked once more ([`Record::still_two`]).
    Alone,
}

impl AddStep {
    fn name(self) -> &'static str {
        match self {
            AddStep::Copy => "copy",
            AddStep::Check => "check",
            AddStep::Leave => "leave",
            AddStep::Replace => "replace",
            AddStep::Alone => "alone",
        }
    }
}

impl Adding {
    fn to_toml(&self) -> toml::Table {
        let mut t = toml::Table::new();
        t.insert("part".into(), self.part.clone().into());
        t.insert("name".into(), self.name.clone().into());
        t.insert("step".into(), self.step.name().into());
        t.insert("missed".into(), self.missed.into());
        if let Some(old) = &self.replaces {
            t.insert("replaces".into(), old.clone().into());
        }
        if self.out {
            t.insert("out".into(), true.into());
        }
        t
    }

    fn from_toml(t: &toml::Value) -> Option<Self> {
        let text = |k: &str| Some(t.get(k)?.as_str()?.to_string());
        let step = [
            AddStep::Copy,
            AddStep::Check,
            AddStep::Leave,
            AddStep::Replace,
            AddStep::Alone,
        ]
        .into_iter()
        .find(|s| Some(s.name()) == t.get("step").and_then(toml::Value::as_str))?;
        Some(Self {
            part: text("part")?,
            name: text("name").unwrap_or_default(),
            step,
            // Not said: be careful, read everything again.
            missed: t
                .get("missed")
                .and_then(toml::Value::as_bool)
                .unwrap_or(true),
            replaces: text("replaces"),
            out: t.get("out").and_then(toml::Value::as_bool) == Some(true),
        })
    }
}

impl Record {
    /// Is a broken disk of the mirror being replaced?
    pub fn replacing(&self) -> bool {
        self.adding
            .as_ref()
            .is_some_and(|a| a.step == AddStep::Replace)
    }

    /// Does the archive go on with one disk of a mirror?
    pub fn goes_alone(&self) -> bool {
        self.adding
            .as_ref()
            .is_some_and(|a| a.step == AddStep::Alone)
    }

    /// Does only the first disk have everything: a second one joins, or a
    /// broken one is being replaced?
    pub fn only_first(&self) -> bool {
        self.adding
            .as_ref()
            .is_some_and(|a| matches!(a.step, AddStep::Copy | AddStep::Replace))
    }

    /// While the archive goes back to one disk, or on with one after a
    /// replacement that failed, until it was opened without the other one: the
    /// record from before that. Both are still written to, and the first one
    /// can still miss something.
    pub(crate) fn still_two(&self) -> Option<Record> {
        let a = self.adding.as_ref().filter(|a| !a.out)?;
        let mut two = self.clone();
        two.names = vec![self.name(0), a.name.clone()];
        two.members.push(a.part.clone());
        match a.step {
            AddStep::Leave => copying_to(&mut two, 0),
            AddStep::Alone if a.replaces.is_some() => {
                two.data_profile = "raid1".into();
                two.adding = Some(Adding {
                    step: AddStep::Replace,
                    missed: true,
                    ..a.clone()
                });
            }
            _ => return None,
        }
        Some(two)
    }

    pub fn to_toml(&self) -> String {
        let mut t = toml::Table::new();
        let (mut members, mut names) = (self.members.clone(), self.names.clone());
        if let Some(a) = self.adding.as_ref().filter(|_| self.replacing()) {
            members[1] = REPLACED.into();
            if let Some(n) = names.get_mut(1) {
                *n = a.replaces.clone().unwrap_or_default();
            }
        }
        // For an ALP-OS from before: a mirror with a disk missing, too.
        let mut profile = self.data_profile.clone();
        if let Some(a) = self.adding.as_ref().filter(|_| self.goes_alone()) {
            names = vec![self.name(0), a.name.clone()];
            members.push(REPLACED.into());
            profile = "raid1".into();
        }
        t.insert("format_version".into(), 1.into());
        t.insert("fs_uuid".into(), self.fs_uuid.clone().into());
        t.insert("data_profile".into(), profile.into());
        t.insert(
            "members".into(),
            toml::Value::Array(members.into_iter().map(Into::into).collect()),
        );
        if !names.is_empty() {
            t.insert(
                "member_names".into(),
                toml::Value::Array(names.into_iter().map(Into::into).collect()),
            );
        }
        if !self.encrypted {
            t.insert("encrypted".into(), false.into());
        }
        if self.lost > 0 {
            let n = i64::try_from(self.lost).unwrap_or(i64::MAX);
            t.insert("lost".into(), n.into());
        }
        if let Some(a) = &self.adding {
            t.insert("adding".into(), toml::Value::Table(a.to_toml()));
        }
        t.to_string()
    }

    pub fn from_toml(s: &str) -> Option<Self> {
        let t: toml::Table = s.parse().ok()?;
        if t.get("format_version")?.as_integer()? != 1 {
            return None;
        }
        let mut members: Vec<String> = t
            .get("members")?
            .as_array()?
            .iter()
            .map(|v| v.as_str().map(str::to_string))
            .collect::<Option<_>>()?;
        if members.is_empty() {
            return None;
        }
        // Optional (added in 0.2.8 before the first release); a list that
        // does not match the members is ignored, never an error.
        let mut names: Vec<String> = t
            .get("member_names")
            .and_then(toml::Value::as_array)
            .and_then(|a| {
                a.iter()
                    .map(|v| v.as_str().map(str::to_string))
                    .collect::<Option<Vec<_>>>()
            })
            .filter(|n| n.len() == members.len())
            .unwrap_or_default();
        // Absent: encrypted (all older records). Anything but a boolean is
        // not a record we understand.
        let encrypted = match t.get("encrypted") {
            None => true,
            Some(v) => v.as_bool()?,
        };
        // Never taken for a whole archive when this cannot be read.
        let lost = match t.get("lost") {
            None => 0,
            Some(v) => usize::try_from(v.as_integer()?).ok()?,
        };
        let mut adding = t.get("adding").and_then(Adding::from_toml);
        if let Some(a) = adding.take_if(|a| a.step == AddStep::Replace)
            && members.len() == 2
            && lost == 0
        {
            members[1] = a.part.clone();
            if let Some(n) = names.get_mut(1) {
                *n = a.name.clone();
            }
            adding = Some(a);
        }
        let mut data_profile = t.get("data_profile")?.as_str()?.to_string();
        if let Some(a) = adding.take_if(|a| a.step == AddStep::Alone)
            && members.len() == 2
            && lost == 0
        {
            members.truncate(1);
            names.truncate(1);
            data_profile = "single".into();
            adding = Some(a);
        }
        Some(Self {
            encrypted,
            lost,
            adding,
            fs_uuid: t.get("fs_uuid")?.as_str()?.to_string(),
            data_profile,
            members,
            names,
        })
    }

    /// What to call member `i` on screen.
    pub fn name(&self, i: usize) -> String {
        match self.names.get(i) {
            Some(n) if !n.is_empty() => n.clone(),
            _ => format!("disk {} of {}", i + 1, self.members.len()),
        }
    }

    /// Names of the member disks not connected now (`present` says
    /// whether a member partition UUID is there).
    pub fn missing(&self, present: &dyn Fn(&str) -> bool) -> Vec<String> {
        self.members
            .iter()
            .enumerate()
            .filter(|(_, u)| !present(u))
            .map(|(i, _)| self.name(i))
            .collect()
    }

    /// How safe what is saved here is, for the screens: `mirror` (a broken
    /// disk loses nothing), `one_disk`, or `all_space` (two disks, one
    /// copy). `repairs`: damage is put right from a second copy, which an
    /// archive on one disk from before ADR 0055 still does.
    pub fn safety(&self) -> (&'static str, bool) {
        let place = match (self.can_lose(), self.members.len()) {
            // Until the new disk has everything, there is one full copy.
            _ if self.adding.is_some() => "one_disk",
            (1.., _) => "mirror",
            (0, 0 | 1) => "one_disk",
            (0, _) => "all_space",
        };
        let copies = ["dup", "raid1", "raid1c3", "raid10"].contains(&self.data_profile.as_str());
        (place, copies && !self.replacing())
    }

    /// Its disk is unplugged and plugged in again: it opens by itself then.
    pub fn opens_again(&self) -> bool {
        self.members.len() == 1 && self.adding.is_none() && self.lost == 0
    }

    /// How many member disks may be missing with the data still whole:
    /// one for the mirrored profiles, none otherwise.
    pub fn can_lose(&self) -> usize {
        match self.data_profile.as_str() {
            "raid1" | "raid10" => 1,
            "raid1c3" => 2,
            _ => 0,
        }
    }
}

/// The installer left a seed: the first start still has to make the pool.
/// Also true for a seed that leaves the disks to be chosen ([`seed_choose`]).
pub fn seed_waiting() -> bool {
    Path::new(SEED).is_file() && record().is_none()
}

/// The installer left the archive disks to be chosen at the first start
/// (seed `archive = "choose"`, ADR 0032): the person picks them on the
/// screen after the password; the installer program prepares them and
/// writes a seed with members over this one. An unreadable seed is not a
/// "choose" seed (the pool step then shows the seed's error).
pub fn seed_choose() -> bool {
    seed_waiting()
        && fs::read_to_string(SEED)
            .ok()
            .and_then(|t| FirstbootSeed::from_toml(&t).ok())
            .is_some_and(|s| s.choose_archive)
}

pub fn record() -> Option<Record> {
    Record::from_toml(&fs::read_to_string(RECORD).ok()?)
}

/// There is a record, readable or not.
pub(crate) fn record_there() -> bool {
    fs::symlink_metadata(RECORD).is_ok_and(|m| m.is_file())
}

/// The pool record, told apart: no file is "no pool" (`Ok(None)`); a file
/// that cannot be read, is damaged or is of a version this system does not
/// know is an error. Closing or forgetting a pool must never take an
/// unreadable record for "there is no pool" (audit K044-01).
fn record_checked() -> Result<Option<Record>, String> {
    record_from(fs::read_to_string(RECORD))
}

fn record_from(text: std::io::Result<String>) -> Result<Option<Record>, String> {
    match text {
        Ok(t) => Record::from_toml(&t)
            .map(Some)
            .ok_or_else(|| "the record of your archive cannot be read".to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("the record of your archive cannot be read ({e})")),
    }
}

/// Member partition UUIDs the last [`open`] had to go on without although
/// they were connected, one per line (ADR 0072). In RAM: every open looks
/// at each disk anew.
const BROKEN: &str = "/run/alp/pool-broken";

/// The archive's only disk was away for a moment (a loose cable, a USB
/// reset) and is back, while the archive is still open on what is gone: every
/// read of it fails, and only opening it again helps. The answer is the disk
/// as plugged in now. With two disks the archive goes on with the other one,
/// and the restart is a decision of ADR 0067.
pub(crate) fn plugged_anew() -> Option<String> {
    let rec = record()?;
    if !rec.opens_again() || !top_is_there() {
        return None;
    }
    crate::plug::plugged_anew(&rec.members[0])
}

/// Names of the pool's disks that cannot be used now (empty without a
/// pool): not connected, or connected but not readable at the last open.
/// Read live from `/dev/disk/by-partuuid`, so a disk plugged back in
/// disappears from the list at once (the pool stays read-only until the
/// next start).
pub fn missing_disks() -> Vec<String> {
    record().map_or_else(Vec::new, |r| r.missing(&|u| usable(u).is_some()))
}

/// The same as partition UUIDs.
pub(crate) fn missing_members(rec: &Record) -> Vec<String> {
    let gone = |u: &&String| usable(u).is_none();
    rec.members.iter().filter(gone).cloned().collect()
}

/// Which member btrfs has at `path`: the partition, or its LUKS mapping.
pub(crate) fn member_at(rec: &Record, path: &str) -> Option<usize> {
    let real = |p: &str| fs::canonicalize(p).unwrap_or_else(|_| p.into());
    let at = real(path);
    (0..rec.members.len()).find(|i| {
        if rec.encrypted {
            at == real(&format!("/dev/mapper/{}{i}", pool::MAPPER_PREFIX))
        } else {
            by_partuuid(&rec.members[*i]).is_some_and(|p| at == Path::new(&p))
        }
    })
}

/// Is one of [`missing_disks`] connected, but could not be read?
pub fn has_broken_disk() -> bool {
    record().is_some_and(|r| {
        r.members
            .iter()
            .any(|u| by_partuuid(u).is_some() && usable(u).is_none())
    })
}

/// The device of member `uuid`, unless the last open could not read it.
fn usable(uuid: &str) -> Option<String> {
    let broken = fs::read_to_string(BROKEN).unwrap_or_default();
    by_partuuid(uuid).filter(|_| !broken.lines().any(|b| b == uuid))
}

/// Every member disk's screen name, in order.
pub fn disk_names() -> Vec<String> {
    record().map_or_else(Vec::new, |r| {
        (0..r.members.len()).map(|i| r.name(i)).collect()
    })
}

/// The whole disk a partition is on, as the kernel calls it: `sdb` for
/// `sdb1`.
pub fn disk_of_part(part: &str) -> Option<String> {
    let at = fs::canonicalize(Path::new("/sys/class/block").join(part)).ok()?;
    let disk = if at.join("partition").exists() {
        at.parent()?
    } else {
        at.as_path()
    };
    Some(disk.file_name()?.to_str()?.to_string())
}

/// The connected disks of the pool, as the kernel calls them (for the
/// screen's graphs of what they read and write).
pub fn devices() -> Vec<String> {
    record()
        .map(|r| {
            r.members
                .iter()
                .filter_map(|u| by_partuuid(u))
                .filter_map(|p| disk_of_part(p.strip_prefix("/dev/")?))
                .collect()
        })
        .unwrap_or_default()
}

/// Why an installation cannot take the open archive along (G41).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotKept {
    /// It is not open, or there is none.
    NotOpen,
    /// It has no disks of its own: the kind before the installer.
    Folder,
    /// A disk of it is away, cannot be read, was lost, or is still joining.
    NotWhole(String),
}

/// The disks of the archive that is open now, for an installation that
/// keeps it: all of them, each read where it is open. Nothing is written.
pub fn disks_to_keep() -> Result<Vec<String>, NotKept> {
    let rec = record().filter(|_| top_is_there());
    let Some(rec) = rec else {
        let folder = record().is_none() && crate::archive::is_open();
        return Err(if folder {
            NotKept::Folder
        } else {
            NotKept::NotOpen
        });
    };
    may_be_kept(&rec, missing_members(&rec).len(), is_degraded())?;
    let parts: Vec<String> = rec.members.iter().filter_map(|u| by_partuuid(u)).collect();
    let open: Vec<String> = match rec.encrypted {
        true => (0..rec.members.len())
            .map(|i| format!("/dev/mapper/{}{i}", pool::MAPPER_PREFIX))
            .collect(),
        false => parts.clone(),
    };
    prove_whole(&open, None).map_err(NotKept::NotWhole)?;
    let disks: Vec<String> = parts
        .iter()
        .filter_map(|p| disk_of_part(p.strip_prefix("/dev/")?))
        .collect();
    match disks.len() == rec.members.len() {
        true => Ok(disks),
        false => Err(NotKept::NotWhole(ONE_MISSING.into())),
    }
}

/// By the record and the last look at the disks.
fn may_be_kept(rec: &Record, missing: usize, degraded: bool) -> Result<(), NotKept> {
    let why = if missing > 0 || rec.lost > 0 {
        ONE_MISSING
    } else if degraded {
        "the archive runs with one disk less"
    } else if rec.adding.is_some() {
        "a second disk is still joining the archive"
    } else {
        return Ok(());
    };
    Err(NotKept::NotWhole(why.into()))
}

/// Open the pool again now? Only when the last open was refused because
/// disks were not connected and every disk is connected now (a USB disk
/// plugged in, or found, after [`open`] stopped waiting). Any other
/// failure is not retried by itself.
pub fn open_again_due() -> bool {
    let why = fs::read_to_string(crate::archive::OPEN_ERROR).unwrap_or_default();
    record().is_some_and(|r| retry_due(&why, &r.missing(&|u| by_partuuid(u).is_some())))
}

fn retry_due(last_error: &str, missing_now: &[String]) -> bool {
    last_error.contains(pool::DISKS_MISSING) && missing_now.is_empty()
}

/// Is the archive open only to look and to copy out: a disk of it is lost
/// for good ([`Record::lost`])?
pub fn look_only() -> bool {
    record().is_some_and(|r| r.lost > 0)
}

/// Is the pool mounted read-only or `degraded` (a disk was missing at
/// start)? Stays true until the next start even when the disk comes back,
/// because the mount does not change by itself.
///
/// A pool that goes back to one disk (ADR 0058), or whose broken disk is
/// replaced or done without (ADR 0068), is mounted `degraded` and writable on purpose: nothing
/// is missing from it.
pub fn is_degraded() -> bool {
    record().is_some_and(|r| {
        crate::mountinfo().is_ok_and(|m| {
            let m = match r.adding {
                Some(a) if matches!(a.step, AddStep::Leave | AddStep::Replace | AddStep::Alone) => {
                    m.replace(",degraded", "")
                }
                _ => m,
            };
            mountinfo_degraded(&m, TOP_MNT)
        })
    })
}

/// Was the pool opened with every disk there (and is still mounted)? Then
/// writes go on when a mirror's disk drops out.
pub fn opened_full() -> bool {
    crate::mountinfo()
        .is_ok_and(|m| mount_words(&m, TOP_MNT).is_some_and(|w| !w.contains(&"degraded")))
}

/// The options of the mount at `at` and of its file system.
fn mount_words<'a>(mountinfo: &'a str, at: &str) -> Option<Vec<&'a str>> {
    mountinfo.lines().find_map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        let sep = f.iter().position(|x| *x == "-")?;
        (f.get(4) == Some(&at)).then(|| {
            [f.get(5), f.get(sep + 3)]
                .into_iter()
                .flatten()
                .flat_map(|o| o.split(','))
                .collect()
        })
    })
}

fn mountinfo_degraded(mountinfo: &str, at: &str) -> bool {
    mount_words(mountinfo, at).is_some_and(|w| w.contains(&"ro") || w.contains(&"degraded"))
}

/// A disk's screen name from its `/dev/disk/by-id` name and size, e.g.
/// `ata-WDC_WD20EZRZ-00Z5HB0_WD-WCC4M1234567` and 2 TB become
/// "WDC WD20EZRZ-00Z5HB0 WD-WCC4M1234567 (2.0 TB)": maker, model and the
/// serial printed on the disk's label, so the user can find it.
pub fn disk_name(by_id: &str, size_bytes: u64) -> String {
    let bare = ["ata-", "nvme-", "usb-", "scsi-", "mmc-", "virtio-", "wwn-"]
        .iter()
        .find_map(|p| by_id.strip_prefix(p))
        .unwrap_or(by_id);
    let words = crate::fail::display_safe(&bare.replace('_', " "), 80);
    let words = words.trim();
    let size = if size_bytes >= 1_000_000_000_000 {
        format!("{:.1} TB", size_bytes as f64 / 1e12)
    } else {
        format!("{} GB", size_bytes / 1_000_000_000)
    };
    if words.is_empty() {
        format!("a {size} disk")
    } else {
        format!("{words} ({size})")
    }
}

/// Write a file so that a power cut leaves the old or the new one: temporary
/// name, fsync, rename, fsync of the folder. `mode` holds from the start: a
/// temporary file left behind is not used again.
pub(crate) fn write_atomic(path: &Path, body: &[u8], mode: u32) -> Result<(), String> {
    // One at a time: two for one file share the name of the new one.
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let tmp = path.with_extension("tmp");
    let _ = fs::remove_file(&tmp);
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&tmp)
        .map_err(|e| e.to_string())?;
    f.write_all(body)
        .and_then(|()| f.sync_all())
        .map_err(|e| e.to_string())?;
    fs::rename(&tmp, path).map_err(|e| e.to_string())?;
    sync_parent(path)
}

/// The pool key from the unlocked index. Only the first start (`make`,
/// from [`create`]) may make it; an existing pool whose key file is gone
/// never gets a new one written in its place.
pub(crate) fn pool_key(make: bool) -> Result<alp_crypto::keys::PoolKey, String> {
    if !crate::index::is_open() {
        return Err("the archive is locked; type your password first".into());
    }
    let path = crate::index::path(KEY_REL);
    if !path.is_file() && !make {
        return Err("the archive's key is missing from the index".into());
    }
    if !path.is_file() {
        let key = alp_crypto::keys::PoolKey::generate().map_err(|e| e.to_string())?;
        let mut bytes = zeroize::Zeroizing::new(Vec::with_capacity(64));
        key.write_key_file(&mut *bytes).map_err(|e| e.to_string())?;
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
                .map_err(|e| e.to_string())?;
        }
        write_atomic(&path, &bytes, 0o600)?;
    }
    let mut f = fs::File::open(&path).map_err(|e| e.to_string())?;
    alp_crypto::keys::PoolKey::read_from(&mut f).map_err(|e| e.to_string())
}

fn by_id_disk(by_id: &str) -> Option<String> {
    let target = fs::canonicalize(Path::new("/dev/disk/by-id").join(by_id)).ok()?;
    Some(target.file_name()?.to_string_lossy().into_owned())
}

/// Seconds [`open`] waits for the pool's disks to appear (USB disks are
/// found after the start has begun); `alp-live-archive.service` allows
/// for it (TimeoutStartSec).
const MEMBER_WAIT_SECS: u32 = 60;

/// Ask `done` up to `tries + 1` times, with a `nap` between; true as soon
/// as it says yes.
fn wait_until(mut done: impl FnMut() -> bool, tries: u32, mut nap: impl FnMut()) -> bool {
    for _ in 0..tries {
        if done() {
            return true;
        }
        nap();
    }
    done()
}

pub(crate) fn by_partuuid(uuid: &str) -> Option<String> {
    let target = fs::canonicalize(Path::new("/dev/disk/by-partuuid").join(uuid)).ok()?;
    Some(target.to_string_lossy().into_owned())
}

pub(crate) fn run(cmd: &str, args: &[&str]) -> Result<(), String> {
    output(cmd, args).map(drop)
}

/// Not known counts as mounted: then closing says that it could not, and
/// not that all is closed.
fn is_mounted(at: &str) -> bool {
    match crate::mountinfo() {
        Ok(m) => mount_words(&m, at).is_some(),
        Err(e) => {
            eprintln!("alp-live: what is mounted cannot be read: {e}");
            true
        }
    }
}

/// Is the pool's top level mounted ([`TOP_MNT`])?
pub(crate) fn top_is_there() -> bool {
    is_mounted(TOP_MNT)
}

/// `@archive` at [`FILES_MNT`] (owned by the archive user, as on Live).
fn show_archive(chown: bool) -> Result<(), String> {
    // The pool's top level is root's alone: /run/alp is passable for the
    // immich user (its originals bind lives below it).
    // Best effort: a pool with a disk missing is mounted read-only (the
    // mode was already set when it was last writable).
    // @archive itself stays root-only for the archive user either way.
    if let Err(e) = fs::set_permissions(TOP_MNT, fs::Permissions::from_mode(0o700)) {
        eprintln!("ALP-OS: {TOP_MNT} stays as it is ({e})");
    }
    let src = format!("{TOP_MNT}/@archive");
    if shown_already(&src, FILES_MNT)? {
        return Ok(());
    }
    if chown {
        std::os::unix::fs::chown(&src, Some(ARCHIVE_UID), Some(ARCHIVE_UID))
            .map_err(|e| e.to_string())?;
        fs::set_permissions(&src, fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
    }
    fs::create_dir_all(POOL_MNT).map_err(|e| e.to_string())?;
    fs::create_dir_all(FILES_MNT).map_err(|e| e.to_string())?;
    run("mount", &["--bind", &src, FILES_MNT])
}

/// `@immich` at Immich's data folder in the index (database, thumbnails):
/// on tens of TB the thumbnails alone outgrow the 1 GiB index. Immich
/// starts only once the index and the archive are open, so the folder is
/// bound before it is first used.
fn show_immich() -> Result<(), String> {
    let at = crate::immich::DATA;
    let src = format!("{TOP_MNT}/@immich");
    if shown_already(&src, at)? {
        return Ok(());
    }
    fs::create_dir_all(at).map_err(|e| e.to_string())?;
    run("mount", &["--bind", &src, at])
}

/// Is the pool's folder `src` what is mounted `at` already? Something else
/// there (the same folder of a disk that was unplugged since) is taken away
/// first: new files would go to a disk that is gone.
pub(crate) fn shown_already(src: &str, at: &str) -> Result<bool, String> {
    if !is_mounted(at) {
        return Ok(false);
    }
    if same_folder(Path::new(src), Path::new(at)) {
        return Ok(true);
    }
    eprintln!("alp-live: {at} still shows another disk; taken away");
    run("umount", &[at])?;
    Ok(false)
}

fn same_folder(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let id = |p: &Path| fs::metadata(p).ok().map(|m| (m.dev(), m.ino()));
    id(a).is_some_and(|a| Some(a) == id(b))
}

fn fail(detail: String) -> HwError {
    HwError {
        code: pool::CODE_CREATE,
        detail,
    }
}

/// First start: make the pool from the seed. `say` gets progress text.
/// The error carries its catalog code: `ALP-INST-005` when the disks are
/// not the ones confirmed, `ALP-STO-008` for anything else.
///
/// `without_lost`: the person said that the missing disk of an old archive
/// is lost ([`look`]).
pub fn create(without_lost: bool, say: &mut dyn FnMut(&str)) -> Result<(), HwError> {
    if record().is_some() {
        seed_done();
        return open().map(drop).map_err(fail);
    }
    // A repair noted for an earlier archive (an older version's Start over
    // does not know the note).
    let _ = fs::remove_file(crate::repair::MARK);
    crate::poolcheck::forget_marks();
    let text = fs::read_to_string(SEED).map_err(|e| fail(format!("no first-boot seed: {e}")))?;
    let seed = FirstbootSeed::from_toml(&text).map_err(fail)?;
    if seed.choose_archive {
        // Nothing to make yet: the disks are chosen first (ADR 0032).
        return Err(fail(
            "choose the disks for your photos first; nothing was changed".into(),
        ));
    }
    if seed.reopen {
        return match seed_members(&text, &seed, true) {
            // An unencrypted archive opens without words: mounted as it is.
            SeedMembers::Plain => reopen_plain(&seed, without_lost, say).map_err(fail),
            // These disks hold an archive: they are opened with the
            // recovery words (`reopen`), never made into a new pool.
            SeedMembers::Encrypted => Err(fail(
                "the installation chose an archive to open with the recovery words".into(),
            )),
            // Never guess which kind it is: try again once all are there.
            SeedMembers::Waiting => Err(fail(
                "not every archive disk is connected or readable yet; connect them all and try again"
                    .into(),
            )),
        };
    }
    say("Checking your disks…");
    let _ = run("udevadm", &["settle", "--timeout=30"]);
    let disks = inspect::inspect(&inspect::Roots::system()).disks;
    // No ledger on this system yet: the seed's digest is the evidence the
    // user confirmed (contract firstboot-seed.md, rule 3); seq 0.
    let checked = seed_check::check(&seed, &disks, &by_id_disk, 0)?;
    // "No encryption" (protection none or console, chosen in the password
    // step just before): the files are never locked (owner 2026-11-29).
    // Read strictly: when unsure, stop before any disk is touched (a retry
    // starts here again), never default to either kind.
    let encrypted = crate::index::files_encrypted().map_err(|e| {
        fail(format!(
            "could not tell whether your files are to be encrypted: {e}; nothing on the disks was changed"
        ))
    })?;
    let devs: Vec<String> = checked
        .found
        .iter()
        .map(|f| format!("/dev/{}", f.partition))
        .collect();
    let id = if encrypted {
        let key = pool_key(true).map_err(fail)?;
        say("Locking your disks with a new key…");
        pool::create(checked.plan.get(), &devs, &key, TOP_MNT, &mut System)?
    } else {
        say("Preparing your disks…");
        pool::create_plain(checked.plan.get(), &devs, TOP_MNT, &mut System)?
    };
    say("Making your archive ready…");
    show_archive(true).map_err(fail)?;
    show_immich().map_err(fail)?;
    crate::userhome::show(TOP_MNT);
    let rec = Record {
        fs_uuid: id.0,
        members: seed
            .members
            .iter()
            .map(|m| m.partition_uuid.to_ascii_lowercase())
            .collect(),
        data_profile: seed.data_profile.name().into(),
        names: seed
            .members
            .iter()
            .map(|m| disk_name(&m.by_id, m.size_bytes))
            .collect(),
        encrypted,
        lost: 0,
        adding: None,
    };
    fs::create_dir_all(STATE_DIR).map_err(|e| fail(e.to_string()))?;
    if rec.can_lose() > 0 {
        crate::poolcheck::in_use();
    }
    write_atomic(Path::new(RECORD), rec.to_toml().as_bytes(), 0o644).map_err(fail)?;
    // Contract rule 4: the seed goes only once the pool exists.
    seed_done();
    Ok(())
}

/// The old archive that was chosen is not opened after all (Back after it
/// failed): it is let go of, and the disks are chosen again. Nothing on it
/// is deleted.
pub fn forget_reopen() -> Result<(), String> {
    let seed = fs::read_to_string(SEED).map_err(|e| e.to_string())?;
    if record_there() || !FirstbootSeed::from_toml(&seed)?.reopen {
        return Err("no old archive waits to be opened".into());
    }
    // What a try that failed half way left open.
    crate::userhome::hide();
    for at in [crate::immich::DATA, FILES_MNT] {
        if is_mounted(at) {
            run("umount", &[at])?;
        }
    }
    pool::close(pool::MAPPINGS, TOP_MNT, &mut System).map_err(|e| e.to_string())?;
    seed_done();
    match Path::new(SEED).exists() {
        true => Err("the choice could not be taken back".into()),
        false => Ok(()),
    }
}

/// The seed goes once the record is there. With a record nothing reads it
/// any more, so one that stays fails nothing: it goes with the next try.
fn seed_done() {
    match fs::remove_file(SEED) {
        Ok(()) => {
            if let Err(e) = sync_parent(Path::new(SEED)) {
                eprintln!("alp-live: the first-boot seed: {e}");
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => eprintln!("alp-live: the first-boot seed stayed: {e}"),
    }
}

/// An encrypted archive whose disks have no key slot for the ALP-OS
/// Password yet (made before 0.3): only its words open it.
pub const NO_PASSWORD_SLOT: &str = "This archive cannot be opened with the password yet (it was made with an older version). Use its 12 recovery words.";

/// Catalog code of a failed `archive.reopen` job (wrong words included).
pub const CODE_REOPEN: &str = "ALP-STO-126";

/// The installer left a seed to open an old archive with the recovery words
/// (docs/plans/0.2.8-reopen-archive.md).
/// Only an encrypted archive needs the words: an unencrypted one (its
/// members hold our Btrfs directly) is opened by [`create`] like a new pool.
/// While a member is not there yet the answer is no: the pool state stays
/// `waiting` and [`create`] asks to try again.
/// `wait`: for a slow disk that somebody else is asking (not at a state
/// poll).
pub fn seed_reopen(wait: bool) -> bool {
    if !seed_waiting() {
        return false;
    }
    let Some(text) = fs::read_to_string(SEED).ok() else {
        return false;
    };
    let Some(seed) = FirstbootSeed::from_toml(&text).ok().filter(|s| s.reopen) else {
        return false;
    };
    seed_members(&text, &seed, wait) == SeedMembers::Encrypted
}

/// The seed opens an unencrypted archive again (every member found and
/// holding our Btrfs): nothing is erased or encrypted.
pub fn seed_plain_reopen() -> bool {
    seed_waiting()
        && fs::read_to_string(SEED).ok().is_some_and(|text| {
            FirstbootSeed::from_toml(&text)
                .ok()
                .filter(|s| s.reopen)
                .is_some_and(|seed| seed_members(&text, &seed, true) == SeedMembers::Plain)
        })
}

/// What the members of a seed to reopen hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeedMembers {
    /// Every member holds our Btrfs directly: an unencrypted archive.
    Plain,
    /// Anything else, every member found: opened with the recovery words
    /// ([`reopen`] checks each member before changing anything).
    Encrypted,
    /// A member is not there yet or could not be read: decide later.
    Waiting,
}

/// [`SeedMembers`] from each member's `(TYPE, LABEL)` (`None`: not found
/// or not readable).
fn classify_members(tags: &[Option<(String, String)>]) -> SeedMembers {
    if tags.is_empty() || tags.iter().any(Option::is_none) {
        SeedMembers::Waiting
    } else if tags
        .iter()
        .flatten()
        .all(|(t, l)| t == "btrfs" && l == pool::LABEL)
    {
        SeedMembers::Plain
    } else {
        SeedMembers::Encrypted
    }
}

/// `blkid -p -o export` output: (TYPE, LABEL), empty when absent.
fn export_tags(out: &str) -> (String, String) {
    let get = |k: &str| {
        out.lines()
            .find_map(|l| l.strip_prefix(k)?.strip_prefix('='))
            .unwrap_or("")
            .to_string()
    };
    (get("TYPE"), get("LABEL"))
}

/// `(TYPE, LABEL)` of `dev`, probed on the disk itself (`blkid -p`, not the
/// cache). Nothing found (exit 2, no output) is an empty answer; any other
/// failure (an I/O error, two signatures) is `None`.
fn member_tags(dev: &str) -> Option<(String, String)> {
    let out = crate::within::output(
        std::process::Command::new("blkid").args(["-p", "-o", "export", dev]),
        std::time::Duration::from_secs(20),
    )
    .ok()?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    match out.status.code() {
        Some(0) => Some(export_tags(&stdout)),
        Some(2) if stdout.trim().is_empty() && out.stderr.is_empty() => {
            Some((String::new(), String::new()))
        }
        _ => None,
    }
}

/// What the seed's members hold. Asked on every state poll: the answer is
/// kept per seed text and disks as plugged in, once every member answered.
/// `wait`: also while somebody else is asking a slow disk.
fn seed_members(text: &str, seed: &FirstbootSeed, wait: bool) -> SeedMembers {
    type Seen = Option<(String, Vec<String>, SeedMembers)>;
    static SEEN: std::sync::Mutex<Seen> = std::sync::Mutex::new(None);
    // One asks the disks; the others do not wait for a slow one.
    static ASKING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let seen = || SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let Some(devs) = seed
        .members
        .iter()
        .map(|m| by_partuuid(&m.partition_uuid.to_ascii_lowercase()))
        .collect::<Option<Vec<String>>>()
    else {
        return SeedMembers::Waiting;
    };
    let plugged: Vec<String> = devs
        .iter()
        .map(|d| {
            let disk = d.strip_prefix("/dev/").and_then(disk_of_part);
            crate::archive::disk_key(&disk.unwrap_or_default())
        })
        .collect();
    if let Some((t, p, v)) = seen().as_ref()
        && t == text
        && *p == plugged
    {
        return *v;
    }
    let _one = match ASKING.try_lock() {
        Ok(g) => g,
        Err(std::sync::TryLockError::WouldBlock) if wait => {
            ASKING.lock().unwrap_or_else(|e| e.into_inner())
        }
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => return SeedMembers::Waiting,
    };
    let tags: Vec<Option<(String, String)>> = devs.iter().map(|d| member_tags(d)).collect();
    let kind = classify_members(&tags);
    if kind != SeedMembers::Waiting {
        *seen() = Some((text.to_string(), plugged, kind));
    }
    kind
}

/// [`reopen`] works on LUKS members only: an unencrypted member (our Btrfs
/// directly) must never get a key written or `cryptsetup` run on it.
fn reopen_refusal(tags: &[Option<(String, String)>]) -> Option<String> {
    match classify_members(tags) {
        SeedMembers::Waiting => Some("not every archive disk could be read; try again".into()),
        SeedMembers::Plain => Some("this archive is not encrypted; it opens without words".into()),
        SeedMembers::Encrypted => tags
            .iter()
            .flatten()
            .any(|(t, _)| t != "crypto_LUKS")
            .then(|| "these disks are not one encrypted archive; nothing was changed".into()),
    }
}

/// An encrypted archive is never opened into an index that is not proven
/// encrypted (ADR 0016 `none` or `console`, or no clear answer): its pool
/// key would then lie readable on the stick or system disk, and anyone
/// holding it could open the archive.
fn plain_index_refusal(index_encrypted: bool) -> Option<&'static str> {
    (!index_encrypted).then_some(
        "this computer's settings are not encrypted, so an encrypted archive cannot be opened here; set up again and choose an ALP-OS Password",
    )
}

fn output(cmd: &str, args: &[&str]) -> Result<String, String> {
    let out = std::process::Command::new(cmd)
        .args(args)
        .output()
        .map_err(|e| format!("{cmd}: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(format!(
            "{cmd}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// `btrfs filesystem df`: the data profile as the record names it.
/// With files of more than one kind (a copy to a second disk that did not
/// end): the one that protects least. A kind with no file in it says
/// nothing.
fn data_profile_of(df: &str) -> Option<String> {
    let mut rows = Vec::new();
    for l in df.lines().filter(|l| l.trim_start().starts_with("Data,")) {
        let p = l.split(',').nth(1)?.split(':').next()?.trim();
        // The least protection first.
        let rank = ["single", "dup", "raid1", "raid10", "raid1c3"]
            .iter()
            .position(|k| p.eq_ignore_ascii_case(k))?;
        let empty = l
            .split_once("used=")
            .is_some_and(|(_, u)| u.trim_end_matches(['B', 'b']).parse() == Ok(0.0));
        rows.push((empty, rank, p.to_ascii_lowercase()));
    }
    rows.into_iter().min().map(|(_, _, p)| p)
}

/// `btrfs filesystem show`: "Total devices N".
fn total_devices(show: &str) -> Option<usize> {
    let rest = show.split("Total devices").nth(1)?;
    rest.split_whitespace().next()?.parse().ok()
}

/// First start after losing the system disk: open the old archive on the
/// seed's members with `secret` (the recovery words' unlock secret). A
/// wrong code answers [`crate::archive::RECOVERY_WRONG`] and changes
/// nothing. Each member gets the new index's pool key in slot 0
/// (`pool::rekey_with_recovery`); the recovery slots stay, so the same
/// words keep working. Safe to run again after a power cut.
/// `without_lost`: as for [`create`].
pub fn reopen(secret: &str, without_lost: bool, say: &mut dyn FnMut(&str)) -> Result<(), String> {
    reopen_with(secret, ReopenBy::Words, without_lost, say)
}

/// What [`test_old`] checks against an old archive's disks.
#[derive(Clone, Copy)]
pub enum OldSecret<'a> {
    /// The recovery words' unlock secret.
    Words(&'a str),
    /// The ALP-OS Password from before (its key slots, ADR 0041).
    Password(&'a str),
}

/// Restore screen, before this system has a password (demo 0.28 order,
/// owner 2026-12-22): does `secret` open the encrypted old archive on
/// `disk` (kernel name)? Read only: `cryptsetup open --test-passphrase` on
/// each member; nothing is written, opened or kept. An archive made before
/// 0.3 (no password slot) answers [`NO_PASSWORD_SLOT`] for a password.
pub fn test_old(disk: &str, secret: OldSecret) -> Result<bool, String> {
    let devs = old_members(disk)?;
    for dev in &devs {
        let ok = match secret {
            OldSecret::Words(s) => pool::recovery_slot_opens(&mut System, dev, s),
            OldSecret::Password(p) => {
                let used = pool::keyslots(&mut System, dev).map_err(|e| e.to_string())?;
                if !pool::PASSWORD_SLOTS.iter().any(|s| used.contains(s)) {
                    return Err(NO_PASSWORD_SLOT.into());
                }
                pool::password_slot_of(&mut System, dev, p).map(|s| s.is_some())
            }
        }
        .map_err(|e| e.to_string())?;
        if !ok {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The partitions of `disk` (a kernel name, letters and digits only), as
/// `/dev/` paths, only when the disk is an encrypted old ALP-Archive by the
/// same rule as the stick's cards (`reopenable_encrypted`: GPT, every
/// partition `alp-data` LUKS of the `alp-pool`, nothing mounted). Any
/// other LUKS disk (say the owner's own encrypted USB disk) is refused, so
/// guesses are never tried against it (review of 75d3f3c, item 3).
fn old_members(disk: &str) -> Result<Vec<String>, String> {
    let d = listed(Some(disk))?
        .into_iter()
        .find(|d| d.name == disk)
        .ok_or_else(|| "that disk is not connected".to_string())?;
    if !inspect::blockdev::reopenable_encrypted(&d) {
        return Err("that disk does not hold an encrypted ALP-Archive".into());
    }
    Ok(partitions(&d))
}

fn partitions(d: &inspect::blockdev::Disk) -> Vec<String> {
    d.partitions
        .iter()
        .map(|p| format!("/dev/{}", p.name))
        .collect()
}

/// `disk` (a kernel name, letters and digits only) or every disk, as the
/// installer lists them.
fn listed(disk: Option<&str>) -> Result<Vec<inspect::blockdev::Disk>, String> {
    let dev = match disk {
        Some(d) if d.is_empty() || !d.chars().all(|c| c.is_ascii_alphanumeric()) => {
            return Err("not a disk name".into());
        }
        d => d.map(|d| format!("/dev/{d}")),
    };
    let _ = run("udevadm", &["settle", "--timeout=30"]);
    let mut args = vec![
        "--json",
        "--bytes",
        "--tree",
        "--output",
        inspect::blockdev::LIST_COLUMNS,
    ];
    args.extend(dev.as_deref());
    let json = output("lsblk", &args).map_err(|_| "that disk is not connected".to_string())?;
    let cards = inspect::sd_cards(&inspect::Roots::system().sys);
    inspect::blockdev::parse_lsblk(&json, &cards)
        .map_err(|_| "that disk could not be read".to_string())
}

/// The old archive of several disks that `disk` is, or may be, one of
/// ([`inspect::archive_share`]), for the warning before it is erased. Null:
/// nothing to say, or the disks could not be listed.
pub fn archive_share(disk: &str) -> serde_json::Value {
    let Ok(mut all) = listed(None) else {
        return serde_json::Value::Null;
    };
    let ours = crate::archive::archive_partuuids();
    for d in &mut all {
        d.own_archive = d
            .partitions
            .iter()
            .any(|p| ours.iter().any(|u| p.partuuid.eq_ignore_ascii_case(u)));
    }
    inspect::archive_share::count_disks(all.iter_mut().filter(|d| !d.own_archive));
    let list: Vec<_> = all.iter().collect();
    list.iter()
        .find(|d| d.name == disk)
        .map(|d| inspect::archive_share::share_json(&list, d))
        .unwrap_or_default()
}

/// The disks of the old archive that `disk` is one of, and how many of them
/// are not connected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WholeOld {
    pub disks: Vec<String>,
    pub missing: usize,
}

/// Which connected disks make up the old archive on `disk`? Read only
/// ([`whole`]): an encrypted archive's disks are found with `secret`, tried
/// only on disks that hold an encrypted ALP-Archive. `None`: `secret` does
/// not open `disk`.
pub fn whole_old(disk: &str, secret: Option<OldSecret>) -> Result<Option<WholeOld>, String> {
    let all = listed(None)?;
    let d = all
        .iter()
        .find(|d| d.name == disk)
        .ok_or_else(|| "that disk is not connected".to_string())?;
    if !inspect::blockdev::reopenable(d) {
        return Err("that disk does not hold an ALP-Archive".into());
    }
    let encrypted = inspect::blockdev::reopenable_encrypted(d);
    if encrypted != secret.is_some() {
        return Err("an encrypted archive opens with its password or words only".into());
    }
    let read = |d: &inspect::blockdev::Disk| -> Result<Option<Vec<whole::Member>>, String> {
        partitions(d)
            .iter()
            .map(|p| old_member(p, secret))
            .collect()
    };
    let Some(ours) = read(d)? else {
        return Ok(None);
    };
    let Some(first) = ours.first().cloned() else {
        return Ok(None);
    };
    let mut found: Vec<(String, whole::Member)> =
        ours.into_iter().map(|m| (d.name.clone(), m)).collect();
    for other in all.iter().filter(|o| o.name != d.name) {
        if !inspect::blockdev::reopenable(other)
            || inspect::blockdev::reopenable_encrypted(other) != encrypted
        {
            continue;
        }
        // A disk that cannot be read is not one of ours as far as we can
        // tell; if it is, one is missing and nothing starts.
        if let Ok(Some(members)) = read(other) {
            found.extend(members.into_iter().map(|m| (other.name.clone(), m)));
        }
    }
    let (mut disks, missing) = whole::of_archive(&first.archive, &found)?;
    disks.dedup();
    if !disks.iter().any(|n| n == disk) {
        return Err(LEFT_IT.into());
    }
    Ok(Some(WholeOld { disks, missing }))
}

/// The chosen disk was taken out of its archive (ADR 0058), which is on
/// another connected disk.
pub const LEFT_IT: &str = "this disk is no part of its archive any more";

/// What the member `dev` says about its archive; `None`: `secret` does not
/// open it.
fn old_member(dev: &str, secret: Option<OldSecret>) -> Result<Option<whole::Member>, String> {
    let r = &mut System;
    match secret {
        None => whole::member(r, dev).map(Some),
        Some(OldSecret::Words(s)) => whole::member_inside(r, dev, whole::Secret::Words(s)),
        Some(OldSecret::Password(s)) => whole::member_inside(r, dev, whole::Secret::Password(s)),
    }
    .map_err(|e| e.to_string())
}

/// Before anything of an old archive is changed or mounted: are `devs` all
/// of one archive, each a different disk of it, and none missing? A member
/// this start has open already is read where it is open.
fn prove_whole(devs: &[String], secret: Option<OldSecret>) -> Result<(), String> {
    match missing_beside(devs, secret)? {
        0 => Ok(()),
        _ => Err(ONE_MISSING.into()),
    }
}

/// How many disks of their archive are missing beside `devs`; an error when
/// they are not different disks of one archive.
fn missing_beside(devs: &[String], secret: Option<OldSecret>) -> Result<usize, String> {
    let mut members = Vec::with_capacity(devs.len());
    for (i, d) in devs.iter().enumerate() {
        let open = format!("/dev/mapper/{}{i}", pool::MAPPER_PREFIX);
        let m = if secret.is_some() && Path::new(&open).exists() {
            old_member(&open, None)?
        } else {
            old_member(d, secret)?
        };
        members.push(m.ok_or("a disk could not be opened to check it")?);
    }
    whole::missing(&members).ok_or_else(|| {
        format!(
            "the chosen disks are not one archive ({} chosen)",
            devs.len()
        )
    })
}

/// A disk of the old archive is not connected; nothing was changed. The
/// person connects it, or says that it is lost ([`look`]).
pub const ONE_MISSING: &str = "a disk of this archive is not connected";
/// What is left does not hold every file.
pub const NOT_ALL_LEFT: &str = "the missing disk held files that are on no other disk";

/// The volume key of the disk `i` that is left, inside the index.
fn left_key(i: usize) -> PathBuf {
    crate::index::path(&format!("keys/left-{i}.key"))
}

/// The disks of an archive that is open only to look, as they are now.
fn left_disks(rec: &Record) -> Result<Vec<look::Left>, String> {
    rec.members
        .iter()
        .enumerate()
        .map(|(i, u)| {
            Ok(look::Left {
                dev: by_partuuid(u)
                    .ok_or_else(|| format!("1 of {} {}", rec.members.len(), pool::DISKS_MISSING))?,
                key: rec.encrypted.then(|| left_key(i)),
            })
        })
        .collect()
}

/// An old archive with a disk lost for good (ADR 0041): opened to look and
/// to copy out. Nothing is written to the disks that are left, no key slot
/// either; see [`alp_storage::look`].
fn open_left(
    seed: &FirstbootSeed,
    devs: &[String],
    secret: Option<OldSecret>,
    say: &mut dyn FnMut(&str),
) -> Result<(), String> {
    let lost = missing_beside(devs, secret)?;
    if lost == 0 {
        return Err("every disk of this archive is connected now; open it as usual".into());
    }
    if let Some(s) = secret {
        let s = match s {
            OldSecret::Words(s) => whole::Secret::Words(s),
            OldSecret::Password(s) => whole::Secret::Password(s),
        };
        for (i, d) in devs.iter().enumerate() {
            keep_left_key(d, s, &left_key(i))?;
        }
    }
    say("Opening your archive…");
    let mut rec = adopted_record(seed, String::new(), String::new(), secret.is_some());
    rec.lost = lost;
    let left = left_disks(&rec)?;
    look::open(&left, TOP_MNT, &mut System).map_err(|e| e.to_string())?;
    let seen = (|| {
        let df = output("btrfs", &["filesystem", "df", TOP_MNT])?;
        if !look::all_here(TOP_MNT, lost, &mut System).map_err(|e| e.to_string())? {
            return Err(NOT_ALL_LEFT.to_string());
        }
        rec.data_profile = data_profile_of(&df).ok_or("the archive could not be read")?;
        rec.fs_uuid = output("findmnt", &["-no", "UUID", TOP_MNT])?
            .trim()
            .to_string();
        show_left()?;
        fs::create_dir_all(STATE_DIR).map_err(|e| e.to_string())?;
        write_atomic(Path::new(RECORD), rec.to_toml().as_bytes(), 0o644)
    })();
    if let Err(e) = seen {
        // Without a record nothing would close it again.
        for at in [crate::immich::DATA, FILES_MNT] {
            if is_mounted(at) {
                let _ = run("umount", &[at]);
            }
        }
        if let Err(e) = pool::close(rec.members.len(), TOP_MNT, &mut System) {
            eprintln!("ALP-OS: {e}");
        }
        look::release(&left, &mut System);
        return Err(e);
    }
    seed_done();
    Ok(())
}

/// The files, and the gallery's small pictures where there are any.
fn show_left() -> Result<(), String> {
    show_archive(false)?;
    if let Err(e) = show_immich() {
        eprintln!("ALP-OS: the gallery's folder is not shown: {e}");
    }
    Ok(())
}

/// On the disk before the archive is said to be open: the next start needs it.
fn keep_left_key(dev: &str, secret: whole::Secret, to: &Path) -> Result<(), String> {
    let new = to.with_extension("new");
    let _ = fs::remove_file(&new);
    if let Some(dir) = to.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
    }
    if !look::keep_key(&mut System, dev, secret, &new).map_err(|e| e.to_string())? {
        return Err("a disk could not be opened to read its key".into());
    }
    fs::File::open(&new)
        .and_then(|f| f.sync_all())
        .and_then(|()| fs::rename(&new, to))
        .map_err(|e| e.to_string())?;
    sync_parent(to)
}

/// [`reopen`] with the ALP-OS Password instead of the words (ADR 0041,
/// owner 2026-12-22): every member must have a password slot that
/// `password` opens; a wrong password (or an archive made before 0.3,
/// with no password slot yet) answers [`crate::archive::PASSWORD_WRONG`]
/// and changes nothing. The password and recovery slots stay.
pub fn reopen_with_password(
    password: &str,
    without_lost: bool,
    say: &mut dyn FnMut(&str),
) -> Result<(), String> {
    reopen_with(password, ReopenBy::Password, without_lost, say)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReopenBy {
    Words,
    Password,
}

fn reopen_with(
    secret: &str,
    by: ReopenBy,
    without_lost: bool,
    say: &mut dyn FnMut(&str),
) -> Result<(), String> {
    if record().is_some() {
        seed_done();
        return open().map(drop);
    }
    let text = fs::read_to_string(SEED).map_err(|e| format!("no first-boot seed: {e}"))?;
    let seed = FirstbootSeed::from_toml(&text)?;
    if !seed.reopen {
        return Err("the installation did not choose an archive to open".into());
    }
    say("Checking your disks…");
    let _ = run("udevadm", &["settle", "--timeout=30"]);
    let disks = inspect::inspect(&inspect::Roots::system()).disks;
    let checked = seed_check::check(&seed, &disks, &by_id_disk, 0).map_err(|e| e.to_string())?;
    let devs: Vec<String> = checked
        .found
        .iter()
        .map(|f| format!("/dev/{}", f.partition))
        .collect();
    let tags: Vec<Option<(String, String)>> = devs.iter().map(|d| member_tags(d)).collect();
    if let Some(why) = reopen_refusal(&tags) {
        return Err(why);
    }
    // The members are encrypted: their key goes into this system's index,
    // which must be encrypted too (review of the 0.3 restore screens, B1).
    if let Some(why) = plain_index_refusal(crate::index::proven_encrypted()) {
        return Err(why.into());
    }
    // Every member first: a wrong code or password never changes any disk.
    match by {
        ReopenBy::Words => {
            say("Checking your recovery words…");
            for d in &devs {
                if !pool::recovery_slot_opens(&mut System, d, secret).map_err(|e| e.to_string())? {
                    return Err(crate::archive::RECOVERY_WRONG.into());
                }
            }
        }
        ReopenBy::Password => {
            say("Checking your password…");
            // Made before 0.3 (or never signed in since): no password slot
            // on a disk. Not a wrong password: the words open it.
            for d in &devs {
                let used = pool::keyslots(&mut System, d).map_err(|e| e.to_string())?;
                if !pool::PASSWORD_SLOTS.iter().any(|s| used.contains(s)) {
                    return Err(NO_PASSWORD_SLOT.into());
                }
            }
            for d in &devs {
                if pool::password_slot_of(&mut System, d, secret)
                    .map_err(|e| e.to_string())?
                    .is_none()
                {
                    return Err(crate::archive::PASSWORD_WRONG.into());
                }
            }
        }
    }
    // Then all of them together, before the first change: a disk of another
    // archive, or one of two, would only show once the keys were replaced.
    let old = Some(match by {
        ReopenBy::Words => OldSecret::Words(secret),
        ReopenBy::Password => OldSecret::Password(secret),
    });
    if without_lost {
        return open_left(&seed, &devs, old, say);
    }
    prove_whole(&devs, old)?;
    let key = pool_key(true)?;
    say("Giving your disks this computer's key…");
    let tmp = Path::new("/run/alp");
    fs::create_dir_all(tmp).map_err(|e| e.to_string())?;
    for d in &devs {
        match by {
            ReopenBy::Words => pool::rekey_with_recovery(&mut System, d, secret, &key, tmp),
            ReopenBy::Password => pool::rekey_with_password(&mut System, d, secret, &key, tmp),
        }
        .map_err(|e| e.to_string())?;
    }
    say("Opening your archive…");
    let members: Vec<(String, bool)> = devs.iter().map(|d| (d.clone(), true)).collect();
    pool::open(&members, 0, &key, TOP_MNT, &mut System).map_err(|e| e.to_string())?;
    adopt(&seed, &devs, true)
}

/// First start after losing the system disk, unencrypted archive: its
/// members hold our Btrfs directly, so they are mounted as they are (no
/// words, nothing written to the partitions) and recorded.
fn reopen_plain(
    seed: &FirstbootSeed,
    without_lost: bool,
    say: &mut dyn FnMut(&str),
) -> Result<(), String> {
    say("Checking your disks…");
    let _ = run("udevadm", &["settle", "--timeout=30"]);
    let disks = inspect::inspect(&inspect::Roots::system()).disks;
    let checked = seed_check::check(seed, &disks, &by_id_disk, 0).map_err(|e| e.to_string())?;
    let devs: Vec<String> = checked
        .found
        .iter()
        .map(|f| format!("/dev/{}", f.partition))
        .collect();
    if without_lost {
        return open_left(seed, &devs, None, say);
    }
    prove_whole(&devs, None)?;
    say("Opening your archive…");
    let members: Vec<(String, bool)> = devs.iter().map(|d| (d.clone(), true)).collect();
    pool::open_plain(&members, 0, TOP_MNT, &mut System).map_err(|e| e.to_string())?;
    adopt(seed, &devs, false)
}

/// The old archive is mounted at [`TOP_MNT`]: check it is whole, set the
/// old gallery database aside, show it and write the record.
fn adopt(seed: &FirstbootSeed, devs: &[String], encrypted: bool) -> Result<(), String> {
    let show = output("btrfs", &["filesystem", "show", TOP_MNT])?;
    if total_devices(&show) != Some(devs.len()) {
        return Err(format!(
            "the chosen disks are not one whole archive ({} chosen)",
            devs.len()
        ));
    }
    let fs_uuid = output("findmnt", &["-no", "UUID", TOP_MNT])?
        .trim()
        .to_string();
    let df = output("btrfs", &["filesystem", "df", TOP_MNT])?;
    let data_profile = data_profile_of(&df).ok_or("the archive's protection could not be read")?;
    // The gallery's database password was in the lost index: the old
    // database is set aside (kept), so the photo service starts a new one
    // and puts the newest backup from the archive back (ADR 0025,
    // crate::immich_restore).
    // A unique name each time: the system disk may be lost again later.
    // After a cut here the new start finds no `postgres` (the photo service
    // starts only once the record exists), so nothing is moved twice.
    for sv in pool::SUBVOLUMES {
        let p = Path::new(TOP_MNT).join(sv);
        if !p.is_dir() {
            run("btrfs", &["subvolume", "create", &p.to_string_lossy()])?;
        }
    }
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    set_databases_aside(&Path::new(TOP_MNT).join("@immich"), secs)?;
    show_archive(false)?;
    show_immich()?;
    crate::userhome::show(TOP_MNT);
    let mut rec = adopted_record(seed, fs_uuid, data_profile, encrypted);
    // Right after the disk joined nothing is on both yet, but the copying is
    // under way: two disks used as one large space have none.
    let copying = || {
        matches!(
            alp_storage::grow::balance(TOP_MNT, &mut System),
            Some(b) if b != alp_storage::grow::Balance::None
        )
    };
    if half_copied(&df) || (devs.len() == 2 && rec.data_profile != "raid1" && copying()) {
        go_on_copying(&mut rec, devs)?;
    }
    fs::create_dir_all(STATE_DIR).map_err(|e| e.to_string())?;
    if rec.can_lose() > 0 {
        crate::poolcheck::in_use();
    }
    write_atomic(Path::new(RECORD), rec.to_toml().as_bytes(), 0o644)?;
    seed_done();
    Ok(())
}

/// `postgres.old` as well: left by a cut while the database was copied
/// (`immich::checksums_again`), it would be taken for the database again.
fn set_databases_aside(immich: &Path, secs: u64) -> Result<(), String> {
    for name in ["postgres", "postgres.old"] {
        let from = immich.join(name);
        if from.exists() {
            let to = immich.join(format!("{name}.before-reopen-{secs}"));
            fs::rename(&from, &to).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// `btrfs filesystem df`: some files are on both disks and some are not,
/// so the system disk was lost while a second disk was being added.
fn half_copied(df: &str) -> bool {
    let data: Vec<bool> = df
        .lines()
        .filter_map(|l| l.trim_start().strip_prefix("Data, "))
        .map(|l| l.starts_with("RAID1:"))
        .collect();
    data.contains(&true) && data.contains(&false)
}

/// Such an archive goes on where it was: the disk btrfs counted first has
/// everything (ADR 0058), the other one is still being filled.
fn go_on_copying(rec: &mut Record, devs: &[String]) -> Result<(), String> {
    let list = alp_storage::grow::devices(TOP_MNT, &mut System).map_err(|e| e.to_string())?;
    let first = list
        .iter()
        .min_by_key(|d| d.id)
        .and_then(|d| d.path.as_deref())
        .ok_or("the archive's first disk was not found")?;
    let at = (0..devs.len())
        .find(|i| devs[*i] == first || first == format!("/dev/mapper/{}{i}", pool::MAPPER_PREFIX))
        .filter(|_| devs.len() == 2)
        .ok_or("the archive's first disk was not found")?;
    copying_to(rec, at);
    Ok(())
}

/// Member `first` has everything, the other one not yet. One copy counts
/// until then, whichever profile `df` named first.
fn copying_to(rec: &mut Record, first: usize) {
    if first == 1 {
        rec.members.swap(0, 1);
        rec.names.swap(0, 1);
    }
    rec.data_profile = "single".into();
    rec.adding = Some(Adding {
        part: rec.members[1].clone(),
        name: rec.name(1),
        step: AddStep::Copy,
        missed: true,
        replaces: None,
        out: false,
    });
}

/// The record of an archive opened again: the seed's members and names,
/// what the pool itself says (UUID, profile), and whether it is encrypted
/// (an unencrypted one opens without a key at every start).
fn adopted_record(
    seed: &FirstbootSeed,
    fs_uuid: String,
    data_profile: String,
    encrypted: bool,
) -> Record {
    Record {
        fs_uuid,
        members: seed
            .members
            .iter()
            .map(|m| m.partition_uuid.to_ascii_lowercase())
            .collect(),
        data_profile,
        names: seed
            .members
            .iter()
            .map(|m| disk_name(&m.by_id, m.size_bytes))
            .collect(),
        encrypted,
        lost: 0,
        adding: None,
    }
}

/// Every start: open the pool (read-only if a mirrored disk is missing or
/// cannot be read).
pub fn open() -> Result<Opened, String> {
    let rec = record().ok_or("no pool set up yet")?;
    let _ = fs::remove_file(BROKEN);
    let anew = !top_is_there();
    if anew {
        crate::repair::opening();
    }
    crate::poolcheck::opening(&rec);
    let opened = open_recorded(&rec);
    if anew && opened.is_ok() {
        crate::plug::archive_opened();
    }
    // Not mounted, or only to look: nothing is written to it.
    if !top_is_there() || is_degraded() {
        crate::poolcheck::closed();
    }
    opened
}

fn open_recorded(rec: &Record) -> Result<Opened, String> {
    if let Some(a) = rec.adding.clone().filter(|a| a.step != AddStep::Check) {
        return open_changing(rec, &a);
    }
    // Field report 0.2.89: on a real computer a USB photos disk shows up
    // seconds after the internal disk, after alpd had already asked for
    // the archive. Opening then failed ("1 of 1 disks missing"; a mirror
    // would open read-only) and the screen said the backup disk was not
    // plugged in. Wait for the members first, within the unit's limit.
    wait_until(
        || rec.missing(&|u| by_partuuid(u).is_some()).is_empty(),
        MEMBER_WAIT_SECS,
        || std::thread::sleep(std::time::Duration::from_secs(1)),
    );
    if rec.lost > 0 {
        look::open(&left_disks(rec)?, TOP_MNT, &mut System).map_err(|e| e.to_string())?;
        show_left()?;
        return Ok(Opened::Degraded {
            missing: Vec::new(),
            broken: Vec::new(),
        });
    }
    let members: Vec<(String, bool)> = rec
        .members
        .iter()
        .map(|u| match by_partuuid(u) {
            Some(dev) => (dev, true),
            None => (format!("/dev/disk/by-partuuid/{u}"), false),
        })
        .collect();
    let opened = if rec.encrypted {
        let key = pool_key(false)?;
        pool::open(&members, rec.can_lose(), &key, TOP_MNT, &mut System)
    } else {
        pool::open_plain(&members, rec.can_lose(), TOP_MNT, &mut System)
    }
    .map_err(|e| e.to_string())?;
    // It was mounted before, without a disk that is back now: the mount does
    // not change by itself, so nothing may be written yet.
    let opened = match opened {
        Opened::Full if is_degraded() => Opened::Degraded {
            missing: Vec::new(),
            broken: Vec::new(),
        },
        o => o,
    };
    note_broken(rec, &members, &opened);
    show_opened(&opened)?;
    Ok(opened)
}

/// Every start while a second disk joins or leaves (ADR 0058) or replaces a
/// broken one (ADR 0068), or the archive goes on without one. The first disk
/// has everything, so only that one is waited for in full; a new disk that is
/// away, slow or broken never keeps the archive closed.
fn open_changing(rec: &Record, a: &Adding) -> Result<Opened, String> {
    let first = rec.members.first().ok_or("no disk in the pool's record")?;
    let nap = || std::thread::sleep(std::time::Duration::from_secs(1));
    wait_until(|| by_partuuid(first).is_some(), MEMBER_WAIT_SECS, nap);
    let dev = by_partuuid(first).ok_or(format!(
        "{}: 1 of 1 {}",
        pool::CODE_OPEN,
        pool::DISKS_MISSING
    ))?;
    let key = rec.encrypted.then(|| pool_key(false)).transpose()?;
    // A mirror's old disk is not looked at, whatever it says of itself.
    let lost = a.step == AddStep::Alone && rec.still_two().is_none();
    if !a.out && !lost {
        // The newest files are only on the new one then ([`crate::repair`]).
        let wait = if crate::repair::noted() {
            MEMBER_WAIT_SECS
        } else {
            NEW_DISK_WAIT_SECS
        };
        wait_until(|| by_partuuid(&a.part).is_some(), wait, nap);
    }
    let mut new = by_partuuid(&a.part).filter(|_| !lost);
    // Also one nobody saw: the first disk dropped out right before the power.
    let older = new
        .as_deref()
        .filter(|_| !(a.out && rec.encrypted))
        .and_then(|new| pool::first_is_older(&dev, new, key.as_ref(), TOP_MNT, &mut System));
    if older == Some(true)
        && !a.out
        && let Err(e) = crate::repair::note_older(first)
    {
        // Mounted together both disks say the same again, and nobody would
        // know any more: only to look, until it can be written down.
        eprintln!("ALP-OS: opening without the new disk: {e}");
        new = None;
    }
    let back = rec
        .still_two()
        .filter(|_| older == Some(true) || crate::repair::noted());
    let (rec, a) = match back
        .as_ref()
        .and_then(|two| two.adding.as_ref().zip(Some(two)))
    {
        Some((a, two)) => {
            eprintln!("ALP-OS: not on one disk yet: the newest files are only on the other one");
            if let Err(e) = save_record(two) {
                // Only to look until it can be written down, as above.
                eprintln!("ALP-OS: opening without the new disk: {e}");
                new = None;
            }
            (two, a)
        }
        None => (rec, a),
    };
    let opened = if a.step == AddStep::Alone {
        let (key, r) = (key.as_ref(), &mut System);
        match pool::open_without(&dev, key, TOP_MNT, r) {
            Ok(()) => {
                note_out(rec);
                Opened::Full
            }
            // Only to look, as before the person chose this.
            Err(e) => {
                eprintln!("ALP-OS: one disk alone does not open writable: {e}");
                pool::open_replacing(&dev, None, key, &rec.fs_uuid, TOP_MNT, r)
                    .map_err(|e| e.to_string())?
            }
        }
    } else if a.step == AddStep::Leave {
        pool::open_without(&dev, key.as_ref(), TOP_MNT, &mut System).map_err(|e| e.to_string())?;
        note_out(rec);
        // Never one that has something the first disk does not have.
        if let Some(left) = new.filter(|_| older == Some(false) && !rec.encrypted) {
            forget_left(&left);
        }
        Opened::Full
    } else {
        let (new_dev, key, r) = (new.as_deref(), key.as_ref(), &mut System);
        let opened = if a.step == AddStep::Replace {
            pool::open_replacing(&dev, new_dev, key, &rec.fs_uuid, TOP_MNT, r)
        } else {
            pool::open_joining(&dev, new_dev, key, TOP_MNT, r)
        }
        .map_err(|e| e.to_string())?;
        // The record has the first disk, then the new one.
        let members: Vec<_> = [Some(dev), new]
            .into_iter()
            .flatten()
            .map(|d| (d, true))
            .collect();
        note_broken(rec, &members, &opened);
        opened
    };
    crate::diskadd::opened(a, matches!(opened, Opened::Full));
    show_opened(&opened)?;
    Ok(opened)
}

/// The archive is open without the disk that goes: nothing on it counts now.
fn note_out(rec: &Record) {
    if rec.still_two().is_none() {
        return;
    }
    let mut rec = rec.clone();
    if let Some(a) = rec.adding.as_mut() {
        a.out = true;
    }
    if let Err(e) = save_record(&rec) {
        eprintln!("ALP-OS: the disk that left may be asked once more: {e}");
    }
}

/// Seconds a joining disk is waited for; the archive opens without it then.
/// Longer when the first one missed something.
const NEW_DISK_WAIT_SECS: u32 = 20;

/// The leaving partition `dev` of an unencrypted pool loses our mark, so it
/// never joins again by itself. Only while nothing uses it. Listed is not
/// used: udev looks at every new disk, and btrfs then names it.
fn forget_left(dev: &str) {
    if pool::in_use(dev) {
        eprintln!("ALP-OS: the disk that left keeps its mark: it is in use");
    } else if let Err(e) = alp_storage::grow::unmark(dev, &mut System) {
        eprintln!("ALP-OS: the disk that left keeps its mark: {e}");
    }
}

/// The opened pool's folders where the rest of the system looks for them.
fn show_opened(opened: &Opened) -> Result<(), String> {
    show_archive(false)?;
    show_immich()?;
    // The Terminal user's home (ADR 0047): only on a writable pool (a
    // mirror opened read-only keeps the Terminal closed).
    if matches!(opened, Opened::Full) {
        crate::userhome::show(TOP_MNT);
    }
    // A disk of the mirror that missed something: noted now, repaired next.
    crate::repair::opened();
    // A new recovery code a restart interrupted (pending or commit).
    if matches!(opened, Opened::Full)
        && let Err(e) = recovery_settle()
    {
        eprintln!("alp-live: recovery code step not finished: {e}");
    }
    Ok(())
}

/// Keep which connected disks could not be read ([`BROKEN`]).
fn note_broken(rec: &Record, members: &[(String, bool)], opened: &Opened) {
    let Opened::Degraded { broken, .. } = opened else {
        return;
    };
    if broken.is_empty() {
        return;
    }
    let uuids = broken_uuids(&rec.members, members, broken);
    eprintln!("alp-live: opened read-only without {uuids:?}: connected, but not readable");
    if let Err(e) = fs::write(BROKEN, uuids.join("\n")) {
        eprintln!("alp-live: the screen cannot name that disk: {BROKEN}: {e}");
    }
}

/// The partition UUIDs (`uuids`, in the order of `members`) of the devices
/// `broken`.
fn broken_uuids<'a>(
    uuids: &'a [String],
    members: &[(String, bool)],
    broken: &[String],
) -> Vec<&'a str> {
    uuids
        .iter()
        .zip(members)
        .filter(|(_, (dev, _))| broken.contains(dev))
        .map(|(u, _)| u.as_str())
        .collect()
}

/// Recovery code on the pool (ADR 0013, plan `0.2.8-first-start.md`): a
/// LUKS key slot made from the recovery words on every member, in one of the two
/// recovery slots. A new code goes into the free slot ("pending"); after
/// the user typed words back, the state file says "commit" and only then
/// the old slot is removed. The state file is in the index, so a restart
/// at any point is finished by [`recovery_settle`]: a pending slot is
/// removed again (the old code stays), a commit is completed.
const RECOVERY_STATE_REL: &str = "keys/pool-recovery.state";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RecoveryStep {
    Pending(u8),
    Commit(u8),
}

fn parse_recovery_state(s: &str) -> Option<RecoveryStep> {
    let (word, n) = s.trim().split_once(' ')?;
    let n: u8 = n.parse().ok()?;
    if !pool::RECOVERY_SLOTS.contains(&n) {
        return None;
    }
    match word {
        "pending" => Some(RecoveryStep::Pending(n)),
        "commit" => Some(RecoveryStep::Commit(n)),
        _ => None,
    }
}

/// `None`: no step is under way. A file that cannot be read or understood is
/// an error: a code that nobody confirmed would count as one that works.
fn recovery_state() -> Result<Option<RecoveryStep>, String> {
    recovery_state_of(fs::read_to_string(crate::index::path(RECOVERY_STATE_REL)))
}

fn recovery_state_of(text: std::io::Result<String>) -> Result<Option<RecoveryStep>, String> {
    const WHY: &str = "the note about the recovery code cannot be read";
    match text {
        Ok(t) => parse_recovery_state(&t).map(Some).ok_or_else(|| WHY.into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{WHY} ({e})")),
    }
}

fn set_recovery_state(step: Option<RecoveryStep>) -> Result<(), String> {
    let path = crate::index::path(RECOVERY_STATE_REL);
    match step {
        None => match fs::remove_file(&path) {
            Ok(()) => sync_parent(&path),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.to_string()),
        },
        Some(RecoveryStep::Pending(n)) => {
            write_atomic(&path, format!("pending {n}\n").as_bytes(), 0o600)
        }
        Some(RecoveryStep::Commit(n)) => {
            write_atomic(&path, format!("commit {n}\n").as_bytes(), 0o600)
        }
    }
}

pub(crate) fn sync_parent(path: &Path) -> Result<(), String> {
    match path.parent() {
        Some(dir) => fs::File::open(dir)
            .and_then(|d| d.sync_all())
            .map_err(|e| e.to_string()),
        None => Ok(()),
    }
}

fn other_slot(n: u8) -> u8 {
    if n == pool::RECOVERY_SLOTS[0] {
        pool::RECOVERY_SLOTS[1]
    } else {
        pool::RECOVERY_SLOTS[0]
    }
}

/// The slot [`recovery_settle`] removes: a new code not confirmed, or the
/// old one once the new one is. It never counts as a code that works.
fn going_slot(step: RecoveryStep) -> u8 {
    match step {
        RecoveryStep::Pending(n) => n,
        RecoveryStep::Commit(n) => other_slot(n),
    }
}

/// Every member's device; refused while one is missing or could not be
/// read, so a code always opens every disk.
fn all_members(rec: &Record) -> Result<Vec<String>, String> {
    if rec.lost > 0 {
        return Err("a disk of this archive is lost, so nothing is written to the others".into());
    }
    // Looked up once: a disk that goes meanwhile is never left out unsaid.
    let devs: Vec<Option<String>> = rec.members.iter().map(|u| usable(u)).collect();
    let missing: Vec<String> = (0..devs.len())
        .filter(|i| devs[*i].is_none())
        .map(|i| rec.name(i))
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "{}{}",
            crate::recovery::DISK_MISSING,
            missing.join(", ")
        ));
    }
    Ok(devs.into_iter().flatten().collect())
}

/// Finish what a restart interrupted (see [`RECOVERY_STATE_REL`]). Needs
/// the index open; does nothing without a state file.
pub fn recovery_settle() -> Result<(), String> {
    let Some(rec) = record().filter(|r| r.encrypted) else {
        return Ok(());
    };
    let Some(step) = recovery_state()? else {
        return Ok(());
    };
    let devs = all_members(&rec)?;
    for d in &devs {
        pool::remove_recovery(&mut System, d, going_slot(step)).map_err(|e| e.to_string())?;
    }
    set_recovery_state(None)
}

/// Is there a recovery code on the pool (a committed one)?
pub fn recovery_has() -> bool {
    let Some(rec) = record().filter(|r| r.encrypted) else {
        return false;
    };
    let Some(dev) = rec.members.iter().find_map(|u| usable(u)) else {
        return false;
    };
    committed_recovery(&dev)
}

/// A committed recovery slot on `dev` (a [`going_slot`] is not one).
/// A disk whose slots cannot be read has none that can be counted on.
fn committed_recovery(dev: &str) -> bool {
    let Ok(step) = recovery_state() else {
        return false;
    };
    let going = step.map(going_slot);
    pool::keyslots(&mut System, dev).is_ok_and(|slots| has_committed(&slots, going))
}

/// Pure part of [`committed_recovery`].
fn has_committed(slots: &[u8], going: Option<u8>) -> bool {
    !committed_of(slots, going).is_empty()
}

/// Could the pool be opened again after a Start over that keeps it (owner
/// decision 2026-12-21)? The stick's index goes, and with it the pool key
/// (slot 0), so an encrypted pool then opens only with its recovery words
/// (`reopen`). Review B1: a member not connected, or whose key slots cannot
/// be read, is [`KeepCheck::Unknown`], never a yes.
pub fn opens_after_keep() -> KeepCheck {
    let Some(rec) = record() else {
        return KeepCheck::NoArchive;
    };
    if !rec.encrypted {
        return KeepCheck::Opens;
    }
    let Ok(step) = recovery_state() else {
        return KeepCheck::Unknown;
    };
    let going = step.map(going_slot);
    // Every member, not only the first one found (review 2026-12-22): a
    // two-disk pool whose second disk lacks a recovery slot never opens
    // again whole.
    let slots: Vec<Option<Result<Vec<u8>, ()>>> = rec
        .members
        .iter()
        .map(|u| usable(u).map(|dev| pool::keyslots(&mut System, &dev).map_err(drop)))
        .collect();
    let refs: Vec<Option<Result<&[u8], &()>>> = slots
        .iter()
        .map(|m| m.as_ref().map(|r| r.as_deref()))
        .collect();
    keep_check(true, &refs, going)
}

/// Pure part of [`opens_after_keep`]: the key slots of each member
/// (`None`: not connected; `Err`: not readable). Opens only when every
/// member has a confirmed recovery slot; a missing or unreadable member is
/// Unknown, never a yes.
fn keep_check(
    encrypted: bool,
    members: &[Option<Result<&[u8], &()>>],
    going: Option<u8>,
) -> KeepCheck {
    if !encrypted {
        return KeepCheck::Opens;
    }
    if members.is_empty() || members.iter().any(|m| !matches!(m, Some(Ok(_)))) {
        return KeepCheck::Unknown;
    }
    if members
        .iter()
        .all(|m| matches!(m, Some(Ok(s)) if has_committed(s, going)))
    {
        KeepCheck::Opens
    } else {
        KeepCheck::Never
    }
}

/// The slot of the committed recovery code that `secret` opens on `dev`;
/// `None`: these are not the archive's words. The same slot is used on a
/// disk that joins, so that a new code later replaces the old one on both.
pub(crate) fn recovery_slot_of(dev: &str, secret: &str) -> Result<Option<u8>, String> {
    for s in committed_slots(dev)? {
        if pool::test_recovery(&mut System, dev, secret, s).map_err(|e| e.to_string())? {
            return Ok(Some(s));
        }
    }
    Ok(None)
}

/// The recovery slots in use on `dev`, without one that is on its way out.
/// An error when they cannot be read.
pub(crate) fn committed_slots(dev: &str) -> Result<Vec<u8>, String> {
    let going = recovery_state()?.map(going_slot);
    let used = pool::keyslots(&mut System, dev).map_err(|e| e.to_string())?;
    Ok(committed_of(&used, going))
}

fn committed_of(used: &[u8], going: Option<u8>) -> Vec<u8> {
    pool::RECOVERY_SLOTS
        .into_iter()
        .filter(|s| used.contains(s) && Some(*s) != going)
        .collect()
}

/// A new recovery code is waiting for its words to be typed back.
pub(crate) fn recovery_pending() -> bool {
    !matches!(recovery_state(), Ok(None))
}

/// Write the pool's record (atomically, and on the disk when it returns).
pub(crate) fn save_record(rec: &Record) -> Result<(), String> {
    write_atomic(Path::new(RECORD), rec.to_toml().as_bytes(), 0o644)
}

/// First step of a new code: add `secret` to the free recovery slot of
/// every member. The current code keeps working until [`recovery_commit`].
pub fn recovery_bind(secret: &str) -> Result<(), String> {
    let rec = record().ok_or(crate::recovery::NOT_OPEN)?;
    if !rec.encrypted {
        return Err(crate::recovery::NOT_ENCRYPTED.into());
    }
    if !crate::archive::is_open() {
        return Err(crate::recovery::NOT_OPEN.into());
    }
    recovery_settle()?;
    let devs = all_members(&rec)?;
    let key = pool_key(false)?;
    let used = pool::keyslots(&mut System, &devs[0]).map_err(|e| e.to_string())?;
    // Both slots in use without a state file: never guess which one is
    // the current code (removing it before the new one is confirmed).
    let target = pool::RECOVERY_SLOTS
        .into_iter()
        .find(|s| !used.contains(s))
        .ok_or("both recovery slots are in use; ask for help before making a new code")?;
    set_recovery_state(Some(RecoveryStep::Pending(target)))?;
    for d in &devs {
        // A slot left by an interrupted earlier attempt on another member.
        pool::remove_recovery(&mut System, d, target).map_err(|e| e.to_string())?;
        pool::add_recovery(&mut System, d, &key, secret, target).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Second step: the new code stays, the old one is removed. Asked again
/// after [`crate::recovery::OLD_LEFT`], it removes the old one.
pub fn recovery_commit() -> Result<(), String> {
    let step = recovery_state()?;
    // Not readable any more: the "commit" may be on the disk, and says so.
    let unsure = match step {
        Some(RecoveryStep::Pending(n)) => Some(RecoveryStep::Commit(n)),
        s => s,
    };
    commit_steps(
        step,
        || all_members(&record().ok_or(crate::recovery::NOT_OPEN)?).map(drop),
        |s| set_recovery_state(Some(s)),
        || recovery_state().unwrap_or(unsure),
        recovery_settle,
    )
}

/// The order of [`recovery_commit`]. Up to the durable "commit" a failure
/// leaves the old code the valid one; from then on only the new one stays,
/// so a failure must say that ([`crate::recovery::OLD_LEFT`]).
fn commit_steps(
    step: Option<RecoveryStep>,
    ready: impl FnOnce() -> Result<(), String>,
    mut set: impl FnMut(RecoveryStep) -> Result<(), String>,
    now: impl FnOnce() -> Option<RecoveryStep>,
    settle: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    match step {
        None => return Err(crate::recovery::NO_PENDING.into()),
        Some(RecoveryStep::Pending(n)) => {
            ready()?;
            if let Err(e) = set(RecoveryStep::Commit(n)) {
                // Maybe in place but not durable: back to what the caller
                // is told, the old code stays.
                if set(RecoveryStep::Pending(n)).is_ok() || now() != Some(RecoveryStep::Commit(n)) {
                    return Err(e);
                }
                return Err(old_left(e));
            }
        }
        // Durable first: a power cut back to "pending" after the old code
        // is removed would remove the new one too.
        Some(c @ RecoveryStep::Commit(_)) => set(c).map_err(old_left)?,
    }
    settle().map_err(old_left)
}

fn old_left(e: String) -> String {
    eprintln!("alp-live: the old recovery code is not removed yet: {e}");
    crate::recovery::OLD_LEFT.into()
}

/// Forget a new code that was not confirmed; the current one stays.
pub fn recovery_cancel() {
    if matches!(recovery_state(), Ok(Some(RecoveryStep::Pending(_)))) {
        let _ = recovery_settle();
    }
}

/// Does `secret` open the pool (the committed code, on the first member
/// connected)? Nothing is opened.
pub fn recovery_check(secret: &str) -> Result<bool, String> {
    let rec = record().ok_or(crate::recovery::NOT_OPEN)?;
    if !rec.encrypted {
        return Err(crate::recovery::NOT_ENCRYPTED.into());
    }
    let dev = rec
        .members
        .iter()
        .find_map(|u| usable(u))
        .ok_or("no disk of the archive is connected")?;
    let going = recovery_state()?.map(going_slot);
    let used = pool::keyslots(&mut System, &dev).map_err(|e| e.to_string())?;
    for s in pool::RECOVERY_SLOTS {
        if used.contains(&s)
            && Some(s) != going
            && pool::test_recovery(&mut System, &dev, secret, s).map_err(|e| e.to_string())?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// What [`password_sync`] does on one member, from its used key slots and
/// the password slot the typed password opens (`None`: none).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PasswordPlan {
    /// A password slot removed first: both were taken by older passwords.
    pub kill_before: Option<u8>,
    /// The slot that gets the password.
    pub add: Option<u8>,
    /// The other password slot, removed once the password's own slot is
    /// there and tested (an older password).
    pub kill_after: Option<u8>,
}

/// Plan for one member. Only slots 3 and 4 are ever named: slot 0 (the
/// pool key) and the recovery slots always stay, so whatever a power cut
/// leaves, the member still opens with the index's key and the words.
pub fn password_plan(used: &[u8], opens: Option<u8>) -> PasswordPlan {
    let [a, b] = pool::PASSWORD_SLOTS;
    let other = |s: u8| if s == a { b } else { a };
    let in_use = |s: u8| used.contains(&s);
    match opens {
        Some(s) => PasswordPlan {
            kill_after: Some(other(s)).filter(|o| in_use(*o)),
            ..PasswordPlan::default()
        },
        None => match [a, b].into_iter().find(|s| !in_use(*s)) {
            Some(free) => PasswordPlan {
                kill_before: None,
                add: Some(free),
                kill_after: Some(other(free)).filter(|o| in_use(*o)),
            },
            None => PasswordPlan {
                kill_before: Some(b),
                add: Some(b),
                kill_after: Some(a),
            },
        },
    }
}

/// Done once this run of alpd; cleared by [`password_changed`]. Read and
/// set under [`PASSWORD_SYNC`].
static PASSWORD_SYNCED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// One [`password_sync`] at a time: two at once could remove each other's
/// new slot (security review 2026-12-22).
static PASSWORD_SYNC: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The ALP-OS Password was changed: the next [`password_sync`] brings the
/// disks' password slots in step again.
pub fn password_changed() {
    let _one = PASSWORD_SYNC
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    PASSWORD_SYNCED.store(false, std::sync::atomic::Ordering::SeqCst);
    crate::sysbackup::password_changed();
}

/// ADR 0041 (owner 2026-12-22): give every member of an encrypted pool a
/// key slot for the ALP-OS `password` (already checked against the index),
/// so the password alone opens the archive after the system disk is lost,
/// as the words do. Adds the new slot and tests it before an older
/// password's slot is removed. Nothing to do for an unencrypted pool, or
/// while the archive is not open (the pool key comes from the index).
///
/// `strict` (the installer, right after making the archive): an archive
/// that is not open is an error, so setup never reports success without
/// the password's slots. Otherwise (sign-in) it waits for a later typing.
pub fn password_sync(password: &str, strict: bool) -> Result<(), String> {
    use std::sync::atomic::Ordering;
    let _one = PASSWORD_SYNC
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if PASSWORD_SYNCED.load(Ordering::SeqCst) {
        return Ok(());
    }
    // An archive that is open only to look keeps the password it had.
    let Some(rec) = record().filter(|r| r.encrypted && r.lost == 0) else {
        return Ok(());
    };
    if !crate::archive::is_open() {
        return if strict {
            Err(crate::recovery::NOT_OPEN.into())
        } else {
            Ok(())
        };
    }
    if password.is_empty() || password.contains('\n') {
        return Err("the password must be one non-empty line".into());
    }
    // A sign-in's sync that runs late must not bring back a password that
    // was changed meanwhile (ADR 0054): the password must still open the
    // index (cryptsetup, nothing opened).
    if !strict && let Err(e) = crate::index::check(password) {
        return Err(format!(
            "not synced: the password does not open the index now ({})",
            e.key
        ));
    }
    let devs = all_members(&rec)?;
    let key = pool_key(false)?;
    for d in &devs {
        let used = pool::keyslots(&mut System, d).map_err(|e| e.to_string())?;
        let opens = pool::password_slot_of(&mut System, d, password).map_err(|e| e.to_string())?;
        let plan = password_plan(&used, opens);
        if let Some(k) = plan.kill_before {
            pool::remove_password(&mut System, d, k).map_err(|e| e.to_string())?;
        }
        if let Some(n) = plan.add {
            pool::add_password(&mut System, d, &key, password, n).map_err(|e| e.to_string())?;
            if !pool::test_password(&mut System, d, password, n).map_err(|e| e.to_string())? {
                return Err(format!("the new password slot of {d} does not open"));
            }
        }
        if let Some(k) = plan.kill_after {
            pool::remove_password(&mut System, d, k).map_err(|e| e.to_string())?;
        }
    }
    PASSWORD_SYNCED.store(true, Ordering::SeqCst);
    Ok(())
}

/// The archive closes to go on without the new disk (`written`: files could
/// be written since it was opened). When it is not `known` whether the first
/// disk has them all, the new one stays, or nobody would ever ask it.
pub(crate) fn keep_both(rec: &Record, written: bool, known: bool) -> Option<Record> {
    rec.still_two().filter(|_| written && !known)
}

/// Lock: the archive view first, then the pool.
pub fn close() -> Result<(), String> {
    let Some(rec) = record_checked()? else {
        return Ok(());
    };
    // The settings' backup is a file on the pool: none is open from here on.
    let _backup = crate::sysbackup::hold();
    // The file manager may show the archive's folders (ADR 0085).
    let _files = crate::fileman::let_go();
    // The Terminal user's sessions, services and home first (ADR 0047);
    // never a reason for the closing to fail (review S4).
    crate::userhome::hide();
    // The Secret folder is on it. In this order: whoever has a file open in
    // there keeps the pool open too.
    crate::secret::shut()?;
    // A damage check or repair holds the pool: it ends first and keeps its
    // place.
    crate::poolcheck::stop();
    // So does copying to a second disk.
    crate::diskadd::stop();
    // The photo service's processes and binds, whatever its units say.
    crate::immich::let_go()?;
    for at in [crate::immich::DATA, FILES_MNT] {
        if is_mounted(at) {
            run("umount", &[at])?;
        }
    }
    // Every mapping there may be, also of a disk that is no member (one that
    // leaves, or one that was made ready to replace another).
    let was_open = top_is_there();
    if was_open {
        // What a disk missed since the last look. Written out first: nobody
        // looks again after a write that fails while it closes.
        let known = run("sync", &["-f", TOP_MNT]).is_ok() & crate::repair::look();
        let written = |two: &Record| crate::repair::written_to(two);
        let written = rec.still_two().as_ref().is_some_and(written);
        if let Some(two) = keep_both(&rec, written, known) {
            save_record(&two)?;
        }
    }
    pool::close(rec.members.len().max(pool::MAPPINGS), TOP_MNT, &mut System)
        .map_err(|e| e.to_string())?;
    crate::plug::archive_closed();
    // Not after an unclean stop with nothing opened since.
    if was_open {
        crate::poolcheck::closed();
    }
    if rec.lost > 0
        && let Ok(left) = left_disks(&rec)
    {
        look::release(&left, &mut System);
    }
    Ok(())
}

/// One member disk of the pool at Start over ([`reset_plan`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemberAt {
    /// Erased and made one empty exFAT disk: its screen name, kernel
    /// name, disk id ([`crate::archive::disk_key`]) and its partitions now
    /// (the format checks again that they are still exactly these).
    Erase {
        name: String,
        disk: String,
        disk_id: String,
        shown: Vec<String>,
    },
    /// Not found now (unplugged, or erased by a Start over that was cut
    /// short): left as it is, named in the result.
    Missing { name: String },
}

/// What Start over does to each member disk (pure). Refused, before
/// anything is erased, when a member is not as ALP-OS made it: found on two
/// disks (a copied disk), not an `alp-data` partition or `alp-pool` file
/// system, on the disk ALP-OS runs from, or on a disk with any partition
/// that is not one of the pool's (the installer erased the whole disk, so
/// anything else there is not ours). `key` gives a disk's id, `system` says
/// whether ALP-OS runs from that disk.
pub fn reset_plan(
    rec: &Record,
    parts: &[crate::archive::Part],
    key: &dyn Fn(&str) -> String,
    system: &dyn Fn(&str) -> bool,
) -> Result<Vec<MemberAt>, String> {
    if rec.lost > 0 {
        return Err(
            "this disk may hold the only copy of your files, so it is not erased; choose to keep it"
                .into(),
        );
    }
    let mut members: Vec<(&String, String)> = rec
        .members
        .iter()
        .enumerate()
        .map(|(i, m)| (m, rec.name(i)))
        .collect();
    // A disk that is leaving is no member any more, but it still holds the
    // photos until that is done. So does one that is out for good.
    let leaves = rec
        .adding
        .as_ref()
        .filter(|a| matches!(a.step, AddStep::Leave | AddStep::Alone))
        .filter(|a| !members.iter().any(|(m, _)| m.eq_ignore_ascii_case(&a.part)));
    if let Some(a) = leaves {
        members.push((&a.part, a.name.clone()));
    }
    let ours = |u: &str| members.iter().any(|(m, _)| m.eq_ignore_ascii_case(u));
    let mut plan: Vec<MemberAt> = Vec::new();
    for (member, name) in members.iter().map(|(m, n)| (*m, n.clone())) {
        let found: Vec<&crate::archive::Part> = parts
            .iter()
            .filter(|p| !p.partuuid.is_empty() && p.partuuid.eq_ignore_ascii_case(member))
            .collect();
        let p = match found.as_slice() {
            [] => {
                plan.push(MemberAt::Missing { name });
                continue;
            }
            [one] => *one,
            _ => {
                return Err(format!(
                    "{name} seems to be connected twice (a copied disk?); remove the copy and try again"
                ));
            }
        };
        if !crate::archive::pool_member(p) {
            return Err(format!(
                "{name} is not as ALP-OS prepared it, so it is not erased"
            ));
        }
        if system(&p.disk) {
            return Err(format!(
                "{name} is the disk ALP-OS runs from; it is never erased"
            ));
        }
        let shown: Vec<String> = parts
            .iter()
            .filter(|x| x.disk == p.disk)
            .map(|x| x.partuuid.clone())
            .collect();
        if !shown.iter().all(|u| ours(u)) {
            return Err(format!(
                "{name} holds more than your archive's photos, so it is not erased"
            ));
        }
        let already = plan
            .iter()
            .any(|m| matches!(m, MemberAt::Erase { disk, .. } if *disk == p.disk));
        if !already {
            plan.push(MemberAt::Erase {
                name,
                disk: p.disk.clone(),
                disk_id: key(&p.disk),
                shown,
            });
        }
    }
    Ok(plan)
}

/// The plan Start over erases, as connected now (review S4): `None`
/// without a pool. `reset/confirm` names its disks and binds its token to
/// [`plan_binding`]; `reset` erases exactly this plan or refuses.
pub fn reset_plan_now() -> Result<Option<Vec<MemberAt>>, String> {
    let Some(rec) = record() else {
        return Ok(None);
    };
    reset_plan(
        &rec,
        &crate::archive::partitions(),
        &crate::archive::disk_key,
        &crate::disks::is_system,
    )
    .map(Some)
}

/// A plan as one line (pure): each disk erased by its id (with diskseq,
/// so a disk plugged in again counts as another) and partitions, each
/// member not found by name. Two plans with the same line erase the same
/// partitions on the same disks.
pub fn plan_binding(plan: &[MemberAt]) -> String {
    plan.iter()
        .map(|m| match m {
            MemberAt::Erase { disk_id, shown, .. } => {
                let mut parts: Vec<String> = shown.iter().map(|u| u.to_ascii_lowercase()).collect();
                parts.sort();
                format!("erase {disk_id} {}", parts.join(","))
            }
            MemberAt::Missing { name } => format!("missing {name}"),
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// The names of a plan's disks (pure): those erased, those not found.
pub fn plan_names(plan: &[MemberAt]) -> (Vec<String>, Vec<String>) {
    let (mut erase, mut missing) = (Vec::new(), Vec::new());
    for m in plan {
        match m {
            MemberAt::Erase { name, .. } => erase.push(name.clone()),
            MemberAt::Missing { name } => missing.push(name.clone()),
        }
    }
    (erase, missing)
}

/// How long "Safe delete" takes on the disks of `plan` that are connected,
/// about; `None` when there is none.
pub fn safe_delete_secs(plan: &[MemberAt]) -> Option<u64> {
    let disks: Vec<(PathBuf, bool)> = plan
        .iter()
        .filter_map(|m| match m {
            MemberAt::Erase { disk, .. } => Some((Path::new("/dev").join(disk), spins(disk))),
            MemberAt::Missing { .. } => None,
        })
        .collect();
    (!disks.is_empty()).then(|| crate::wipe::guess_secs(&disks))
}

/// Does `disk` spin? Many USB sticks say they do; one of 256 GB or more is
/// believed.
fn spins(disk: &str) -> bool {
    let read = |f: &str| {
        fs::read_to_string(Path::new("/sys/block").join(disk).join(f)).unwrap_or_default()
    };
    read("queue/rotational").trim() == "1"
        && read("size").trim().parse::<u64>().unwrap_or(0) >= 500_000_000
}

/// The result of Start over on the pool, in words (pure). `mode`: how the
/// disks were erased.
pub fn reset_words(erased: &[String], missing: &[String], mode: Mode) -> String {
    let list = |v: &[String]| match v {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    };
    let how = match mode {
        Mode::Quick => "erased",
        Mode::Secure => "written over",
    };
    let mut out = match erased {
        [] => "no photo disk was connected, so none was erased".to_string(),
        [one] => format!("{one} was {how} and is now an empty exFAT disk"),
        _ => format!("{} were {how} and are now empty exFAT disks", list(erased)),
    };
    if !missing.is_empty() {
        let one = missing.len() == 1;
        out.push_str(&format!(
            "; {} {} not found (unplugged, or erased already), so nothing was done to {}",
            list(missing),
            if one { "was" } else { "were" },
            if one { "it" } else { "them" },
        ));
    }
    out
}

/// How often Start over tries to close the pool before it gives up.
const CLOSE_TRIES: u32 = 5;

/// Start over with a pool (owner report 0.2.93: it was refused). The pool
/// is closed, then each member disk becomes one empty exFAT disk (a new
/// partition table and file system; with [`Mode::Secure`] its partitions
/// are overwritten first, which takes hours). An encrypted pool's key
/// slots are destroyed first, so its photos can never be decrypted again;
/// without encryption and with [`Mode::Quick`] its photos could be found
/// again with special tools (the warning says so). The pool's key
/// goes with the index right after. The record goes only once every connected disk is erased, so a
/// power cut or a failure part-way leaves it: Start over then runs again,
/// skipping a disk already erased (its partition is gone, so it counts as
/// not connected). Without a pool: nothing to do (`None`).
///
/// `bound`: the [`plan_binding`] the person confirmed (review S4). The plan
/// is looked at again once the pool is closed; anything else (another
/// disk, a member unplugged or plugged in, a pool that appeared) and
/// nothing is erased. An encrypted pool's key slots are destroyed on each
/// disk before its format (review S2, [`crate::format::erase_for_start_over`]).
pub fn start_over(
    bound: Option<&str>,
    mode: Mode,
    say: crate::job::Progress,
) -> Result<Option<String>, String> {
    const CHANGED: &str = "the photo disks connected changed since the last warning, so nothing was erased; open Start over again to see which disks it erases";
    let Some(rec) = record_checked()? else {
        return match bound {
            None => Ok(None),
            Some(_) => Err(CHANGED.into()),
        };
    };
    let Some(bound) = bound else {
        return Err(CHANGED.into());
    };
    say(&crate::job::Update::step(
        "deleting",
        "Closing your photo disks…",
        3,
    ));
    // The device-event daemon probes a pool disk or mapping again after any
    // open or close (and after a header backup); a close that meets that
    // moment fails with "busy" (CI 2026-12-22, T-SCREEN-04 C: the job ended
    // at once, no disk touched). Nothing is erased yet, so try a few times.
    let mut closed = Err(String::new());
    for attempt in 0..CLOSE_TRIES {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
        let _ = run("udevadm", &["settle", "--timeout=30"]);
        closed = close().and_then(|()| {
            if still_open(&rec) {
                Err("the photo disks are still in use".into())
            } else {
                Ok(())
            }
        });
        if closed.is_ok() {
            break;
        }
        eprintln!(
            "{} reset: closing the photo disks failed (try {}): {}",
            crate::job::LOG_PREFIX,
            attempt + 1,
            closed.as_ref().err().map_or("", String::as_str)
        );
    }
    closed.map_err(|e| format!("the photo disks could not be closed ({e}); nothing was erased"))?;
    let _ = run("udevadm", &["settle", "--timeout=30"]);
    let plan = reset_plan(
        &rec,
        &crate::archive::partitions(),
        &crate::archive::disk_key,
        &crate::disks::is_system,
    )
    .map_err(|e| format!("{e}; nothing was erased"))?;
    if plan_binding(&plan) != bound {
        return Err(CHANGED.into());
    }
    let (mut erased, mut missing) = (Vec::new(), Vec::new());
    let disks = plan.len().max(1) as u64;
    // What a safe delete writes over, on all the disks and so far.
    let sizes: Vec<u64> = plan
        .iter()
        .map(|m| match m {
            MemberAt::Erase { disk, .. } => {
                crate::wipe::size_of(&Path::new("/dev").join(disk)).unwrap_or(0)
            }
            MemberAt::Missing { .. } => 0,
        })
        .collect();
    let total: u64 = sizes.iter().sum();
    for (nth, m) in (0u64..).zip(plan) {
        let before: u64 = sizes.iter().take(nth as usize).sum();
        match m {
            MemberAt::Missing { name } => missing.push(name),
            MemberAt::Erase {
                name,
                disk_id,
                shown,
                ..
            } => {
                eprintln!(
                    "{} reset: erasing the photo disk {disk_id} (Start over, password and last warning checked)",
                    crate::job::LOG_PREFIX
                );
                let text = format!("Erasing {name}…");
                crate::format::erase_for_start_over(
                    &disk_id,
                    &shown,
                    rec.encrypted,
                    mode,
                    &mut |u| {
                        // The disk's own steps, as this disk's share.
                        let at = (nth * 90 + u64::from(u.percent.min(100)) * 90 / 100) / disks;
                        let mut mine =
                            crate::job::Update::step("deleting", &text, 5 + at.min(90) as u8);
                        if u.step == "overwriting" {
                            mine.step = "overwriting";
                            mine.bytes_per_second = u.bytes_per_second;
                            mine.done_bytes = u.done_bytes.map(|d| before + d);
                            mine.total_bytes = u.done_bytes.map(|_| total);
                        }
                        say(&mine);
                    },
                )
                .map_err(|e| {
                    format!(
                        "{name} could not be erased ({}); {}Start over can be run again",
                        crate::archive::end_text(&e),
                        if erased.is_empty() {
                            String::new()
                        } else {
                            format!("{} already erased. ", reset_words(&erased, &[], mode))
                        }
                    )
                })?;
                erased.push(name);
            }
        }
    }
    // Contract rule 4 in reverse: the record goes only once its disks are.
    forget_record()?;
    Ok(Some(reset_words(&erased, &missing, mode)))
}

/// Is any part of the pool still open (mounted, or a LUKS mapping)?
fn still_open(rec: &Record) -> bool {
    [TOP_MNT, FILES_MNT, crate::immich::DATA]
        .iter()
        .any(|at| is_mounted(at))
        || (0..rec.members.len().max(pool::MAPPINGS))
            .any(|i| Path::new(&format!("/dev/mapper/alp-pool-{i}")).exists())
}

/// Remove any seed, the pool record and a noted repair, durably; the open
/// error goes too.
///
/// Review S3: the seed goes first and durably, then the record. A power cut
/// between them leaves a record without a seed (the pool opens as before,
/// Start over runs again), never a seed without a record, which the next
/// start would take as disks to make a new pool on.
fn forget_record() -> Result<(), String> {
    for f in [SEED, crate::repair::MARK, RECORD] {
        match fs::remove_file(f) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{f}: {e}")),
        }
        if let Some(dir) = Path::new(f).parent() {
            fs::File::open(dir)
                .and_then(|d| d.sync_all())
                .map_err(|e| e.to_string())?;
        }
    }
    for f in [crate::archive::OPEN_ERROR, BROKEN] {
        let _ = fs::remove_file(f);
    }
    crate::poolcheck::forget_marks();
    Ok(())
}

/// The result of a Start over that keeps the pool, in words (pure).
pub fn keep_words(names: &[String], encrypted: bool) -> String {
    let list = |v: &[String]| match v {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    };
    let what = match names {
        [] => "the photo disks were kept as they are".to_string(),
        [one] => format!("{one} was kept as it is, with every photo on it"),
        _ => format!(
            "{} were kept as they are, with every photo on them",
            list(names)
        ),
    };
    if encrypted {
        format!("{what}; they open again only with the archive's 12 recovery words")
    } else {
        format!("{what}; they are not encrypted")
    }
}

/// Start over that keeps the photos (owner decision 2026-12-21, the
/// default): the pool is closed and forgotten, and its disks are never
/// written. Only the record (and any seed) goes, so setup comes back; the
/// stick's index, and so the pool key, is erased by the caller right after.
/// An encrypted pool then opens only with its recovery words: the caller
/// refuses this path first when the pool has none
/// ([`opens_after_keep`]). Without a pool: nothing to do (`None`).
///
/// A power cut or a failure before the record is removed leaves everything
/// as it was (Start over runs again); after it, the pool is only forgotten.
pub fn forget(say: crate::job::Progress) -> Result<Option<String>, String> {
    let Some(rec) = record_checked()? else {
        return Ok(None);
    };
    say(&crate::job::Update::step(
        "deleting",
        "Closing your photo disks…",
        3,
    ));
    close()
        .map_err(|e| format!("the photo disks could not be closed ({e}); nothing was deleted"))?;
    if still_open(&rec) {
        return Err("the photo disks are still in use; nothing was deleted".into());
    }
    eprintln!(
        "{} reset: the photo disks are kept as they are (Start over without erasing)",
        crate::job::LOG_PREFIX
    );
    // The forgotten pool's words must not prove a password change (ADR
    // 0054); the index is erased right after anyway.
    if let Err(e) = crate::index::words_check_remove() {
        eprintln!("ALP-OS Live: reset: the words' check stays until the erase: {e}");
    }
    forget_record()?;
    let names: Vec<String> = (0..rec.members.len()).map(|i| rec.name(i)).collect();
    Ok(Some(keep_words(&names, rec.encrypted)))
}

#[cfg(test)]
mod tests {
    fn member(disk: &str, partuuid: &str, part_label: &str) -> crate::archive::Part {
        crate::archive::Part {
            name: format!("{disk}1"),
            disk: disk.into(),
            partuuid: partuuid.into(),
            part_label: part_label.into(),
            fs_type: "crypto_LUKS".into(),
            ..Default::default()
        }
    }

    /// G41: nothing is installed beside an archive that is not whole.
    #[test]
    fn only_a_whole_archive_comes_along_to_another_system() {
        let why = |r: &Record, missing, degraded| may_be_kept(r, missing, degraded).is_err();
        let whole = mirror();
        assert_eq!(may_be_kept(&whole, 0, false), Ok(()));
        assert!(why(&whole, 1, false));
        assert!(why(&whole, 0, true));
        let lost = Record {
            lost: 1,
            ..mirror()
        };
        assert!(why(&lost, 0, false));
        // No pool is open on this machine.
        assert_eq!(disks_to_keep(), Err(NotKept::NotOpen));
    }

    fn mirror() -> Record {
        Record {
            fs_uuid: "f".into(),
            members: vec!["aa".into(), "bb".into()],
            data_profile: "raid1".into(),
            names: vec!["WDC (500 GB)".into(), "SanDisk (31 GB)".into()],
            encrypted: true,
            lost: 0,
            adding: None,
        }
    }

    /// A restart in between reads the same; an ALP-OS from before sees a
    /// mirror with a disk missing, whose disk that has everything it opens.
    #[test]
    fn a_replacement_is_in_the_record_and_safe_to_go_back_from() {
        let mut rec = mirror();
        rec.names[1] = "New (2 TB)".into();
        rec.members[1] = "cc".into();
        rec.adding = Some(Adding {
            part: "cc".into(),
            name: "New (2 TB)".into(),
            step: AddStep::Replace,
            missed: false,
            replaces: Some("SanDisk (31 GB)".into()),
            out: false,
        });
        let text = rec.to_toml();
        assert_eq!(Record::from_toml(&text), Some(rec.clone()));
        let old = Record::from_toml(&text.replace("\"replace\"", "\"unheard of\"")).unwrap();
        assert_eq!(old.members, ["aa", "replaced"]);
        assert_eq!(old.names[1], "SanDisk (31 GB)");
        assert_eq!((old.adding.as_ref(), old.can_lose()), (None, 1));
        // One full copy until it is done, and no damage is put right yet.
        assert_eq!(rec.safety(), ("one_disk", false));
        // Nonsense never becomes a member.
        rec.adding = None;
        rec.members.pop();
        rec.names.pop();
        let odd = rec.to_toml() + "\n[adding]\npart = \"cc\"\nstep = \"replace\"\n";
        assert_eq!(Record::from_toml(&odd), Some(rec));
    }

    /// Going on with one disk: after a restart the lost one is no member any
    /// more, and an ALP-OS from before opens the good one only to look.
    #[test]
    fn the_lost_disk_is_out_of_the_record_for_good() {
        let mut rec = mirror();
        rec.members.pop();
        rec.names.pop();
        rec.data_profile = "single".into();
        rec.adding = Some(Adding {
            part: "bb".into(),
            name: "SanDisk (31 GB)".into(),
            step: AddStep::Alone,
            missed: false,
            replaces: None,
            out: false,
        });
        let text = rec.to_toml();
        assert_eq!(Record::from_toml(&text), Some(rec.clone()));
        assert_eq!((rec.can_lose(), rec.safety()), (0, ("one_disk", false)));
        // After a replacement that failed, also what is known of the new one.
        for out in [false, true] {
            let mut new = rec.clone();
            let a = new.adding.as_mut().unwrap();
            (a.replaces, a.out) = (Some(String::new()), out);
            assert_eq!(Record::from_toml(&new.to_toml()), Some(new));
        }
        let old = Record::from_toml(&text.replace("\"alone\"", "\"unheard of\"")).unwrap();
        assert_eq!(old.members, ["aa", "replaced"]);
        assert_eq!(old.names, ["WDC (500 GB)", "SanDisk (31 GB)"]);
        assert_eq!((old.adding.as_ref(), old.can_lose()), (None, 1));
        // Nonsense changes nothing.
        rec.adding = None;
        let odd = rec.to_toml() + "\n[adding]\npart = \"cc\"\nstep = \"alone\"\n";
        assert_eq!(Record::from_toml(&odd), Some(rec));
    }

    #[test]
    fn a_code_on_its_way_out_opens_no_new_disk() {
        assert_eq!(committed_of(&[0, 1, 2, 3], Some(2)), [1]);
        assert_eq!(committed_of(&[0, 2, 3], None), [2]);
        assert!(committed_of(&[0, 1], Some(1)).is_empty());
    }

    /// `df` may name `RAID1` first when only half of the files are on both.
    #[test]
    fn a_copy_that_goes_on_after_a_reopening_is_one_copy() {
        let mut rec = mirror();
        copying_to(&mut rec, 1);
        assert_eq!(rec.members, ["bb", "aa"]);
        assert_eq!(rec.names[0], "SanDisk (31 GB)");
        assert_eq!((rec.data_profile.as_str(), rec.can_lose()), ("single", 0));
        assert_eq!(rec.adding.unwrap().part, "aa");
    }

    #[test]
    fn no_old_database_is_left_to_be_taken_again() {
        let d = std::env::temp_dir().join(format!("alp-aside-{}", std::process::id()));
        for n in ["postgres", "postgres.old", "upload"] {
            fs::create_dir_all(d.join(n)).unwrap();
        }
        set_databases_aside(&d, 7).unwrap();
        set_databases_aside(&d, 8).unwrap();
        let mut left: Vec<_> = fs::read_dir(&d)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        let kept = [
            "postgres.before-reopen-7",
            "postgres.old.before-reopen-7",
            "upload",
        ];
        assert_eq!(left, kept);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn an_archive_without_its_lost_disk_is_never_written_to() {
        let mut rec = mirror();
        rec.lost = 1;
        assert_eq!(Record::from_toml(&rec.to_toml()), Some(rec.clone()));
        assert!(!mirror().to_toml().contains("lost"));
        // Unreadable: no record at all, never a whole archive.
        for bad in ["\"1\"", "-1"] {
            let t = rec.to_toml().replace("lost = 1", &format!("lost = {bad}"));
            assert_eq!(Record::from_toml(&t), None);
        }
        // New words and a new password need every disk; Start over keeps it.
        assert!(all_members(&rec).is_err());
        let plan = reset_plan(&rec, &[], &|d| d.into(), &|_| false);
        assert!(plan.unwrap_err().contains("not erased"));
    }

    /// Owner report 0.2.93: Start over with a two-disk copy erases both
    /// disks, and only disks that are exactly as ALP-OS made them.
    #[test]
    fn start_over_erases_only_the_pools_own_disks() {
        let key = |d: &str| format!("{d}-9");
        let none = |_: &str| false;
        let rec = mirror();
        let windows = crate::archive::Part {
            name: "sda1".into(),
            disk: "sda".into(),
            partuuid: "win".into(),
            fs_type: "ntfs".into(),
            ..Default::default()
        };
        let parts = [
            windows.clone(),
            member("sdb", "AA", "alp-data"),
            member("sdc", "bb", "alp-data"),
        ];
        let plan = reset_plan(&rec, &parts, &key, &none).unwrap();
        assert_eq!(
            plan,
            [
                MemberAt::Erase {
                    name: "WDC (500 GB)".into(),
                    disk: "sdb".into(),
                    disk_id: "sdb-9".into(),
                    shown: vec!["AA".into()],
                },
                MemberAt::Erase {
                    name: "SanDisk (31 GB)".into(),
                    disk: "sdc".into(),
                    disk_id: "sdc-9".into(),
                    shown: vec!["bb".into()],
                },
            ]
        );
        // The Windows disk is never in the plan.
        assert!(
            plan.iter()
                .all(|m| !matches!(m, MemberAt::Erase { disk, .. } if disk == "sda"))
        );
        // One disk unplugged (or already erased by a run cut short): the
        // other is erased, the missing one named.
        let plan = reset_plan(&rec, &parts[..2], &key, &none).unwrap();
        assert!(matches!(&plan[0], MemberAt::Erase { disk, .. } if disk == "sdb"));
        assert_eq!(
            plan[1],
            MemberAt::Missing {
                name: "SanDisk (31 GB)".into()
            }
        );
        // A disk on its way out still holds the photos.
        let going = Record {
            members: vec!["aa".into()],
            names: vec!["WDC (500 GB)".into()],
            adding: Some(Adding {
                part: "bb".into(),
                name: "SanDisk (31 GB)".into(),
                step: AddStep::Leave,
                missed: false,
                replaces: None,
                out: true,
            }),
            ..mirror()
        };
        // So does the one the person went on without.
        let mut without = going.clone();
        without.adding.as_mut().unwrap().step = AddStep::Alone;
        for rec in [going, without] {
            let both = reset_plan(&rec, &parts, &key, &none).unwrap();
            assert!(matches!(&both[1], MemberAt::Erase { disk, .. } if disk == "sdc"));
            let one = reset_plan(&rec, &parts[..2], &key, &none).unwrap();
            assert_eq!(
                one[1],
                MemberAt::Missing {
                    name: "SanDisk (31 GB)".into()
                }
            );
        }
        // Refused before anything is erased: a copied disk, a partition
        // ALP-OS did not make, another partition on the disk, the system's
        // disk.
        let twice = [parts[1].clone(), member("sdd", "aa", "alp-data")];
        assert!(
            reset_plan(&rec, &twice, &key, &none)
                .unwrap_err()
                .contains("twice")
        );
        let mut foreign = parts[1].clone();
        foreign.part_label = "Basic data".into();
        foreign.label = String::new();
        let e = reset_plan(&rec, &[foreign], &key, &none).unwrap_err();
        assert!(e.contains("not as ALP-OS prepared it"), "{e}");
        let mut extra = windows;
        extra.disk = "sdb".into();
        let e = reset_plan(&rec, &[parts[1].clone(), extra], &key, &none).unwrap_err();
        assert!(e.contains("more than"), "{e}");
        let e = reset_plan(&rec, &parts, &key, &|d: &str| d == "sdc").unwrap_err();
        assert!(e.contains("never erased"), "{e}");
        // An unencrypted pool's member (Btrfs labelled alp-pool) counts too.
        let mut plain = member("sdb", "aa", "");
        plain.fs_type = "btrfs".into();
        plain.label = "alp-pool".into();
        assert!(reset_plan(&rec, &[plain], &key, &none).is_ok());
    }

    /// Review S4: the token from the last warning is bound to the plan it
    /// named; the same disks give the same line, any change another.
    #[test]
    fn start_over_erases_only_the_plan_that_was_shown() {
        let key = |d: &str| format!("{d}-9");
        let none = |_: &str| false;
        let rec = mirror();
        let parts = [
            member("sdb", "AA", "alp-data"),
            member("sdc", "bb", "alp-data"),
        ];
        let plan = reset_plan(&rec, &parts, &key, &none).unwrap();
        let line = plan_binding(&plan);
        assert_eq!(line, "erase sdb-9 aa; erase sdc-9 bb");
        assert_eq!(
            plan_names(&plan),
            (
                vec!["WDC (500 GB)".to_string(), "SanDisk (31 GB)".into()],
                vec![]
            )
        );
        // Looked at again: the same.
        assert_eq!(
            plan_binding(&reset_plan(&rec, &parts, &key, &none).unwrap()),
            line
        );
        // A disk unplugged meanwhile, or plugged in again (new diskseq),
        // or the member found on another disk: another plan.
        let one = reset_plan(&rec, &parts[..1], &key, &none).unwrap();
        assert_ne!(plan_binding(&one), line);
        assert_eq!(plan_names(&one).1, vec!["SanDisk (31 GB)".to_string()]);
        let again = |d: &str| format!("{d}-10");
        assert_ne!(
            plan_binding(&reset_plan(&rec, &parts, &again, &none).unwrap()),
            line
        );
        let moved = [parts[0].clone(), member("sdd", "bb", "alp-data")];
        assert_ne!(
            plan_binding(&reset_plan(&rec, &moved, &key, &none).unwrap()),
            line
        );
    }

    #[test]
    fn without_a_connected_disk_there_is_no_time_for_a_safe_delete() {
        let gone = MemberAt::Missing { name: "A".into() };
        assert_eq!(safe_delete_secs(&[gone]), None);
        assert_eq!(safe_delete_secs(&[]), None);
        assert!(!spins("no-such-disk"));
    }

    #[test]
    fn start_over_says_what_happened_to_each_disk() {
        let w = |e: &[&str], m: &[&str]| {
            let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
            reset_words(&v(e), &v(m), Mode::Quick)
        };
        assert_eq!(
            w(&["WDC (500 GB)", "SanDisk (31 GB)"], &[]),
            "WDC (500 GB) and SanDisk (31 GB) were erased and are now empty exFAT disks"
        );
        assert_eq!(
            w(&["WDC (500 GB)"], &["SanDisk (31 GB)"]),
            "WDC (500 GB) was erased and is now an empty exFAT disk; SanDisk (31 GB) was not found (unplugged, or erased already), so nothing was done to it"
        );
        assert_eq!(
            w(&[], &["A", "B"]),
            "no photo disk was connected, so none was erased; A and B were not found (unplugged, or erased already), so nothing was done to them"
        );
        assert_eq!(
            reset_words(&["A".into()], &[], Mode::Secure),
            "A was written over and is now an empty exFAT disk"
        );
    }

    #[test]
    fn start_over_that_keeps_says_the_disks_stay_and_what_opens_them() {
        let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            keep_words(&v(&["WDC (500 GB)", "SanDisk (31 GB)"]), true),
            "WDC (500 GB) and SanDisk (31 GB) were kept as they are, with every photo on them; they open again only with the archive's 12 recovery words"
        );
        assert_eq!(
            keep_words(&v(&["WDC (500 GB)"]), false),
            "WDC (500 GB) was kept as it is, with every photo on it; they are not encrypted"
        );
        assert!(!keep_words(&[], true).contains("erased"));
    }

    #[test]
    fn a_kept_pool_that_cannot_be_looked_at_is_never_a_yes() {
        // Review B1: the only key goes with the index; an encrypted pool
        // whose disks are not connected or not readable cannot be checked.
        assert_eq!(keep_check(true, &[], None), KeepCheck::Unknown);
        assert_eq!(keep_check(true, &[None], None), KeepCheck::Unknown);
        assert_eq!(
            keep_check(true, &[Some(Err(&()))], None),
            KeepCheck::Unknown
        );
        assert_eq!(keep_check(true, &[Some(Ok(&[0]))], None), KeepCheck::Never);
        assert_eq!(
            keep_check(true, &[Some(Ok(&[0, 1]))], Some(1)),
            KeepCheck::Never
        );
        assert_eq!(
            keep_check(true, &[Some(Ok(&[0, 2]))], None),
            KeepCheck::Opens
        );
        // Two disks: one missing is never a yes, even when the other is fine.
        assert_eq!(
            keep_check(true, &[Some(Ok(&[0, 2])), None], None),
            KeepCheck::Unknown
        );
        // Both connected: both need a confirmed recovery slot.
        assert_eq!(
            keep_check(true, &[Some(Ok(&[0, 2])), Some(Ok(&[0]))], None),
            KeepCheck::Never
        );
        assert_eq!(
            keep_check(true, &[Some(Ok(&[0, 2])), Some(Ok(&[0, 1]))], None),
            KeepCheck::Opens
        );
        // Not encrypted: no key to lose, connected or not.
        assert_eq!(keep_check(false, &[None], None), KeepCheck::Opens);
    }

    #[test]
    fn only_a_committed_recovery_slot_reopens_a_kept_pool() {
        // Slot 0 is the pool key (in the index, erased by Start over).
        assert!(!has_committed(&[0], None));
        assert!(has_committed(&[0, 1], None));
        assert!(has_committed(&[0, 2], None));
        // A new code not confirmed yet (pending) does not count.
        assert!(!has_committed(&[0, 1], Some(1)));
        assert!(has_committed(&[0, 1, 2], Some(2)));
        assert!(!has_committed(&[], None));
    }

    #[test]
    fn a_broken_disk_is_noted_by_its_own_partition() {
        let uuids = ["u-a".to_string(), "u-b".to_string()];
        let members = [
            ("/dev/sdb1".to_string(), true),
            ("/dev/sdc1".to_string(), true),
        ];
        assert_eq!(
            super::broken_uuids(&uuids, &members, &["/dev/sdc1".into()]),
            ["u-b"]
        );
        assert!(super::broken_uuids(&uuids, &members, &[]).is_empty());
    }

    #[test]
    fn a_refused_open_is_retried_only_once_its_disks_are_there() {
        let refused = "ALP-STO-005: 1 of 1 disks missing";
        assert!(super::retry_due(refused, &[]));
        assert!(!super::retry_due(refused, &["WDC (2.0 TB)".into()]));
        assert!(!super::retry_due("ALP-STO-005: wrong key", &[]));
        assert!(!super::retry_due("", &[]));
    }

    #[test]
    fn open_waits_for_a_late_disk_within_its_limit() {
        // The disk appears at the third look: two naps, then yes.
        let (mut looks, mut naps) = (0, 0);
        assert!(super::wait_until(
            || {
                looks += 1;
                looks == 3
            },
            60,
            || naps += 1
        ));
        assert_eq!((looks, naps), (3, 2));
        // Never there: gives up after the limit, without waiting more.
        let mut naps = 0;
        assert!(!super::wait_until(|| false, 5, || naps += 1));
        assert_eq!(naps, 5);
        // Already there: no wait at all.
        let mut naps = 0;
        assert!(super::wait_until(|| true, 60, || naps += 1));
        assert_eq!(naps, 0);
    }

    use super::*;

    #[test]
    fn an_encrypted_archive_never_opens_into_a_plain_index() {
        assert!(plain_index_refusal(false).is_some());
        assert_eq!(plain_index_refusal(true), None);
    }

    fn tags(list: &[Option<(&str, &str)>]) -> Vec<Option<(String, String)>> {
        list.iter()
            .map(|t| t.map(|(a, b)| (a.to_string(), b.to_string())))
            .collect()
    }

    #[test]
    fn seed_members_are_plain_encrypted_or_not_all_there_yet() {
        let btrfs = Some(("btrfs", "alp-pool"));
        let luks = Some(("crypto_LUKS", "alp-pool"));
        assert_eq!(classify_members(&tags(&[btrfs])), SeedMembers::Plain);
        assert_eq!(classify_members(&tags(&[btrfs, btrfs])), SeedMembers::Plain);
        assert_eq!(
            classify_members(&tags(&[luks, luks])),
            SeedMembers::Encrypted
        );
        // A member not found yet (or unreadable): never decided, whatever
        // the others hold, so the words are never asked for a plain pool.
        assert_eq!(
            classify_members(&tags(&[btrfs, None])),
            SeedMembers::Waiting
        );
        assert_eq!(classify_members(&tags(&[None, luks])), SeedMembers::Waiting);
        assert_eq!(classify_members(&[]), SeedMembers::Waiting);
        // A Btrfs that is not ours, or a mix: not plain (the words path
        // then refuses it before changing anything).
        assert_eq!(
            classify_members(&tags(&[Some(("btrfs", "other"))])),
            SeedMembers::Encrypted
        );
        assert_eq!(
            classify_members(&tags(&[btrfs, luks])),
            SeedMembers::Encrypted
        );
    }

    #[test]
    fn the_words_never_touch_a_plain_member() {
        let btrfs = Some(("btrfs", "alp-pool"));
        let luks = Some(("crypto_LUKS", "alp-pool"));
        assert_eq!(reopen_refusal(&tags(&[luks, luks])), None);
        assert!(reopen_refusal(&tags(&[btrfs])).is_some());
        assert!(reopen_refusal(&tags(&[luks, btrfs])).is_some());
        assert!(reopen_refusal(&tags(&[luks, None])).is_some());
        assert!(reopen_refusal(&tags(&[Some(("", ""))])).is_some());
    }

    #[test]
    fn blkid_export_tags() {
        let out =
            "DEVNAME=/dev/vdb1\nLABEL=alp-pool\nUUID=f00d\nTYPE=btrfs\nPART_ENTRY_NAME=alp-data\n";
        assert_eq!(export_tags(out), ("btrfs".into(), "alp-pool".into()));
        assert_eq!(
            export_tags("PART_ENTRY_NAME=alp-data\n"),
            (String::new(), String::new())
        );
    }

    #[test]
    fn a_plain_archive_opened_again_is_recorded_unencrypted() {
        let seed = FirstbootSeed {
            format_version: 1,
            installer_version: "0.2.8".into(),
            profile: "generic-x86_64".into(),
            protection_tier: "standard".into(),
            members: vec![alp_hw::firstboot::SeedMember {
                by_id: "ata-Disk_A".into(),
                serial: None,
                size_bytes: 2_000_000_000_000,
                partition_uuid: "ABCD-1".into(),
            }],
            data_profile: alp_hw::RaidProfile::Dup,
            metadata_profile: alp_hw::RaidProfile::Dup,
            usable_bytes: 1,
            protection: alp_hw::Protection::BitRotOnly,
            confirmed_at: "2026-11-29T00:00:00Z".into(),
            plan_digest: [0; 32],
            reopen: true,
            choose_archive: false,
        };
        let rec = adopted_record(&seed, "f00d".into(), "dup".into(), false);
        assert_eq!(rec.members, ["abcd-1"]);
        assert!(!rec.encrypted);
        // Read back at the next start: still unencrypted (opened without a key).
        let back = Record::from_toml(&rec.to_toml()).unwrap();
        assert!(!back.encrypted);
        assert!(adopted_record(&seed, "f00d".into(), "dup".into(), true).encrypted);
    }

    #[test]
    fn record_round_trip_and_tolerance() {
        let r = Record {
            fs_uuid: "f00d".into(),
            members: vec!["u1".into(), "u2".into()],
            data_profile: "raid1".into(),
            names: vec!["Disk A (2.0 TB)".into(), "Disk B (2.0 TB)".into()],
            encrypted: true,
            lost: 0,
            adding: None,
        };
        assert_eq!(Record::from_toml(&r.to_toml()), Some(r.clone()));
        // Without names (or with a list of the wrong length): still read.
        let bare = Record {
            names: vec![],
            ..r.clone()
        };
        assert_eq!(Record::from_toml(&bare.to_toml()), Some(bare.clone()));
        let odd = r.to_toml().replace("\"Disk B (2.0 TB)\"", "");
        assert_eq!(Record::from_toml(&odd).map(|x| x.names), Some(vec![]));
        assert_eq!(r.can_lose(), 1);
        let one = Record {
            data_profile: "dup".into(),
            members: vec!["u1".into()],
            ..r.clone()
        };
        assert_eq!(one.can_lose(), 0);
        assert_eq!(
            Record::from_toml(
                &r.to_toml()
                    .replace("format_version = 1", "format_version = 2")
            ),
            None
        );
        assert_eq!(
            Record::from_toml(
                "format_version = 1\nfs_uuid = \"x\"\ndata_profile = \"dup\"\nmembers = []"
            ),
            None
        );
    }

    #[test]
    fn an_unreadable_record_is_an_error_not_no_pool() {
        use std::io::{Error, ErrorKind};
        let good =
            "format_version = 1\nfs_uuid = \"x\"\ndata_profile = \"single\"\nmembers = [\"u0\"]";
        assert!(record_from(Ok(good.into())).unwrap().is_some());
        // No file: there is no pool.
        assert!(
            record_from(Err(Error::from(ErrorKind::NotFound)))
                .unwrap()
                .is_none()
        );
        // Anything else is a reason to stop, never "nothing to close".
        assert!(record_from(Err(Error::from(ErrorKind::PermissionDenied))).is_err());
        assert!(record_from(Ok("not toml [".into())).is_err());
        assert!(record_from(Ok(good.replace("= 1", "= 2"))).is_err());
        assert!(record_from(Ok(String::new())).is_err());
    }

    #[test]
    fn the_record_says_how_safe_the_archive_is() {
        let rec = |profile: &str, n: usize| {
            let members: Vec<String> = (0..n).map(|i| format!("\"u{i}\"")).collect();
            Record::from_toml(&format!(
                "format_version = 1\nfs_uuid = \"x\"\ndata_profile = \"{profile}\"\nmembers = [{}]",
                members.join(", ")
            ))
            .unwrap()
            .safety()
        };
        assert_eq!(rec("single", 1), ("one_disk", false));
        assert_eq!(rec("dup", 1), ("one_disk", true));
        assert_eq!(rec("raid1", 2), ("mirror", true));
        assert_eq!(rec("single", 2), ("all_space", false));
    }

    #[test]
    fn the_record_says_whether_the_pool_is_encrypted() {
        // An encrypted record's text is exactly what it was before the
        // field existed (owner 2026-11-29: the encrypted path unchanged).
        let enc = Record {
            fs_uuid: "f00d".into(),
            members: vec!["u1".into()],
            data_profile: "dup".into(),
            names: vec![],
            encrypted: true,
            lost: 0,
            adding: None,
        };
        assert_eq!(
            enc.to_toml(),
            "data_profile = \"dup\"\nformat_version = 1\nfs_uuid = \"f00d\"\nmembers = [\"u1\"]\n"
        );
        // Older records have no field: encrypted.
        assert!(Record::from_toml(&enc.to_toml()).unwrap().encrypted);
        let plain = Record {
            encrypted: false,
            lost: 0,
            ..enc.clone()
        };
        assert!(plain.to_toml().contains("encrypted = false"));
        assert_eq!(Record::from_toml(&plain.to_toml()), Some(plain.clone()));
        let said_true = format!("{}encrypted = true\n", enc.to_toml());
        assert_eq!(Record::from_toml(&said_true), Some(enc.clone()));
        // Anything but a boolean: not a record we understand.
        let odd = format!("{}encrypted = \"no\"\n", enc.to_toml());
        assert_eq!(Record::from_toml(&odd), None);
    }

    #[test]
    fn missing_disks_by_name() {
        let r = Record {
            fs_uuid: "f00d".into(),
            members: vec!["u1".into(), "u2".into()],
            data_profile: "raid1".into(),
            names: vec!["Disk A (2.0 TB)".into(), "Disk B (2.0 TB)".into()],
            encrypted: true,
            lost: 0,
            adding: None,
        };
        assert!(r.missing(&|_| true).is_empty());
        assert_eq!(r.missing(&|u| u == "u1"), ["Disk B (2.0 TB)"]);
        let bare = Record { names: vec![], ..r };
        assert_eq!(bare.missing(&|u| u == "u2"), ["disk 1 of 2"]);
    }

    #[test]
    fn disk_names_for_the_screen() {
        assert_eq!(
            disk_name(
                "ata-WDC_WD20EZRZ-00Z5HB0_WD-WCC4M1234567",
                2_000_398_934_016
            ),
            "WDC WD20EZRZ-00Z5HB0 WD-WCC4M1234567 (2.0 TB)"
        );
        assert_eq!(
            disk_name("nvme-Samsung_SSD_980_500GB_S64DNX0R123456", 500_107_862_016),
            "Samsung SSD 980 500GB S64DNX0R123456 (500 GB)"
        );
        assert_eq!(disk_name("", 64_000_000_000), "a 64 GB disk");
        // Device text is made safe for the screen.
        assert_eq!(
            disk_name("usb-Evil\u{202E}_x", 1_000_000_000),
            "Evil? x (1 GB)"
        );
    }
    #[test]
    fn the_password_slot_plan_never_leaves_a_member_without_it() {
        // Already there: only an older password's slot goes.
        assert_eq!(password_plan(&[0, 1, 3], Some(3)), PasswordPlan::default());
        assert_eq!(
            password_plan(&[0, 1, 3, 4], Some(4)),
            PasswordPlan {
                kill_after: Some(3),
                ..Default::default()
            }
        );
        // Not there: the free slot first, then the old one.
        assert_eq!(
            password_plan(&[0, 1], None),
            PasswordPlan {
                add: Some(3),
                ..Default::default()
            }
        );
        assert_eq!(
            password_plan(&[0, 1, 3], None),
            PasswordPlan {
                kill_before: None,
                add: Some(4),
                kill_after: Some(3)
            }
        );
        // Both taken by other passwords (a cut during an earlier change).
        assert_eq!(
            password_plan(&[0, 1, 3, 4], None),
            PasswordPlan {
                kill_before: Some(4),
                add: Some(4),
                kill_after: Some(3)
            }
        );
        // Slot 0 and the recovery slots are never named.
        for used in [&[0u8, 1, 2][..], &[0, 2, 3], &[0, 1, 2, 3, 4]] {
            for opens in [None, Some(3), Some(4)] {
                let p = password_plan(used, opens);
                for s in [p.kill_before, p.add, p.kill_after].into_iter().flatten() {
                    assert!(
                        pool::PASSWORD_SLOTS.contains(&s),
                        "{used:?} {opens:?} {p:?}"
                    );
                }
                assert!(p.add.is_none() || p.add != p.kill_after);
            }
        }
    }

    #[test]
    fn a_confirmed_code_is_never_called_the_old_one() {
        use crate::recovery::{NO_PENDING, OLD_LEFT};
        let run_all = |step, ready: Result<(), String>, set_fails: usize, now, settle| {
            let mut sets = Vec::new();
            let r = commit_steps(
                step,
                || ready,
                |s| {
                    sets.push(s);
                    if sets.len() <= set_fails {
                        Err("disk full".into())
                    } else {
                        Ok(())
                    }
                },
                || now,
                || settle,
            );
            (r, sets)
        };
        let run = |step, ready, set_fails: bool, settle| {
            run_all(step, ready, usize::from(set_fails), None, settle)
        };
        let gone = || Err("a disk is missing".to_string());
        let (p, c) = (RecoveryStep::Pending(2), RecoveryStep::Commit(2));
        assert_eq!(run(Some(p), Ok(()), false, Ok(())), (Ok(()), vec![c]));
        // A member is gone: nothing is written, the old code stays.
        assert_eq!(run(Some(p), gone(), false, Ok(())), (gone(), vec![]));
        // The state file could not be written: put back.
        assert_eq!(
            run(Some(p), Ok(()), true, Ok(())),
            (Err("disk full".into()), vec![c, p])
        );
        // Committed, the old slot still there: the new words are the ones.
        assert_eq!(
            run(Some(p), Ok(()), false, gone()),
            (Err(OLD_LEFT.into()), vec![c])
        );
        // Not put back either: what the file says now is what counts.
        assert_eq!(
            run_all(Some(p), Ok(()), 2, Some(c), Ok(())),
            (Err(OLD_LEFT.into()), vec![c, p])
        );
        assert_eq!(
            run_all(Some(p), Ok(()), 2, Some(p), Ok(())),
            (Err("disk full".into()), vec![c, p])
        );
        // Asked again: finished, and never "nothing is waiting"; the old
        // code is not touched before "commit" is durable.
        assert_eq!(run(Some(c), gone(), false, Ok(())), (Ok(()), vec![c]));
        assert_eq!(
            run(Some(c), gone(), true, Ok(())),
            (Err(OLD_LEFT.into()), vec![c])
        );
        assert_eq!(
            run(Some(c), gone(), false, gone()),
            (Err(OLD_LEFT.into()), vec![c])
        );
        assert_eq!(
            run(None, Ok(()), false, Ok(())),
            (Err(NO_PENDING.into()), vec![])
        );
        // The slot that goes next never counts as a code that works.
        assert_eq!((going_slot(p), going_slot(c)), (2, 1));
        assert!(!has_committed(&[0, 1], Some(going_slot(c))));
        assert!(has_committed(&[0, 1, 2], Some(going_slot(c))));
    }

    #[test]
    fn recovery_state_file() {
        assert_eq!(
            parse_recovery_state("pending 2\n"),
            Some(RecoveryStep::Pending(2))
        );
        assert_eq!(
            parse_recovery_state("commit 1"),
            Some(RecoveryStep::Commit(1))
        );
        // Slot 0 (the pool key) or unknown words are never a step.
        assert_eq!(parse_recovery_state("pending 0"), None);
        assert_eq!(parse_recovery_state("commit 3"), None);
        assert_eq!(parse_recovery_state("drop 1"), None);
        assert_eq!(parse_recovery_state(""), None);
        // Not there: nothing is under way. Damaged: said, never "nothing".
        let gone = || Err(std::io::Error::from(std::io::ErrorKind::NotFound));
        assert_eq!(recovery_state_of(gone()), Ok(None));
        assert!(recovery_state_of(Ok("pend".into())).is_err());
        let denied = || Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
        assert!(recovery_state_of(denied()).is_err());
        assert_eq!(other_slot(1), 2);
        assert_eq!(other_slot(2), 1);
    }
    #[test]
    fn reads_what_btrfs_says_about_a_reopened_archive() {
        let df = "Data, RAID1: total=1.00GiB, used=200.00MiB\nSystem, RAID1: total=8.00MiB, used=16.00KiB\nMetadata, RAID1: total=256.00MiB, used=1.00MiB\n";
        assert_eq!(data_profile_of(df).as_deref(), Some("raid1"));
        assert_eq!(
            data_profile_of("Data, DUP: total=1GiB\n").as_deref(),
            Some("dup")
        );
        assert_eq!(data_profile_of("Data, RAID5: total=1GiB\n"), None);
        let two = |single: &str| {
            let df = format!(
                "Data, RAID1: total=2.00GiB, used=1.50GiB\nData, single: total=1.00GiB, used={single}\n"
            );
            data_profile_of(&df)
        };
        assert_eq!(
            two("512.00MiB").as_deref(),
            Some("single"),
            "not all copied"
        );
        assert_eq!(two("0.00B").as_deref(), Some("raid1"), "nothing in it");
        let show = "Label: 'alp-pool'  uuid: 1234\n\tTotal devices 2 FS bytes used 200MiB\n\tdevid 1 size 40GiB used 2GiB path /dev/mapper/alp-pool-0\n";
        assert_eq!(total_devices(show), Some(2));
        assert_eq!(total_devices("nothing"), None);
    }

    #[test]
    fn degraded_from_the_mount() {
        let ro = "40 30 0:52 / /run/alp/pool ro,relatime shared:1 - btrfs /dev/mapper/alp-pool-0 ro,degraded,rescue=nologreplay,space_cache=v2\n";
        let rw = "40 30 0:52 / /run/alp/pool rw,relatime shared:1 - btrfs /dev/mapper/alp-pool-0 rw,space_cache=v2\n";
        assert!(mountinfo_degraded(ro, "/run/alp/pool"));
        assert!(!mountinfo_degraded(rw, "/run/alp/pool"));
        assert!(!mountinfo_degraded(ro, "/elsewhere"));
        // Btrfs that went read-only by itself was still opened in full.
        let forced = "40 30 0:52 / /run/alp/pool rw,relatime - btrfs /dev/mapper/alp-pool-0 ro\n";
        let full = |m| mount_words(m, "/run/alp/pool").is_some_and(|w| !w.contains(&"degraded"));
        assert_eq!((full(ro), full(rw), full(forced)), (false, true, true));
    }

    #[test]
    fn pool_pure_helpers_edges() {
        // Helper closures for concise assertions
        let assert_eq_opt = |got: Option<String>, want: &str| {
            assert!(got.is_some(), "expected Some, got None");
            assert_eq!(got.unwrap(), want, "unexpected string");
        };
        let assert_none = |got: Option<String>| {
            assert!(got.is_none(), "expected None, got Some");
        };

        // ---- classify_members --------------------------------------------------
        use super::SeedMembers;
        let tags: Vec<Option<(String, String)>> = vec![];
        assert_eq!(classify_members(&tags), SeedMembers::Waiting);
        let tags = vec![None, None];
        assert_eq!(classify_members(&tags), SeedMembers::Waiting);

        let all_btrfs = vec![
            Some(("btrfs".into(), super::pool::LABEL.into())),
            Some(("btrfs".into(), super::pool::LABEL.into())),
        ];
        assert_eq!(classify_members(&all_btrfs), SeedMembers::Plain);

        let wrong_label = vec![
            Some(("btrfs".into(), "wrong".into())),
            Some(("btrfs".into(), "wrong".into())),
        ];
        assert_eq!(classify_members(&wrong_label), SeedMembers::Encrypted);

        let crypto_luks = vec![
            Some(("crypto_LUKS".into(), "".into())),
            Some(("crypto_LUKS".into(), "".into())),
        ];
        assert_eq!(classify_members(&crypto_luks), SeedMembers::Encrypted);

        // ---- reopen_refusal ----------------------------------------------------
        // Waiting
        let waiting_tags: Vec<Option<(String, String)>> = vec![None];
        assert_eq_opt(
            reopen_refusal(&waiting_tags),
            "not every archive disk could be read; try again",
        );

        // Plain
        assert_eq_opt(
            reopen_refusal(&all_btrfs),
            "this archive is not encrypted; it opens without words",
        );

        // Encrypted but not all crypto_LUKS
        assert_eq_opt(
            reopen_refusal(&wrong_label),
            "these disks are not one encrypted archive; nothing was changed",
        );
        // Encrypted and all crypto_LUKS -> None
        assert_none(reopen_refusal(&crypto_luks));

        // ---- export_tags -------------------------------------------------------
        let txt = "TYPE=crypto_LUKS\nLABEL=alp\n";
        assert_eq!(export_tags(txt), ("crypto_LUKS".into(), "alp".into()));

        let txt = "TYPE=btrfs\nLABEL=some\n";
        assert_eq!(export_tags(txt), ("btrfs".into(), "some".into()));

        let txt = "TYPE=\n";
        assert_eq!(export_tags(txt), ("".into(), "".into()));

        let txt = "FOO=bar\n";
        assert_eq!(export_tags(txt), ("".into(), "".into()));

        // ---- data_profile_of ---------------------------------------------------
        let df = "Data, raid1, 100% (100 GiB of 100 GiB)\n";
        assert_eq!(data_profile_of(df), Some("raid1".into()));

        let df = "Data, RAID10, 100% (100 GiB of 100 GiB)\n";
        assert_eq!(data_profile_of(df), Some("raid10".into()));

        let df = "Data, dup, 100% (100 GiB of 100 GiB)\n";
        assert_eq!(data_profile_of(df), Some("dup".into()));

        let df = "Data, single, 100% (100 GiB of 100 GiB)\n";
        assert_eq!(data_profile_of(df), Some("single".into()));

        let df = "Data, unknown, 100% (100 GiB of 100 GiB)\n";
        assert_eq!(data_profile_of(df), None);

        // ---- total_devices -----------------------------------------------------
        let show = "Btrfs filesystem show\n\
                Total devices 3\n\
                ...";
        assert_eq!(total_devices(show), Some(3));

        let show = "Btrfs filesystem show\n\
                Total devices 0\n\
                ...";
        assert_eq!(total_devices(show), Some(0));

        let show = "Btrfs filesystem show\n\
                Some other line\n";
        assert_eq!(total_devices(show), None);
    }
}
