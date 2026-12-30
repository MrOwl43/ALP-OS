// SPDX-License-Identifier: AGPL-3.0-or-later
//! The disk manager's rules (T58, ADR 0022): how ALP-OS Live classes each
//! disk, and the one place that says which disks Live may ever change.
//!
//! - **Stick:** the disk the running system booted from.
//! - **External:** a whole physical disk on the USB bus that is not the
//!   stick. Ejected and checked here. Since ADR 0046 the
//!   archive may also be on an Internal disk (`archive::place_allowed`).
//! - **Internal:** everything else: NVMe, SATA, MMC/eMMC and SD readers on
//!   the board, virtio, Thunderbolt, eSATA, any unknown transport, and any
//!   disk whose facts could not be read. When unsure, a disk is Internal.
//!
//! Virtual block devices (loop, dm, md, zram, nbd, ram) are never disks
//! here at all (review R1: Live itself runs on loop and dm devices).
//! Partitions take the class of their disk. If the stick is not found,
//! every disk is Internal ([`classes`]): nothing is offered for writing.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use alp_hw::inspect::blockdev::UsbDrive;
use alp_hw::{DiskInfo, DiskTransport};
use serde_json::{Value, json};

use crate::archive::{self, Part};
use crate::job::{End, Progress, RunError, Update};

/// The stick or an internal disk was asked to change (`403 disk.locked`).
pub const CODE_LOCKED: &str = "ALP-STO-124";
/// The read-only disk check could not run to the end.
pub const CODE_CHECK: &str = "ALP-STO-125";

/// What Live may do with a disk (ADR 0022).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    Stick,
    External,
    Internal,
}

impl Class {
    /// The `kind` the API shows (`GET live/disks`).
    pub fn kind(self) -> &'static str {
        match self {
            Class::Stick => "stick",
            Class::External => "external",
            Class::Internal => "internal",
        }
    }
}

/// Kernel names of virtual block devices: never a disk Live may use, even
/// if a future kernel gives one a `device` link (review R1).
pub fn is_virtual(name: &str) -> bool {
    ["loop", "dm-", "md", "zram", "nbd", "ram"]
        .iter()
        .any(|p| name.starts_with(p))
}

/// The class of one disk, given whether the stick was found at all.
pub fn class_of(d: &DiskInfo, stick_found: bool) -> Class {
    if d.is_system_disk {
        return Class::Stick;
    }
    if stick_found && !is_virtual(&d.id.0) && d.transport == DiskTransport::Usb {
        Class::External
    } else {
        Class::Internal
    }
}

/// Every disk of the report with its class. Without the stick found, no
/// disk is External (fail closed: the stick itself would look like an
/// external USB disk; QA review 0.2.5).
pub fn classes(disks: &[DiskInfo]) -> Vec<(&DiskInfo, Class)> {
    let stick_found = disks.iter().any(|d| d.is_system_disk);
    if !stick_found {
        eprintln!("alpd: the system stick was not found; every disk is treated as internal");
    }
    disks
        .iter()
        .filter(|d| !is_virtual(&d.id.0))
        .map(|d| (d, class_of(d, stick_found)))
        .collect()
}

/// [`classes`] for a whole report: the disk behind the root filesystem is
/// the stick too, even when the computer started from another disk (the
/// start stick still in after an install: both carry the same root
/// partitions and root may come from the stick). It is in use, so it must
/// never be ejected or formatted (0.2.87 field report: the screen offered
/// both for the system's own stick).
pub fn classes_in(r: &alp_hw::inspect::HwReport) -> Vec<(&DiskInfo, Class)> {
    let mut v = classes(&r.disks);
    for (d, c) in &mut v {
        if r.root_disk.as_deref() == Some(d.id.0.as_str()) {
            *c = Class::Stick;
        }
    }
    v
}

/// Is the disk with kernel name `disk` the one ALP-OS runs from (the
/// stick, or the installed system's disk)? Looked up again each time.
pub fn is_system(disk: &str) -> bool {
    let r = alp_hw::inspect::inspect(&alp_hw::inspect::Roots::system());
    classes_in(&r)
        .iter()
        .any(|(d, c)| d.id.0 == disk && *c == Class::Stick)
}

/// May ALP-OS write to the disk with kernel name `disk` (archive, prepare)?
/// Never the disk ALP-OS runs from, and nothing at all when the stick is
/// not found (fail closed, as `classes` does). Looked up again each time.
pub fn may_write(disk: &str) -> bool {
    may_write_in(
        &alp_hw::inspect::inspect(&alp_hw::inspect::Roots::system()),
        disk,
    )
}

/// A disk that is not there (any more) is never one to write to.
fn may_write_in(r: &alp_hw::inspect::HwReport, disk: &str) -> bool {
    r.disks.iter().any(|d| d.is_system_disk)
        && classes_in(r)
            .iter()
            .any(|(d, c)| d.id.0 == disk && *c != Class::Stick)
}

/// Is the disk with kernel name `disk` External right now? Looked up again
/// from the system each time (the screen's word is never trusted).
pub fn is_external(disk: &str) -> bool {
    let r = alp_hw::inspect::inspect(&alp_hw::inspect::Roots::system());
    classes_in(&r)
        .iter()
        .any(|(d, c)| d.id.0 == disk && *c == Class::External)
}

/// What a disk's own health check (SMART) says, for the list (T58).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Smart {
    /// `healthy`, `wear` or `failing`; None when the disk does not answer
    /// (a stick, a USB bridge without SMART, a disk asleep).
    pub health: Option<&'static str>,
    pub temperature_c: Option<i64>,
    /// How long it has been switched on in its life.
    pub hours: Option<u64>,
    /// Areas it could not read or replaced (demo 0.28 "Damaged areas"):
    /// replaced and waiting sectors, or an NVMe disk's media errors.
    pub damaged: Option<u64>,
    /// It sleeps now; the rest is from when it was last awake.
    pub asleep: bool,
}

/// `smartctl -j -H -A -n standby` output and exit code, read (pure).
/// Failing: the disk says so (exit bits 3-4, or `passed: false`). Wear:
/// an NVMe disk 80 % used or with a critical warning, or an ATA disk with
/// reallocated, pending or uncorrectable sectors.
pub fn parse_smart(out: &str, code: Option<i32>) -> Smart {
    let Some(code) = code else {
        return Smart::default();
    };
    // Bits 0-1: bad command line, or the device could not be opened (also
    // "in standby" with -n standby): no answer.
    if code & 0b11 != 0 {
        return Smart {
            asleep: ["STANDBY", "SLEEP"].iter().any(|w| out.contains(w)),
            ..Smart::default()
        };
    }
    let v: Value = serde_json::from_str(out).unwrap_or(Value::Null);
    let temperature_c = v["temperature"]["current"]
        .as_i64()
        .filter(|t| (-40..=150).contains(t));
    let hours = v["power_on_time"]["hours"]
        .as_u64()
        .filter(|h| *h < 1_000_000);
    let table = v["ata_smart_attributes"]["table"].as_array();
    let raw = |id: u64| {
        table?
            .iter()
            .find(|a| a["id"].as_u64() == Some(id))
            .and_then(|a| a["raw"]["value"].as_u64())
    };
    // 197 (waiting) and 198 (not readable) count the same areas twice.
    let damaged = match (raw(5), raw(197).max(raw(198))) {
        (None, None) => v["nvme_smart_health_information_log"]["media_errors"].as_u64(),
        (a, b) => Some(a.unwrap_or(0).saturating_add(b.unwrap_or(0))),
    };
    let passed = v["smart_status"]["passed"].as_bool();
    let health = if code & 0b1_1000 != 0 || passed == Some(false) {
        Some("failing")
    } else if passed.is_none() {
        None
    } else {
        let nvme = &v["nvme_smart_health_information_log"];
        let nvme_wear = nvme["percentage_used"].as_u64().is_some_and(|p| p >= 80)
            || nvme["critical_warning"].as_u64().is_some_and(|w| w != 0);
        let ata_wear = [5, 197, 198]
            .into_iter()
            .any(|id| raw(id).is_some_and(|r| r > 0));
        Some(if nvme_wear || ata_wear {
            "wear"
        } else {
            "healthy"
        })
    };
    Smart {
        health,
        temperature_c,
        hours,
        damaged,
        asleep: false,
    }
}

/// How a disk is connected: `usb`, `sata`, `nvme` or `other`, and the speed
/// agreed on in megabits a second (the kernel's own words in sysfs).
pub fn link_in(sys: &Path, name: &str, transport: DiskTransport) -> (&'static str, Option<u64>) {
    let kind = match transport {
        DiskTransport::Usb => "usb",
        DiskTransport::Sata => "sata",
        DiskTransport::Nvme => "nvme",
        _ => return ("other", None),
    };
    let read = |p: PathBuf| fs::read_to_string(p).ok();
    let path = fs::canonicalize(sys.join("block").join(name)).unwrap_or_default();
    let mbps = match transport {
        // The nearest USB device above the disk: "480", "5000", "10000".
        DiskTransport::Usb => path
            .ancestors()
            .find(|d| d.join("busnum").exists())
            .and_then(|d| read(d.join("speed")))
            .and_then(|s| s.trim().parse::<f64>().ok())
            .map(|v| v as u64),
        // ".../ata3/host2/...": link3 says "6.0 Gbps".
        DiskTransport::Sata => path
            .ancestors()
            .filter_map(|d| d.file_name()?.to_str()?.strip_prefix("ata"))
            .find(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|n| read(sys.join(format!("class/ata_link/link{n}/sata_spd"))))
            .and_then(|s| s.strip_suffix(" Gbps\n")?.parse::<f64>().ok())
            .map(|v| (v * 1000.0) as u64),
        _ => None,
    };
    (kind, mbps.filter(|m| *m > 0))
}

/// Can the USB disk itself only do USB 2? From the same USB device as its
/// speed: `version` is what the disk says of itself. One that can do more
/// says 2.10 where it runs at USB 2 speed. None: not known.
fn usb2_only(sys: &Path, name: &str) -> Option<bool> {
    let path = fs::canonicalize(sys.join("block").join(name)).ok()?;
    let port = path.ancestors().find(|d| d.join("busnum").exists())?;
    let v = fs::read_to_string(port.join("version")).ok()?;
    let v: f64 = v.trim().parse().ok()?;
    (v > 0.0).then_some(v < 2.1)
}

/// Where the partition `p` is mounted.
fn mounted_at(p: &Part, mounts: &str) -> Option<String> {
    let dev = format!("/dev/{}", p.name);
    // "36 35 98:0 / /mnt rw,noatime - ext4 /dev/sda1 rw"
    mounts.lines().find_map(|l| {
        let (left, right) = l.split_once(" - ")?;
        (right.split(' ').nth(1)? == dev).then(|| left.split(' ').nth(4).map(unescape))?
    })
}

/// Nothing of the person's is on the disk: `Some` only when every partition
/// of it is open, and `true` only when each holds nothing but what a file
/// system or Windows puts there itself.
fn empty_of(mine: &[&Part], mounts: &str) -> Option<bool> {
    let mut empty = true;
    // A folder of it that is mounted elsewhere says nothing about the rest.
    let whole: Vec<&str> = mounts
        .lines()
        .filter(|l| l.split(' ').nth(3) == Some("/"))
        .collect();
    let mounts = whole.join("\n");
    for p in mine {
        let top = PathBuf::from(mounted_at(p, &mounts)?);
        empty &= within(&top.clone(), EMPTY_WITHIN, move || nothing_in(&top))??;
    }
    (!mine.is_empty()).then_some(empty)
}

/// How long the look at the first folders of a partition may take.
const EMPTY_WITHIN: Duration = Duration::from_secs(2);

/// What `look` says about `at`, or `None` when it takes longer than `limit`:
/// a stuck disk must not hold up the list. Its thread ends when the disk
/// lets it; until then no other look starts there.
fn within<T: Send + 'static>(
    at: &Path,
    limit: Duration,
    look: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    static STARTED: Mutex<BTreeMap<PathBuf, Instant>> = Mutex::new(BTreeMap::new());
    let started = || STARTED.lock().unwrap_or_else(|e| e.into_inner());
    {
        let mut s = started();
        if s.get(at).is_some_and(|t| t.elapsed() >= limit) {
            return None;
        }
        s.insert(at.to_path_buf(), Instant::now());
    }
    let (tell, told) = std::sync::mpsc::channel();
    let key = at.to_path_buf();
    std::thread::spawn(move || {
        let said = look();
        started().remove(&key);
        let _ = tell.send(said);
    });
    told.recv_timeout(limit).ok()
}

/// Nothing but what a file system or Windows puts there itself, or `None`
/// when it cannot be read. Files in a trash folder are still files.
fn nothing_in(top: &Path) -> Option<bool> {
    let mut names = fs::read_dir(top).ok()?;
    Some(names.all(|e| {
        e.is_ok_and(|e| {
            let n = e.file_name();
            let n = n.to_string_lossy();
            n != archive::DIR
                && archive::only_leftovers(&[&n])
                && (n == "System Volume Information" || only_folders(&e.path(), 3))
        })
    }))
}

/// Only folders (at most `depth` deep) and `desktop.ini`, as in an emptied
/// trash.
fn only_folders(dir: &Path, depth: u32) -> bool {
    fs::read_dir(dir).is_ok_and(|mut l| {
        l.all(|e| {
            e.is_ok_and(|e| {
                e.file_type().is_ok_and(|t| {
                    if t.is_dir() {
                        depth > 0 && only_folders(&e.path(), depth - 1)
                    } else {
                        t.is_file() && e.file_name().eq_ignore_ascii_case("desktop.ini")
                    }
                })
            })
        })
    })
}

/// Partitions smaller than this (boot, reserved) do not count.
const SMALL: u64 = 1 << 30;

/// The free room on a disk that is open: every real partition of it is
/// mounted. None: not known, because ALP-OS does not open a disk to look.
fn free_of(
    mine: &[&Part],
    mounts: &str,
    usage: impl Fn(&str) -> Option<(u64, u64)>,
) -> Option<u64> {
    let mut sum = None;
    for p in mine.iter().filter(|p| p.size_bytes >= SMALL) {
        sum = Some(sum.unwrap_or(0) + usage(&mounted_at(p, mounts)?)?.1);
    }
    sum
}

/// mountinfo writes a space as `\040`.
fn unescape(s: &str) -> String {
    s.replace("\\040", " ")
        .replace("\\011", "\t")
        .replace("\\012", "\n")
        .replace("\\134", "\\")
}

/// SMART answers, kept about a minute per disk id (review: not on every
/// list call).
static SMART_CACHE: Mutex<Option<HashMap<String, (Instant, Smart)>>> = Mutex::new(None);
const SMART_TTL: Duration = Duration::from_secs(60);

/// Ask the disk (never waking one that sleeps; 5 s at most; a USB disk is
/// asked again through SAT).
fn smart(name: &str, key: &str, usb: bool) -> Smart {
    if let Some((at, s)) = SMART_CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get_or_insert_with(HashMap::new)
        .get(key)
        && at.elapsed() < SMART_TTL
    {
        return *s;
    }
    let before = SMART_CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .and_then(|c| c.get(key).map(|(_, s)| *s));
    let dev = format!("/dev/{name}");
    let no = AtomicBool::new(false);
    let ask = |sat: bool| {
        let mut a = vec!["-j", "-H", "-A", "-n", "standby"];
        if sat {
            a.extend(["-d", "sat"]);
        }
        a.push(&dev);
        match crate::job::run_code("smartctl", &a, &no, Some(Duration::from_secs(5))) {
            Ok((code, out)) => parse_smart(&out, code),
            Err(_) => Smart::default(),
        }
    };
    let mut s = ask(false);
    // One that sleeps has answered.
    if s.health.is_none() && !s.asleep && usb {
        let again = ask(true);
        if again != Smart::default() {
            s = again;
        }
    }
    if s.asleep
        && let Some(b) = before
    {
        s = Smart { asleep: true, ..b };
    }
    SMART_CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get_or_insert_with(HashMap::new)
        .insert(key.to_string(), (Instant::now(), s));
    s
}

/// What the archive's disks last said about their health, by archive
/// partition: the disk that answered (model, serial number, size; never
/// shown) and its word. A disk that is asleep or slow says nothing, which
/// must not end an alarm (audit 2026-12-23). One that is not connected
/// raises none: the photos go to the other disk of a mirror, and the missing
/// disk has its own alert. Its word waits for its return.
// shortcut: in memory, so a restart of alpd forgets it until the disk
// answers again; keep it in a file when a disk is seen that rarely answers.
#[derive(Debug, Default)]
pub struct ArchiveHealth(HashMap<String, (String, &'static str)>);

/// One archive partition now: the disk it is on and that disk's answer.
/// `None`: not connected.
type HealthNow = Option<(String, Option<&'static str>)>;

impl ArchiveHealth {
    /// The worst word of every disk the archive is on (each member of a
    /// pool, owner report 0.2.93), or None when there is no archive or none
    /// ever answered. `ask`: a closed archive's disks are not asked.
    pub fn look(&mut self, ask: bool) -> Option<&'static str> {
        let parts = archive::partitions();
        let r = alp_hw::inspect::inspect(&alp_hw::inspect::Roots::system());
        let now = archive::archive_partuuids()
            .into_iter()
            .map(|uuid| {
                let disk = archive::disks_holding(&parts, std::slice::from_ref(&uuid))
                    .first()
                    .and_then(|name| r.disks.iter().find(|d| d.id.0 == *name));
                let now = disk.map(|d| {
                    let name = &d.id.0;
                    let usb = d.transport == DiskTransport::Usb;
                    (
                        format!("{} {:?} {}", d.model, d.serial, d.size_bytes),
                        ask.then(|| smart(name, &archive::disk_key(name), usb).health)
                            .flatten(),
                    )
                });
                (uuid, now)
            })
            .collect();
        self.note(now)
    }

    /// [`Self::look`]'s rule (pure). A word goes when its partition is no
    /// longer the archive's, or is on another disk now (a copy).
    fn note(&mut self, now: Vec<(String, HealthNow)>) -> Option<&'static str> {
        self.0.retain(|uuid, _| now.iter().any(|(u, _)| u == uuid));
        let here: Vec<String> = now
            .iter()
            .filter(|(_, disk)| disk.is_some())
            .map(|(uuid, _)| uuid.clone())
            .collect();
        for (uuid, disk) in now {
            match disk {
                Some((disk, Some(word))) => {
                    self.0.insert(uuid, (disk, word));
                }
                Some((disk, None)) if self.0.get(&uuid).is_some_and(|(d, _)| *d != disk) => {
                    self.0.remove(&uuid);
                }
                _ => {}
            }
        }
        worst_health(here.iter().filter_map(|u| Some(self.0.get(u)?.1)))
    }
}

/// The worst of several disks' health words (pure): failing, then wear,
/// then healthy; None when no disk answered.
pub fn worst_health(all: impl Iterator<Item = &'static str>) -> Option<&'static str> {
    let rank = |h: &str| match h {
        "failing" => 2,
        "wear" => 1,
        _ => 0,
    };
    all.max_by_key(|h| rank(h))
}

/// Whether a disk holds this stick's archive, and how that archive is now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveOn {
    /// Not the archive's disk.
    No,
    /// The archive's disk, and the archive is open (in use).
    Open,
    /// The archive's disk; the archive waits for the ALP-OS Password (the
    /// index on the stick is locked, ADR 0038).
    Locked,
    /// The archive's disk; the archive is not open for another reason
    /// (the disk came late, a repair failed, ...).
    Closed,
}

impl ArchiveOn {
    /// From the facts `list_json` reads: the disk holds the archive's
    /// partition, the archive is open, the index is open, the index is
    /// encrypted (only then does a password open it; an unprotected index
    /// opens by itself at start).
    pub fn of(holds_archive: bool, archive_open: bool, index_open: bool, encrypted: bool) -> Self {
        match (holds_archive, archive_open, index_open) {
            (false, _, _) => ArchiveOn::No,
            (true, true, _) => ArchiveOn::Open,
            (true, false, false) if encrypted => ArchiveOn::Locked,
            (true, false, _) => ArchiveOn::Closed,
        }
    }
}

/// Why a disk must stay plugged in now, if so (pure): `backup` (the open
/// archive's: a mirror without encryption shows a mount on its first disk
/// only) or `open`. `held`: an open LUKS mapping is on it, which shows no
/// mount of the disk itself.
pub fn in_use(mounted: bool, held: bool, archive: ArchiveOn) -> Option<&'static str> {
    match archive {
        ArchiveOn::Open => Some("backup"),
        ArchiveOn::No => (mounted || held).then_some("open"),
        ArchiveOn::Locked | ArchiveOn::Closed => (mounted || held).then_some("backup"),
    }
}

/// [`in_use`] of the disk `name`, looked up now.
fn in_use_now(name: &str) -> Option<&'static str> {
    let parts = archive::partitions();
    let mine: Vec<&Part> = parts.iter().filter(|p| p.disk == name).collect();
    let on = ArchiveOn::of(
        holds_archive(&mine, &archive::archive_partuuids()),
        archive::is_open(),
        crate::index::is_open(),
        !crate::index::plain(),
    );
    in_use(archive::disk_in_use(name), archive::disk_held(name), on)
}

/// Why a disk cannot be changed now, most important first: the stick, the
/// open archive's disk, write-protected, the archive's disk while the
/// archive waits for the password or is closed, open (mounted). Each value
/// has its own words and next step on the screen (owner report 0.2.89: a
/// disk only said "locked", without why or what to do).
pub fn lock_reason(
    class: Class,
    archive: ArchiveOn,
    write_protected: bool,
    open: bool,
) -> Option<&'static str> {
    match class {
        Class::Stick => Some("stick"),
        // Owner 2026-12-12: a computer's own disk is no longer "offline":
        // it is locked only for the same reasons as a USB disk (formatting
        // it warns about Windows or macOS on it first).
        _ if archive == ArchiveOn::Open => Some("backup"),
        // A closed archive on a write-protected disk: the switch is what
        // keeps it closed, so that is what the person needs to know.
        _ if write_protected => Some("write_protected"),
        _ if archive == ArchiveOn::Locked => Some("archive_locked"),
        _ if archive == ArchiveOn::Closed => Some("archive_closed"),
        _ if open => Some("open"),
        _ => None,
    }
}

/// One partition as `live/disks` shows it (no UUIDs but the PARTUUID the
/// format call needs; labels made safe for the screen).
fn part_json(p: &Part) -> Value {
    json!({
        "partuuid": p.partuuid,
        "name": p.name,
        "label": crate::fail::display_safe(&p.label, 64),
        "fs": p.fs_type,
        "size_bytes": p.size_bytes,
    })
}

/// The alert level of a disk's health (spec block 10 disk mapping, ADR
/// 0023): healthy is none, showing wear is `action`, failing is `now`, or
/// `critical` when the failing disk holds the archive.
pub fn health_level(health: Option<&str>, backup: bool) -> Option<&'static str> {
    match health {
        Some("wear") => Some("action"),
        Some("failing") if backup => Some("critical"),
        Some("failing") => Some("now"),
        _ => None,
    }
}

/// The operating system on one of the computer's own disks, for its line in
/// Settings > All disks (`windows` or `macos`; nothing is mounted or read
/// for it). Named only when the partitions say so together: the start
/// partition (EFI), and beside it Windows' reserved or recovery partition
/// and a Windows volume, or a Mac volume. Everything less stays "files".
pub fn os_on(mine: &[&Part]) -> Option<&'static str> {
    const ESP: &str = "C12A7328-F81F-11D2-BA4B-00A0C93EC93B";
    const MS_RESERVED: &str = "E3C9E316-0B5C-4DB8-817D-F92DF00215AE";
    const WIN_RECOVERY: &str = "DE94BBA4-06D1-4D40-A16A-BFD50179D6AC";
    let ty = |t: &str| mine.iter().any(|p| p.type_uuid.eq_ignore_ascii_case(t));
    let fs = |names: &[&str]| {
        mine.iter()
            .any(|p| names.iter().any(|n| p.fs_type.eq_ignore_ascii_case(n)))
    };
    if !ty(ESP) {
        None
    } else if (ty(MS_RESERVED) || ty(WIN_RECOVERY)) && fs(&["ntfs", "BitLocker"]) {
        Some("windows")
    } else if fs(&["apfs", "hfsplus"]) {
        Some("macos")
    } else {
        None
    }
}

/// Does a disk with the partitions `mine` hold the archive, whose
/// partitions are `archive_parts` (Live's one, or the pool's members)?
/// Owner report 0.2.92: a pool's photos disk was not known as the archive's
/// disk, so after a restart it said "Files from this disk are open" (or
/// nothing while locked) instead of what the archive's disk says.
pub fn holds_archive(mine: &[&Part], archive_parts: &[String]) -> bool {
    mine.iter().any(|p| {
        !p.partuuid.is_empty()
            && archive_parts
                .iter()
                .any(|a| a.eq_ignore_ascii_case(&p.partuuid))
    })
}

/// Every disk's health at the same time, into the cache of [`smart`]: a slow
/// one holds up the list once, not each after the other. A second call waits
/// for the first and then finds the answers.
fn ask_all(disks: &[(&alp_hw::DiskInfo, Class)]) {
    static ASKING: Mutex<()> = Mutex::new(());
    let _one = ASKING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    std::thread::scope(|s| {
        for (d, _) in disks {
            let name = d.id.0.as_str();
            let usb = d.transport == DiskTransport::Usb;
            s.spawn(move || smart(name, &archive::disk_key(name), usb));
        }
    });
}

type Media = HashMap<String, (Instant, Option<UsbDrive>)>;
/// What USB disks said about their medium, per plug-in ([`archive::disk_key`]).
/// `None`: asked, no answer (yet).
static MEDIA: Mutex<Option<Media>> = Mutex::new(None);
/// A picture waits no longer than this for a disk's answer.
const MEDIUM_WAIT: Duration = Duration::from_secs(3);

fn media<T>(f: impl FnOnce(&mut Media) -> T) -> T {
    f(MEDIA
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get_or_insert_with(HashMap::new))
}

/// Asked again: never once it answered, else after a minute (it slept).
fn ask_medium_now(last: Option<(Duration, Option<UsbDrive>)>) -> bool {
    last.is_none_or(|(age, answer)| answer.is_none() && age >= SMART_TTL)
}

/// Asks the disk what it is (once more through the ATA translation), without
/// waking it.
fn ask_medium(name: &str) -> Option<UsbDrive> {
    use alp_hw::inspect::blockdev::{medium_probe_args, usb_drive};
    let no = AtomicBool::new(false);
    [false, true].into_iter().find_map(|sat| {
        let a = medium_probe_args(name, sat);
        let a: Vec<&str> = a.iter().map(String::as_str).collect();
        let (_, out) =
            crate::job::run_code("smartctl", &a, &no, Some(Duration::from_secs(5))).ok()?;
        usb_drive(&out)
    })
}

/// A USB disk whose medium stays in; a stick or a card reader says that it
/// is removable.
fn may_be_usb_drive(d: &alp_hw::DiskInfo) -> bool {
    d.transport == DiskTransport::Usb && !d.removable
}

/// The kernel names of the USB disks with an SSD inside, for their picture
/// and one word only: no rule asks for it (ADR 0098).
pub fn usb_ssds() -> Vec<String> {
    usb_ssds_in(&alp_hw::inspect::inspect(&alp_hw::inspect::Roots::system()))
}

fn usb_ssds_in(r: &alp_hw::inspect::HwReport) -> Vec<String> {
    usb_answers(r)
        .into_iter()
        .filter(|(d, a)| alp_hw::inspect::blockdev::usb_ssd(*a, d.rotational, &d.model))
        .map(|(d, _)| d.id.0.clone())
        .collect()
}

/// The USB disks that are a hard disk or an SSD for certain: the medium stays
/// in, and the disk itself answered as one. Only these may hold a second copy
/// (owner 2026-12-30, ADR 0058). A stick, a card reader and a disk that does
/// not answer (yet) are not here.
pub fn usb_drives() -> Vec<String> {
    let r = alp_hw::inspect::inspect(&alp_hw::inspect::Roots::system());
    usb_answers(&r)
        .into_iter()
        .filter(|(_, a)| a.is_some())
        .map(|(d, _)| d.id.0.clone())
        .collect()
}

/// The first of `names` that may not be one of two disks with a copy: a USB
/// stick, a memory card, or a disk that is not known (any more).
pub fn no_copy_disk(names: &[String]) -> Option<String> {
    let r = alp_hw::inspect::inspect(&alp_hw::inspect::Roots::system());
    no_copy_disk_in(&r.disks, &usb_drives(), names)
}

fn no_copy_disk_in(disks: &[DiskInfo], drives: &[String], names: &[String]) -> Option<String> {
    let good = |n: &String| {
        disks.iter().any(|d| {
            d.id.0 == *n
                && !d.removable
                && !is_card(n)
                && (d.transport != DiskTransport::Usb || drives.contains(n))
        })
    };
    names.iter().find(|n| !good(n)).cloned()
}

/// A memory card in a slot of the computer itself; its built-in storage
/// (eMMC) has the same kernel name.
fn is_card(name: &str) -> bool {
    let kind = std::fs::read_to_string(format!("/sys/block/{name}/device/type"));
    is_card_kind(name, kind.ok().as_deref())
}

/// `kind`: what the kernel calls it. Not readable counts as a card, which is
/// refused.
fn is_card_kind(name: &str, kind: Option<&str>) -> bool {
    name.starts_with("mmcblk") && kind.is_none_or(|t| t.trim() != "MMC")
}

/// Every USB disk whose medium stays in, with its own answer. A slow disk
/// holds nobody up: its thread goes on, and until then it has no answer.
fn usb_answers(r: &alp_hw::inspect::HwReport) -> Vec<(&alp_hw::DiskInfo, Option<UsbDrive>)> {
    let all: Vec<_> = r.disks.iter().filter(|d| may_be_usb_drive(d)).collect();
    let (tell, told) = std::sync::mpsc::channel();
    for d in &all {
        let name = d.id.0.clone();
        let key = archive::disk_key(&name);
        let ask = media(|m| {
            let ask = ask_medium_now(m.get(&key).map(|(at, a)| (at.elapsed(), *a)));
            if ask {
                m.insert(key.clone(), (Instant::now(), None));
            }
            ask
        });
        if ask {
            let tell = tell.clone();
            std::thread::spawn(move || {
                let answer = ask_medium(&name);
                media(|m| m.insert(key, (Instant::now(), answer)));
                let _ = tell.send(());
            });
        }
    }
    drop(tell);
    // Ends when every thread has answered (all senders gone) or time is up.
    let end = Instant::now() + MEDIUM_WAIT;
    while told
        .recv_timeout(end.saturating_duration_since(Instant::now()))
        .is_ok()
    {}
    all.into_iter()
        .map(|d| {
            let key = archive::disk_key(&d.id.0);
            (d, media(|m| m.get(&key).and_then(|(_, a)| *a)))
        })
        .collect()
}

/// `GET live/disks` (T58): every disk with its class, role, lock and
/// health; never serial numbers or WWNs (review). Internal disks show
/// their partitions only so the person can recognise the disk; nothing on
/// them is mounted or read.
pub fn list_json() -> Value {
    let r = alp_hw::inspect::inspect(&alp_hw::inspect::Roots::system());
    let parts = archive::partitions();
    // The archive's partitions: the pool's members (disks erased by
    // ALP-OS, one or a two-disk copy), or Live's folder archive.
    let archive_parts = archive::archive_partuuids();
    let (archive_open, index_open) = (archive::is_open(), crate::index::is_open());
    let encrypted = !crate::index::plain();
    let mounts = crate::mountinfo().unwrap_or_default();
    let archive_free = match archive::status() {
        archive::Status::Open { free_bytes, .. } => Some(free_bytes),
        _ => None,
    };
    let classes = classes_in(&r);
    ask_all(&classes);
    let ssds = usb_ssds_in(&r);
    let disks: Vec<Value> = classes
        .into_iter()
        .map(|(d, class)| {
            let name = d.id.0.as_str();
            let key = archive::disk_key(name);
            let mine: Vec<&Part> = parts.iter().filter(|p| p.disk == name).collect();
            let backup = holds_archive(&mine, &archive_parts);
            let write_protected = archive::hw_read_only(name);
            let role = match (class, backup) {
                (Class::Stick, _) => "system",
                (_, true) => "backup",
                _ => "other",
            };
            let archive = ArchiveOn::of(backup, archive_open, index_open, encrypted);
            let used = in_use(
                archive::disk_in_use(name),
                archive::disk_held(name),
                archive,
            );
            let lock = lock_reason(class, archive, write_protected, used.is_some());
            let s = smart(name, &key, d.transport == DiskTransport::Usb);
            let level = health_level(s.health, backup);
            let usb = d.transport == DiskTransport::Usb;
            let (link, mbps) = link_in(Path::new("/sys"), name, d.transport);
            let usb2 = usb.then(|| usb2_only(Path::new("/sys"), name)).flatten();
            let free = match role {
                // A pool's members share their room: each says the same.
                _ if backup => archive_free,
                "system" if index_open => {
                    crate::index::usage(crate::index::MNT).map(|(_, free)| free)
                }
                "system" => None,
                _ => free_of(&mine, &mounts, crate::index::usage),
            };
            json!({
                "id": key,
                "name": name,
                "model": crate::fail::display_safe(&d.model, 64),
                "size_bytes": d.size_bytes,
                "kind": class.kind(),
                // For its picture: an SSD (in a USB case or not), and a
                // stick or a card, whose medium the disk calls removable.
                "ssd": ssds.iter().any(|n| n == name) || (!usb && !d.rotational),
                "stick": usb && d.removable,
                "role": role,
                "locked": lock.is_some(),
                "lock": lock,
                "safe_to_remove": class == Class::External && used.is_none(),
                // An ALP-OS archive (this one or an old one, by its labels):
                // its erase button says "Destroy archive" (owner,
                // 2026-12-23); any other disk says "Delete".
                "alp_archive": backup || mine.iter().any(|p| archive::pool_member(p)),
                // Only the computer's own disks: its system starts from there.
                "os": if class == Class::Internal && !backup { os_on(&mine) } else { None },
                "health": s.health,
                "temperature_c": s.temperature_c,
                "hours": s.hours,
                "damaged": s.damaged,
                "asleep": s.asleep,
                "link": {"kind": link, "mbps": mbps, "usb2_only": usb2},
                "free_bytes": free,
                "empty": if role == "other" { empty_of(&mine, &mounts) } else { None },
                "level": level,
                "parts": mine.iter().map(|p| part_json(p)).collect::<Vec<_>>(),
            })
        })
        .collect();
    json!({ "disks": disks })
}

/// The read-only check program for a file system, as argv (`dev` is the
/// partition). None: this kind cannot be checked here.
pub fn check_command(fs: &str, dev: &str) -> Option<Vec<String>> {
    let v: &[&str] = match fs {
        "exfat" => &["fsck.exfat", "-n"],
        "ext4" | "ext3" | "ext2" => &["e2fsck", "-n", "-f"],
        "ntfs" => &["ntfsfix", "-n"],
        _ => return None,
    };
    let mut a: Vec<String> = v.iter().map(|s| s.to_string()).collect();
    a.push(dev.to_string());
    Some(a)
}

/// What a check's exit code means, in words (pure). fsck convention: 0
/// clean, 1 or 4 errors found (nothing is changed with -n); ntfsfix -n: 0
/// fine, any other code: needs repair. 8 and up, a signal or no program:
/// the check itself could not run (None).
pub fn check_verdict(fs: &str, code: Option<i32>) -> Option<bool> {
    match (fs, code) {
        (_, Some(0)) => Some(true),
        ("ntfs", Some(c)) if c > 0 && c < 8 => Some(false),
        (_, Some(1 | 4)) => Some(false),
        _ => None,
    }
}

/// systemd-run arguments for one read-only check (review R8): no network,
/// only this partition, read-only, no capabilities, limits; its output
/// comes back on a pipe and is never logged.
pub fn sandbox_args(dev: &str, argv: &[String]) -> Vec<String> {
    sandbox("alp-disk-check", dev, "r", 1800, argv)
}

/// The same box for one program on one partition: `access` is `r`, or `rw`
/// for a new name; `seconds` is how long it may run.
fn sandbox(unit: &str, dev: &str, access: &str, seconds: u32, argv: &[String]) -> Vec<String> {
    // Without a description systemd puts the whole command in the journal,
    // and with it a disk's new name.
    let what = format!("--description={unit}");
    let unit = format!("--unit={unit}");
    let mut a: Vec<String> = [
        "--wait",
        "--pipe",
        "--quiet",
        "--collect",
        unit.as_str(),
        what.as_str(),
        "-p",
        "PrivateNetwork=yes",
        "-p",
        "DevicePolicy=closed",
        "-p",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    a.push(format!("DeviceAllow={dev} {access}"));
    let most = format!("RuntimeMaxSec={seconds}");
    for p in [
        "CapabilityBoundingSet=",
        "NoNewPrivileges=yes",
        "ProtectSystem=strict",
        "ProtectHome=yes",
        "PrivateTmp=yes",
        "ProtectKernelTunables=yes",
        "ProtectKernelModules=yes",
        "RestrictAddressFamilies=AF_UNIX",
        // Review N3.
        "RestrictNamespaces=yes",
        "SystemCallFilter=@system-service",
        "LockPersonality=yes",
        "ProtectProc=invisible",
        "ProtectControlGroups=yes",
        "ProtectKernelLogs=yes",
        "PrivateIPC=yes",
        "MemoryMax=512M",
        "TasksMax=16",
        most.as_str(),
    ] {
        a.push("-p".into());
        a.push(p.into());
    }
    a.push("--".into());
    a.extend(argv.iter().cloned());
    a
}

/// The first line of the check's result: what the disk says of itself.
fn health_words(s: Smart) -> &'static str {
    match s.health {
        Some("healthy") => "Disk health: good.",
        Some("wear") => {
            "Disk health: showing wear. It still works. Keep a second copy of what is on it and plan for a new disk."
        }
        Some(_) => "Disk health: failing. Copy what is on it to another disk now, then replace it.",
        None if s.asleep => "Disk health: not known, because the disk is asleep.",
        None => "Disk health: not known. This disk does not report it.",
    }
}

/// May the files of a disk be checked now? `known`: it is not the disk ALP-OS
/// runs from, and that disk is known ([`may_write`]); `system`: it is that
/// disk. A file system that is open changes during the check, so its result
/// would be wrong.
fn files_check(known: bool, system: bool, in_use: bool) -> Result<(), &'static str> {
    match (known, system, in_use) {
        (_, true, _) => Err("File check: not done, because ALP-OS runs from this disk."),
        (false, ..) => {
            Err("File check: not done, because ALP-OS cannot tell which disk it runs from.")
        }
        (.., true) => Err("File check: not done, because the disk is in use."),
        _ => Ok(()),
    }
}

/// What a look at a partition said before its check. None: it could not be
/// looked at, or the question is not for its kind.
#[derive(Debug, Clone, Copy, Default)]
struct Look {
    /// A Windows sleeps on it (NTFS).
    asleep: Option<bool>,
    /// Its journal still holds changes (ext4, [`needs_recovery`]).
    unclean: Option<bool>,
}

fn look(p: &Part, dev: &str) -> Look {
    match p.fs_type.as_str() {
        "ntfs" => Look {
            asleep: archive::probe(p)
                .inspect_err(|e| eprintln!("ALP-OS Live: disk.check: {}: {e}", p.name))
                .ok()
                .map(|l| l.hibernated),
            ..Look::default()
        },
        "ext4" | "ext3" => {
            use std::os::unix::fs::FileExt;
            let mut sb = [0; 1024];
            let read = std::fs::File::open(dev).and_then(|f| f.read_exact_at(&mut sb, 1024));
            Look {
                unclean: read.ok().and_then(|()| needs_recovery(&sb)),
                ..Look::default()
            }
        }
        _ => Look::default(),
    }
}

/// Does an ext superblock say that its journal must be played back first?
/// (`EXT4_FEATURE_INCOMPAT_RECOVER`.) None: not an ext superblock.
fn needs_recovery(sb: &[u8; 1024]) -> Option<bool> {
    (sb[0x38..0x3a] == [0x53, 0xef]).then(|| sb[0x60] & 0x4 != 0)
}

/// Why a partition is not checked: the check would call it damaged, and it is
/// not, or only its own system can open it. Only for a sure answer: a damaged
/// one often cannot be looked at, and that one needs the check.
fn not_checked(fs: &str, l: Look) -> Option<&'static str> {
    match fs {
        "BitLocker" => {
            Some("not checked. It is locked with BitLocker, so only Windows can check it.")
        }
        "ntfs" if l.asleep == Some(true) => Some(
            "not checked. The Windows on it is asleep. Start Windows, hold Shift and click Shut down, then check again.",
        ),
        _ if l.unclean == Some(true) => Some(
            "not checked. It was not shut down cleanly. Start the system that uses it once, shut it down, then check again.",
        ),
        _ => None,
    }
}

/// The words for a check that found problems. A disk inside the computer is
/// never told to be formatted: a system may start from it.
fn problem_words(fs: &str, l: Look, external: bool) -> String {
    let asleep = if fs == "ntfs" && l.asleep.is_none() {
        " ALP-OS could not see whether a Windows on it is asleep; that looks like a problem too."
    } else {
        ""
    };
    let then = if external {
        "format the disk or repair it on a computer"
    } else {
        "repair it with the system that uses this disk"
    };
    format!("problems found.{asleep} Nothing was changed; copy what you need, then {then}.")
}

/// The job `disk.check` (T58): the disk's own health (SMART, read only), for
/// every disk (owner, 2026-12-30). A disk that is not in use, also one inside
/// the computer, gets a read-only file system check of every partition too
/// ([`files_check`]). Returns the result,
/// one line each: "Disk health: good.", "Photos (EXFAT): no problems found."
pub fn check_disk(disk_id: &str, cancel: &AtomicBool, say: Progress) -> Result<String, End> {
    let fail = |m: String| End::failed(CODE_CHECK, "checking", m);
    say(&Update::step(
        "checking",
        "Checking the disk (nothing is changed)…",
        2,
    ));
    let name = archive::disk_of_id(disk_id)
        .filter(|n| archive::disk_key(n) == disk_id)
        .ok_or_else(|| fail("the disk is not plugged in any more".into()))?
        .to_string();
    // `true`: only a second question where the first had no answer.
    let mut lines = vec![health_words(smart(&name, disk_id, true)).to_string()];
    let known = may_write(&name);
    let system = !known && is_system(&name);
    if let Err(why) = files_check(known, system, in_use_now(&name).is_some()) {
        lines.push(why.into());
        say(&Update::step("done", "The check is finished.", 100));
        return Ok(lines.join("\n"));
    }
    let parts: Vec<Part> = archive::partitions()
        .into_iter()
        .filter(|p| p.disk == name)
        .collect();
    if parts.is_empty() {
        lines.push("File check: there are no files on this disk to check.".into());
    }
    // Checks that were started, and those that came to an end.
    let (mut begun, mut ended) = (0, 0);
    let n = parts.len();
    for (i, p) in parts.iter().enumerate() {
        let shown = if p.label.is_empty() {
            p.name.clone()
        } else {
            crate::fail::display_safe(&p.label, 40)
        };
        let kind = p.fs_type.to_ascii_uppercase();
        let pct = 5 + u8::try_from(i * 90 / n).unwrap_or(90);
        say(&Update::step("checking", format!("Checking {shown}…"), pct));
        let dev = format!("/dev/{}", p.name);
        if let Some(why) = not_checked(&p.fs_type, Look::default()) {
            lines.push(format!("{shown}: {why}"));
            continue;
        }
        let Some(argv) = check_command(&p.fs_type, &dev) else {
            lines.push(format!(
                "{shown}: this kind of disk cannot be checked here."
            ));
            continue;
        };
        if archive::disk_key(&name) != disk_id {
            return Err(fail("the disk was unplugged".into()));
        }
        // It may have been opened while the one before was checked.
        if in_use_now(&name).is_some() {
            return Err(fail("the disk is open; eject it in Files first".into()));
        }
        let seen = look(p, &dev);
        if let Some(why) = not_checked(&p.fs_type, seen) {
            lines.push(format!("{shown} ({kind}): {why}"));
            continue;
        }
        begun += 1;
        let args = sandbox_args(&dev, &argv);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let res = crate::job::run_code(
            "systemd-run",
            &args,
            cancel,
            Some(Duration::from_secs(1800)),
        );
        let code = match res {
            Ok((code, _out)) => code,
            Err(RunError::Cancelled) => {
                stop_check();
                return Err(End::Cancelled);
            }
            Err(_) => {
                stop_check();
                None
            }
        };
        let verdict = check_verdict(&p.fs_type, code);
        ended += i32::from(verdict.is_some());
        lines.push(match verdict {
            Some(true) => format!("{shown} ({kind}): no problems found."),
            Some(false) => format!(
                "{shown} ({kind}): {}",
                problem_words(&p.fs_type, seen, is_external(&name))
            ),
            None => format!("{shown} ({kind}): the check could not finish."),
        });
    }
    if begun > 0 && ended == 0 {
        return Err(fail(lines.join("\n")));
    }
    say(&Update::step("done", "The check is finished.", 100));
    Ok(lines.join("\n"))
}

/// The longest name a file system takes here. None: ALP-OS does not rename
/// this kind.
fn longest_name(fs: &str) -> Option<usize> {
    match fs {
        "exfat" | "vfat" => Some(11),
        "ext4" | "ext3" | "ext2" => Some(16),
        "ntfs" => Some(32),
        _ => None,
    }
}

/// A new name for a disk with the file system `fs`: letters, digits, space,
/// `-` and `_` (as for a format, [`crate::format::label_for`]), never empty.
pub fn new_name(given: &str, fs: &str) -> Option<String> {
    let t = given.trim();
    let ok = !t.is_empty()
        && t.len() <= longest_name(fs)?
        && !t.starts_with('-')
        && t.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_'));
    ok.then(|| t.to_string())
}

/// The program that writes a file system's name, as argv.
pub fn rename_command(fs: &str, dev: &str, name: &str) -> Option<Vec<String>> {
    let cmd = match fs {
        "exfat" => "exfatlabel",
        "vfat" => "fatlabel",
        "ext4" | "ext3" | "ext2" => "e2label",
        "ntfs" => "ntfslabel",
        _ => return None,
    };
    Some([cmd, dev, name].map(str::to_string).to_vec())
}

/// Why a disk was not renamed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenameRefusal {
    Disk(archive::PrepareRefusal),
    /// The stick or a disk inside the computer.
    Locked,
    /// This file system has no name ALP-OS can write.
    Kind,
    /// Too long for the file system, or with other characters.
    Name,
    Failed,
}

/// `disks/rename` (demo 0.28, the Disk manager): the name of one partition
/// of an external disk that nothing has open. The disk must hold exactly
/// the partitions `shown`, and never the archive ([`crate::format::check`],
/// the rule for a format). Only the name is written, in the sandbox of the
/// disk check with this partition alone writable.
pub fn rename(
    disk_id: &str,
    shown: &[String],
    partuuid: &str,
    name: &str,
) -> Result<(), RenameRefusal> {
    let disk = crate::format::check(disk_id, shown).map_err(RenameRefusal::Disk)?;
    if !is_external(&disk) {
        return Err(RenameRefusal::Locked);
    }
    let gone = || RenameRefusal::Disk(archive::PrepareRefusal::Changed);
    let all = archive::partitions();
    let mut mine = all
        .iter()
        .filter(|p| p.disk == disk && !partuuid.is_empty() && p.partuuid == partuuid);
    let (Some(p), None) = (mine.next(), mine.next()) else {
        return Err(gone());
    };
    if p.read_only {
        return Err(RenameRefusal::Locked);
    }
    if longest_name(&p.fs_type).is_none() {
        return Err(RenameRefusal::Kind);
    }
    let name = new_name(name, &p.fs_type).ok_or(RenameRefusal::Name)?;
    let dev = format!("/dev/{}", p.name);
    let argv = rename_command(&p.fs_type, &dev, &name).ok_or(RenameRefusal::Kind)?;
    if archive::disk_key(&disk) != disk_id {
        return Err(gone());
    }
    // A Windows that sleeps writes its old view back over the new name.
    if let Some(f) = crate::media::windows_asleep(p) {
        return Err(RenameRefusal::Disk(archive::PrepareRefusal::Refused(
            f.message,
        )));
    }
    let why = |e: String| {
        eprintln!("ALP-OS Live: disk.rename: {disk_id}: {e}");
        RenameRefusal::Failed
    };
    let hold = crate::writing::Hold::take(p).map_err(why)?;
    if archive::disk_key(&disk) != disk_id {
        return Err(gone());
    }
    let args = sandbox("alp-disk-rename", &dev, "rw", 60, &argv);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = crate::job::run_code(
        "systemd-run",
        &args,
        &AtomicBool::new(false),
        Some(Duration::from_secs(70)),
    );
    drop(hold);
    // The new name is read again before the list is asked for.
    let _ = std::process::Command::new("udevadm")
        .args(["settle", "--timeout=5"])
        .output();
    match done {
        Ok((Some(0), _)) => Ok(()),
        // Never what the program said: it can hold the name.
        Ok((code, _)) => Err(why(format!("{} ended with {code:?}", argv[0]))),
        Err(_) => Err(why(format!("{} did not end", argv[0]))),
    }
}

fn stop_check() {
    let _ = std::process::Command::new("systemctl")
        .args(["stop", "alp-disk-check.service"])
        .output();
}

/// Runs a program and tells whether it started and ended with status 0.
fn ran_ok(program: &str, args: &[&str]) -> bool {
    std::process::Command::new(program)
        .args(args)
        .output()
        .is_ok_and(|o| o.status.success())
}

/// `disks/eject` (T58): an external disk that is not open is synced and
/// switched off (its SCSI device deleted), so it can be pulled out.
pub fn eject(disk_id: &str) -> Result<(), &'static str> {
    let name = archive::disk_of_id(disk_id)
        .filter(|n| archive::disk_key(n) == disk_id)
        .ok_or("not_found")?
        .to_string();
    if !is_external(&name) {
        return Err("locked");
    }
    if let Some(why) = in_use_now(&name) {
        return Err(why);
    }
    // A failed flush must stop here: switching the disk off with data
    // still in the cache would lose it.
    if !ran_ok("sync", &[]) || !ran_ok("blockdev", &["--flushbufs", &format!("/dev/{name}")]) {
        return Err("failed");
    }
    // The flush takes time; the kernel name may have changed hands. Check
    // the identity and the use again just before the delete.
    if archive::disk_of_id(disk_id) != Some(name.as_str())
        || archive::disk_key(&name) != disk_id
        || in_use_now(&name).is_some()
    {
        return Err("failed");
    }
    std::fs::write(
        std::path::Path::new("/sys/block")
            .join(&name)
            .join("device/delete"),
        "1",
    )
    .map_err(|_| "failed")
}

#[cfg(test)]
mod tests {
    use super::*;
    use alp_hw::DiskId;

    fn disk(name: &str, t: DiskTransport, system: bool) -> DiskInfo {
        DiskInfo {
            id: DiskId(name.into()),
            model: "M".into(),
            serial: None,
            size_bytes: 1 << 30,
            transport: t,
            rotational: false,
            removable: false,
            is_system_disk: system,
            partitions: vec![],
        }
    }

    #[test]
    fn a_failed_program_is_not_ok() {
        assert!(ran_ok("true", &[]));
        assert!(!ran_ok("false", &[]));
        assert!(!ran_ok("alp-no-such-program", &[]));
    }

    #[test]
    fn only_usb_disks_that_are_not_the_stick_are_external() {
        use DiskTransport::*;
        let ds = vec![
            disk("sda", Usb, true),
            disk("sdb", Usb, false),
            disk("nvme0n1", Nvme, false),
            disk("sdc", Sata, false),
            disk("vdb", Virtio, false),
            disk("mmcblk0", Other, false),
        ];
        let got: Vec<(&str, Class)> = classes(&ds)
            .into_iter()
            .map(|(d, c)| (d.id.0.as_str(), c))
            .collect();
        assert_eq!(
            got,
            [
                ("sda", Class::Stick),
                ("sdb", Class::External),
                ("nvme0n1", Class::Internal),
                ("sdc", Class::Internal),
                ("vdb", Class::Internal),
                ("mmcblk0", Class::Internal),
            ]
        );
    }

    #[test]
    fn the_disk_behind_root_is_the_stick_too() {
        use DiskTransport::*;
        // Installed to the NVMe disk, started from it, the start stick still
        // in and root read from the stick (0.2.87 field report).
        let r = alp_hw::inspect::HwReport {
            machine: String::new(),
            cpu: alp_hw::inspect::Cpu {
                model: String::new(),
                threads: 1,
                is_64bit: true,
                x86_64_v2: true,
                avx2: true,
            },
            ram_bytes: 0,
            uefi: true,
            secure_boot: None,
            tpm_version: None,
            disks: vec![
                disk("nvme0n1", Nvme, true),
                disk("sda", Usb, false),
                disk("sdb", Usb, false),
            ],
            root_elsewhere: true,
            start_unclear: false,
            root_disk: Some("sda".into()),
            nics: vec![],
            gpus: vec![],
        };
        let got: Vec<(&str, Class)> = classes_in(&r)
            .into_iter()
            .map(|(d, c)| (d.id.0.as_str(), c))
            .collect();
        assert_eq!(
            got,
            [
                ("nvme0n1", Class::Stick),
                ("sda", Class::Stick),
                ("sdb", Class::External),
            ]
        );
    }

    #[test]
    fn without_the_stick_nothing_is_external() {
        let ds = vec![disk("sda", DiskTransport::Usb, false)];
        assert_eq!(classes(&ds)[0].1, Class::Internal);
    }

    #[test]
    fn files_are_checked_on_every_disk_that_is_not_in_use() {
        assert_eq!(files_check(true, false, false), Ok(()));
        let why = |k, s, u| files_check(k, s, u).unwrap_err();
        assert!(why(true, false, true).contains("in use"));
        for in_use in [false, true] {
            assert!(why(false, true, in_use).contains("runs from this disk"));
            assert!(why(false, false, in_use).contains("cannot tell which disk"));
        }
    }

    #[test]
    fn only_a_sure_answer_skips_the_file_check() {
        let ntfs = |asleep| Look {
            asleep,
            ..Look::default()
        };
        let ext = |unclean| Look {
            unclean,
            ..Look::default()
        };
        assert!(
            not_checked("ntfs", ntfs(Some(true)))
                .unwrap()
                .contains("asleep")
        );
        assert_eq!(not_checked("ntfs", ntfs(Some(false))), None);
        assert_eq!(not_checked("ntfs", ntfs(None)), None, "damaged: check it");
        assert!(
            not_checked("BitLocker", Look::default())
                .unwrap()
                .contains("BitLocker")
        );
        assert!(
            not_checked("ext4", ext(Some(true)))
                .unwrap()
                .contains("not shut down cleanly")
        );
        assert_eq!(not_checked("ext4", ext(Some(false))), None);
        assert_eq!(not_checked("ext4", ext(None)), None);
        assert_eq!(not_checked("exfat", Look::default()), None);
        // The words when the check then finds problems.
        assert!(problem_words("ntfs", ntfs(None), true).contains("asleep"));
        assert!(!problem_words("ntfs", ntfs(Some(false)), true).contains("asleep"));
        assert!(problem_words("ext4", ext(Some(false)), true).contains("format"));
        assert!(!problem_words("ext4", ext(Some(false)), false).contains("format"));
    }

    #[test]
    fn an_ext_disk_that_was_not_shut_down_cleanly_is_known() {
        let mut sb = [0u8; 1024];
        assert_eq!(needs_recovery(&sb), None, "no ext superblock");
        sb[0x38..0x3a].copy_from_slice(&0xef53u16.to_le_bytes());
        // FILETYPE | EXTENTS | 64BIT | FLEX_BG, as mke2fs makes it.
        sb[0x60..0x64].copy_from_slice(&0x2c2u32.to_le_bytes());
        assert_eq!(needs_recovery(&sb), Some(false));
        sb[0x60..0x64].copy_from_slice(&0x2c6u32.to_le_bytes());
        assert_eq!(needs_recovery(&sb), Some(true));
    }

    #[test]
    fn a_card_is_known_by_its_kind_and_refused_without_one() {
        assert!(is_card_kind("mmcblk0", Some("SD\n")));
        assert!(is_card_kind("mmcblk0", None));
        assert!(!is_card_kind("mmcblk0", Some("MMC\n")), "built in");
        assert!(!is_card_kind("sda", None));
    }

    #[test]
    fn a_second_copy_never_goes_on_a_stick_or_an_unknown_disk() {
        let mut stick = disk("sdb", DiskTransport::Usb, false);
        stick.removable = true;
        let all = [
            disk("sda", DiskTransport::Sata, false),
            stick,
            disk("sdc", DiskTransport::Usb, false),
            disk("sdd", DiskTransport::Usb, false),
        ];
        // Only sdc answered as a hard disk; sdb says so too, but its medium
        // comes out.
        let drives = ["sdb".to_string(), "sdc".to_string()];
        let no = |n: &[&str]| {
            let n: Vec<String> = n.iter().map(|s| s.to_string()).collect();
            no_copy_disk_in(&all, &drives, &n)
        };
        assert_eq!(no(&["sda", "sdc"]), None);
        assert_eq!(no(&["sda", "sdb"]).as_deref(), Some("sdb"), "a stick");
        assert_eq!(no(&["sdd", "sda"]).as_deref(), Some("sdd"), "no answer");
        assert_eq!(no(&["sda", "sdz"]).as_deref(), Some("sdz"), "gone");
    }

    #[test]
    fn a_removable_disk_is_not_external_by_that_alone() {
        let mut sd = disk("mmcblk0", DiskTransport::Other, false);
        sd.removable = true;
        assert_eq!(class_of(&sd, true), Class::Internal);
    }

    #[test]
    fn a_disk_of_the_open_archive_stays_plugged_in() {
        use ArchiveOn::*;
        // Encrypted: mounted from /dev/mapper, so only held. A mirror's
        // second disk without encryption: neither, but the archive is open.
        assert_eq!(in_use(false, true, Open), Some("backup"));
        assert_eq!(in_use(false, false, Open), Some("backup"));
        // Closed with a mapping left open.
        assert_eq!(in_use(false, true, Closed), Some("backup"));
        assert_eq!(in_use(true, false, No), Some("open"));
        assert_eq!(in_use(false, true, No), Some("open"));
        for on in [No, Locked, Closed] {
            assert_eq!(in_use(false, false, on), None);
        }
    }

    #[test]
    fn virtual_devices_are_never_disks() {
        for n in ["loop0", "dm-0", "md127", "zram0", "nbd0", "ram0"] {
            assert!(is_virtual(n), "{n}");
            let ds = vec![
                disk("sda", DiskTransport::Usb, true),
                disk(n, DiskTransport::Usb, false),
            ];
            assert_eq!(classes(&ds).len(), 1, "{n} is left out");
            assert_eq!(class_of(&ds[1], true), Class::Internal, "{n}");
        }
        for n in ["sda", "nvme0n1", "vdb", "mmcblk0"] {
            assert!(!is_virtual(n), "{n}");
        }
    }

    #[test]
    fn kinds_are_the_api_words() {
        assert_eq!(Class::Stick.kind(), "stick");
        assert_eq!(Class::External.kind(), "external");
        assert_eq!(Class::Internal.kind(), "internal");
    }

    #[test]
    fn a_disk_is_asked_what_it_is_until_it_answers() {
        let s = Duration::from_secs;
        assert!(ask_medium_now(None));
        assert!(!ask_medium_now(Some((s(5), None))), "still being asked");
        assert!(ask_medium_now(Some((s(61), None))), "it may have slept");
        assert!(!ask_medium_now(Some((s(9999), Some(UsbDrive::Turning)))));
    }

    #[test]
    fn a_stick_is_never_asked_whether_it_is_an_ssd() {
        let mut d = disk("sdb", DiskTransport::Usb, false);
        d.removable = false;
        assert!(may_be_usb_drive(&d));
        d.removable = true;
        assert!(!may_be_usb_drive(&d));
        assert!(!may_be_usb_drive(&disk("sda", DiskTransport::Sata, false)));
    }

    #[test]
    fn hours_and_damaged_areas_are_read() {
        let ata = r#"{"smart_status":{"passed":true},"power_on_time":{"hours":4210},
            "ata_smart_attributes":{"table":[{"id":5,"raw":{"value":3}},{"id":9,"raw":{"value":4210}},
            {"id":197,"raw":{"value":2}},{"id":198,"raw":{"value":2}}]}}"#;
        let s = parse_smart(ata, Some(0));
        assert_eq!((s.hours, s.damaged), (Some(4210), Some(5)));
        let nvme = r#"{"smart_status":{"passed":true},"power_on_time":{"hours":12},
            "nvme_smart_health_information_log":{"media_errors":0}}"#;
        let s = parse_smart(nvme, Some(0));
        assert_eq!((s.hours, s.damaged), (Some(12), Some(0)));
        // A disk that does not say: not "0".
        assert_eq!(
            parse_smart(r#"{"smart_status":{"passed":true}}"#, Some(0)).damaged,
            None
        );
        let asleep =
            r#"{"smartctl":{"messages":[{"string":"Device is in STANDBY mode, exit(2)"}]}}"#;
        let s = parse_smart(asleep, Some(2));
        assert_eq!((s.asleep, s.health), (true, None));
        assert!(!parse_smart("{}", Some(2)).asleep);
    }

    #[test]
    fn the_connection_is_what_the_kernel_agreed_on() {
        let t = std::env::temp_dir().join(format!("alp-link-{}", std::process::id()));
        let usb = t.join("devices/pci/usb2/2-1/2-1:1.0/host6/target6:0:0/6:0:0:0/block/sdb");
        let ata = t.join("devices/pci/ata3/host2/target2:0:0/2:0:0:0/block/sda");
        for d in [
            &usb,
            &ata,
            &t.join("block"),
            &t.join("class/ata_link/link3"),
        ] {
            fs::create_dir_all(d).unwrap();
        }
        let port = t.join("devices/pci/usb2/2-1");
        fs::write(port.join("busnum"), "2\n").unwrap();
        fs::write(port.join("speed"), "5000\n").unwrap();
        fs::write(t.join("class/ata_link/link3/sata_spd"), "6.0 Gbps\n").unwrap();
        std::os::unix::fs::symlink(&usb, t.join("block/sdb")).unwrap();
        std::os::unix::fs::symlink(&ata, t.join("block/sda")).unwrap();
        assert_eq!(link_in(&t, "sdb", DiskTransport::Usb), ("usb", Some(5000)));
        assert_eq!(usb2_only(&t, "sdb"), None, "it says nothing");
        for (v, only) in [
            (" 2.00\n", Some(true)),
            (" 2.01\n", Some(true)),
            (" 2.10\n", Some(false)),
            (" 3.20\n", Some(false)),
            ("?\n", None),
        ] {
            fs::write(port.join("version"), v).unwrap();
            assert_eq!(usb2_only(&t, "sdb"), only, "{v}");
        }
        assert_eq!(
            link_in(&t, "sda", DiskTransport::Sata),
            ("sata", Some(6000))
        );
        assert_eq!(link_in(&t, "nvme0n1", DiskTransport::Nvme), ("nvme", None));
        fs::write(t.join("class/ata_link/link3/sata_spd"), "<unknown>\n").unwrap();
        assert_eq!(link_in(&t, "sda", DiskTransport::Sata), ("sata", None));
        let _ = fs::remove_dir_all(&t);
    }

    #[test]
    fn free_room_only_of_a_disk_that_is_open() {
        let part = |name: &str, size_bytes| Part {
            name: name.into(),
            size_bytes,
            ..Part::default()
        };
        let (small, a, b) = (
            part("sdb1", 1 << 20),
            part("sdb2", 4 << 30),
            part("sdb20", 4 << 30),
        );
        let mounts = "36 35 8:18 / /run/media/My\\040disk ro - exfat /dev/sdb2 ro\n";
        let usage = |at: &str| {
            assert_eq!(at, "/run/media/My disk");
            Some((100, 40))
        };
        assert_eq!(free_of(&[&small, &a], mounts, usage), Some(40));
        // One of two is not open: the sum would be wrong.
        assert_eq!(free_of(&[&a, &b], mounts, usage), None);
        assert_eq!(free_of(&[], mounts, usage), None);
        assert_eq!(free_of(&[&a], "", usage), None);
    }

    #[test]
    fn smart_answers_become_words() {
        let ok = r#"{"smart_status":{"passed":true},"temperature":{"current":38}}"#;
        assert_eq!(
            parse_smart(ok, Some(0)),
            Smart {
                health: Some("healthy"),
                temperature_c: Some(38),
                ..Smart::default()
            }
        );
        let fail = r#"{"smart_status":{"passed":false}}"#;
        assert_eq!(parse_smart(fail, Some(8)).health, Some("failing"));
        // Exit bit 3 alone is enough.
        assert_eq!(parse_smart(ok, Some(8)).health, Some("failing"));
        let worn = r#"{"smart_status":{"passed":true},"nvme_smart_health_information_log":{"percentage_used":85}}"#;
        assert_eq!(parse_smart(worn, Some(0)).health, Some("wear"));
        let warn = r#"{"smart_status":{"passed":true},"nvme_smart_health_information_log":{"critical_warning":1}}"#;
        assert_eq!(parse_smart(warn, Some(0)).health, Some("wear"));
        let realloc = r#"{"smart_status":{"passed":true},"ata_smart_attributes":{"table":[{"id":9,"raw":{"value":100}},{"id":5,"raw":{"value":3}}]}}"#;
        assert_eq!(parse_smart(realloc, Some(0)).health, Some("wear"));
        let clean = r#"{"smart_status":{"passed":true},"ata_smart_attributes":{"table":[{"id":5,"raw":{"value":0}}]}}"#;
        assert_eq!(parse_smart(clean, Some(0)).health, Some("healthy"));
        // Asleep, not opened, no program, garbage: unknown.
        assert_eq!(parse_smart(ok, Some(2)), Smart::default());
        assert_eq!(parse_smart("", None), Smart::default());
        assert_eq!(parse_smart("not json", Some(0)), Smart::default());
        // A silly temperature is dropped.
        let hot = r#"{"smart_status":{"passed":true},"temperature":{"current":900}}"#;
        assert_eq!(parse_smart(hot, Some(0)).temperature_c, None);
    }

    #[test]
    fn locks_in_order() {
        use ArchiveOn::*;
        assert_eq!(lock_reason(Class::Stick, No, false, false), Some("stick"));
        assert_eq!(lock_reason(Class::Internal, No, false, false), None);
        assert_eq!(
            lock_reason(Class::Internal, Open, true, true),
            Some("backup")
        );
        assert_eq!(
            lock_reason(Class::External, Open, true, true),
            Some("backup")
        );
        assert_eq!(
            lock_reason(Class::External, No, true, true),
            Some("write_protected")
        );
        assert_eq!(lock_reason(Class::External, No, false, true), Some("open"));
        assert_eq!(lock_reason(Class::External, No, false, false), None);
    }

    /// Owner report 0.2.92: the pool's photos disk (an erased, encrypted
    /// disk, also with the stick) is the archive's disk like Live's folder
    /// archive's disk.
    #[test]
    fn the_worst_disk_health_counts() {
        assert_eq!(
            worst_health(["healthy", "failing", "wear"].into_iter()),
            Some("failing")
        );
        assert_eq!(worst_health(["healthy", "wear"].into_iter()), Some("wear"));
        assert_eq!(worst_health(["healthy"].into_iter()), Some("healthy"));
        assert_eq!(worst_health(std::iter::empty()), None);
    }

    #[test]
    fn a_failing_disk_stays_failing_until_it_says_otherwise() {
        let at = |disk: &str, word| Some((disk.to_string(), word));
        let one = |now: HealthNow| vec![("p1".to_string(), now)];
        let mut h = ArchiveHealth::default();
        assert_eq!(h.note(one(at("A", None))), None);
        assert_eq!(h.note(one(at("A", Some("failing")))), Some("failing"));
        // Asleep or slow, or the archive closed.
        assert_eq!(h.note(one(at("A", None))), Some("failing"));
        // Pulled out: no alarm while it is away, and back with it.
        assert_eq!(h.note(one(None)), None);
        assert_eq!(h.note(one(at("A", None))), Some("failing"));
        assert_eq!(h.note(one(at("A", Some("healthy")))), Some("healthy"));
        // The other disk of a mirror does not speak for the failing one.
        let two = |a, b| {
            vec![
                ("p1".to_string(), at("A", a)),
                ("p2".to_string(), at("B", b)),
            ]
        };
        assert_eq!(
            h.note(two(Some("failing"), Some("healthy"))),
            Some("failing")
        );
        assert_eq!(h.note(two(None, Some("healthy"))), Some("failing"));
        // It is pulled out: the photos go to the healthy one, uploads go on.
        let mut left = two(None, Some("healthy"));
        left[0].1 = None;
        assert_eq!(h.note(left), Some("healthy"));
        assert_eq!(h.note(two(None, None)), Some("failing"));
        assert_eq!(h.note(two(Some("wear"), None)), Some("wear"));
        // Copied to a new disk that does not answer: not that disk's word.
        assert_eq!(h.note(one(at("A", Some("failing")))), Some("failing"));
        assert_eq!(h.note(one(at("NEW", None))), None);
        // Another archive, or none any more.
        assert_eq!(h.note(one(at("A", Some("failing")))), Some("failing"));
        assert_eq!(h.note(vec![("p9".to_string(), at("C", None))]), None);
        assert_eq!(h.note(one(at("A", Some("failing")))), Some("failing"));
        assert_eq!(h.note(vec![]), None);
    }

    #[test]
    fn the_computers_own_system_is_named_only_when_the_partitions_say_so() {
        let part = |ty: &str, fs: &str| Part {
            external: false,
            name: "nvme0n1p1".into(),
            disk: "nvme0n1".into(),
            partuuid: String::new(),
            type_uuid: ty.into(),
            fs_type: fs.into(),
            fs_uuid: String::new(),
            label: String::new(),
            part_label: String::new(),
            size_bytes: 1,
            read_only: false,
        };
        let esp = part("C12A7328-F81F-11D2-BA4B-00A0C93EC93B", "vfat");
        let msr = part("E3C9E316-0B5C-4DB8-817D-F92DF00215AE", "");
        let data = |fs| part("EBD0A0A2-B9E5-4433-87C0-68B6B72699C7", fs);
        let mac = part("7C3457EF-0000-11AA-AA11-00306543ECAC", "apfs");
        let (ntfs, locked, exfat) = (data("ntfs"), data("BitLocker"), data("exfat"));
        assert_eq!(os_on(&[&esp, &msr, &ntfs]), Some("windows"));
        assert_eq!(os_on(&[&esp, &msr, &locked]), Some("windows"));
        assert_eq!(os_on(&[&esp, &mac]), Some("macos"));
        // A disk that only holds files, or nothing.
        assert_eq!(os_on(&[&msr, &ntfs]), None);
        assert_eq!(os_on(&[&esp, &exfat]), None);
        assert_eq!(os_on(&[]), None);
    }

    #[test]
    fn a_disk_is_empty_only_when_every_part_was_seen() {
        let t = std::env::temp_dir().join(format!("alp-empty {}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        fs::create_dir_all(t.join("System Volume Information")).unwrap();
        let part = |name: &str| Part {
            name: name.into(),
            disk: "sdb".into(),
            ..Default::default()
        };
        let (a, b) = (part("sdb1"), part("sdb2"));
        let at = t.to_string_lossy().replace(' ', "\\040");
        let mounts = format!("36 35 8:17 / {at} rw - exfat /dev/sdb1 rw\n");
        assert_eq!(empty_of(&[&a], &mounts), Some(true));
        assert_eq!(empty_of(&[&a, &b], &mounts), None, "one is not open");
        assert_eq!(empty_of(&[&a], ""), None);
        let folder = mounts.replace(" / ", " /Photos ");
        assert_eq!(empty_of(&[&a], &folder), None, "only a folder of it");
        assert_eq!(empty_of(&[], &mounts), None);
        // An emptied trash is nothing; a deleted file is still a file.
        let bin = t.join("$RECYCLE.BIN/S-1-5-21");
        fs::create_dir_all(&bin).unwrap();
        fs::write(bin.join("desktop.ini"), "x").unwrap();
        assert_eq!(empty_of(&[&a], &mounts), Some(true));
        fs::write(bin.join("$R1.jpg"), "x").unwrap();
        assert_eq!(empty_of(&[&a], &mounts), Some(false), "in the trash");
        fs::remove_dir_all(t.join("$RECYCLE.BIN")).unwrap();
        fs::create_dir(t.join(archive::DIR)).unwrap();
        assert_eq!(empty_of(&[&a], &mounts), Some(false), "an archive folder");
        fs::remove_dir(t.join(archive::DIR)).unwrap();
        fs::write(t.join("a.jpg"), "x").unwrap();
        assert_eq!(empty_of(&[&a], &mounts), Some(false));
        let _ = fs::remove_dir_all(&t);
    }

    #[test]
    fn a_stuck_disk_does_not_hold_up_the_list() {
        let (at, limit) = (Path::new("/stuck"), Duration::from_millis(50));
        let (free, stuck) = std::sync::mpsc::channel::<()>();
        let look = move || stuck.recv().unwrap_or(());
        assert_eq!(within(at, limit, look), None);
        assert_eq!(within(at, limit, || ()), None, "no second look beside it");
        assert_eq!(within(Path::new("/other"), EMPTY_WITHIN, || 7), Some(7));
        drop(free);
        let end = Instant::now() + Duration::from_secs(20);
        while within(at, limit, || ()).is_none() {
            assert!(Instant::now() < end, "looked at again once it answers");
        }
    }

    #[test]
    fn the_check_says_the_health_first_in_plain_words() {
        let s = |health| Smart {
            health,
            ..Smart::default()
        };
        assert_eq!(health_words(s(Some("healthy"))), "Disk health: good.");
        assert!(health_words(s(Some("wear"))).contains("showing wear"));
        assert!(health_words(s(Some("failing"))).contains("failing"));
        // No answer is never "good".
        assert!(health_words(s(None)).contains("not known"));
        let asleep = Smart {
            asleep: true,
            ..Smart::default()
        };
        assert!(health_words(asleep).contains("asleep"));
    }

    #[test]
    fn a_name_alone_is_no_pool() {
        let part = |fs: &str, label: &str, part_label: &str| Part {
            fs_type: fs.into(),
            label: label.into(),
            part_label: part_label.into(),
            ..Default::default()
        };
        for fs in ["btrfs", "crypto_LUKS", ""] {
            assert!(archive::pool_member(&part(fs, "alp-pool", "")), "{fs}");
        }
        assert!(archive::pool_member(&part("exfat", "", "alp-data")));
        // Formatted as a plain disk that kept the old name (owner, 0.3.65).
        for fs in ["exfat", "ext4", "ntfs", "vfat"] {
            assert!(!archive::pool_member(&part(fs, "alp-pool", "")), "{fs}");
        }
    }

    #[test]
    fn a_pool_member_is_the_archive_disk() {
        let part = |uuid: &str| Part {
            external: true,
            name: "sdb1".into(),
            disk: "sdb".into(),
            partuuid: uuid.into(),
            type_uuid: String::new(),
            fs_type: "crypto_LUKS".into(),
            fs_uuid: String::new(),
            label: String::new(),
            part_label: "alp-data".into(),
            size_bytes: 1 << 40,
            read_only: false,
        };
        let (a, b, empty) = (part("AAAA-1"), part("bbbb-2"), part(""));
        let members = vec!["aaaa-1".to_string(), "cccc-3".to_string()];
        assert!(holds_archive(&[&b, &a], &members), "any member, any case");
        assert!(!holds_archive(&[&b], &members));
        assert!(
            !holds_archive(&[&empty], &[String::new()]),
            "no id, no match"
        );
        assert!(!holds_archive(&[&a], &[]), "no archive");
        // So it says what the archive's disk says, not "files are open".
        let on = ArchiveOn::of(holds_archive(&[&a], &members), true, true, true);
        assert_eq!(
            lock_reason(Class::External, on, false, true),
            Some("backup")
        );
        let on = ArchiveOn::of(holds_archive(&[&a], &members), false, false, true);
        assert_eq!(
            lock_reason(Class::External, on, false, false),
            Some("archive_locked")
        );
    }

    /// Owner report 0.2.89: after a restart the archive's disk said only
    /// "locked". Each state of its archive now has its own reason.
    #[test]
    fn the_archive_disk_says_why_it_is_locked() {
        use ArchiveOn::*;
        assert_eq!(ArchiveOn::of(false, true, true, true), No);
        assert_eq!(ArchiveOn::of(true, true, true, true), Open);
        assert_eq!(ArchiveOn::of(true, false, false, true), Locked);
        assert_eq!(ArchiveOn::of(true, false, true, true), Closed);
        // No password exists on an unprotected stick: never "type it".
        assert_eq!(ArchiveOn::of(true, false, false, false), Closed);
        let ext = Class::External;
        // Encrypted, before the password: "type your ALP-OS Password".
        assert_eq!(
            lock_reason(ext, Locked, false, false),
            Some("archive_locked")
        );
        // Not open although the index is: the disk came late or failed.
        assert_eq!(
            lock_reason(ext, Closed, false, false),
            Some("archive_closed")
        );
        assert_eq!(
            lock_reason(ext, Closed, false, true),
            Some("archive_closed")
        );
        // A write-protect switch is what keeps a closed archive closed.
        assert_eq!(
            lock_reason(ext, Locked, true, false),
            Some("write_protected")
        );
        assert_eq!(
            lock_reason(ext, Closed, true, false),
            Some("write_protected")
        );
        // In use: only Start over erases it.
        assert_eq!(lock_reason(ext, Open, false, true), Some("backup"));
        // The stick stays the stick.
        assert_eq!(
            lock_reason(Class::Stick, Locked, false, false),
            Some("stick")
        );
    }

    #[test]
    fn a_new_name_fits_its_file_system_and_is_plain() {
        assert_eq!(
            new_name(" Holiday 26 ", "exfat").as_deref(),
            Some("Holiday 26")
        );
        assert_eq!(new_name("twelve chars", "exfat"), None);
        assert_eq!(
            new_name("twelve chars", "ext4").as_deref(),
            Some("twelve chars")
        );
        assert_eq!(new_name(&"a".repeat(32), "ntfs").map(|n| n.len()), Some(32));
        assert_eq!(new_name(&"a".repeat(33), "ntfs"), None);
        for bad in ["", "  ", "-L", "a;b", "a/b", "a\nb", "Müll", "$(x)"] {
            assert_eq!(new_name(bad, "exfat"), None, "{bad}");
        }
        // A kind ALP-OS does not rename: also not by its name rule.
        for fs in ["", "apfs", "crypto_LUKS", "btrfs", "swap"] {
            assert_eq!(new_name("Name", fs), None, "{fs}");
            assert_eq!(rename_command(fs, "/dev/sdb1", "Name"), None, "{fs}");
        }
    }

    #[test]
    fn a_rename_writes_one_partition_in_the_sandbox() {
        for (fs, cmd) in [
            ("exfat", "exfatlabel"),
            ("vfat", "fatlabel"),
            ("ext4", "e2label"),
            ("ntfs", "ntfslabel"),
        ] {
            let argv = rename_command(fs, "/dev/sdb1", "My disk").unwrap();
            assert_eq!(argv, [cmd, "/dev/sdb1", "My disk"]);
            let a = sandbox("alp-disk-rename", "/dev/sdb1", "rw", 60, &argv);
            assert!(a.contains(&"DeviceAllow=/dev/sdb1 rw".to_string()));
            assert_eq!(
                a.iter().filter(|x| x.starts_with("DeviceAllow=")).count(),
                1
            );
            for p in [
                "DevicePolicy=closed",
                "PrivateNetwork=yes",
                "CapabilityBoundingSet=",
                "NoNewPrivileges=yes",
                "RuntimeMaxSec=60",
            ] {
                assert!(a.contains(&p.to_string()), "{p}");
            }
            // The unit has a description of its own: without one systemd
            // writes the whole command, and the name, into the journal.
            assert!(a.contains(&"--description=alp-disk-rename".to_string()));
            // The name is one word of the command, after "--".
            assert_eq!(a[a.len() - 4..], ["--", cmd, "/dev/sdb1", "My disk"]);
        }
    }

    #[test]
    fn a_disk_that_is_not_there_is_not_renamed() {
        assert_eq!(
            rename("nosuch-1", &[], "p1", "Name"),
            Err(RenameRefusal::Disk(archive::PrepareRefusal::NotFound))
        );
    }

    #[test]
    fn checks_are_read_only_and_sandboxed() {
        assert_eq!(
            check_command("exfat", "/dev/sdb1").unwrap(),
            ["fsck.exfat", "-n", "/dev/sdb1"]
        );
        assert_eq!(
            check_command("ext4", "/dev/sdb1").unwrap()[..3],
            ["e2fsck", "-n", "-f"]
        );
        assert_eq!(
            check_command("ntfs", "/dev/sdb1").unwrap()[..2],
            ["ntfsfix", "-n"]
        );
        assert_eq!(check_command("BitLocker", "/dev/sdb1"), None);
        assert_eq!(check_command("", "/dev/sdb1"), None);
        let a = sandbox_args("/dev/sdb1", &check_command("exfat", "/dev/sdb1").unwrap());
        for want in [
            "PrivateNetwork=yes",
            "DevicePolicy=closed",
            "DeviceAllow=/dev/sdb1 r",
            "CapabilityBoundingSet=",
            "NoNewPrivileges=yes",
            "--pipe",
        ] {
            assert!(a.iter().any(|x| x == want), "{want}");
        }
        let dd = a.iter().position(|x| x == "--").unwrap();
        assert_eq!(a[dd + 1..], ["fsck.exfat", "-n", "/dev/sdb1"]);
    }

    #[test]
    fn check_codes_in_words() {
        assert_eq!(check_verdict("exfat", Some(0)), Some(true));
        assert_eq!(check_verdict("exfat", Some(4)), Some(false));
        assert_eq!(check_verdict("ext4", Some(1)), Some(false));
        assert_eq!(check_verdict("ntfs", Some(1)), Some(false));
        assert_eq!(check_verdict("exfat", Some(8)), None);
        assert_eq!(check_verdict("exfat", None), None);
    }

    #[test]
    fn health_maps_to_levels() {
        assert_eq!(health_level(Some("healthy"), true), None);
        assert_eq!(health_level(None, true), None);
        assert_eq!(health_level(Some("wear"), true), Some("action"));
        assert_eq!(health_level(Some("failing"), false), Some("now"));
        assert_eq!(health_level(Some("failing"), true), Some("critical"));
    }

    #[test]
    fn classes_in_edge_cases() {
        use DiskTransport::*;

        // Build a report from given disks and an optional root disk
        let report = |disks: Vec<DiskInfo>, root_disk: Option<&str>| -> alp_hw::inspect::HwReport {
            alp_hw::inspect::HwReport {
                machine: String::new(),
                cpu: alp_hw::inspect::Cpu {
                    model: String::new(),
                    threads: 1,
                    is_64bit: true,
                    x86_64_v2: true,
                    avx2: true,
                },
                ram_bytes: 0,
                uefi: true,
                secure_boot: None,
                tpm_version: None,
                disks,
                root_elsewhere: true,
                start_unclear: false,
                root_disk: root_disk.map(str::to_string),
                nics: vec![],
                gpus: vec![],
            }
        };

        // Convert the output of `classes_in` into a vector of (&str, Class)
        fn as_vec(r: &alp_hw::inspect::HwReport) -> Vec<(&str, Class)> {
            classes_in(r)
                .into_iter()
                .map(|(d, c)| (d.id.0.as_str(), c))
                .collect()
        }

        // Common disk list used in the first three cases
        let disks = vec![
            disk("nvme0n1", Nvme, true),
            disk("sda", Usb, false),
            disk("sdb", Usb, false),
        ];

        // Case 1: no root disk specified
        let r1 = report(disks.clone(), None);
        assert!(may_write_in(&r1, "sda"));
        assert!(!may_write_in(&r1, "nvme0n1"), "ALP-OS runs from it");
        assert!(!may_write_in(&r1, "sdz"), "not connected");
        let got1 = as_vec(&r1);
        assert_eq!(
            got1,
            vec![
                ("nvme0n1", Class::Stick),
                ("sda", Class::External),
                ("sdb", Class::External)
            ]
        );

        // Case 2: root disk is the system disk itself
        let r2 = report(disks.clone(), Some("nvme0n1"));
        assert_eq!(as_vec(&r2), got1);

        // Case 3: root disk not present in the list
        let r3 = report(disks, Some("sdz"));
        assert_eq!(as_vec(&r3), got1);

        // Case 4: no system disk, root disk is one of the USB disks
        let disks_no_stick = vec![
            disk("nvme0n1", Nvme, false),
            disk("sda", Usb, false),
            disk("sdb", Usb, false),
        ];
        let r4 = report(disks_no_stick, Some("sda"));
        assert_eq!(
            as_vec(&r4),
            vec![
                ("nvme0n1", Class::Internal),
                ("sda", Class::Stick),
                ("sdb", Class::Internal)
            ]
        );
    }

    #[test]
    fn lock_reason_full_table() {
        use ArchiveOn::*;
        let classes = [Class::Stick, Class::External, Class::Internal];
        for &class in &classes {
            for archive in [No, Open, Locked, Closed] {
                for i in 0..4 {
                    let write_protected = i & 1 != 0;
                    let open = i & 2 != 0;
                    let expected = match class {
                        Class::Stick => Some("stick"),
                        _ if archive == Open => Some("backup"),
                        _ if write_protected => Some("write_protected"),
                        _ if archive == Locked => Some("archive_locked"),
                        _ if archive == Closed => Some("archive_closed"),
                        _ if open => Some("open"),
                        _ => None,
                    };
                    let actual = lock_reason(class, archive, write_protected, open);
                    assert_eq!(
                        actual, expected,
                        "class={class:?}, archive={archive:?}, write_protected={write_protected}, open={open}"
                    );
                }
            }
        }
    }
}
