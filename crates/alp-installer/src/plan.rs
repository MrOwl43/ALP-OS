// SPDX-License-Identifier: AGPL-3.0-or-later
//! The install plan (ADR 0028, plan `docs/plans/0.2.8-installer.md` (c)
//! and (d)): from the disk list and the user's choice to an ordered,
//! fully explicit list of steps, plus the exact list of disks that will be
//! erased for the confirm screen.
//!
//! Pure: nothing here touches a disk. The steps name the systemd-repart
//! definition sets of the disk-layout contract (`image/install-layout/`);
//! the executor (later) runs them. Right before writing, the executor
//! discovers the disks again and calls [`InstallPlan::recheck`]; any
//! change refuses the whole plan (spec block 7: never touch a disk the user
//! did not confirm).

use alp_hw::inspect::blockdev::{Assessed, Contents, Disk, Role, Verdict, maybe_one_archive};
use alp_hw::{HwError, Protection, RaidProfile, Result};
use alp_live::pool::WholeOld;

use crate::capacity;

/// The user's choice cannot be planned (a disk not usable, a profile that
/// does not fit the number of disks, ...).
pub const CODE_REFUSED: &str = "ALP-INST-402";
/// The disks changed between the confirm screen and writing.
pub const CODE_CHANGED: &str = "ALP-INST-401";

/// Smallest data disk: a disk must be bigger than this (owner decision
/// 2026-11-29: above 2 GB; the screen warns under 8 GB,
/// `alp_screen::model::SMALL_DISK_BYTES`; was 32 GB from 2026-11-24). A
/// constant until the hardware profile gets the field (contract change
/// request in `docs/streams/d-installer.md`).
pub const MIN_DATA_DISK_BYTES: u64 = 2_000_000_000;

/// Keeping the stick (0.3 stick ways, owner 2026-12-17): the archive's new
/// disks are all inside the computer (scenario C, "Keep ALP-Archive inside
/// this computer", `internal == Some(true)`) or all outside it (Live,
/// `Some(false)`), as the screen's way says; the installer checks it on
/// its own fresh discovery, so no caller can erase an internal disk on the
/// Live way. `None` with new disks is refused (the way must be said); old
/// archives to open again are never erased and are not checked. A disk
/// that is not found is left to [`plan`], which refuses it.
pub fn keep_running_place(
    discovery: &[Assessed],
    data: &[String],
    internal: Option<bool>,
) -> std::result::Result<(), String> {
    if data.is_empty() {
        return Ok(());
    }
    let Some(inside) = internal else {
        return Err("say whether the archive goes inside this computer (--internal) or on an outside disk (--external)".into());
    };
    for name in data {
        if let Some(a) = discovery.iter().find(|a| &a.disk.name == name)
            && a.disk.is_internal() != inside
        {
            return Err(if inside {
                format!("disk {name} is not inside this computer")
            } else {
                format!("disk {name} is inside this computer; ALP-OS Live never uses it")
            });
        }
    }
    Ok(())
}

/// The two ways to start (ADR 0028 decision 2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartPath {
    /// Install the system on this internal disk (kernel name).
    InstallTo { system_disk: String },
    /// Keep running from the USB stick ALP-OS started from; only its
    /// existing `alp-state` partition is used, nothing on it is erased.
    KeepRunning,
    /// First start of an installed system whose seed leaves the archive
    /// to be chosen (ADR 0032): the disk ALP-OS runs from is never erased;
    /// its mounted `alp-state` takes the new seed. Data disks are prepared
    /// as on [`StartPath::KeepRunning`]; with none (and no old archive) the
    /// archive goes on the system disk's own empty `alp-data` partition,
    /// made by the install ("this disk"; nothing is repartitioned).
    FirstStart,
}

/// Data protection: automatic (spec block 4) or an explicit choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileChoice {
    /// One disk: one copy of the data (`single`), the whole disk is room
    /// (owner 2026-12-22, ADR 0055). Two or more `raid1`: a second copy of
    /// everything on another disk (owner 2026-12-21: the mirror is the
    /// default). Metadata, which is small, is always kept twice.
    Auto,
    /// "Use all the space" on two disks (owner 2026-12-18 and 2026-12-21):
    /// data `single` over both, so the archive holds as much as both disks
    /// together; metadata stays `raid1`, so the file system itself
    /// survives one disk, but the files whose blocks were on a lost disk
    /// are gone. One disk: the same as `Auto`. More than two: refused (the
    /// archive uses at most two disks).
    AllSpace,
    /// Advanced: one of `single` (one disk only), `raid1c3` (three disks
    /// or more), `raid10` (four or more). RAID5/6 do not exist in
    /// [`RaidProfile`].
    Explicit(RaidProfile),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub path: StartPath,
    /// Kernel names of the chosen data disks. Empty with `InstallTo` and
    /// not [`Choice::archive_later`]: a single-disk install (system and
    /// archive on the system disk, chosen now).
    pub data_disks: Vec<String>,
    pub profile: ProfileChoice,
    /// Kernel names of old archive disks to open again with the recovery
    /// words at first start (docs/plans/0.2.8-reopen-archive.md). Never
    /// erased; excludes `data_disks`.
    pub reopen_disks: Vec<String>,
    /// `InstallTo` only: install the system disk alone and leave the
    /// archive disks to be chosen at the first start, after the password
    /// (ADR 0032; seed `archive = "choose"`). The CLI never sets it: every
    /// answer is given before installing (ADR 0034), and with no `--data`
    /// the photos stay on the system disk. The system disk still gets its `alp-data`
    /// partition when it is big enough for both, so "this disk" can be
    /// chosen then without repartitioning the running disk.
    pub archive_later: bool,
}

/// A systemd-repart definition set (contract `disk-layout.md`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// ESP, two root slots with verity, `alp-state`, `alp-index`,
    /// `ALP-REPORT`.
    System,
    /// `alp-data` filling the rest of a single disk, after `System`.
    SingleDiskData,
    /// One `alp-data` partition filling a dedicated data disk.
    DataDisk,
}

impl Layout {
    /// Directory under `image/install-layout/`.
    pub fn dir(self) -> &'static str {
        match self {
            Layout::System => "system",
            Layout::SingleDiskData => "single-disk-data",
            Layout::DataDisk => "data-disk",
        }
    }

    /// GPT partition labels the set creates, in order. `@v` stands for
    /// the running version (`IMAGE_VERSION`: digits and dots).
    pub fn labels(self) -> &'static [&'static str] {
        match self {
            Layout::System => &[
                // Renamed `esp` when the install is finished.
                alp_hw::inspect::blockdev::UNFINISHED_LABEL,
                "alp-os_@v",
                "alp-os_@v_verity",
                "_empty",
                "_empty",
                "alp-state",
                "alp-index",
                "ALP-REPORT",
            ],
            Layout::SingleDiskData | Layout::DataDisk => &["alp-data"],
        }
    }
}

/// One step, in the order the executor runs them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Erase the disk and write a new GPT with these definition sets
    /// (`systemd-repart --empty=force`, one run with all sets).
    Partition { disk: String, layouts: Vec<Layout> },
    /// Make the system disk start: systemd-boot and the running start file
    /// (UKI) on its ESP. Root slot 1 was already filled during
    /// partitioning (`CopyBlocks=auto`, disk-layout contract).
    CopySystem { disk: String },
    /// Keep-running path: use the start stick's existing `alp-state`
    /// partition. Nothing on the stick is erased.
    UseExistingState { disk: String, partition: String },
    /// Write the first-boot seed (`firstboot-seed.md`) to `alp-state` on
    /// `state_disk`: the `alp-data` partition of every member disk, by
    /// partition UUID read after partitioning, plus the pool profiles.
    WriteSeed {
        state_disk: String,
        members: Vec<String>,
        data_profile: RaidProfile,
        metadata_profile: RaidProfile,
        /// The members are an old archive to open with the recovery words.
        reopen: bool,
        /// No members: the seed says the archive is chosen at the first
        /// start (`archive = "choose"`).
        choose: bool,
    },
    /// Reopen path: read the existing `alp-data` partition of an old
    /// archive disk (its partition UUID for the seed). Nothing is written.
    FindArchive { disk: String },
    /// First start, "this disk": read the partition UUID of the running
    /// system disk's own empty `alp-data` partition for the seed. Nothing
    /// is written (first start formats it, after its own checks).
    UseSystemData { disk: String, partition: String },
}

/// A disk the plan erases, for the confirm screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Erase {
    pub disk: String,
    pub model: String,
    pub size_bytes: u64,
    /// This plug-in of the disk ([`Disk::plugged`]).
    pub plugged: String,
    /// What is on it now. `Files` means the strong warning naming it and
    /// the slide to confirm (owner decision 2026-11-24).
    pub contents: Contents,
}

/// The pool first boot will create (block 4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolSketch {
    /// Disks holding an `alp-data` partition.
    pub members: Vec<String>,
    pub data_profile: RaidProfile,
    pub metadata_profile: RaidProfile,
    /// Estimated capacity after redundancy ([`capacity`]).
    pub usable_bytes: u64,
    pub protection: Protection,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallPlan {
    pub choice: Choice,
    pub steps: Vec<Step>,
    /// Every disk that will be erased, in step order. Nothing else is
    /// touched.
    pub erases: Vec<Erase>,
    /// The pool first start makes; `None` when the archive disks are
    /// chosen at the first start ([`Choice::archive_later`]).
    pub pool: Option<PoolSketch>,
    /// The discovery the plan was made from; [`InstallPlan::recheck`]
    /// compares a fresh one with it.
    pub discovery: Vec<Assessed>,
}

impl InstallPlan {
    /// Some erased disk holds files: show the strong warning and the slide.
    pub fn needs_strong_warning(&self) -> bool {
        self.erases.iter().any(|e| e.contents.will_erase_files())
    }

    /// Right before writing: refuses (`ALP-INST-401`) if anything in a
    /// fresh discovery differs from the one the user confirmed, then plans
    /// again from it and refuses unless the result is identical.
    pub fn recheck(&self, fresh: &[Assessed]) -> Result<()> {
        same_discovery(&self.discovery, fresh)?;
        let again = plan(fresh, &self.choice)?;
        if again != *self {
            return Err(changed("the plan differs when made again".into()));
        }
        Ok(())
    }
}

fn refuse(detail: String) -> HwError {
    HwError {
        code: CODE_REFUSED,
        detail,
    }
}

fn changed(detail: String) -> HwError {
    HwError {
        code: CODE_CHANGED,
        detail,
    }
}

/// Refuses (`ALP-INST-401`) unless two discoveries are identical: the same
/// disks in the same order, each with the same facts (size, model,
/// connection, partitions, contents, mounts) and the same verdict.
pub fn same_discovery(before: &[Assessed], after: &[Assessed]) -> Result<()> {
    let names = |l: &[Assessed]| l.iter().map(|a| a.disk.name.clone()).collect::<Vec<_>>();
    if names(before) != names(after) {
        return Err(changed(format!(
            "disks were {:?}, now {:?}",
            names(before),
            names(after)
        )));
    }
    for (a, b) in before.iter().zip(after) {
        if a != b {
            return Err(changed(format!("disk {} changed", a.disk.name)));
        }
    }
    Ok(())
}

fn find<'a>(list: &'a [Assessed], name: &str) -> Result<&'a Assessed> {
    list.iter()
        .find(|a| a.disk.name == name)
        .ok_or_else(|| refuse(format!("disk {name} is not connected")))
}

/// The disk if it may take `role`; its current contents for the erase list.
fn usable_for<'a>(list: &'a [Assessed], name: &str, role: Role) -> Result<(&'a Disk, Contents)> {
    let a = find(list, name)?;
    match &a.verdict {
        Verdict::Usable { roles, contents } if roles.contains(&role) => {
            Ok((&a.disk, contents.clone()))
        }
        Verdict::Usable { .. } => Err(refuse(format!("disk {name} cannot be used as {role:?}"))),
        Verdict::NotUsable(r) => Err(refuse(format!("disk {name}: {}", r.key()))),
    }
}

/// Data and metadata profiles for `n` member disks.
fn profiles(n: usize, choice: ProfileChoice) -> Result<(RaidProfile, RaidProfile)> {
    use RaidProfile::*;
    match (choice, n) {
        (_, 0) => Err(refuse("no data disk".into())),
        // The file system's own data twice (it is small and everything hangs
        // on it), the files once: a second copy belongs on another disk.
        (ProfileChoice::Auto | ProfileChoice::AllSpace, 1) => Ok((Single, Dup)),
        (ProfileChoice::Auto, _) => Ok((Raid1, Raid1)),
        (ProfileChoice::AllSpace, 2) => Ok((Single, Raid1)),
        (ProfileChoice::AllSpace, n) => Err(refuse(format!(
            "\"use all the space\" takes one or two disks, not {n}"
        ))),
        (ProfileChoice::Explicit(Single), 1) => Ok((Single, Dup)),
        (ProfileChoice::Explicit(Dup), 1) => Ok((Dup, Dup)),
        (ProfileChoice::Explicit(Raid1), n) if n >= 2 => Ok((Raid1, Raid1)),
        (ProfileChoice::Explicit(Raid1c3), n) if n >= 3 => Ok((Raid1c3, Raid1c3)),
        // VERIFY: Btrfs RAID10 minimum device count in trixie's kernel;
        // four is the safe historical minimum.
        (ProfileChoice::Explicit(Raid10), n) if n >= 4 => Ok((Raid10, Raid1)),
        (ProfileChoice::Explicit(p), n) => Err(refuse(format!("{p:?} does not fit {n} disk(s)"))),
    }
}

fn protection(data: RaidProfile) -> Protection {
    match data {
        RaidProfile::Single => Protection::None,
        RaidProfile::Dup => Protection::BitRotOnly,
        _ => Protection::DiskFailure,
    }
}

/// The one plan that is shown and carried out: [`plan`], and for an old
/// archive [`restore_is_whole`].
pub fn checked_plan(
    discovery: &[Assessed],
    choice: &Choice,
    own_parts: &[String],
    whole: &dyn Fn(&str) -> std::result::Result<Option<WholeOld>, String>,
) -> Result<InstallPlan> {
    let p = plan(discovery, choice)?;
    own_archive_is_whole(discovery, choice, own_parts)?;
    restore_is_whole(discovery, choice, whole)?;
    Ok(p)
}

/// The disks of this system's own archive in `reopen`, as they are once
/// alpd has closed the archive. Only to show a plan while it is still open:
/// an install never calls this and refuses a disk in use.
pub fn as_if_closed(discovery: &mut [Assessed], reopen: &[String]) {
    for a in discovery {
        if a.disk.own_archive && reopen.contains(&a.disk.name) {
            a.disk.mounted = false;
            for p in &mut a.disk.partitions {
                p.mounted = false;
            }
            a.verdict = Verdict::NotUsable(alp_hw::inspect::blockdev::Reason::AlpArchive);
        }
    }
}

/// An installation that keeps the archive of the running system names every
/// disk of it, and no disk of another one: `own_parts` are its partitions
/// by this system's record. Nothing is erased before this.
fn own_archive_is_whole(
    discovery: &[Assessed],
    choice: &Choice,
    own_parts: &[String],
) -> Result<()> {
    let mut chosen = Vec::new();
    for name in &choice.reopen_disks {
        chosen.push(&find(discovery, name)?.disk);
    }
    if !chosen.iter().any(|d| d.own_archive) {
        return Ok(());
    }
    if let Some(d) = chosen.iter().find(|d| !d.own_archive) {
        return Err(refuse(format!(
            "disk {} is no part of the archive of this system",
            d.name
        )));
    }
    let there = |uuid: &String| {
        let mut parts = chosen.iter().flat_map(|d| &d.partitions);
        parts.any(|p| p.partuuid.eq_ignore_ascii_case(uuid))
    };
    match own_parts.iter().filter(|u| !there(u)).count() {
        0 => Ok(()),
        n => Err(refuse(format!(
            "{n} disk(s) of the archive of this system are not connected, or not in the plan"
        ))),
    }
}

/// Before anything is erased: does `choice` open every connected disk of the
/// old archive it names? `whole` reads from the disk itself which ones make
/// up its archive ([`alp_live::pool::whole_old`]). An encrypted archive does
/// not say that before its secret is typed, which an installed system asks
/// for only after the restart: there every encrypted archive disk that is
/// connected must be chosen. A disk left out, or one that is not connected
/// (or not readable) now, would make the first start say that one is missing,
/// with the system disk already erased: refused before that. With ALP-OS left
/// on the stick nothing is erased, and the screen asks about a lost disk.
fn restore_is_whole(
    discovery: &[Assessed],
    choice: &Choice,
    whole: &dyn Fn(&str) -> std::result::Result<Option<WholeOld>, String>,
) -> Result<()> {
    use alp_hw::inspect::blockdev::{reopenable, reopenable_encrypted};
    let installs = matches!(choice.path, StartPath::InstallTo { .. });
    let chosen = |n: &String| choice.reopen_disks.contains(n);
    let refuse_without = |disk: &str, other: &str| {
        Err(refuse(format!(
            "disk {other} is, or may be, a part of the archive on {disk}: choose both, or unplug {other}"
        )))
    };
    for name in &choice.reopen_disks {
        let d = &find(discovery, name)?.disk;
        // Which disks are this system's own its record says.
        if d.own_archive && reopenable_encrypted(d) {
            continue;
        }
        if reopenable_encrypted(d) {
            let other = discovery.iter().map(|a| &a.disk).find(|d| {
                reopenable(d) && reopenable_encrypted(d) && !d.own_archive && !chosen(&d.name)
            });
            if let (true, Some(o)) = (installs, other) {
                return refuse_without(name, &o.name);
            }
            continue;
        }
        let old = whole(name).map_err(refuse)?;
        if let Some(o) = old.iter().flat_map(|w| &w.disks).find(|d| !chosen(d)) {
            return refuse_without(name, o);
        }
        let missing = old.map_or(1, |w| w.missing);
        if installs && missing > 0 {
            return Err(refuse(format!(
                "the archive on {name} has {missing} more disk(s) that could not be read: connect every disk of it first"
            )));
        }
    }
    Ok(())
}

/// Plans the user's choice over a discovery. Refuses (`ALP-INST-402`) any
/// disk that is not usable for its role, the start stick (except its
/// existing `alp-state` on the keep-running path), a disk named twice, and
/// a profile that does not fit the number of disks.
pub fn plan(discovery: &[Assessed], choice: &Choice) -> Result<InstallPlan> {
    let mut seen = std::collections::BTreeSet::new();
    if !choice.reopen_disks.is_empty() && !choice.data_disks.is_empty() {
        return Err(refuse(
            "an old archive cannot be mixed with new data disks".into(),
        ));
    }
    if !choice.reopen_disks.is_empty() && choice.profile != ProfileChoice::Auto {
        return Err(refuse("an old archive keeps its own protection".into()));
    }
    if choice.archive_later {
        let ok = matches!(choice.path, StartPath::InstallTo { .. })
            && choice.data_disks.is_empty()
            && choice.reopen_disks.is_empty()
            && choice.profile == ProfileChoice::Auto;
        if !ok {
            return Err(refuse(
                "archive disks chosen at the first start: install the system disk only".into(),
            ));
        }
    }
    for d in choice.data_disks.iter().chain(&choice.reopen_disks) {
        if !seen.insert(d.as_str()) {
            return Err(refuse(format!("disk {d} chosen twice")));
        }
    }
    let mut steps = Vec::new();
    let mut erases = Vec::new();
    let mut members: Vec<(String, u64)> = Vec::new();
    let erase = |d: &Disk, contents: Contents| Erase {
        disk: d.name.clone(),
        model: d.model.clone(),
        size_bytes: d.size_bytes,
        plugged: d.plugged.clone(),
        contents,
    };

    let state_disk = match &choice.path {
        StartPath::InstallTo { system_disk } => {
            if seen.contains(system_disk.as_str()) {
                return Err(refuse(format!(
                    "disk {system_disk} is the system disk and a data disk"
                )));
            }
            if find(discovery, system_disk)?.disk.own_archive {
                return Err(refuse(format!(
                    "disk {system_disk} holds the archive of this system"
                )));
            }
            let later = choice.archive_later;
            let single = !later && choice.data_disks.is_empty() && choice.reopen_disks.is_empty();
            // Archive chosen later: the alp-data partition is made when the
            // disk is big enough for both, else the system alone.
            let both = later && usable_for(discovery, system_disk, Role::SystemAndData).is_ok();
            // Too small for photos too: the first start then needs another
            // disk. Refused here, before anything is erased, when none is
            // connected (else setup could never finish).
            if later && !both {
                let other = discovery.iter().any(|a| {
                    a.disk.name != *system_disk
                        && (matches!(&a.verdict, Verdict::Usable { roles, .. } if roles.contains(&Role::Data))
                            || alp_hw::inspect::blockdev::reopenable(&a.disk))
                });
                if !other {
                    return Err(refuse(format!(
                        "disk {system_disk} has no room for photos too; connect a second disk for the photos first"
                    )));
                }
            }
            let role = if single || both {
                Role::SystemAndData
            } else {
                Role::System
            };
            let (d, contents) = usable_for(discovery, system_disk, role)?;
            let layouts = if both {
                vec![Layout::System, Layout::SingleDiskData]
            } else if single {
                members.push((
                    d.name.clone(),
                    capacity::data_partition_bytes(d.size_bytes, true),
                ));
                vec![Layout::System, Layout::SingleDiskData]
            } else {
                vec![Layout::System]
            };
            steps.push(Step::Partition {
                disk: d.name.clone(),
                layouts,
            });
            erases.push(erase(d, contents));
            d.name.clone()
        }
        StartPath::KeepRunning | StartPath::FirstStart => {
            let first = choice.path == StartPath::FirstStart;
            // The disk this system started from: the stick, or on an
            // installed system its own disk. Never in the erase list.
            let stick = discovery
                .iter()
                .find(|a| {
                    a.verdict == Verdict::NotUsable(alp_hw::inspect::blockdev::Reason::BootStick)
                })
                .ok_or_else(|| {
                    refuse(if first {
                        "the disk ALP-OS started from was not found".into()
                    } else {
                        "the start stick was not found".into()
                    })
                })?;
            let state = stick
                .disk
                .partitions
                .iter()
                .find(|p| p.label == "alp-state")
                .ok_or_else(|| refuse("the start stick has no alp-state partition".into()))?;
            let none = choice.data_disks.is_empty() && choice.reopen_disks.is_empty();
            if none && !first {
                return Err(refuse("keep running needs at least one data disk".into()));
            }
            steps.push(Step::UseExistingState {
                disk: stick.disk.name.clone(),
                partition: state.name.clone(),
            });
            if none {
                // "This disk": its own alp-data partition, made by the
                // install and still empty. Never repartitioned here.
                let data = stick
                    .disk
                    .partitions
                    .iter()
                    .filter(|p| p.label == "alp-data")
                    .collect::<Vec<_>>();
                let [part] = data.as_slice() else {
                    return Err(refuse(
                        "this disk has no room kept for photos; choose another disk".into(),
                    ));
                };
                if part.mounted || !part.fstype.is_empty() {
                    return Err(refuse(format!("{} on this disk is not empty", part.name)));
                }
                steps.push(Step::UseSystemData {
                    disk: stick.disk.name.clone(),
                    partition: part.name.clone(),
                });
                members.push((stick.disk.name.clone(), part.size_bytes));
            }
            stick.disk.name.clone()
        }
    };

    for name in &choice.data_disks {
        let (d, contents) = usable_for(discovery, name, Role::Data)?;
        steps.push(Step::Partition {
            disk: d.name.clone(),
            layouts: vec![Layout::DataDisk],
        });
        erases.push(erase(d, contents));
        members.push((
            d.name.clone(),
            capacity::data_partition_bytes(d.size_bytes, false),
        ));
    }

    for name in &choice.reopen_disks {
        let a = find(discovery, name)?;
        let archive = a.verdict
            == Verdict::NotUsable(alp_hw::inspect::blockdev::Reason::AlpArchive)
            && alp_hw::inspect::blockdev::reopenable(&a.disk);
        if !archive {
            return Err(refuse(format!(
                "disk {name} is not an archive that can be opened again"
            )));
        }
        // An old archive of two disks: never erase one and open the other.
        if let StartPath::InstallTo { system_disk } = &choice.path
            && maybe_one_archive(&find(discovery, system_disk)?.disk, &a.disk)
        {
            return Err(refuse(format!(
                "disks {system_disk} and {name} may hold the same archive; install on another disk to restore it"
            )));
        }
        // Looked at before the first disk is erased.
        let at = steps
            .iter()
            .position(|s| matches!(s, Step::Partition { .. }))
            .unwrap_or(steps.len());
        steps.insert(
            at,
            Step::FindArchive {
                disk: a.disk.name.clone(),
            },
        );
        let part: u64 = a.disk.partitions.iter().map(|p| p.size_bytes).sum();
        members.push((a.disk.name.clone(), part));
    }

    if let StartPath::InstallTo { system_disk } = &choice.path {
        steps.push(Step::CopySystem {
            disk: system_disk.clone(),
        });
    }
    let pool = if choice.archive_later {
        steps.push(Step::WriteSeed {
            state_disk,
            members: Vec::new(),
            data_profile: RaidProfile::Single,
            metadata_profile: RaidProfile::Dup,
            reopen: false,
            choose: true,
        });
        None
    } else {
        let (data_profile, metadata_profile) = profiles(members.len(), choice.profile)?;
        let sizes: Vec<u64> = members.iter().map(|(_, s)| *s).collect();
        let pool = PoolSketch {
            members: members.into_iter().map(|(n, _)| n).collect(),
            data_profile,
            metadata_profile,
            usable_bytes: capacity::usable_bytes(data_profile, &sizes),
            protection: protection(data_profile),
        };
        steps.push(Step::WriteSeed {
            state_disk,
            members: pool.members.clone(),
            data_profile,
            metadata_profile,
            reopen: !choice.reopen_disks.is_empty(),
            choose: false,
        });
        Some(pool)
    };
    Ok(InstallPlan {
        choice: choice.clone(),
        steps,
        erases,
        pool,
        discovery: discovery.to_vec(),
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use alp_hw::inspect::blockdev::{Context, Limits, discover};

    const GB: u64 = 1_000_000_000;

    fn limits() -> Limits {
        Limits {
            system_and_data_bytes: 64 * GB,
            system_bytes: 32 * GB,
            data_bytes: MIN_DATA_DISK_BYTES,
        }
    }

    /// Start stick `sdc` (with `alp-state`); `sda` internal 500 GB blank;
    /// `sdb` internal 1 TB with NTFS files; `nvme0n1` Windows; `sdd` USB
    /// 20 TB blank; `sde` internal 20 TB blank.
    const HOME: &str = include_str!("../tests/fixtures/lsblk/home.json");

    #[test]
    fn keeping_the_stick_uses_only_disks_of_the_way() {
        let d = disks(HOME, Some("sdc"));
        let names = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // Live: the USB disk only; never an internal one.
        assert!(keep_running_place(&d, &names(&["sdd"]), Some(false)).is_ok());
        assert!(keep_running_place(&d, &names(&["sde"]), Some(false)).is_err());
        assert!(keep_running_place(&d, &names(&["sdd", "sde"]), Some(false)).is_err());
        // Scenario C: internal disks only.
        assert!(keep_running_place(&d, &names(&["sde"]), Some(true)).is_ok());
        assert!(keep_running_place(&d, &names(&["sdd"]), Some(true)).is_err());
        // The way must be said once a disk is to be prepared.
        assert!(keep_running_place(&d, &names(&["sdd"]), None).is_err());
        // Nothing to prepare (a restore): nothing to check.
        assert!(keep_running_place(&d, &[], None).is_ok());
    }

    fn disks(json: &str, boot: Option<&str>) -> Vec<Assessed> {
        discover(
            json,
            &Context {
                delete_os: &[],
                destroy_archive: &[],
                ours: alp_hw::inspect::blockdev::Ours::default(),
                boot_disk: boot,
                sd_cards: &[],
                limits: limits(),
            },
        )
        .expect("fixture parses")
    }

    fn home() -> Vec<Assessed> {
        disks(HOME, Some("sdc"))
    }

    fn install(system: &str, data: &[&str], profile: ProfileChoice) -> Choice {
        Choice {
            path: StartPath::InstallTo {
                system_disk: system.into(),
            },
            data_disks: data.iter().map(|s| s.to_string()).collect(),
            profile,
            reopen_disks: Vec::new(),
            archive_later: false,
        }
    }

    fn keep(data: &[&str]) -> Choice {
        Choice {
            path: StartPath::KeepRunning,
            data_disks: data.iter().map(|s| s.to_string()).collect(),
            profile: ProfileChoice::Auto,
            reopen_disks: Vec::new(),
            archive_later: false,
        }
    }

    /// `home()` with `sde` turned into a disk of an old archive.
    pub(crate) fn with_archive() -> Vec<Assessed> {
        use alp_hw::inspect::blockdev::{PartType, Partition, Reason};
        let mut l = home();
        let a = l.iter_mut().find(|a| a.disk.name == "sde").unwrap();
        a.disk.table = "gpt".into();
        a.disk.partitions = vec![Partition {
            partuuid: String::new(),
            name: "sde1".into(),
            size_bytes: 19_000 * GB,
            part_type: PartType::Gpt("0FC63DAF-8483-4772-8E79-3D69D8477DE4".into()),
            label: "alp-data".into(),
            fstype: "crypto_LUKS".into(),
            fs_label: "alp-pool".into(),
            fs_uuid: String::new(),
            boot_flag: false,
            mounted: false,
            look: None,
            archive_disks: None,
        }];
        a.verdict = Verdict::NotUsable(Reason::AlpArchive);
        l
    }

    /// Field report of the code review: an old archive of two disks, one of
    /// them chosen for ALP-OS. The other must not be opened again after it.
    #[test]
    fn half_an_old_archive_is_never_erased_for_the_other() {
        let one = |sda: (&str, &str), sde: (&str, &str)| {
            let mut l = with_archive();
            let part = l
                .iter()
                .find(|a| a.disk.name == "sde")
                .unwrap()
                .disk
                .partitions[0]
                .clone();
            for (name, (kind, uuid)) in [("sda", sda), ("sde", sde)] {
                let d = &mut l.iter_mut().find(|a| a.disk.name == name).unwrap().disk;
                let mut p = part.clone();
                p.name = format!("{name}1");
                (p.fstype, p.fs_uuid) = (kind.into(), uuid.into());
                if kind.is_empty() {
                    p.fs_label.clear();
                }
                d.partitions = vec![p];
            }
            let mut c = install("sda", &[], ProfileChoice::Auto);
            c.reopen_disks = vec!["sde".into()];
            plan(&l, &c)
        };
        let refused = [
            (("btrfs", "aa"), ("btrfs", "aa")),
            // Not known to be different ones.
            (("btrfs", ""), ("btrfs", "aa")),
            (("crypto_LUKS", "aa"), ("crypto_LUKS", "bb")),
            (("crypto_LUKS", "aa"), ("btrfs", "bb")),
        ];
        for (a, b) in refused {
            let e = one(a, b).unwrap_err().to_string();
            assert!(e.contains("may hold the same archive"), "{a:?} {b:?}: {e}");
        }
        one(("btrfs", "aa"), ("btrfs", "bb")).unwrap();
        // An ALP-OS disk whose room for photos was never used.
        one(("", ""), ("crypto_LUKS", "bb")).unwrap();
    }

    #[test]
    fn an_old_archive_is_opened_again_never_erased() {
        let l = with_archive();
        let mut c = install("sda", &[], ProfileChoice::Auto);
        c.reopen_disks = vec!["sde".into()];
        let p = plan(&l, &c).unwrap();
        assert_eq!(
            p.steps,
            vec![
                // Checked before the first disk is erased.
                Step::FindArchive { disk: "sde".into() },
                Step::Partition {
                    disk: "sda".into(),
                    layouts: vec![Layout::System]
                },
                Step::CopySystem { disk: "sda".into() },
                Step::WriteSeed {
                    state_disk: "sda".into(),
                    members: vec!["sde".into()],
                    data_profile: RaidProfile::Single,
                    metadata_profile: RaidProfile::Dup,
                    reopen: true,
                    choose: false,
                },
            ]
        );
        let erased: Vec<_> = p.erases.iter().map(|e| e.disk.as_str()).collect();
        assert_eq!(erased, ["sda"]);
        // A disk with other contents is never an archive to open.
        c.reopen_disks = vec!["sdb".into()];
        assert_eq!(code(plan(&l, &c)), CODE_REFUSED);
        // Not mixed with new data disks.
        let mut c = install("sda", &["sdd"], ProfileChoice::Auto);
        c.reopen_disks = vec!["sde".into()];
        assert_eq!(code(plan(&l, &c)), CODE_REFUSED);
    }

    #[test]
    fn a_restore_names_every_connected_disk_of_its_archive() {
        let mut l = with_archive();
        // A second disk of an archive, beside the one of the fixture.
        let mut twin = find(&l, "sde").unwrap().clone();
        twin.disk.name = "sdf".into();
        l.push(twin);
        let of = |kind: &str, l: &mut Vec<Assessed>| {
            for a in l
                .iter_mut()
                .filter(|a| ["sde", "sdf"].contains(&&*a.disk.name))
            {
                for p in &mut a.disk.partitions {
                    p.fstype = kind.into();
                }
            }
        };
        let of_disks = |disks: &[&str], missing| {
            let disks = disks.iter().map(|d| d.to_string()).collect();
            Ok(Some(WholeOld { disks, missing }))
        };
        let both = |_: &str| of_disks(&["sde", "sdf"], 0);
        let mut c = install("sda", &[], ProfileChoice::Auto);
        c.reopen_disks = vec!["sde".into()];
        of("btrfs", &mut l);
        assert_eq!(
            restore_is_whole(&l, &c, &both).unwrap_err().code,
            CODE_REFUSED
        );
        // Another archive on the other disk; a disk that cannot be read.
        restore_is_whole(&l, &c, &|_| of_disks(&["sde"], 0)).unwrap();
        assert!(restore_is_whole(&l, &c, &|_| Err("unreadable".into())).is_err());
        // R06-3: one of its disks is not there, or nobody can say: refused
        // while ALP-OS goes on a disk, which would be erased for nothing.
        let on_stick = Choice {
            path: StartPath::KeepRunning,
            ..c.clone()
        };
        for lost in [Some(1), None] {
            let whole = |_: &str| match lost {
                Some(n) => of_disks(&["sde"], n),
                None => Ok(None),
            };
            assert_eq!(
                restore_is_whole(&l, &c, &whole).unwrap_err().code,
                CODE_REFUSED
            );
            restore_is_whole(&l, &on_stick, &whole).unwrap();
        }
        // Encrypted: nobody can say that they are two archives.
        of("crypto_LUKS", &mut l);
        let never = |_: &str| -> std::result::Result<Option<WholeOld>, String> {
            panic!("an encrypted one says nothing")
        };
        assert_eq!(
            restore_is_whole(&l, &c, &never).unwrap_err().code,
            CODE_REFUSED
        );
        // R06-7: the plan that the program makes asks it.
        assert!(plan(&l, &c).is_ok());
        assert_eq!(code(checked_plan(&l, &c, &[], &never)), CODE_REFUSED);
        // From the stick its secret is asked right after the plan.
        let stick = Choice {
            path: StartPath::KeepRunning,
            ..c.clone()
        };
        restore_is_whole(&l, &stick, &never).unwrap();
        // Both chosen.
        c.reopen_disks.push("sdf".into());
        restore_is_whole(&l, &c, &never).unwrap();
        of("btrfs", &mut l);
        restore_is_whole(&l, &c, &both).unwrap();
    }

    /// G41: an installation that keeps the archive this system has open. Its
    /// two disks are in use while the plan is shown.
    fn with_own_archive() -> (Vec<Assessed>, Vec<String>) {
        let mut l = with_archive();
        let mut twin = find(&l, "sde").unwrap().clone();
        twin.disk.name = "sdf".into();
        l.push(twin);
        let mut own = Vec::new();
        for a in &mut l {
            if !["sde", "sdf"].contains(&&*a.disk.name) {
                continue;
            }
            a.verdict = Verdict::NotUsable(alp_hw::inspect::blockdev::Reason::InUse);
            (a.disk.own_archive, a.disk.mounted) = (true, true);
            for p in &mut a.disk.partitions {
                p.partuuid = format!("uuid-of-{}", a.disk.name);
                (p.fstype, p.mounted) = ("crypto_LUKS".into(), true);
                own.push(p.partuuid.to_uppercase());
            }
        }
        (l, own)
    }

    fn keeps(system: &str, own: &[&str]) -> Choice {
        let mut c = install(system, &[], ProfileChoice::Auto);
        c.reopen_disks = own.iter().map(|d| d.to_string()).collect();
        c
    }

    fn never(_: &str) -> std::result::Result<Option<WholeOld>, String> {
        panic!("this system's own record says which disks they are")
    }

    #[test]
    fn an_install_that_keeps_the_open_archive_waits_until_it_is_closed() {
        let (open, own) = with_own_archive();
        let c = keeps("sda", &["sde", "sdf"]);
        // In use: the install never starts.
        assert_eq!(code(checked_plan(&open, &c, &own, &never)), CODE_REFUSED);
        // The plan that is shown takes them as closed, and only them.
        let mut shown = open.clone();
        find_mut(&mut shown, "sdb").disk.mounted = true;
        as_if_closed(&mut shown, &c.reopen_disks);
        assert!(find(&shown, "sdb").unwrap().disk.mounted);
        let p = checked_plan(&shown, &c, &own, &never).unwrap();
        let erased: Vec<_> = p.erases.iter().map(|e| e.disk.as_str()).collect();
        assert_eq!(erased, ["sda"]);
        assert!(p.steps.iter().any(|s| matches!(s, Step::WriteSeed {
            members, reopen: true, choose: false, ..
        } if *members == ["sde", "sdf"])));
    }

    #[test]
    fn the_open_archive_is_kept_whole_or_nothing_is_installed() {
        let (mut l, own) = with_own_archive();
        as_if_closed(&mut l, &["sde".into(), "sdf".into()]);
        for part in [&["sde"][..], &["sdf"]] {
            let c = keeps("sda", part);
            assert_eq!(code(checked_plan(&l, &c, &own, &never)), CODE_REFUSED);
        }
        // One that is not connected any more.
        let left: Vec<_> = l.iter().filter(|a| a.disk.name != "sdf").cloned().collect();
        let c = keeps("sda", &["sde"]);
        assert_eq!(code(checked_plan(&left, &c, &own, &never)), CODE_REFUSED);
        // A disk of another archive beside it.
        find_mut(&mut l, "sdf").disk.own_archive = false;
        let c = keeps("sda", &["sde", "sdf"]);
        assert_eq!(code(checked_plan(&l, &c, &own[..1], &never)), CODE_REFUSED);
    }

    #[test]
    fn alp_os_never_goes_on_a_disk_of_its_own_archive() {
        let (mut l, _) = with_own_archive();
        as_if_closed(&mut l, &["sde".into(), "sdf".into()]);
        // Whatever else says that the disk can be used, and without the
        // archive in the plan.
        find_mut(&mut l, "sde").verdict = Verdict::Usable {
            roles: vec![Role::System, Role::SystemAndData],
            contents: Contents::Empty,
        };
        for c in [keeps("sde", &[]), keeps("sde", &["sdf"])] {
            let e = plan(&l, &c).unwrap_err().to_string();
            assert!(e.contains("holds the archive of this system"), "{e}");
        }
    }

    fn find_mut<'a>(l: &'a mut [Assessed], name: &str) -> &'a mut Assessed {
        l.iter_mut().find(|a| a.disk.name == name).unwrap()
    }

    fn pool(p: &InstallPlan) -> &PoolSketch {
        p.pool.as_ref().expect("a pool is planned")
    }

    fn code(r: Result<InstallPlan>) -> &'static str {
        r.expect_err("must be refused").code
    }

    fn later(system: &str) -> Choice {
        let mut c = install(system, &[], ProfileChoice::Auto);
        c.archive_later = true;
        c
    }

    fn first(data: &[&str]) -> Choice {
        Choice {
            path: StartPath::FirstStart,
            data_disks: data.iter().map(|s| s.to_string()).collect(),
            profile: ProfileChoice::Auto,
            reopen_disks: Vec::new(),
            archive_later: false,
        }
    }

    /// `home()` as seen by an installed system started from `sdc` (its
    /// mounted alp-state, and its own alp-data partition with `fstype`).
    fn installed(fstype: &str) -> Vec<Assessed> {
        use alp_hw::inspect::blockdev::{PartType, Partition};
        let mut l = home();
        let sys = l.iter_mut().find(|a| a.disk.name == "sdc").unwrap();
        sys.disk.partitions.push(Partition {
            partuuid: String::new(),
            name: "sdc8".into(),
            size_bytes: 20 * GB,
            fs_uuid: String::new(),
            part_type: PartType::Gpt("0FC63DAF-8483-4772-8E79-3D69D8477DE4".into()),
            label: "alp-data".into(),
            fstype: fstype.into(),
            fs_label: String::new(),
            boot_flag: false,
            mounted: false,
            look: None,
            archive_disks: None,
        });
        l
    }

    #[test]
    fn an_install_can_leave_the_archive_to_the_first_start() {
        let p = plan(&home(), &later("sda")).unwrap();
        assert_eq!(
            p.steps,
            vec![
                // Big enough for both: the alp-data partition is made now,
                // so "this disk" needs no repartitioning later.
                Step::Partition {
                    disk: "sda".into(),
                    layouts: vec![Layout::System, Layout::SingleDiskData]
                },
                Step::CopySystem { disk: "sda".into() },
                Step::WriteSeed {
                    state_disk: "sda".into(),
                    members: vec![],
                    data_profile: RaidProfile::Single,
                    metadata_profile: RaidProfile::Dup,
                    reopen: false,
                    choose: true,
                },
            ]
        );
        assert_eq!(p.pool, None);
        let erased: Vec<_> = p.erases.iter().map(|e| e.disk.as_str()).collect();
        assert_eq!(erased, ["sda"], "only the system disk is erased");
        // Only big enough for the system: no alp-data partition.
        let mut small = home();
        let sda = small.iter_mut().find(|a| a.disk.name == "sda").unwrap();
        sda.disk.size_bytes = 40 * GB;
        sda.verdict = Verdict::Usable {
            roles: vec![Role::System, Role::Data],
            contents: Contents::Empty,
        };
        let p = plan(&small, &later("sda")).unwrap();
        assert_eq!(
            p.steps[0],
            Step::Partition {
                disk: "sda".into(),
                layouts: vec![Layout::System]
            }
        );
        // ...but only with another disk for the photos connected: alone,
        // the first start could never finish (refused before erasing).
        let alone: Vec<_> = small
            .into_iter()
            .filter(|a| {
                a.disk.name == "sda"
                    || !matches!(&a.verdict, Verdict::Usable { roles, .. } if roles.contains(&Role::Data))
            })
            .collect();
        assert_eq!(code(plan(&alone, &later("sda"))), CODE_REFUSED);
        // Never mixed with disks chosen now, an old archive or a profile.
        let mut c = later("sda");
        c.data_disks = vec!["sde".into()];
        assert_eq!(code(plan(&home(), &c)), CODE_REFUSED);
        let mut c = later("sda");
        c.reopen_disks = vec!["sde".into()];
        assert_eq!(code(plan(&with_archive(), &c)), CODE_REFUSED);
        let mut c = later("sda");
        c.profile = ProfileChoice::Explicit(RaidProfile::Single);
        assert_eq!(code(plan(&home(), &c)), CODE_REFUSED);
        // Only an install can leave it for later.
        let mut c = keep(&["sdd"]);
        c.archive_later = true;
        assert_eq!(code(plan(&home(), &c)), CODE_REFUSED);
        // The same safety for the system disk: Windows, the stick, USB.
        for bad in ["nvme0n1", "sdc", "sdd"] {
            assert_eq!(code(plan(&home(), &later(bad))), CODE_REFUSED, "{bad}");
        }
    }

    #[test]
    fn first_start_prepares_only_the_chosen_disks() {
        let l = installed("");
        let p = plan(&l, &first(&["sde", "sdd"])).unwrap();
        assert_eq!(
            p.steps,
            vec![
                Step::UseExistingState {
                    disk: "sdc".into(),
                    partition: "sdc6".into()
                },
                Step::Partition {
                    disk: "sde".into(),
                    layouts: vec![Layout::DataDisk]
                },
                Step::Partition {
                    disk: "sdd".into(),
                    layouts: vec![Layout::DataDisk]
                },
                Step::WriteSeed {
                    state_disk: "sdc".into(),
                    members: vec!["sde".into(), "sdd".into()],
                    data_profile: RaidProfile::Raid1,
                    metadata_profile: RaidProfile::Raid1,
                    reopen: false,
                    choose: false,
                },
            ]
        );
        let erased: Vec<_> = p.erases.iter().map(|e| e.disk.as_str()).collect();
        assert_eq!(erased, ["sde", "sdd"], "the system disk is never erased");
        assert_eq!(pool(&p).protection, Protection::DiskFailure);
        // The system disk, a Windows disk and unknown disks are refused.
        for bad in ["sdc", "nvme0n1", "sdq"] {
            assert_eq!(code(plan(&l, &first(&[bad]))), CODE_REFUSED, "{bad}");
        }
        assert_eq!(code(plan(&l, &first(&["sde", "sde"]))), CODE_REFUSED);
        // A disk with files: offered with the strong warning.
        let p = plan(&l, &first(&["sdb"])).unwrap();
        assert!(p.needs_strong_warning());
        // Not without the disk it started from.
        assert_eq!(
            code(plan(&disks(HOME, None), &first(&["sde"]))),
            CODE_REFUSED
        );
    }

    #[test]
    fn windows_on_the_laptop_disk_only_after_the_wizard() {
        // Without the wizard's confirmation the Windows disk is refused.
        assert_eq!(
            code(plan(&home(), &install("nvme0n1", &[], ProfileChoice::Auto))),
            CODE_REFUSED
        );
        // Confirmed (alp-installer --delete-os nvme0n1): usable, and the
        // erase list names Windows.
        let l = discover(
            HOME,
            &Context {
                delete_os: &["nvme0n1".to_string()],
                destroy_archive: &[],
                ours: alp_hw::inspect::blockdev::Ours::default(),
                boot_disk: Some("sdc"),
                sd_cards: &[],
                limits: limits(),
            },
        )
        .unwrap();
        let p = plan(&l, &install("nvme0n1", &["sde"], ProfileChoice::Auto)).unwrap();
        let e = p.erases.iter().find(|e| e.disk == "nvme0n1").unwrap();
        match &e.contents {
            Contents::Files(lines) => assert!(lines[0].contains("Windows"), "{lines:?}"),
            Contents::Empty => panic!("Windows not named"),
        }
        assert!(p.needs_strong_warning());
        // Only that disk: the confirmation names no other.
        let l2 = discover(
            HOME,
            &Context {
                delete_os: &["sdb".to_string()],
                destroy_archive: &[],
                ours: alp_hw::inspect::blockdev::Ours::default(),
                boot_disk: Some("sdc"),
                sd_cards: &[],
                limits: limits(),
            },
        )
        .unwrap();
        assert_eq!(
            code(plan(&l2, &install("nvme0n1", &[], ProfileChoice::Auto))),
            CODE_REFUSED
        );
    }

    #[test]
    fn two_disks_copy_by_default_or_use_all_the_space() {
        use RaidProfile::*;
        // The standard: a second copy (owner 2026-12-21).
        assert_eq!(profiles(2, ProfileChoice::Auto).unwrap(), (Raid1, Raid1));
        // "Use all the space": data over both, the file system kept twice.
        assert_eq!(
            profiles(2, ProfileChoice::AllSpace).unwrap(),
            (Single, Raid1)
        );
        assert_eq!(profiles(1, ProfileChoice::Auto).unwrap(), (Single, Dup));
        assert_eq!(profiles(1, ProfileChoice::AllSpace).unwrap(), (Single, Dup));
        assert!(profiles(3, ProfileChoice::AllSpace).is_err());
        assert!(profiles(0, ProfileChoice::AllSpace).is_err());
        let l = installed("");
        let mut c = first(&["sde", "sdd"]);
        c.profile = ProfileChoice::AllSpace;
        let p = plan(&l, &c).unwrap();
        let sk = pool(&p);
        assert_eq!((sk.data_profile, sk.metadata_profile), (Single, Raid1));
        assert_eq!(sk.protection, Protection::None, "a lost disk loses files");
        let both = plan(&l, &first(&["sde", "sdd"])).unwrap();
        assert!(
            sk.usable_bytes > pool(&both).usable_bytes,
            "all the space holds more than a second copy"
        );
    }

    #[test]
    fn first_start_this_disk_uses_its_empty_data_partition() {
        let p = plan(&installed(""), &first(&[])).unwrap();
        assert_eq!(
            p.steps,
            vec![
                Step::UseExistingState {
                    disk: "sdc".into(),
                    partition: "sdc6".into()
                },
                Step::UseSystemData {
                    disk: "sdc".into(),
                    partition: "sdc8".into()
                },
                Step::WriteSeed {
                    state_disk: "sdc".into(),
                    members: vec!["sdc".into()],
                    data_profile: RaidProfile::Single,
                    metadata_profile: RaidProfile::Dup,
                    reopen: false,
                    choose: false,
                },
            ]
        );
        assert!(p.erases.is_empty(), "nothing is erased for this disk");
        assert_eq!(
            pool(&p).usable_bytes,
            capacity::usable_bytes(RaidProfile::Single, &[20 * GB])
        );
        // Already holding something (a pool begun, any file system): refused.
        for fs in ["crypto_LUKS", "btrfs", "ext4"] {
            assert_eq!(
                code(plan(&installed(fs), &first(&[]))),
                CODE_REFUSED,
                "{fs}"
            );
        }
        // No alp-data partition (a system disk too small for both).
        assert_eq!(code(plan(&home(), &first(&[]))), CODE_REFUSED);
        // The plan is made again before writing: a partition filled since
        // the person confirmed is caught.
        let p = plan(&installed(""), &first(&[])).unwrap();
        assert_eq!(
            p.recheck(&installed("ext4")).unwrap_err().code,
            CODE_CHANGED
        );
    }

    #[test]
    fn first_start_can_open_an_old_archive_instead() {
        let mut l = with_archive();
        let sys = installed("");
        l.retain(|a| a.disk.name != "sdc");
        l.push(sys.into_iter().find(|a| a.disk.name == "sdc").unwrap());
        let mut c = first(&[]);
        c.reopen_disks = vec!["sde".into()];
        let p = plan(&l, &c).unwrap();
        assert_eq!(
            p.steps,
            vec![
                Step::UseExistingState {
                    disk: "sdc".into(),
                    partition: "sdc6".into()
                },
                Step::FindArchive { disk: "sde".into() },
                Step::WriteSeed {
                    state_disk: "sdc".into(),
                    members: vec!["sde".into()],
                    data_profile: RaidProfile::Single,
                    metadata_profile: RaidProfile::Dup,
                    reopen: true,
                    choose: false,
                },
            ]
        );
        assert!(p.erases.is_empty());
        // Not mixed with new disks.
        c.data_disks = vec!["sdd".into()];
        assert_eq!(code(plan(&l, &c)), CODE_REFUSED);
    }

    #[test]
    fn single_disk_install_is_system_plus_data_with_one_copy() {
        let p = plan(&home(), &install("sda", &[], ProfileChoice::Auto)).unwrap();
        assert_eq!(
            p.steps,
            vec![
                Step::Partition {
                    disk: "sda".into(),
                    layouts: vec![Layout::System, Layout::SingleDiskData]
                },
                Step::CopySystem { disk: "sda".into() },
                Step::WriteSeed {
                    state_disk: "sda".into(),
                    members: vec!["sda".into()],
                    data_profile: RaidProfile::Single,
                    metadata_profile: RaidProfile::Dup,
                    reopen: false,
                    choose: false,
                },
            ]
        );
        assert_eq!(p.erases.len(), 1);
        assert_eq!(p.erases[0].contents, Contents::Empty);
        assert!(!p.needs_strong_warning());
        assert_eq!(pool(&p).protection, Protection::None);
        let data = capacity::data_partition_bytes(500_107_862_016, true);
        assert_eq!(pool(&p).usable_bytes, data, "the whole disk is room");
    }

    #[test]
    fn two_data_disks_are_a_mirror_and_the_system_disk_stays_out() {
        let p = plan(
            &home(),
            &install("sda", &["sde", "sdd"], ProfileChoice::Auto),
        )
        .unwrap();
        assert_eq!(
            p.steps,
            vec![
                Step::Partition {
                    disk: "sda".into(),
                    layouts: vec![Layout::System]
                },
                Step::Partition {
                    disk: "sde".into(),
                    layouts: vec![Layout::DataDisk]
                },
                Step::Partition {
                    disk: "sdd".into(),
                    layouts: vec![Layout::DataDisk]
                },
                Step::CopySystem { disk: "sda".into() },
                Step::WriteSeed {
                    state_disk: "sda".into(),
                    members: vec!["sde".into(), "sdd".into()],
                    data_profile: RaidProfile::Raid1,
                    metadata_profile: RaidProfile::Raid1,
                    reopen: false,
                    choose: false,
                },
            ]
        );
        let erased: Vec<_> = p.erases.iter().map(|e| e.disk.as_str()).collect();
        assert_eq!(erased, vec!["sda", "sde", "sdd"]);
        assert_eq!(pool(&p).protection, Protection::DiskFailure);
        // Two 20 TB disks: 20 TB minus the headers.
        assert_eq!(
            pool(&p).usable_bytes,
            capacity::data_partition_bytes(20_000_000_000_000, false)
        );
        assert_eq!(Layout::System.labels().last(), Some(&"ALP-REPORT"));
        assert_eq!(Layout::DataDisk.dir(), "data-disk");
    }

    #[test]
    fn a_disk_with_files_is_offered_with_the_strong_warning() {
        let p = plan(
            &home(),
            &install("sda", &["sdb", "sde"], ProfileChoice::Auto),
        )
        .unwrap();
        let sdb = &p.erases[1];
        assert_eq!(sdb.disk, "sdb");
        assert_eq!(
            sdb.contents,
            Contents::Files(vec!["ntfs \"Old photos\" (1 TB)".into()])
        );
        assert!(p.needs_strong_warning());
        // Mixed sizes: the mirror is as big as the smaller side.
        assert_eq!(
            pool(&p).usable_bytes,
            capacity::data_partition_bytes(1_000_204_886_016, false)
        );
    }

    #[test]
    fn keep_running_uses_only_the_sticks_state_partition() {
        let p = plan(&home(), &keep(&["sdd"])).unwrap();
        assert_eq!(
            p.steps,
            vec![
                Step::UseExistingState {
                    disk: "sdc".into(),
                    partition: "sdc6".into()
                },
                Step::Partition {
                    disk: "sdd".into(),
                    layouts: vec![Layout::DataDisk]
                },
                Step::WriteSeed {
                    state_disk: "sdc".into(),
                    members: vec!["sdd".into()],
                    data_profile: RaidProfile::Single,
                    metadata_profile: RaidProfile::Dup,
                    reopen: false,
                    choose: false,
                },
            ]
        );
        // The stick is never in the erase list.
        assert!(p.erases.iter().all(|e| e.disk != "sdc"));
        // Without data disks there is nothing to keep running for.
        assert_eq!(code(plan(&home(), &keep(&[]))), CODE_REFUSED);
        // The stick itself is never a data disk.
        assert_eq!(code(plan(&home(), &keep(&["sdc"]))), CODE_REFUSED);
    }

    /// The first setup's "Keep a second copy on another disk" (screen,
    /// owner 0.2.93): kept on the stick with two data disks, both are
    /// erased and become a mirror (RAID1 data and metadata).
    #[test]
    fn keep_running_with_two_data_disks_is_a_mirror() {
        let p = plan(&home(), &keep(&["sdd", "sde"])).unwrap();
        assert_eq!(
            p.steps.last(),
            Some(&Step::WriteSeed {
                state_disk: "sdc".into(),
                members: vec!["sdd".into(), "sde".into()],
                data_profile: RaidProfile::Raid1,
                metadata_profile: RaidProfile::Raid1,
                reopen: false,
                choose: false,
            })
        );
        let erased: Vec<_> = p.erases.iter().map(|e| e.disk.as_str()).collect();
        assert_eq!(erased, ["sdd", "sde"], "the stick is never erased");
        assert_eq!(pool(&p).protection, Protection::DiskFailure);
        // The same disk twice is not a mirror.
        assert_eq!(code(plan(&home(), &keep(&["sdd", "sdd"]))), CODE_REFUSED);
    }

    #[test]
    fn keep_running_refuses_without_a_known_stick_or_its_state() {
        // Start stick not found: no keep-running path, and no USB disk.
        assert_eq!(
            code(plan(&disks(HOME, None), &keep(&["sde"]))),
            CODE_REFUSED
        );
        // A stick without alp-state (from the shared fixtures).
        let stick = disks(
            include_str!("../../alp-hw/tests/fixtures/lsblk/boot-stick.json"),
            Some("sdb"),
        );
        assert_eq!(code(plan(&stick, &keep(&["sdc"]))), CODE_REFUSED);
    }

    #[test]
    fn unusable_and_wrong_disks_are_refused() {
        let h = home();
        let auto = ProfileChoice::Auto;
        // Windows disk, as system or data disk.
        assert_eq!(code(plan(&h, &install("nvme0n1", &[], auto))), CODE_REFUSED);
        assert_eq!(
            code(plan(&h, &install("sda", &["nvme0n1"], auto))),
            CODE_REFUSED
        );
        // The start stick.
        assert_eq!(code(plan(&h, &install("sdc", &[], auto))), CODE_REFUSED);
        assert_eq!(
            code(plan(&h, &install("sda", &["sdc"], auto))),
            CODE_REFUSED
        );
        // A USB disk cannot hold the system.
        assert_eq!(code(plan(&h, &install("sdd", &[], auto))), CODE_REFUSED);
        // Unknown disk, a disk twice, system disk also a data disk.
        assert_eq!(code(plan(&h, &install("sdq", &[], auto))), CODE_REFUSED);
        assert_eq!(
            code(plan(&h, &install("sda", &["sde", "sde"], auto))),
            CODE_REFUSED
        );
        assert_eq!(
            code(plan(&h, &install("sda", &["sda"], auto))),
            CODE_REFUSED
        );
    }

    #[test]
    fn explicit_profiles_must_fit_the_number_of_disks() {
        let h = home();
        let ex = ProfileChoice::Explicit;
        let p = plan(&h, &install("sda", &[], ex(RaidProfile::Single))).unwrap();
        assert_eq!(
            (pool(&p).data_profile, pool(&p).metadata_profile),
            (RaidProfile::Single, RaidProfile::Dup)
        );
        assert_eq!(pool(&p).protection, Protection::None);
        assert_eq!(
            code(plan(&h, &install("sda", &[], ex(RaidProfile::Raid1)))),
            CODE_REFUSED
        );
        assert_eq!(
            code(plan(
                &h,
                &install("sda", &["sde", "sdd"], ex(RaidProfile::Raid1c3))
            )),
            CODE_REFUSED
        );
        assert_eq!(
            code(plan(
                &h,
                &install("sda", &["sde", "sdd"], ex(RaidProfile::Single))
            )),
            CODE_REFUSED
        );
        let p = plan(
            &h,
            &install("sda", &["sdb", "sdd", "sde"], ex(RaidProfile::Raid1c3)),
        )
        .unwrap();
        assert_eq!(pool(&p).data_profile, RaidProfile::Raid1c3);
        assert_eq!(
            code(plan(
                &h,
                &install("sda", &["sdb", "sdd", "sde"], ex(RaidProfile::Raid10))
            )),
            CODE_REFUSED
        );
    }

    #[test]
    fn recheck_refuses_any_change() {
        let p = plan(
            &home(),
            &install("sda", &["sde", "sdd"], ProfileChoice::Auto),
        )
        .unwrap();
        assert!(p.recheck(&home()).is_ok());

        // A disk unplugged.
        let mut fresh = home();
        fresh.retain(|a| a.disk.name != "sdd");
        assert_eq!(p.recheck(&fresh).unwrap_err().code, CODE_CHANGED);

        // Same names, but a disk of another size answers as sde.
        let mut fresh = home();
        let sde = fresh.iter_mut().find(|a| a.disk.name == "sde").unwrap();
        sde.disk.size_bytes -= 1;
        assert_eq!(p.recheck(&fresh).unwrap_err().code, CODE_CHANGED);

        // Something got written to a disk the user saw as empty.
        let mut fresh = home();
        let sda = fresh.iter_mut().find(|a| a.disk.name == "sda").unwrap();
        sda.disk.table = "gpt".into();
        assert_eq!(p.recheck(&fresh).unwrap_err().code, CODE_CHANGED);

        // What the read-only look found changed (ADR 0064): empty when the
        // person saw the list, files now.
        let with_look = |look| {
            use alp_hw::inspect::blockdev::{PartType, Partition};
            let mut l = home();
            let sdd = l.iter_mut().find(|a| a.disk.name == "sdd").unwrap();
            sdd.disk.partitions.push(Partition {
                partuuid: String::new(),
                name: "sdd1".into(),
                size_bytes: GB,
                fs_uuid: String::new(),
                part_type: PartType::Unknown,
                label: String::new(),
                fstype: "ntfs".into(),
                fs_label: String::new(),
                boot_flag: false,
                mounted: false,
                look,
                archive_disks: None,
            });
            l
        };
        use alp_hw::inspect::blockdev::Look;
        assert!(
            same_discovery(&with_look(Some(Look::Empty)), &with_look(Some(Look::Empty))).is_ok()
        );
        assert_eq!(
            same_discovery(&with_look(Some(Look::Empty)), &with_look(Some(Look::Files)))
                .unwrap_err()
                .code,
            CODE_CHANGED
        );

        // A new disk plugged in.
        let mut fresh = home();
        fresh.push(fresh[0].clone());
        fresh.last_mut().unwrap().disk.name = "sdf".into();
        assert_eq!(p.recheck(&fresh).unwrap_err().code, CODE_CHANGED);
    }
}
