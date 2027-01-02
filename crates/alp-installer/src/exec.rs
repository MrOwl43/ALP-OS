// SPDX-License-Identifier: AGPL-3.0-or-later
//! Carries out an [`InstallPlan`] step by step (plan
//! `docs/plans/0.2.8-installer.md`, "Executor").
//!
//! Safety rules, in the order they apply:
//! 1. Nothing is written before the preflight: a fresh discovery must pass
//!    [`InstallPlan::recheck`], every disk the plan uses must have the same
//!    `/dev/disk/by-id` name, serial and size as when the user confirmed,
//!    the seed must be buildable, and what is copied from the start stick
//!    must be there (its start file: `find_start_files`). The disk's
//!    identity is read once more right before it is erased: another disk
//!    may have its name by then.
//! 2. Every device path passed to a program belongs to a disk in the plan's
//!    erase list; anything else is a safety stop (`ALP-INST-408`). Two
//!    exceptions, both on the start stick and never written: its ESP and
//!    `alp-boot`, mounted read-only to copy the running start file, and
//!    (keep-running only) its own mounted `alp-state`.
//! 3. Programs and arguments are fixed lists built here from the plan;
//!    disk names come from the discovery, never from typed text.
//! 4. Every step reports progress; every failure stops at once with an
//!    `ALP-INST-*` code and the step that failed. Disks not in the plan are
//!    never named in any command, so they stay untouched.
//!
//! Pool creation (LUKS2, Btrfs) is not done here: first boot does it from
//! the seed (`firstboot-seed.md`; stream B's `StorageBackend::create_pool`).

use std::collections::BTreeSet;

use alp_core::firstboot::{FirstbootSeed, SEED_FORMAT_VERSION, SeedMember};
use alp_hw::inspect::blockdev::{Assessed, Context, Limits, Ours, PartType, discover_looked};
use alp_hw::{DiskId, PoolMember, PoolPlan};
use serde_json::Value;

use crate::older_mac::{self, Need};
use crate::plan::{InstallPlan, Step};
use crate::run::{Runner, probe_signatures};
use crate::seed;

/// Two discoveries differ, or a disk's identity changed.
pub const CODE_CHANGED: &str = crate::plan::CODE_CHANGED;
/// The disk list could not be read.
pub const CODE_DISK_LIST: &str = alp_hw::inspect::blockdev::CODE_DISK_LIST;
/// A disk in the plan has no stable `/dev/disk/by-id` name.
pub const CODE_NO_IDENTITY: &str = "ALP-INST-403";
/// Partitioning a disk failed.
pub const CODE_PARTITION: &str = "ALP-INST-404";
/// Copying the system failed, after the disks were erased.
pub const CODE_COPY: &str = "ALP-INST-405";
/// The start stick lacks what the install copies; nothing was erased.
pub const CODE_STICK: &str = "ALP-INST-411";
/// Two connected disks hold the running system and nothing says which one
/// started; nothing was erased.
pub const CODE_UNCLEAR: &str = "ALP-INST-412";
/// How long to wait for an update action on the start stick (marking a
/// start good, a check) to end; as long as marking a start good waits.
const UPDATE_WAIT: std::time::Duration = std::time::Duration::from_secs(240);
/// Writing the first-boot seed failed.
pub const CODE_SEED: &str = "ALP-INST-406";
/// ESP label while an install runs (see `alp_hw::inspect::blockdev`).
pub const UNFINISHED_LABEL: &str = alp_hw::inspect::blockdev::UNFINISHED_LABEL;
/// This installer cannot finish an install yet (the pool plan digest of
/// block 4 is missing).
pub const CODE_NOT_READY: &str = "ALP-INST-407";
/// Internal safety stop: a command would have named a disk outside the plan.
pub const CODE_SAFETY: &str = "ALP-INST-408";

/// `lsblk` columns for the disk list (`blockdev` reads these).
pub const LSBLK_LIST_ARGS: &[&str] = &[
    "--json",
    "--bytes",
    "--tree",
    "--output",
    alp_hw::inspect::blockdev::LIST_COLUMNS,
];
/// `lsblk` columns for disk identities (checked on util-linux 2.39.3:
/// the JSON key is `id-link`).
pub const LSBLK_ID_ARGS: &[&str] = &[
    "--json",
    "--bytes",
    "--nodeps",
    "--output",
    "NAME,ID-LINK,SERIAL,SIZE",
];

/// Where things are on the installer image and what goes into the seed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecConfig {
    /// `image/install-layout/` as shipped in the installer image.
    pub layout_dir: String,
    /// Empty directory the new `alp-state` is mounted on to write the seed.
    pub mount_dir: String,
    /// Empty directory the new ESP is mounted on.
    pub esp_dir: String,
    /// Empty directory the start stick's ESP, then its `alp-boot`, is
    /// mounted on, read-only.
    pub stick_esp_dir: String,
    /// Held while the start stick is mounted: updates mount its `alp-boot`
    /// read-write (`alp_live::update`).
    pub update_lock: String,
    /// The running version (`IMAGE_VERSION` in `/etc/os-release`); names
    /// the start file on the new ESP.
    pub image_version: String,
    /// `roothash=` of the running system (`/proc/cmdline`): picks the
    /// running start file when the stick has several.
    pub roothash: Option<String>,
    /// `/proc/cmdline` of the running system and the maker of the computer:
    /// whether it starts through the entry for older Macs.
    pub cmdline: String,
    pub vendor: String,
    /// `alp-state` of the running system (keep-running path):
    /// `alp_core::state::STATE_ROOT`.
    pub running_state_root: String,
    /// Kernel name of the start stick (from `alp_hw::inspect`).
    pub boot_disk: Option<String>,
    /// Kernel names of the memory cards (from `alp_hw::inspect::sd_cards`).
    pub sd_cards: Vec<String>,
    pub limits: Limits,
    pub installer_version: String,
    pub profile: String,
    /// When the user confirmed (RFC 3339, UTC).
    pub confirmed_at: String,
    /// The disks with Windows or macOS confirmed in the delete wizard
    /// (`--delete-os`); the fresh discovery before writing must see them the
    /// same way the plan did.
    pub delete_os: Vec<String>,
    /// The old archive disks confirmed for destroying (`--destroy-archive`).
    pub destroy_archive: Vec<String>,
    /// `/sys` of the running system: which disks are in use now.
    pub sys_dir: String,
    /// Partition UUIDs of the archive this system has on record
    /// (`alp_live::pool::record`).
    pub archive_parts: Vec<String>,
}

impl ExecConfig {
    /// The installer image's paths (stream A ships the trees there).
    pub fn image_defaults(
        boot_disk: Option<String>,
        sd_cards: Vec<String>,
        limits: Limits,
    ) -> Self {
        Self {
            layout_dir: "/usr/lib/alp/install-layout".into(),
            mount_dir: "/run/alp-installer/state".into(),
            esp_dir: "/run/alp-installer/esp".into(),
            stick_esp_dir: "/run/alp-installer/stick-esp".into(),
            update_lock: alp_live::update::LOCK.into(),
            image_version: String::new(),
            roothash: None,
            cmdline: String::new(),
            vendor: String::new(),
            running_state_root: alp_core::state::STATE_ROOT.into(),
            boot_disk,
            sd_cards,
            limits,
            installer_version: env!("CARGO_PKG_VERSION").into(),
            profile: "generic-x86_64".into(),
            confirmed_at: String::new(),
            delete_os: Vec::new(),
            destroy_archive: Vec::new(),
            sys_dir: "/sys".into(),
            archive_parts: Vec::new(),
        }
    }
}

/// A disk's stable identity, read with [`LSBLK_ID_ARGS`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub name: String,
    /// `/dev/disk/by-id` name (`ID-LINK`); empty when the disk has none.
    pub by_id: String,
    pub serial: Option<String>,
    pub size_bytes: u64,
}

/// Identities from [`LSBLK_ID_ARGS`] output.
pub fn parse_identities(json: &str) -> Result<Vec<Identity>, String> {
    let v: Value = serde_json::from_str(json).map_err(|e| format!("lsblk JSON: {e}"))?;
    let list = v
        .get("blockdevices")
        .and_then(Value::as_array)
        .ok_or("lsblk JSON has no blockdevices array")?;
    let text = |d: &Value, k: &str| {
        d.get(k)
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string()
    };
    Ok(list
        .iter()
        .map(|d| Identity {
            name: text(d, "name"),
            by_id: text(d, "id-link"),
            serial: Some(text(d, "serial")).filter(|s| !s.is_empty()),
            size_bytes: d.get("size").and_then(Value::as_u64).unwrap_or(0),
        })
        .collect())
}

/// A partition read back after partitioning.
#[derive(Debug, Clone, PartialEq, Eq)]
struct NewPartition {
    name: String,
    partuuid: String,
    label: String,
}

fn parse_partitions(json: &str) -> Result<Vec<NewPartition>, String> {
    let v: Value = serde_json::from_str(json).map_err(|e| format!("lsblk JSON: {e}"))?;
    let disk = v
        .get("blockdevices")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .ok_or("lsblk JSON has no disk")?;
    let text = |d: &Value, k: &str| {
        d.get(k)
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string()
    };
    Ok(disk
        .get("children")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .map(|p| NewPartition {
            name: text(p, "name"),
            partuuid: text(p, "partuuid").to_ascii_lowercase(),
            label: text(p, "partlabel"),
        })
        .collect())
}

/// Computes the pool plan digest (`alp_hw::PlanDigest`, block 4).
pub trait Digester {
    /// False until block 4 implements the digest; then the installer
    /// refuses before writing anything (`ALP-INST-407`).
    fn ready(&self) -> bool;
    fn digest(&self, plan: &PoolPlan) -> [u8; 32];
}

/// The contract implementation: `alp_hw::PlanDigest for PoolPlan`, the
/// one first boot also uses.
#[derive(Debug, Default)]
pub struct ContractDigest;

impl Digester for ContractDigest {
    fn ready(&self) -> bool {
        true
    }
    fn digest(&self, plan: &PoolPlan) -> [u8; 32] {
        alp_hw::PlanDigest::plan_digest(plan)
    }
}

/// Progress for the Installing screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Progress {
    /// 0 for the preflight, then the 1-based plan step.
    pub step: usize,
    pub steps: usize,
    pub percent: u8,
    /// Translation key of `message`.
    pub key: &'static str,
    /// Plain English fallback.
    pub message: String,
}

/// Why the install stopped. Nothing after `step` ran.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecError {
    pub code: &'static str,
    /// 0: preflight (nothing written); otherwise the 1-based plan step.
    pub step: usize,
    /// Technician detail (program, exit status, last lines of its errors).
    pub detail: String,
}

/// Last lines of a program's error output, for technician detail.
fn tail(s: &str) -> String {
    let lines: Vec<&str> = s.lines().rev().take(5).collect();
    lines.into_iter().rev().collect::<Vec<_>>().join(" | ")
}

struct Exec<'a> {
    plan: &'a InstallPlan,
    cfg: &'a ExecConfig,
    runner: &'a mut dyn Runner,
    progress: &'a mut dyn FnMut(Progress),
    step: usize,
}

impl Exec<'_> {
    fn fail(&self, code: &'static str, detail: String) -> ExecError {
        ExecError {
            code,
            step: self.step,
            detail,
        }
    }

    fn say(&mut self, key: &'static str, message: String) {
        let steps = self.plan.steps.len();
        let percent = if key == "install.done" {
            100
        } else {
            u8::try_from(self.step * 100 / (steps + 1)).unwrap_or(100)
        };
        (self.progress)(Progress {
            step: self.step,
            steps,
            percent,
            key,
            message,
        });
    }

    /// `/dev/<disk>` for a disk the plan erases; anything else stops.
    fn dev(&self, disk: &str) -> Result<String, ExecError> {
        if self.plan.erases.iter().any(|e| e.disk == disk) {
            Ok(format!("/dev/{disk}"))
        } else {
            Err(self.fail(
                CODE_SAFETY,
                format!("refused to name /dev/{disk}: not in the erase list"),
            ))
        }
    }

    /// The same disk by its `/dev/disk/by-id` name: a disk plugged in after
    /// the last check can take over `/dev/sdX`, never this one.
    fn by_id(&self, disk: &str, confirmed: &[Identity]) -> Result<String, ExecError> {
        self.dev(disk)?;
        confirmed
            .iter()
            .find(|i| i.name == disk)
            .map(|i| i.by_id.as_str())
            .filter(|id| !id.is_empty() && !id.contains('/') && !id.starts_with('.'))
            .map(|id| format!("/dev/disk/by-id/{id}"))
            .ok_or_else(|| self.fail(CODE_NO_IDENTITY, format!("disk {disk} has no by-id name")))
    }

    /// The disk now called `name` is the one the user confirmed.
    fn same_disk(
        &self,
        name: &str,
        confirmed: &[Identity],
        now: &[Identity],
    ) -> Result<(), ExecError> {
        let then = confirmed.iter().find(|i| i.name == name);
        let now = now.iter().find(|i| i.name == name);
        match (then, now) {
            (Some(t), _) if t.by_id.is_empty() => {
                Err(self.fail(CODE_NO_IDENTITY, format!("disk {name} has no by-id name")))
            }
            (None, _) => Err(self.fail(
                CODE_NO_IDENTITY,
                format!("disk {name} was not identified at confirmation"),
            )),
            // Two sizes that could not be read are not the same size.
            (Some(t), Some(n)) if t == n && t.size_bytes > 0 => Ok(()),
            (Some(t), n) => Err(self.fail(
                CODE_CHANGED,
                format!(
                    "disk {name} was {:?}, now {:?}",
                    t.by_id,
                    n.map(|n| &n.by_id)
                ),
            )),
        }
    }

    /// No other connected disk answers to the same identity. Some USB boxes
    /// all carry one serial number: pulling one of them would hand its name
    /// to the other in the moment before a disk is written by that name.
    fn no_twin(&self, name: &str, now: &[Identity]) -> Result<(), ExecError> {
        let Some(own) = now.iter().find(|i| i.name == name) else {
            return Ok(());
        };
        let twin = now.iter().filter(|i| i.name != name).find(|i| {
            i.by_id == own.by_id
                || (i.serial.is_some() && i.serial == own.serial && i.size_bytes == own.size_bytes)
        });
        match twin {
            Some(t) => Err(self.fail(
                CODE_NO_IDENTITY,
                format!(
                    "disks {name} and {} cannot be told apart: unplug one of them",
                    t.name
                ),
            )),
            None => Ok(()),
        }
    }

    /// The seed is written below [`ExecConfig::running_state_root`], and
    /// that must be the file system of the partition the plan names: the
    /// stick of a second ALP-OS has an `alp-state` too (K021-03).
    fn running_state_on(&mut self, partition: &str) -> Result<(), ExecError> {
        let root = &self.cfg.running_state_root;
        match self.runner.is_on(root, &format!("/dev/{partition}")) {
            Ok(true) => Ok(()),
            Ok(false) => Err(self.fail(CODE_SEED, format!("{root} is not on {partition}"))),
            Err(e) => Err(self.fail(CODE_SEED, format!("{root} on {partition}: {e}"))),
        }
    }

    /// Nothing uses the disk at the moment it is erased (a mirror's second
    /// disk shows no mount point). `sure` is the name it is written by.
    fn not_in_use(&mut self, name: &str, sure: &str) -> Result<(), ExecError> {
        if alp_hw::inspect::in_use::busy(std::path::Path::new(&self.cfg.sys_dir), name) {
            return Err(self.fail(CODE_CHANGED, format!("disk {name} is in use")));
        }
        self.runner
            .free(sure)
            .map_err(|e| self.fail(CODE_CHANGED, format!("disk {name} is in use: {e}")))
    }

    /// Runs a fixed command; a failure to start or a non-zero exit is
    /// `code`.
    fn run(
        &mut self,
        code: &'static str,
        program: &str,
        args: &[String],
        stdin: Option<&[u8]>,
    ) -> Result<String, ExecError> {
        match self.runner.run(program, args, stdin) {
            Ok(o) if o.ok() => Ok(o.stdout),
            Ok(o) => Err(self.fail(
                code,
                format!("{program} exited with {:?}: {}", o.status, tail(&o.stderr)),
            )),
            Err(e) => Err(self.fail(code, format!("{program} could not start: {e}"))),
        }
    }
}

fn owned(args: &[&str]) -> Vec<String> {
    args.iter().map(|s| (*s).to_string()).collect()
}

/// Carries out `plan`. `confirmed` are the disk identities read when the
/// user confirmed (same [`LSBLK_ID_ARGS`]). Stops at the first failure.
pub fn execute(
    plan: &InstallPlan,
    confirmed: &[Identity],
    cfg: &ExecConfig,
    runner: &mut dyn Runner,
    digester: &dyn Digester,
    progress: &mut dyn FnMut(Progress),
) -> Result<(), ExecError> {
    let mut x = Exec {
        plan,
        cfg,
        runner,
        progress,
        step: 0,
    };

    // ---- preflight: nothing is written before this passes.
    x.say("install.check", "Checking the disks again…".into());
    if !digester.ready() {
        return Err(x.fail(
            CODE_NOT_READY,
            "pool plan digest (alp_hw::PlanDigest for PoolPlan, block 4) not implemented".into(),
        ));
    }
    let start = if plan
        .steps
        .iter()
        .any(|s| matches!(s, Step::CopySystem { .. }))
    {
        let seen = disks_now(&mut x)?;
        Some(find_start_files(&mut x, &seen).map_err(|e| ExecError {
            code: CODE_STICK,
            ..e
        })?)
    } else {
        None
    };
    // After the search, which may be slow: nothing slow may stand between
    // this check of the disks and the first erase.
    let fresh = disks_now(&mut x)?;
    plan.recheck(&fresh).map_err(|e| x.fail(e.code, e.detail))?;
    let ids_json = x.run(CODE_DISK_LIST, "lsblk", &owned(LSBLK_ID_ARGS), None)?;
    let ids = parse_identities(&ids_json).map_err(|e| x.fail(CODE_DISK_LIST, e))?;
    let mut used: Vec<&str> = plan.erases.iter().map(|e| e.disk.as_str()).collect();
    if let Some(Step::UseExistingState { disk, .. }) = plan.steps.first() {
        used.push(disk);
    }
    // An old archive is found again by the same identity (`seed_check`).
    used.extend(plan.choice.reopen_disks.iter().map(String::as_str));
    for name in &used {
        x.same_disk(name, confirmed, &ids)?;
        x.no_twin(name, &ids)?;
    }

    // ---- the steps.
    let mut parts: Vec<(String, Vec<NewPartition>)> = Vec::new();
    for (i, step) in plan.steps.iter().enumerate() {
        x.step = i + 1;
        match step {
            Step::Partition { disk, layouts } => {
                let dev = x.dev(disk)?;
                // Again right before each disk is erased: writing the disk
                // before it takes minutes, and a disk unplugged meanwhile
                // hands its kernel name to the next one plugged in.
                // Asked by the name the disk is written by below: two disks that
                // say the same serial share one such name, and then this stops.
                let sure = x.by_id(disk, confirmed)?;
                let mut args = owned(LSBLK_ID_ARGS);
                args.push(sure.clone());
                let now = x.run(CODE_CHANGED, "lsblk", &args, None)?;
                let now = parse_identities(&now).map_err(|e| x.fail(CODE_CHANGED, e))?;
                x.same_disk(disk, confirmed, &now)?;
                x.not_in_use(disk, &sure)?;
                let model = plan
                    .erases
                    .iter()
                    .find(|e| e.disk == *disk)
                    .map(|e| e.model.clone())
                    .unwrap_or_default();
                x.say("install.partition", format!("Preparing the disk {model}…"));
                let mut args = owned(&[
                    "--dry-run=no",
                    "--no-pager",
                    "--empty=force",
                    "--seed=random",
                ]);
                for l in layouts {
                    args.push(format!("--definitions={}/{}", cfg.layout_dir, l.dir()));
                }
                args.push(sure.clone());
                x.run(CODE_PARTITION, "systemd-repart", &args, None)?;
                x.run(
                    CODE_PARTITION,
                    "udevadm",
                    &owned(&["settle", "--timeout=30"]),
                    None,
                )?;
                let out = x.run(
                    CODE_PARTITION,
                    "lsblk",
                    // By the name it was written by, as above.
                    &owned(&["--json", "--output", "NAME,PARTUUID,PARTLABEL", &sure]),
                    None,
                )?;
                let got = parse_partitions(&out).map_err(|e| x.fail(CODE_PARTITION, e))?;
                let want: Vec<&str> = layouts
                    .iter()
                    .flat_map(|l| l.labels().iter().copied())
                    .collect();
                let labels: Vec<&str> = got.iter().map(|p| p.label.as_str()).collect();
                let as_wanted = labels.len() == want.len()
                    && want
                        .iter()
                        .zip(&labels)
                        .all(|(w, l)| label_matches(w, l, &cfg.image_version));
                if !as_wanted || got.iter().any(|p| p.partuuid.is_empty()) {
                    return Err(x.fail(
                        CODE_PARTITION,
                        format!("{dev}: partitions {labels:?}, expected {want:?}"),
                    ));
                }
                parts.push((disk.clone(), got));
                // Every partition UUID must be new and unique: pool members
                // are found by it (repart's --seed=random, VERIFY).
                let mut seen = BTreeSet::new();
                if !parts
                    .iter()
                    .flat_map(|(_, p)| p)
                    .all(|p| seen.insert(p.partuuid.clone()))
                {
                    return Err(x.fail(CODE_PARTITION, "two partitions got the same UUID".into()));
                }
            }
            Step::CopySystem { disk } => {
                x.say("install.copy", "Making the disk start ALP-OS…".into());
                let esp = parts
                    .iter()
                    .find(|(d, _)| d == disk)
                    .and_then(|(_, p)| p.iter().find(|p| p.label == UNFINISHED_LABEL))
                    .map(|p| format!("/dev/disk/by-partuuid/{}", p.partuuid))
                    .ok_or_else(|| x.fail(CODE_COPY, format!("no esp partition on {disk}")))?;
                verify_copy(&mut x, disk, confirmed, &parts)?;
                let start = start
                    .as_ref()
                    .ok_or_else(|| x.fail(CODE_COPY, "no start file was found".into()))?;
                install_start_files(&mut x, &esp, start)?;
            }
            Step::UseExistingState { disk, partition } => {
                x.say("install.state", "Using the USB stick's own storage…".into());
                let ok = fresh.iter().any(|a| {
                    a.disk.name == *disk
                        && a.disk
                            .partitions
                            .iter()
                            .any(|p| p.name == *partition && p.label == "alp-state" && p.mounted)
                });
                if !ok {
                    return Err(x.fail(
                        CODE_SEED,
                        format!("{partition} on {disk} is not the mounted alp-state"),
                    ));
                }
                x.running_state_on(partition)?;
            }
            Step::FindArchive { disk } => {
                // Nothing is written: the old archive's alp-data partition
                // UUID goes into the seed (docs/plans/0.2.8-reopen-archive.md).
                let dev = format!("/dev/{disk}");
                let out = x.run(
                    CODE_SEED,
                    "lsblk",
                    &owned(&["--json", "--output", "NAME,PARTUUID,PARTLABEL", &dev]),
                    None,
                )?;
                let got = parse_partitions(&out).map_err(|e| x.fail(CODE_SEED, e))?;
                if got.is_empty()
                    || got
                        .iter()
                        .any(|p| p.label != "alp-data" || p.partuuid.is_empty())
                {
                    return Err(x.fail(CODE_SEED, format!("{dev} is not an archive disk")));
                }
                parts.push((disk.clone(), got));
            }
            Step::UseSystemData { disk, partition } => {
                // Nothing is written: the running disk's own empty
                // alp-data partition goes into the seed (ADR 0032). Only
                // that partition is kept, so nothing else on this disk is
                // ever named again (the ESP relabel below skips it).
                let dev = format!("/dev/{disk}");
                let out = x.run(
                    CODE_SEED,
                    "lsblk",
                    &owned(&["--json", "--output", "NAME,PARTUUID,PARTLABEL", &dev]),
                    None,
                )?;
                let got = parse_partitions(&out).map_err(|e| x.fail(CODE_SEED, e))?;
                let mine: Vec<NewPartition> =
                    got.into_iter().filter(|p| p.name == *partition).collect();
                match mine.as_slice() {
                    [p] if p.label == "alp-data" && !p.partuuid.is_empty() => {}
                    _ => {
                        return Err(x.fail(
                            CODE_SEED,
                            format!("{partition} on {dev} is not its alp-data partition"),
                        ));
                    }
                }
                parts.push((disk.clone(), mine));
            }
            Step::WriteSeed {
                choose: true,
                state_disk,
                ..
            } => {
                x.say(
                    "install.seed",
                    "Saving your choices for the first start…".into(),
                );
                // Only "the archive is chosen at the first start"; no
                // disk, no plan (ADR 0032). Always a new alp-state.
                let text = seed::to_toml(&FirstbootSeed::choose(
                    cfg.installer_version.clone(),
                    cfg.profile.clone(),
                    "standard".into(),
                    cfg.confirmed_at.clone(),
                ));
                let Some(uuid) = part_of_new(&parts, state_disk, "alp-state")
                    .filter(|_| plan.erases.iter().any(|e| e.disk == *state_disk))
                else {
                    return Err(x.fail(
                        CODE_SEED,
                        format!("no new alp-state partition on {state_disk}"),
                    ));
                };
                write_seed_new_state(&mut x, &uuid, &text)?;
            }
            Step::WriteSeed {
                choose: false,
                state_disk,
                members,
                data_profile,
                metadata_profile,
                reopen,
            } => {
                x.say(
                    "install.seed",
                    "Saving your choices for the first start…".into(),
                );
                let Some(sketch) = plan.pool.as_ref() else {
                    return Err(x.fail(CODE_SEED, "no pool in the plan".into()));
                };
                let part_of = |disk: &str, label: &str| part_of_new(&parts, disk, label);
                let mut seed_members = Vec::new();
                let mut pool_members = Vec::new();
                for m in members {
                    let id = ids.iter().find(|i| i.name == *m);
                    let (Some(id), Some(uuid)) = (id, part_of(m, "alp-data")) else {
                        return Err(x.fail(CODE_SEED, format!("no alp-data partition on {m}")));
                    };
                    seed_members.push(SeedMember {
                        by_id: id.by_id.clone(),
                        serial: id.serial.clone(),
                        size_bytes: id.size_bytes,
                        partition_uuid: uuid.clone(),
                    });
                    pool_members.push(PoolMember::ExistingPartition {
                        disk: DiskId(id.by_id.clone()),
                        partition_uuid: uuid,
                    });
                }
                let pool = PoolPlan {
                    members: pool_members,
                    data_profile: *data_profile,
                    metadata_profile: *metadata_profile,
                    usable_bytes: sketch.usable_bytes,
                    protection: sketch.protection,
                };
                let text = seed::to_toml(&FirstbootSeed {
                    format_version: SEED_FORMAT_VERSION,
                    installer_version: cfg.installer_version.clone(),
                    profile: cfg.profile.clone(),
                    protection_tier: "standard".into(),
                    members: seed_members,
                    data_profile: pool.data_profile,
                    metadata_profile: pool.metadata_profile,
                    usable_bytes: pool.usable_bytes,
                    protection: pool.protection,
                    confirmed_at: cfg.confirmed_at.clone(),
                    plan_digest: digester.digest(&pool),
                    reopen: *reopen,
                    choose_archive: false,
                });
                if plan.erases.iter().any(|e| e.disk == *state_disk) {
                    let Some(uuid) = part_of(state_disk, "alp-state") else {
                        return Err(
                            x.fail(CODE_SEED, format!("no alp-state partition on {state_disk}"))
                        );
                    };
                    write_seed_new_state(&mut x, &uuid, &text)?;
                } else {
                    // The running alp-state (keep-running, first start):
                    // written beside the file and renamed over it, so a
                    // power cut leaves the old seed or the new one, never
                    // half of one (the first start's "choose" seed is
                    // replaced here).
                    let root = std::path::Path::new(&cfg.running_state_root);
                    let file = alp_core::state::paths_under(root, root, root).firstboot_seed;
                    let file = file.to_string_lossy().into_owned();
                    let tmp = format!("{file}.new");
                    x.run(
                        CODE_SEED,
                        "install",
                        &owned(&["-m", "0600", "/dev/stdin", &tmp]),
                        Some(text.as_bytes()),
                    )?;
                    x.run(CODE_SEED, "sync", &owned(&["-f", &tmp]), None)?;
                    x.run(CODE_SEED, "mv", &owned(&["-f", "-T", &tmp, &file]), None)?;
                    x.run(CODE_SEED, "sync", &owned(&["-f", &file]), None)?;
                }
            }
        }
    }
    // Everything is written: the ESP gets its contract label. Until here it
    // carries the "install not finished" mark, which repart writes with the
    // partition table (layout 10-esp.conf), so a failed or cut install can be
    // erased again (alp_hw blockdev: unfinished_install).
    for (disk, got) in &parts {
        if let Some(n) = got.iter().position(|p| p.label == UNFINISHED_LABEL) {
            let sure = x.by_id(disk, confirmed)?;
            x.run(
                CODE_SEED,
                "sfdisk",
                &owned(&["--part-label", &sure, &(n + 1).to_string(), "esp"]),
                None,
            )?;
            // The first restart goes to this disk, also with the stick still
            // in. The install is finished either way.
            let sys = std::path::Path::new(&x.cfg.sys_dir);
            let (order, next) = crate::firmware::start_next(sys, &got[n].partuuid);
            eprintln!("start entry of {disk}: {order:?}, for the next start: {next:?}");
        }
    }
    x.step = plan.steps.len();
    x.say("install.done", "ALP-OS is installed.".into());
    Ok(())
}

/// The connected disks now, with the same looks inside as the list the
/// person confirmed (`main`), or the contents would differ.
fn disks_now(x: &mut Exec<'_>) -> Result<Vec<Assessed>, ExecError> {
    // Before the list, so that a partition another run is looking at does not
    // read as in use. No look at all without the lock.
    let guard = if cfg!(test) {
        None
    } else {
        crate::look::lock()
    };
    let list = x.run(CODE_DISK_LIST, "lsblk", &owned(LSBLK_LIST_ARGS), None)?;
    let cfg = x.cfg;
    let ctx = Context {
        delete_os: &cfg.delete_os,
        destroy_archive: &cfg.destroy_archive,
        ours: Ours {
            sys: Some(std::path::Path::new(&cfg.sys_dir)),
            archive_parts: &cfg.archive_parts,
        },
        boot_disk: cfg.boot_disk.as_deref(),
        sd_cards: &cfg.sd_cards,
        limits: cfg.limits,
    };
    let seen = {
        let runner = std::cell::RefCell::new(&mut *x.runner);
        let looks = guard.is_some();
        discover_looked(
            &list,
            &ctx,
            &mut |d| probe_signatures(&mut **runner.borrow_mut(), d),
            &mut |p| {
                if looks {
                    crate::look::look(&mut **runner.borrow_mut(), p)
                } else {
                    None
                }
            },
        )
    };
    seen.map_err(|e| x.fail(e.code, e.detail))
}

/// The partition UUID of the partition labelled `label` that a step found
/// or made on `disk`.
fn part_of_new(parts: &[(String, Vec<NewPartition>)], disk: &str, label: &str) -> Option<String> {
    parts
        .iter()
        .find(|(d, _)| d == disk)
        .and_then(|(_, p)| p.iter().find(|p| p.label == label))
        .map(|p| p.partuuid.clone())
}

/// GPT type of the ESP.
const ESP_TYPE: &str = "C12A7328-F81F-11D2-BA4B-00A0C93EC93B";
/// GPT type of `alp-boot` (XBOOTLDR), where updates in place put the start
/// files of new versions (ADR 0026, image/extra/usr/lib/alp/repart-update.d).
const BOOT_TYPE: &str = "BC13C2FF-59E6-4262-A352-B275FD6F7172";

/// A label read back after partitioning matches the layout's: `@v` is the
/// running version, which must be digits and dots.
fn label_matches(want: &str, got: &str, version: &str) -> bool {
    if !want.contains("@v") {
        return want == got;
    }
    let ok_version = !version.is_empty() && version.chars().all(|c| c.is_ascii_digit() || c == '.');
    ok_version && want.replace("@v", version) == got
}

/// The running start file among the `.efi` files in `dir`: the one whose
/// command line carries the running `roothash=`; without a root hash, the
/// only one.
pub fn pick_uki(
    dir: &std::path::Path,
    roothash: Option<&str>,
) -> Result<std::path::PathBuf, String> {
    let unread = |e: std::io::Error| format!("{}: {e}", dir.display());
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(dir)
        .map_err(unread)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(unread)?
        .into_iter()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("efi")) && p.is_file())
        .collect();
    files.sort();
    // Told when none matches: the one looked for may be the one that cannot
    // be read.
    let mut bad = Vec::new();
    let found: Vec<std::path::PathBuf> = match roothash {
        None => files,
        Some(h) => {
            let needle = format!("roothash={h}");
            files
                .into_iter()
                .filter(|f| {
                    file_contains(f, needle.as_bytes()).unwrap_or_else(|e| {
                        bad.push(format!("; {}: {e}", f.display()));
                        false
                    })
                })
                .collect()
        }
    };
    match found.as_slice() {
        [one] => Ok(one.clone()),
        [] => Err(format!(
            "no start file for this system in {}{}",
            dir.display(),
            bad.concat()
        )),
        _ => Err(format!("several start files match in {}", dir.display())),
    }
}

/// `needle` occurs in the file (read in pieces; start files are large).
fn file_contains(path: &std::path::Path, needle: &[u8]) -> std::io::Result<bool> {
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut buf = vec![0u8; 1 << 20];
    let mut keep = 0usize;
    loop {
        let n = f.read(&mut buf[keep..])?;
        if n == 0 {
            return Ok(false);
        }
        let have = keep + n;
        if buf[..have].windows(needle.len()).any(|w| w == needle) {
            return Ok(true);
        }
        keep = needle.len().saturating_sub(1).min(have);
        buf.copy_within(have - keep..have, 0);
    }
}

/// Where the start files are on the start stick.
struct StartFiles {
    /// The stick's ESP (`/dev/<partition>`), with `loader/loader.conf`.
    esp: String,
    /// The partition with the running start file: the ESP, or `alp-boot`
    /// after an update in place.
    uki_dev: String,
    /// The stick's entry for older Macs, when this computer needs it on the
    /// new disk, and whether it is the one that starts by itself.
    mac: Option<(String, bool)>,
}

/// Size of the new ESP (image/install-layout/system/10-esp.conf) without room
/// for systemd-boot, the entries and FAT itself.
const ESP_ROOM: u64 = (1 << 30) - (64 << 20);

/// The entry for older Macs on the mounted stick, for a computer that needs
/// it. Refused, with nothing erased, when this computer runs through it and
/// the new disk could not get it: the install would end well and the
/// computer would not start.
fn find_mac_entry(
    x: &Exec<'_>,
    src: &std::path::Path,
) -> Result<Option<(String, bool)>, ExecError> {
    let need = older_mac::need(&x.cfg.cmdline, &x.cfg.vendor);
    if need == Need::No {
        return Ok(None);
    }
    let read = || -> Result<String, String> {
        let entry = std::fs::read_to_string(src.join(older_mac::ENTRY))
            .map_err(|e| format!("{}: {e}", older_mac::ENTRY))?;
        if !older_mac::fits(&entry, x.cfg.roothash.as_deref()) {
            return Err("the stick's entry for older Macs is of another version".into());
        }
        let size = |p: &std::path::Path| std::fs::metadata(p).map(|m| m.len());
        let mut sum = 0;
        for f in older_mac::FILES {
            let p = src.join(older_mac::DIR).join(f);
            sum += size(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        }
        // The start file is the same kernel and initrd once more, and a
        // little; it may lie on another partition that is not mounted now.
        if sum.saturating_mul(2) > ESP_ROOM {
            return Err(format!("{sum} bytes for older Macs do not fit"));
        }
        Ok(entry)
    };
    match (read(), need) {
        (Ok(e), _) => Ok(Some((e, need == Need::Default))),
        (Err(e), Need::Default) => Err(x.fail(CODE_COPY, e)),
        (Err(_), _) => Ok(None),
    }
}

/// Mounts a partition of the start stick read-only, runs `f`, and unmounts
/// it, also after a failure (the first failure is reported). No update
/// action runs meanwhile: it mounts `alp-boot` read-write, and one of the two
/// mounts would fail. Held for one short step only, since marking a start
/// good restarts the computer when it waits too long.
fn on_stick<T>(
    x: &mut Exec<'_>,
    dev: &str,
    f: impl FnOnce(&mut Exec<'_>) -> Result<T, ExecError>,
) -> Result<T, ExecError> {
    let _lock = alp_live::update::lock_at(std::path::Path::new(&x.cfg.update_lock), UPDATE_WAIT)
        .map_err(|e| x.fail(CODE_COPY, e.message))?;
    let src = x.cfg.stick_esp_dir.clone();
    x.run(CODE_COPY, "mkdir", &owned(&["-p", &src]), None)?;
    x.run(
        CODE_COPY,
        "mount",
        &owned(&["-t", "vfat", "-o", "ro,nodev,nosuid,noexec", dev, &src]),
        None,
    )?;
    let r = f(x);
    let unmounted = x.run(CODE_COPY, "umount", &owned(&[&src]), None);
    both(r, unmounted)
}

/// The new system partition is what the running system is, to the last block.
/// repart copies it without looking: a bad cable or a worn disk would show
/// only at some later start, as a computer that does not come up. Read back
/// from the disk itself, not from memory (`--flushbufs`), and compared with
/// the root hash this system started with. By the disk's own name and the
/// number of the partition, never by partition UUID: the copy has the same
/// ones as the stick, so that name may lead to the stick (ADR 0088).
fn verify_copy(
    x: &mut Exec<'_>,
    disk: &str,
    confirmed: &[Identity],
    parts: &[(String, Vec<NewPartition>)],
) -> Result<(), ExecError> {
    let hash = x
        .cfg
        .roothash
        .clone()
        .ok_or_else(|| x.fail(CODE_COPY, "the running system has no root hash".into()))?;
    let version = x.cfg.image_version.clone();
    let sure = x.by_id(disk, confirmed)?;
    let part = |x: &Exec<'_>, label: &str| {
        parts
            .iter()
            .filter(|(d, _)| d == disk)
            .find_map(|(_, p)| {
                p.iter()
                    .position(|p| label_matches(label, &p.label, &version))
            })
            .map(|n| format!("{sure}-part{}", n + 1))
            .ok_or_else(|| x.fail(CODE_COPY, format!("no {label} partition on {disk}")))
    };
    let (root, tree) = (part(x, "alp-os_@v")?, part(x, "alp-os_@v_verity")?);
    for dev in [&root, &tree] {
        x.run(CODE_COPY, "blockdev", &owned(&["--flushbufs", dev]), None)?;
    }
    x.run(
        CODE_COPY,
        "veritysetup",
        &owned(&["verify", &root, &tree, &hash]),
        None,
    )?;
    Ok(())
}

/// Everything [`install_start_files`] reads from the start stick, looked for
/// before anything is erased. Nothing is written.
fn find_start_files(x: &mut Exec<'_>, fresh: &[Assessed]) -> Result<StartFiles, ExecError> {
    let version = &x.cfg.image_version;
    if !label_matches("@v", version, version) {
        return Err(x.fail(CODE_COPY, format!("bad running version {version:?}")));
    }
    let part = |gpt_type: &str| {
        fresh
            .iter()
            .find(|a| x.cfg.boot_disk.as_deref() == Some(a.disk.name.as_str()))?
            .disk
            .partitions
            .iter()
            .find(|p| matches!(&p.part_type, PartType::Gpt(t) if t.eq_ignore_ascii_case(gpt_type)))
            .map(|p| format!("/dev/{}", p.name))
    };
    let (esp, boot) = (part(ESP_TYPE), part(BOOT_TYPE));
    let esp = esp.ok_or_else(|| x.fail(CODE_COPY, "the start stick has no ESP".into()))?;
    if x.cfg.roothash.is_none() {
        // Only the root hash says which of several versions is running, and
        // whether its copy is right (`verify_copy`).
        return Err(x.fail(CODE_COPY, "the running system has no root hash".into()));
    }
    let src = std::path::PathBuf::from(&x.cfg.stick_esp_dir);
    let pick = |x: &mut Exec<'_>| Ok(pick_uki(&src.join("EFI/Linux"), x.cfg.roothash.as_deref()));
    let (on_esp, mac) = on_stick(x, &esp, |x| {
        let conf = src.join("loader/loader.conf");
        std::fs::read(&conf).map_err(|e| x.fail(CODE_COPY, format!("{}: {e}", conf.display())))?;
        Ok((pick(x)?, find_mac_entry(x, &src)?))
    })?;
    let uki_dev = match (on_esp, boot) {
        (Ok(_), _) => esp.clone(),
        (Err(e), Some(boot)) => {
            on_stick(x, &boot, pick)?
                .map_err(|e2| x.fail(CODE_COPY, format!("{e}; on {boot}: {e2}")))?;
            boot
        }
        (Err(e), None) => return Err(x.fail(CODE_COPY, e)),
    };
    Ok(StartFiles { esp, uki_dev, mac })
}

/// One file onto the new ESP, with its folders.
fn put(x: &mut Exec<'_>, from: &str, to: &str, text: Option<&str>) -> Result<String, ExecError> {
    x.run(
        CODE_COPY,
        "install",
        &owned(&["-D", "-m", "0644", from, to]),
        text.map(str::as_bytes),
    )
}

/// systemd-boot, the stick's loader.conf, the running start file and, where
/// the computer needs it, the entry for older Macs onto the new ESP, which is unmounted again, also after a failure (the first
/// failure is reported).
fn install_start_files(x: &mut Exec<'_>, esp: &str, start: &StartFiles) -> Result<(), ExecError> {
    let (dir, src) = (x.cfg.esp_dir.clone(), x.cfg.stick_esp_dir.clone());
    x.run(CODE_COPY, "mkdir", &owned(&["-p", &dir]), None)?;
    x.run(CODE_COPY, "mount", &owned(&["-t", "vfat", esp, &dir]), None)?;
    let r = (|| {
        // Firmware entry where the firmware allows it; the fallback
        // path EFI/BOOT/BOOTX64.EFI is written either way. The
        // start file is a UKI in EFI/Linux, so no entry directory
        // and no entry token: bootctl would write the token to the
        // read-only /etc/kernel/entry-token (bootctl-install.c v257,
        // install_entry_token: skipped only for machine-id + no
        // entry directory).
        x.run(
            CODE_COPY,
            "bootctl",
            &owned(&[
                "install",
                "--graceful",
                "--entry-token=machine-id",
                "--make-entry-directory=no",
                &format!("--esp-path={dir}"),
            ]),
            None,
        )?;
        // The stick's loader.conf: 'editor no' (the root hash in
        // the start file cannot be dropped at the menu) and a short
        // menu, so the "safe graphics" entry for older computers can
        // be picked. bootctl only writes a commented default.
        // A stick with the icon menu (ADR 0065) skips systemd-boot's own menu
        // (timeout 0) and keeps the original for systems installed without
        // that menu.
        on_stick(x, &start.esp, |x| {
            let installed_conf = format!("{src}/loader/loader-installed.conf");
            let from = if std::path::Path::new(&installed_conf).is_file() {
                installed_conf
            } else {
                format!("{src}/loader/loader.conf")
            };
            let to = format!("{dir}/loader/loader.conf");
            let Some((entry, by_itself)) = &start.mac else {
                return put(x, &from, &to, None).map(|_| ());
            };
            let conf = std::fs::read_to_string(&from)
                .map_err(|e| x.fail(CODE_COPY, format!("{from}: {e}")))?;
            let conf = if *by_itself {
                older_mac::as_default(&conf)
            } else {
                conf
            };
            put(x, "/dev/stdin", &to, Some(&conf))?;
            for f in older_mac::FILES {
                let file = format!("{}/{f}", older_mac::DIR);
                put(x, &format!("{src}/{file}"), &format!("{dir}/{file}"), None)?;
            }
            let uuid = esp.rsplit('/').next().unwrap_or_default();
            let entry = older_mac::entry_for(entry, uuid, &x.cfg.cmdline);
            let to = format!("{dir}/{}", older_mac::ENTRY);
            put(x, "/dev/stdin", &to, Some(&entry)).map(|_| ())
        })?;
        let target = format!("{dir}/EFI/Linux/alp-os_{}.efi", x.cfg.image_version);
        on_stick(x, &start.uki_dev, |x| {
            // Looked for again: marking a start good renames the file.
            let linux = std::path::Path::new(&src).join("EFI/Linux");
            let uki =
                pick_uki(&linux, x.cfg.roothash.as_deref()).map_err(|e| x.fail(CODE_COPY, e))?;
            put(x, &uki.to_string_lossy(), &target, None)
        })?;
        x.run(CODE_COPY, "sync", &owned(&["-f", &target]), None)
    })();
    let unmounted = x.run(CODE_COPY, "umount", &owned(&[&dir]), None);
    both(r, unmounted).map(|_| ())
}

/// The first failure counts; one to unmount after it is told as well.
fn both<T>(
    done: Result<T, ExecError>,
    unmounted: Result<String, ExecError>,
) -> Result<T, ExecError> {
    match (done, unmounted) {
        (Ok(v), Ok(_)) => Ok(v),
        (Ok(_), Err(e)) | (Err(e), Ok(_)) => Err(e),
        (Err(e), Err(u)) => Err(ExecError {
            detail: format!("{}; and {}", e.detail, u.detail),
            ..e
        }),
    }
}

/// Mount the new `alp-state` (by its partition UUID, read back after
/// partitioning a disk in the erase list), write the seed, unmount.
fn write_seed_new_state(x: &mut Exec<'_>, uuid: &str, text: &str) -> Result<(), ExecError> {
    let dir = x.cfg.mount_dir.clone();
    let dev = format!("/dev/disk/by-partuuid/{uuid}");
    x.run(CODE_SEED, "mkdir", &owned(&["-p", &dir]), None)?;
    x.run(
        CODE_SEED,
        "mount",
        &owned(&["-t", "ext4", &dev, &dir]),
        None,
    )?;
    let root = std::path::Path::new(&dir);
    let file = alp_core::state::paths_under(root, root, root).firstboot_seed;
    let file = file.to_string_lossy().into_owned();
    let written = x
        .run(
            CODE_SEED,
            "install",
            &owned(&["-m", "0600", "/dev/stdin", &file]),
            Some(text.as_bytes()),
        )
        .and_then(|_| x.run(CODE_SEED, "sync", &owned(&["-f", &file]), None));
    // Unmount even when writing failed; report the first failure.
    let unmounted = x.run(CODE_SEED, "umount", &owned(&[&dir]), None);
    both(written, unmounted).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::{Choice, Layout, ProfileChoice, StartPath, plan};
    use crate::run::Output;
    use alp_hw::inspect::blockdev::discover;

    const GB: u64 = 1_000_000_000;
    const HOME: &str = include_str!("../tests/fixtures/lsblk/home.json");

    fn limits() -> Limits {
        Limits {
            system_and_data_bytes: 64 * GB,
            system_bytes: 32 * GB,
            data_bytes: crate::plan::MIN_DATA_DISK_BYTES,
        }
    }

    /// A stick ESP with two start files; the running one carries `abc`.
    fn stick_esp() -> String {
        // One directory per call: tests run in parallel.
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("alp-inst-esp-{}-{n}", std::process::id()));
        let linux = dir.join("EFI/Linux");
        std::fs::create_dir_all(&linux).unwrap();
        std::fs::write(linux.join("alp-os-6.12-1.efi"), b"MZ.. roothash=abc ..").unwrap();
        std::fs::write(linux.join("alp-os_0.2.7.efi"), b"MZ.. roothash=old ..").unwrap();
        std::fs::create_dir_all(dir.join("loader")).unwrap();
        std::fs::write(dir.join("loader/loader.conf"), "editor no\n").unwrap();
        dir.to_string_lossy().into_owned()
    }

    fn cfg() -> ExecConfig {
        let mut c = ExecConfig::image_defaults(Some("sdc".into()), Vec::new(), limits());
        c.installer_version = "0.2.8".into();
        c.sys_dir = "/nonexistent".into();
        c.confirmed_at = "2026-11-24T09:30:00Z".into();
        c.image_version = "0.2.8".into();
        c.roothash = Some("abc".into());
        c.stick_esp_dir = stick_esp();
        c.update_lock = format!("{}.lock", c.stick_esp_dir);
        c
    }

    fn home() -> Vec<Assessed> {
        discover(
            HOME,
            &Context {
                delete_os: &[],
                destroy_archive: &[],
                ours: alp_hw::inspect::blockdev::Ours::default(),
                boot_disk: Some("sdc"),
                sd_cards: &[],
                limits: limits(),
            },
        )
        .unwrap()
    }

    fn ids() -> Vec<Identity> {
        ["nvme0n1", "sda", "sdb", "sdc", "sdd", "sde"]
            .iter()
            .map(|n| Identity {
                name: (*n).into(),
                by_id: format!("ata-DISK_{n}"),
                serial: Some(format!("SER{n}")),
                size_bytes: 1,
            })
            .collect()
    }

    fn ids_json(ids: &[Identity]) -> String {
        let list: Vec<Value> = ids
            .iter()
            .map(|i| {
                serde_json::json!({"name": i.name, "id-link": i.by_id, "serial": i.serial, "size": i.size_bytes})
            })
            .collect();
        serde_json::json!({ "blockdevices": list }).to_string()
    }

    /// Partitions repart would make on `disk` for its labels.
    fn parts_json(disk: &str, labels: &[&str]) -> String {
        let children: Vec<Value> = labels
            .iter()
            .enumerate()
            .map(|(i, l)| {
                serde_json::json!({"name": format!("{disk}{}", i + 1),
                    "partuuid": format!("00000000-0000-4000-8000-{:06}{:06}", disk.len() * 1000 + disk.bytes().last().unwrap() as usize, i),
                    "partlabel": l})
            })
            .collect();
        serde_json::json!({"blockdevices": [{"name": disk, "partuuid": null, "partlabel": null, "children": children}]})
            .to_string()
    }

    #[derive(Default)]
    struct Mock {
        calls: Vec<(String, Vec<String>, Option<String>)>,
        list: String,
        ids: String,
        /// Identities once the first disk is written (another disk was
        /// plugged in meanwhile).
        ids_later: Option<String>,
        /// Program whose run fails (exit 1).
        fail: Option<&'static str>,
        /// Only when one of its arguments contains this.
        fail_arg: Option<&'static str>,
        /// Labels repart produces per disk.
        layout: Vec<(String, Vec<&'static str>)>,
        /// Every new partition reads back with the same UUID.
        same_uuid: bool,
        /// The read-only signature probes (`wipefs --no-act`), kept apart from
        /// `calls` so the command lists stay those that change disks.
        probed: Vec<String>,
        /// The read-only looks inside partitions (`mount -o ro`, `umount`),
        /// kept apart the same way.
        looked: Vec<String>,
        /// Device and the folder its mount shows (a link at the mount point).
        mounts: Vec<(&'static str, String)>,
        /// The update lock: held while the stick is mounted, free while disks
        /// are erased.
        lock: Option<String>,
        /// A start file marked good (renamed) while the disks are erased.
        renamed: Option<(String, String)>,
        /// The kernel says this device is in use.
        busy: Option<&'static str>,
        /// The running state is not on the partition the plan names.
        state_elsewhere: bool,
    }

    impl Runner for Mock {
        fn is_on(&mut self, _: &str, _: &str) -> std::io::Result<bool> {
            Ok(!self.state_elsewhere)
        }

        fn free(&mut self, dev: &str) -> std::io::Result<()> {
            match self.busy {
                Some(b) if dev.contains(b) => Err(std::io::ErrorKind::ResourceBusy.into()),
                _ => Ok(()),
            }
        }

        fn run(
            &mut self,
            program: &str,
            args: &[String],
            stdin: Option<&[u8]>,
        ) -> std::io::Result<Output> {
            if (program == "timeout" || program == "umount")
                && args.iter().any(|a| a.starts_with(crate::look::LOOK_DIR))
            {
                assert!(
                    program == "umount" || args.iter().any(|a| a.starts_with("ro,")),
                    "a look mounts read-only: {args:?}"
                );
                self.looked.push(format!("{program} {}", args.join(" ")));
                return Ok(Output {
                    status: Some(0),
                    ..Output::default()
                });
            }
            if program == "wipefs" {
                self.probed.push(args.join(" "));
                if self.fail == Some("wipefs") {
                    return Ok(Output {
                        status: Some(1),
                        ..Output::default()
                    });
                }
                return Ok(Output {
                    status: Some(0),
                    stdout: r#"{"signatures": []}"#.into(),
                    stderr: String::new(),
                });
            }
            self.calls.push((
                program.into(),
                args.to_vec(),
                stdin.map(|s| String::from_utf8_lossy(s).into_owned()),
            ));
            if self.fail == Some(program)
                && self
                    .fail_arg
                    .is_none_or(|f| args.iter().any(|a| a.contains(f)))
            {
                return Ok(Output {
                    status: Some(1),
                    stdout: String::new(),
                    stderr: "boom".into(),
                });
            }
            if let Some(l) = &self.lock {
                let free = std::fs::File::create(l)?.try_lock().is_ok();
                if program == "systemd-repart" {
                    assert!(free, "an update action waits for the whole install");
                } else if args.iter().any(|a| a.starts_with("ro,")) {
                    assert!(!free, "an update action may mount the stick too");
                }
            }
            if let (Some((from, to)), "systemd-repart") = (&self.renamed, program) {
                std::fs::rename(from, to)?;
            }
            if !self.mounts.is_empty() && program.ends_with("mount") {
                let _ = std::fs::remove_file(args.last().unwrap());
                if let Some((_, dir)) = self
                    .mounts
                    .iter()
                    .find(|(d, _)| args.iter().any(|a| a == d))
                {
                    std::os::unix::fs::symlink(dir, args.last().unwrap())?;
                }
            }
            let stdout = match (program, args.get(2).map(String::as_str)) {
                ("lsblk", Some("--tree")) => self.list.clone(),
                ("lsblk", Some("--nodeps")) => match &self.ids_later {
                    Some(later) if self.calls.iter().any(|c| c.0 == "systemd-repart") => {
                        later.clone()
                    }
                    _ => self.ids.clone(),
                },
                ("lsblk", _) => {
                    let dev = args
                        .last()
                        .unwrap()
                        .trim_start_matches("/dev/")
                        .trim_start_matches("disk/by-id/ata-DISK_")
                        .to_string();
                    let labels = self
                        .layout
                        .iter()
                        .find(|(d, _)| *d == dev)
                        .map(|(_, l)| l.clone())
                        .unwrap_or_default();
                    let json = parts_json(&dev, &labels);
                    if self.same_uuid {
                        let mut v: Value = serde_json::from_str(&json).unwrap();
                        for c in v["blockdevices"][0]["children"].as_array_mut().unwrap() {
                            c["partuuid"] = "11111111-2222-4333-8444-555555555555".into();
                        }
                        v.to_string()
                    } else {
                        json
                    }
                }
                _ => String::new(),
            };
            Ok(Output {
                status: Some(0),
                stdout,
                stderr: String::new(),
            })
        }
    }

    struct TestDigest(bool);
    impl Digester for TestDigest {
        fn ready(&self) -> bool {
            self.0
        }
        fn digest(&self, plan: &PoolPlan) -> [u8; 32] {
            [plan.members.len() as u8; 32]
        }
    }

    const SYSTEM: &[&str] = &[
        "alp-installing",
        "alp-os_0.2.8",
        "alp-os_0.2.8_verity",
        "_empty",
        "_empty",
        "alp-state",
        "alp-index",
        "ALP-REPORT",
    ];

    fn mock() -> Mock {
        Mock {
            list: HOME.into(),
            ids: ids_json(&ids()),
            layout: vec![
                ("sda".into(), [SYSTEM, &["alp-data"]].concat()),
                ("sdd".into(), vec!["alp-data"]),
                ("sde".into(), vec!["alp-data"]),
                ("sdb".into(), vec!["alp-data"]),
            ],
            ..Mock::default()
        }
    }

    fn install(system: &str, data: &[&str]) -> InstallPlan {
        plan(
            &home(),
            &Choice {
                path: StartPath::InstallTo {
                    system_disk: system.into(),
                },
                data_disks: data.iter().map(|s| s.to_string()).collect(),
                profile: ProfileChoice::Auto,
                reopen_disks: Vec::new(),
                archive_later: false,
            },
        )
        .unwrap()
    }

    fn run_it(
        p: &InstallPlan,
        m: &mut Mock,
        d: &dyn Digester,
    ) -> (Result<(), ExecError>, Vec<Progress>) {
        let mut events = Vec::new();
        let r = execute(p, &ids(), &cfg(), m, d, &mut |e| events.push(e));
        (r, events)
    }

    fn programs(m: &Mock) -> Vec<String> {
        m.calls.iter().map(|(p, _, _)| p.clone()).collect()
    }

    fn device_args(m: &Mock) -> Vec<String> {
        m.calls
            .iter()
            .filter(|(p, _, _)| p != "lsblk")
            .flat_map(|(_, a, _)| a.iter())
            .filter(|a| a.contains("/dev/"))
            .cloned()
            .collect()
    }

    #[test]
    fn two_disk_install_runs_exactly_the_planned_commands() {
        let p = install("sda", &["sde", "sdd"]);
        let mut m = mock();
        m.layout[0].1 = SYSTEM.to_vec();
        let (r, events) = run_it(&p, &mut m, &TestDigest(true));
        r.unwrap();
        assert_eq!(
            programs(&m),
            vec![
                "lsblk",
                "mkdir",
                "mount", // stick ESP, read-only: its start file is there
                "umount",
                "lsblk",
                "lsblk", // list, identities: right before the first erase
                "lsblk", // the same disk still
                "systemd-repart",
                "udevadm",
                "lsblk", // sda
                "lsblk", // the same disk still
                "systemd-repart",
                "udevadm",
                "lsblk", // sde
                "lsblk", // the same disk still
                "systemd-repart",
                "udevadm",
                "lsblk", // sdd
                "blockdev",
                "blockdev",
                "veritysetup", // the copy is right
                "mkdir",
                "mount", // new ESP
                "bootctl",
                "mkdir",
                "mount",   // stick ESP, read-only
                "install", // loader.conf
                "umount",
                "mkdir",
                "mount",
                "install", // start file
                "umount",
                "sync",
                "umount",
                "mkdir",
                "mount",
                "install",
                "sync",
                "umount",
                "sfdisk", // ESP label back: finished
            ]
        );
        let sf: Vec<_> = m
            .calls
            .iter()
            .filter(|c| c.0 == "sfdisk")
            .map(|c| c.1.clone())
            .collect();
        let by_id = "/dev/disk/by-id/ata-DISK_sda";
        assert_eq!(sf, [["--part-label", by_id, "1", "esp"]]);
        // The mark is in what repart writes: a power cut between partitioning
        // and a later relabel left a disk refused for good.
        assert!(
            include_str!("../../../image/install-layout/system/10-esp.conf")
                .lines()
                .any(|l| l == format!("Label={UNFINISHED_LABEL}"))
        );
        let repart = &m.calls[7].1;
        assert_eq!(
            repart,
            &vec![
                "--dry-run=no".to_string(),
                "--no-pager".into(),
                "--empty=force".into(),
                "--seed=random".into(),
                "--definitions=/usr/lib/alp/install-layout/system".into(),
                by_id.into(),
            ]
        );
        // Asked by that name right before it is written.
        assert_eq!(m.calls[6].1.last().unwrap(), by_id);
        assert_eq!(
            m.calls[11].1[4],
            "--definitions=/usr/lib/alp/install-layout/data-disk"
        );
        // Only the three planned disks are ever named.
        for a in device_args(&m) {
            assert!(
                ["/dev/sda", "/dev/sde", "/dev/sdd", "/dev/sdc1"].contains(&a.as_str())
                    || a.starts_with("/dev/disk/by-partuuid/")
                    || a.starts_with("/dev/disk/by-id/ata-DISK_sd")
                    || a == "/dev/stdin",
                "unexpected device argument {a}"
            );
        }
        // The seed goes to the new alp-state, with both members.
        for n in [2, 25, 29] {
            let (_, args, _) = &m.calls[n];
            assert_eq!(args[..4], ["-t", "vfat", "-o", "ro,nodev,nosuid,noexec"]);
            assert_eq!(args[4], "/dev/sdc1");
        }
        let (_, args, _) = &m.calls[26];
        assert!(args[3].ends_with("/loader/loader.conf"), "{args:?}");
        assert_eq!(args[4], "/run/alp-installer/esp/loader/loader.conf");
        let (_, args, _) = &m.calls[30];
        assert!(args[3].ends_with("EFI/Linux/alp-os-6.12-1.efi"), "{args:?}");
        assert_eq!(args[4], "/run/alp-installer/esp/EFI/Linux/alp-os_0.2.8.efi");
        let (_, args, stdin) = &m.calls[36];
        assert_eq!(args[..3], ["-m", "0600", "/dev/stdin"]);
        assert_eq!(args[3], "/run/alp-installer/state/firstboot-seed.toml");
        let seed: toml::Table = stdin.as_deref().unwrap().parse().unwrap();
        let members = seed["members"].as_array().unwrap();
        assert_eq!(members[0]["by_id"].as_str(), Some("ata-DISK_sde"));
        assert_eq!(members[1]["by_id"].as_str(), Some("ata-DISK_sdd"));
        assert_eq!(seed["plan_digest"].as_str(), Some("02".repeat(32).as_str()));
        assert_eq!(seed["confirmed_at"].as_str(), Some("2026-11-24T09:30:00Z"));
        // Progress: preflight, every step, done; percent never goes back.
        assert_eq!(events.first().unwrap().key, "install.check");
        assert_eq!(events.last().unwrap().key, "install.done");
        assert_eq!(events.last().unwrap().percent, 100);
        assert!(events.windows(2).all(|w| w[0].percent <= w[1].percent));
    }

    /// A copy with a fault is never called installed, and the disk can be
    /// installed again (its ESP keeps the "not finished" mark).
    #[test]
    fn a_copy_that_reads_back_wrong_stops_the_install() {
        let p = install("sda", &[]);
        let mut m = mock();
        run_it(&p, &mut m, &TestDigest(true)).0.unwrap();
        let of = |p: &str| -> Vec<Vec<String>> {
            let calls = m.calls.iter().filter(|c| c.0 == p);
            calls.map(|c| c.1.clone()).collect()
        };
        let (flushed, verified) = (of("blockdev"), of("veritysetup"));
        let [v] = verified.as_slice() else {
            panic!("{verified:?}")
        };
        // On the new disk itself: the stick has the same partition UUIDs.
        let on_disk = |n: u8| format!("/dev/disk/by-id/ata-DISK_sda-part{n}");
        assert_eq!(*v, ["verify", &on_disk(2), &on_disk(3), "abc"]);
        assert_eq!(flushed, [["--flushbufs", &v[1]], ["--flushbufs", &v[2]]]);

        let mut m = Mock {
            fail: Some("veritysetup"),
            ..mock()
        };
        let (r, events) = run_it(&p, &mut m, &TestDigest(true));
        assert_eq!(r.unwrap_err().code, CODE_COPY);
        assert!(events.iter().all(|e| e.key != "install.done"));
        for never in ["bootctl", "sfdisk"] {
            assert!(!programs(&m).contains(&never.to_string()), "{never}");
        }
    }

    #[test]
    fn single_disk_install_checks_system_and_data_partitions() {
        let p = install("sda", &[]);
        let mut m = mock();
        run_it(&p, &mut m, &TestDigest(true)).0.unwrap();
        let repart = &m.calls[7].1;
        assert!(
            repart.contains(
                &"--definitions=/usr/lib/alp/install-layout/single-disk-data".to_string()
            )
        );
        // Wrong partitions after repart: stop before copying anything.
        let mut m = mock();
        m.layout[0].1 = vec!["alp-installing"];
        let (r, _) = run_it(&p, &mut m, &TestDigest(true));
        let e = r.unwrap_err();
        assert_eq!((e.code, e.step), (CODE_PARTITION, 1));
        assert!(!programs(&m).iter().any(|p| p == "bootctl"));
    }

    #[test]
    fn keep_running_writes_only_to_the_running_state() {
        let p = plan(
            &home(),
            &Choice {
                path: StartPath::KeepRunning,
                data_disks: vec!["sdd".into()],
                profile: ProfileChoice::Auto,
                reopen_disks: Vec::new(),
                archive_later: false,
            },
        )
        .unwrap();
        let mut m = mock();
        run_it(&p, &mut m, &TestDigest(true)).0.unwrap();
        assert_eq!(
            programs(&m),
            vec![
                "lsblk",
                "lsblk",
                "lsblk",
                "systemd-repart",
                "udevadm",
                "lsblk",
                "install",
                "sync",
                "mv",
                "sync"
            ]
        );
        assert_eq!(m.calls[3].1.last().unwrap(), "/dev/disk/by-id/ata-DISK_sdd");
        // Written beside the seed and renamed over it: never half a seed.
        assert_eq!(m.calls[6].1[3], "/var/lib/alp/firstboot-seed.toml.new");
        assert_eq!(
            m.calls[8].1,
            [
                "-f",
                "-T",
                "/var/lib/alp/firstboot-seed.toml.new",
                "/var/lib/alp/firstboot-seed.toml"
            ]
        );
        assert!(device_args(&m).iter().all(|a| !a.contains("sdc")));
        // The running state is on another stick's partition: no seed there.
        let mut m = mock();
        m.state_elsewhere = true;
        let e = run_it(&p, &mut m, &TestDigest(true)).0.unwrap_err();
        assert_eq!(e.code, CODE_SEED);
        assert!(!programs(&m).contains(&"systemd-repart".to_string()));
    }

    /// The seed text a run wrote (the stdin of its `install` call).
    fn seed_written(m: &Mock) -> FirstbootSeed {
        let text = m
            .calls
            .iter()
            .find_map(|(p, _, stdin)| stdin.clone().filter(|_| p == "install"))
            .expect("a seed was written");
        FirstbootSeed::from_toml(&text).unwrap()
    }

    #[test]
    fn an_install_for_later_writes_a_choose_seed_on_the_new_state() {
        let mut c = Choice {
            path: StartPath::InstallTo {
                system_disk: "sda".into(),
            },
            data_disks: Vec::new(),
            profile: ProfileChoice::Auto,
            reopen_disks: Vec::new(),
            archive_later: true,
        };
        let p = plan(&home(), &c).unwrap();
        let mut m = mock();
        run_it(&p, &mut m, &TestDigest(true)).0.unwrap();
        let seed = seed_written(&m);
        assert!(seed.choose_archive && seed.members.is_empty());
        // Only the system disk was named; the seed went to its new state.
        assert!(
            device_args(&m)
                .iter()
                .all(|a| !a.contains("sdd") && !a.contains("sde"))
        );
        assert!(programs(&m).contains(&"mount".to_string()));
        c.archive_later = false;
        assert_ne!(plan(&home(), &c).unwrap(), p);
    }

    /// The installed system started from `sdc`: its alp-state is mounted
    /// and it has its own empty alp-data partition `sdc9` (after the
    /// report drive, partition 8).
    fn installed_mock() -> (Vec<Assessed>, Mock) {
        let mut v: Value = serde_json::from_str(HOME).unwrap();
        for d in v["blockdevices"].as_array_mut().unwrap() {
            if d["name"] == "sdc" {
                d["children"].as_array_mut().unwrap().push(serde_json::json!({
                    "name": "sdc9", "path": "/dev/sdc9", "type": "part",
                    "size": 20_000_000_000u64, "parttype": "0fc63daf-8483-4772-8e79-3d69d8477de4",
                    "partlabel": "alp-data", "fstype": null, "label": null,
                    "mountpoints": [null]
                }));
            }
        }
        let list = v.to_string();
        let found = discover(
            &list,
            &Context {
                delete_os: &[],
                destroy_archive: &[],
                ours: alp_hw::inspect::blockdev::Ours::default(),
                boot_disk: Some("sdc"),
                sd_cards: &[],
                limits: limits(),
            },
        )
        .unwrap();
        let mut m = mock();
        m.list = list;
        m.layout
            .push(("sdc".into(), [SYSTEM, &["alp-data"]].concat()));
        (found, m)
    }

    fn first_start(data: &[&str]) -> Choice {
        Choice {
            path: StartPath::FirstStart,
            data_disks: data.iter().map(|s| s.to_string()).collect(),
            profile: ProfileChoice::Auto,
            reopen_disks: Vec::new(),
            archive_later: false,
        }
    }

    #[test]
    fn first_start_on_this_disk_writes_nothing_but_the_seed() {
        let (found, mut m) = installed_mock();
        let p = plan(&found, &first_start(&[])).unwrap();
        run_it(&p, &mut m, &TestDigest(true)).0.unwrap();
        // Only reads, then the seed beside the old one and the rename.
        assert_eq!(
            programs(&m),
            ["lsblk", "lsblk", "lsblk", "install", "sync", "mv", "sync"]
        );
        let seed = seed_written(&m);
        assert!(!seed.choose_archive);
        assert_eq!(seed.members.len(), 1);
        assert_eq!(seed.members[0].by_id, "ata-DISK_sdc");
        // sdc9: the 9th partition the mock reads back on sdc.
        assert_eq!(
            seed.members[0].partition_uuid,
            serde_json::from_str::<Value>(&parts_json("sdc", &[SYSTEM, &["alp-data"]].concat()))
                .unwrap()["blockdevices"][0]["children"][8]["partuuid"]
        );
        assert_eq!(seed.plan_digest, [1; 32]);
    }

    #[test]
    fn first_start_erases_only_the_chosen_disks() {
        let (found, mut m) = installed_mock();
        let p = plan(&found, &first_start(&["sde"])).unwrap();
        run_it(&p, &mut m, &TestDigest(true)).0.unwrap();
        let repart: Vec<_> = m
            .calls
            .iter()
            .filter(|(p, _, _)| p == "systemd-repart")
            .map(|(_, a, _)| a.last().unwrap().clone())
            .collect();
        assert_eq!(repart, ["/dev/disk/by-id/ata-DISK_sde"]);
        assert!(device_args(&m).iter().all(|a| !a.contains("sdc")));
        let seed = seed_written(&m);
        assert_eq!(seed.members.len(), 1);
        assert_eq!(seed.members[0].by_id, "ata-DISK_sde");
        // A wrong partition read back on this disk stops before the seed.
        let (found, mut m) = installed_mock();
        m.layout.retain(|(d, _)| d != "sdc");
        let p = plan(&found, &first_start(&[])).unwrap();
        let e = run_it(&p, &mut m, &TestDigest(true)).0.unwrap_err();
        assert_eq!(e.code, CODE_SEED);
        assert!(!programs(&m).contains(&"install".to_string()));
    }

    #[test]
    fn nothing_is_written_when_the_preflight_fails() {
        let p = install("sda", &["sde", "sdd"]);
        // The start stick is looked at first, read-only.
        let looks = ["lsblk", "mkdir", "mount", "umount"];
        let writes = |m: &Mock| {
            let all = programs(m);
            all.iter().filter(|p| !looks.contains(&p.as_str())).count()
        };

        // The disks that look empty (sda, sdd, sde) are read again before
        // the recheck, and a failed read stops it.
        let mut m = mock();
        let _ = run_it(&p, &mut m, &TestDigest(true));
        assert_eq!(
            m.probed,
            // Twice: to find the stick's start files, and before the erase.
            [
                "--no-act --json /dev/sda",
                "--no-act --json /dev/sdd",
                "--no-act --json /dev/sde"
            ]
            .repeat(2)
        );
        let mut m = mock();
        m.fail = Some("wipefs");
        let e = run_it(&p, &mut m, &TestDigest(true)).0.unwrap_err();
        assert_eq!((e.code, e.step), (CODE_CHANGED, 0));
        assert_eq!(writes(&m), 0);

        // Block 4 digest not ready.
        let mut m = mock();
        let e = run_it(&p, &mut m, &TestDigest(false)).0.unwrap_err();
        assert_eq!((e.code, e.step), (CODE_NOT_READY, 0));
        assert!(m.calls.is_empty());
        assert!(ContractDigest.ready());

        // A disk changed since the confirm screen.
        let mut m = mock();
        m.list = HOME.replace("Elements 25A3", "Elements 25A4");
        let e = run_it(&p, &mut m, &TestDigest(true)).0.unwrap_err();
        assert_eq!((e.code, e.step), (CODE_CHANGED, 0));
        assert_eq!(writes(&m), 0);

        // Same names, but another disk answers as sde (by-id differs).
        let mut m = mock();
        let mut now = ids();
        now[5].by_id = "ata-OTHER".into();
        m.ids = ids_json(&now);
        let e = run_it(&p, &mut m, &TestDigest(true)).0.unwrap_err();
        assert_eq!((e.code, e.step), (CODE_CHANGED, 0));
        assert_eq!(writes(&m), 0);

        // A planned disk without a by-id name (virtio without serial).
        let mut m = mock();
        let mut confirmed = ids();
        confirmed[1].by_id.clear();
        let e = execute(
            &p,
            &confirmed,
            &cfg(),
            &mut m,
            &TestDigest(true),
            &mut |_| {},
        )
        .unwrap_err();
        assert_eq!(e.code, CODE_NO_IDENTITY);
        assert_eq!(writes(&m), 0);

        // Unreadable disk list.
        let mut m = mock();
        m.list = "not json".into();
        let e = run_it(&p, &mut m, &TestDigest(true)).0.unwrap_err();
        assert_eq!(e.code, CODE_DISK_LIST);
        assert_eq!(writes(&m), 0);
    }

    /// 0.3 delete wizard: a plan that deletes Windows on the laptop's own
    /// disk runs only when the execute-time discovery also carries that
    /// confirmation; without it the recheck refuses before any write.
    #[test]
    fn windows_disk_is_written_only_with_the_same_confirmation() {
        let ctx = Context {
            delete_os: &["nvme0n1".to_string()],
            destroy_archive: &[],
            ours: alp_hw::inspect::blockdev::Ours::default(),
            boot_disk: Some("sdc"),
            sd_cards: &[],
            limits: limits(),
        };
        let p = plan(
            &discover(HOME, &ctx).unwrap(),
            &Choice {
                path: StartPath::InstallTo {
                    system_disk: "nvme0n1".into(),
                },
                data_disks: vec!["sde".into()],
                profile: ProfileChoice::Auto,
                reopen_disks: Vec::new(),
                archive_later: false,
            },
        )
        .unwrap();
        // The start stick is looked at first, read-only.
        let looks = ["lsblk", "mkdir", "mount", "umount"];
        let writes = |m: &Mock| {
            let all = programs(m);
            all.iter().filter(|p| !looks.contains(&p.as_str())).count()
        };

        // The same plan without the confirmation at execute time.
        let mut m = mock();
        let e = run_it(&p, &mut m, &TestDigest(true)).0.unwrap_err();
        assert_eq!((e.code, e.step), (CODE_CHANGED, 0));
        assert_eq!(writes(&m), 0);

        // A confirmation for another disk does not count either.
        let mut m = mock();
        let mut c = cfg();
        c.delete_os = vec!["sdb".into()];
        let e = execute(&p, &ids(), &c, &mut m, &TestDigest(true), &mut |_| {}).unwrap_err();
        assert_eq!((e.code, e.step), (CODE_CHANGED, 0));
        assert_eq!(writes(&m), 0);

        // With it, the install goes through.
        let mut m = mock();
        m.layout.push(("nvme0n1".into(), SYSTEM.to_vec()));
        let mut c = cfg();
        c.delete_os = vec!["nvme0n1".into()];
        execute(&p, &ids(), &c, &mut m, &TestDigest(true), &mut |_| {}).unwrap();
        assert!(device_args(&m).iter().any(|a| a.contains("nvme0n1")));
    }

    #[test]
    fn a_disk_that_something_uses_is_never_erased() {
        let p = install("sda", &["sde", "sdd"]);
        let erased = |m: &Mock| m.calls.iter().any(|(p, _, _)| p == "systemd-repart");
        // The kernel itself says no, right before the disk is written.
        let mut m = mock();
        m.busy = Some("DISK_sda");
        let (r, _) = run_it(&p, &mut m, &TestDigest(true));
        assert_eq!(r.unwrap_err().code, CODE_CHANGED);
        assert!(!erased(&m));
        // Second disk of an open archive: no mount point in the disk list.
        let sys = std::env::temp_dir().join(format!("alp-inst-sys-{}", std::process::id()));
        std::fs::create_dir_all(sys.join("fs/btrfs/8c6d/devices/sdd1")).unwrap();
        let mut c = cfg();
        c.sys_dir = sys.to_string_lossy().into_owned();
        let mut m = mock();
        let r = execute(&p, &ids(), &c, &mut m, &TestDigest(true), &mut |_| {});
        assert!(r.is_err());
        assert!(!erased(&m), "refused before anything is written");
        std::fs::remove_dir_all(&sys).unwrap();
    }

    #[test]
    fn two_disks_with_one_identity_are_refused_before_anything_is_written() {
        let p = install("sda", &["sde", "sdd"]);
        let twin = |change: &dyn Fn(&mut Identity, &Identity)| {
            let mut now = ids();
            let sdd = now.iter().find(|i| i.name == "sdd").unwrap().clone();
            let mut other = Identity {
                name: "sdz".into(),
                by_id: "usb-BOX_2".into(),
                serial: Some("0123456789".into()),
                size_bytes: sdd.size_bytes,
            };
            change(&mut other, &sdd);
            now.push(other);
            let mut m = Mock {
                ids: ids_json(&now),
                ..mock()
            };
            let (r, _) = run_it(&p, &mut m, &TestDigest(true));
            (r, m.calls.iter().any(|(p, ..)| p == "systemd-repart"))
        };
        let by_id = twin(&|o, d| o.by_id.clone_from(&d.by_id));
        let serial = twin(&|o, d| o.serial.clone_from(&d.serial));
        for (r, erased) in [by_id, serial] {
            assert_eq!(r.unwrap_err().code, CODE_NO_IDENTITY);
            assert!(!erased);
        }
        // One box with two slots says one serial for both, and another size.
        let slots = twin(&|o, d| {
            o.serial.clone_from(&d.serial);
            o.size_bytes = d.size_bytes + 1;
        });
        assert_ne!(slots.0.err().map(|e| e.code), Some(CODE_NO_IDENTITY));
    }

    #[test]
    fn a_disk_swapped_while_another_is_written_is_never_erased() {
        let p = install("sda", &["sde", "sdd"]);
        for swap in ["sde", "sdd"] {
            let mut later = ids();
            let i = later.iter_mut().find(|i| i.name == swap).unwrap();
            i.by_id = "usb-SOMEONE_ELSES_PHOTOS".into();
            let mut m = Mock {
                ids_later: Some(ids_json(&later)),
                ..mock()
            };
            m.layout[0].1 = SYSTEM.to_vec();
            let (r, _) = run_it(&p, &mut m, &TestDigest(true));
            assert_eq!(r.unwrap_err().code, CODE_CHANGED, "{swap}");
            let dev = format!("/dev/{swap}");
            assert!(
                !m.calls
                    .iter()
                    .any(|(p, a, _)| p != "lsblk" && a.contains(&dev)),
                "{swap} was written"
            );
        }
    }

    /// `HOME` with the start stick updated in place (ADR 0026): the running
    /// start file is on its `alp-boot`, the ESP keeps the written one.
    fn updated_stick() -> (InstallPlan, Mock, ExecConfig) {
        let mut v: Value = serde_json::from_str(HOME).unwrap();
        for d in v["blockdevices"].as_array_mut().unwrap() {
            if d["name"] == "sdc" {
                d["children"]
                    .as_array_mut()
                    .unwrap()
                    .push(serde_json::json!({
                        "name": "sdc7", "path": "/dev/sdc7", "type": "part",
                        "size": 1u64 << 30, "parttype": BOOT_TYPE.to_lowercase(),
                        "partlabel": "alp-boot", "fstype": "vfat", "label": null,
                        "mountpoints": [null]
                    }));
            }
        }
        let list = v.to_string();
        let found = discover(
            &list,
            &Context {
                delete_os: &[],
                destroy_archive: &[],
                ours: alp_hw::inspect::blockdev::Ours::default(),
                boot_disk: Some("sdc"),
                sd_cards: &[],
                limits: limits(),
            },
        )
        .unwrap();
        let mut c = cfg();
        let (esp, boot) = (c.stick_esp_dir.clone(), stick_esp());
        let linux = std::path::Path::new(&boot).join("EFI/Linux");
        // Its first start: marked good (the counter goes) during the install.
        let name = |n: &str| linux.join(n).to_string_lossy().into_owned();
        let (first, good) = (name("alp-os_0.2.9+2-1.efi"), name("alp-os_0.2.9.efi"));
        std::fs::write(&first, b"MZ.. roothash=new ..").unwrap();
        c.roothash = Some("new".into());
        c.stick_esp_dir = format!("{esp}-mnt");
        let mut m = mock();
        m.list = list;
        m.mounts = vec![("/dev/sdc1", esp), ("/dev/sdc7", boot)];
        m.renamed = Some((first, good));
        m.lock = Some(c.update_lock.clone());
        let choice = install("sda", &[]).choice;
        (plan(&found, &choice).unwrap(), m, c)
    }

    #[test]
    fn a_stick_updated_in_place_gives_its_running_start_file() {
        let (p, mut m, c) = updated_stick();
        execute(&p, &ids(), &c, &mut m, &TestDigest(true), &mut |_| {}).unwrap();
        let copied: Vec<&String> = m
            .calls
            .iter()
            .filter(|(p, a, _)| p == "install" && a[3].contains("/EFI/Linux/"))
            .map(|(_, a, _)| &a[3])
            .collect();
        assert_eq!(copied.len(), 1);
        assert!(copied[0].ends_with("alp-os_0.2.9.efi"), "{copied:?}");
    }

    /// Started from the entry for older Macs: the new disk gets it too, as the
    /// one that starts by itself.
    fn older_mac() -> ExecConfig {
        let mut c = cfg();
        c.cmdline = r"quiet roothash=abc alp.esp=old initrd=\EFI\alp-os-mac\initrd".into();
        c.vendor = "Apple Inc.".into();
        let dir = std::path::Path::new(&c.stick_esp_dir);
        std::fs::create_dir_all(dir.join(older_mac::DIR)).unwrap();
        std::fs::create_dir_all(dir.join("loader/entries")).unwrap();
        for f in older_mac::FILES {
            std::fs::write(dir.join(older_mac::DIR).join(f), "x").unwrap();
        }
        let entry = format!("title t\noptions {}\n", c.cmdline);
        std::fs::write(dir.join(older_mac::ENTRY), entry).unwrap();
        c
    }

    #[test]
    fn an_older_mac_gets_the_entry_that_it_starts_with() {
        let p = install("sda", &[]);
        let written = |c: &ExecConfig| -> Vec<(String, Option<String>)> {
            let mut m = mock();
            execute(&p, &ids(), c, &mut m, &TestDigest(true), &mut |_| {}).unwrap();
            m.calls
                .into_iter()
                .filter(|(p, a, _)| p == "install" && a.len() == 5)
                .map(|(_, a, text)| {
                    let to = a[4].strip_prefix("/run/alp-installer/esp/").unwrap();
                    (to.to_string(), text)
                })
                .collect()
        };
        let c = older_mac();
        let got = written(&c);
        let names: Vec<&str> = got.iter().map(|g| g.0.as_str()).collect();
        assert_eq!(
            names,
            [
                "loader/loader.conf",
                "EFI/alp-os-mac/linux.efi",
                "EFI/alp-os-mac/initrd",
                "loader/entries/alp-os-older-macs.conf",
                "EFI/Linux/alp-os_0.2.8.efi",
            ]
        );
        let conf = got[0].1.as_deref().unwrap();
        assert!(
            conf.starts_with("editor no\n") && conf.ends_with("default alp-os-older-macs.conf\n")
        );
        let entry = got[3].1.as_deref().unwrap();
        assert!(
            !entry.contains("alp.esp=old") && entry.contains("roothash=abc"),
            "{entry}"
        );
        let uuid = entry
            .split("alp.esp=")
            .nth(1)
            .unwrap()
            .split(' ')
            .next()
            .unwrap();
        assert_eq!(uuid.len(), 36, "{entry}");
        // A Mac that starts the usual way: in the menu, not by itself.
        let mut c = older_mac();
        c.cmdline = "quiet roothash=abc".into();
        let got = written(&c);
        assert_eq!(got.len(), 5);
        assert!(!got[0].1.as_deref().unwrap().contains("default"));
        // Any other computer: nothing of it.
        c.vendor = "LENOVO".into();
        assert_eq!(written(&c).len(), 2);
    }

    #[test]
    fn an_older_mac_is_not_erased_when_the_entry_cannot_be_copied() {
        let p = install("sda", &[]);
        for file in ["EFI/alp-os-mac/initrd", older_mac::ENTRY] {
            let c = older_mac();
            std::fs::remove_file(std::path::Path::new(&c.stick_esp_dir).join(file)).unwrap();
            let mut m = mock();
            let e = execute(&p, &ids(), &c, &mut m, &TestDigest(true), &mut |_| {}).unwrap_err();
            assert_eq!((e.code, e.step), (CODE_STICK, 0), "{}", e.detail);
            assert!(!programs(&m).contains(&"systemd-repart".to_string()));
        }
    }

    #[test]
    fn nothing_is_erased_when_the_stick_lacks_what_the_install_copies() {
        let refused = |p: &InstallPlan, m: &mut Mock, c: &ExecConfig| {
            let e = execute(p, &ids(), c, m, &TestDigest(true), &mut |_| {}).unwrap_err();
            assert_eq!((e.code, e.step), (CODE_STICK, 0), "{}", e.detail);
            assert!(!programs(m).contains(&"systemd-repart".to_string()));
            let count = |what: &str| programs(m).iter().filter(|p| *p == what).count();
            assert_eq!(count("mount"), count("umount"), "nothing stays mounted");
        };
        // The running start file is nowhere on the stick.
        let (p, mut m, mut c) = updated_stick();
        c.roothash = Some("gone".into());
        refused(&p, &mut m, &c);
        // Several versions on it and no root hash to tell them apart.
        let (p, mut m, mut c) = updated_stick();
        c.roothash = None;
        refused(&p, &mut m, &c);
        // No loader.conf; an unknown running version.
        let p = install("sda", &[]);
        let c = cfg();
        std::fs::remove_file(format!("{}/loader/loader.conf", c.stick_esp_dir)).unwrap();
        refused(&p, &mut mock(), &c);
        let mut c = cfg();
        c.image_version.clear();
        refused(&p, &mut mock(), &c);
    }

    /// The memory cards reach the check right before the erase: without
    /// them a card would look like the computer's own disk there.
    #[test]
    fn a_memory_card_is_still_a_memory_card_at_the_last_check() {
        let list = HOME.replace("sde", "mmcblk1");
        let cards = vec!["mmcblk1".to_string()];
        let ctx = Context {
            delete_os: &[],
            destroy_archive: &[],
            ours: alp_hw::inspect::blockdev::Ours::default(),
            boot_disk: Some("sdc"),
            sd_cards: &cards,
            limits: limits(),
        };
        let choice = install("sda", &["sdd"]).choice;
        let p = plan(&discover(&list, &ctx).unwrap(), &choice).unwrap();
        let mut c = cfg();
        for (sd_cards, code) in [(cards.clone(), None), (vec![], Some(CODE_CHANGED))] {
            c.sd_cards = sd_cards;
            let mut m = mock();
            m.layout[0].1 = SYSTEM.to_vec();
            m.list.clone_from(&list);
            let r = execute(&p, &ids(), &c, &mut m, &TestDigest(true), &mut |_| {});
            assert_eq!(r.err().map(|e| e.code), code);
        }
    }

    /// An old archive disk without a by-id name is not found again after the
    /// install (`seed_check`): refused before the system disk is erased.
    #[test]
    fn an_old_archive_without_an_identity_stops_before_erasing() {
        let mut p = install("sda", &[]);
        p.choice.reopen_disks = vec!["sde".into()];
        let mut v: Value = serde_json::from_str(HOME).unwrap();
        for d in v["blockdevices"].as_array_mut().unwrap() {
            if d["name"] == "sde" {
                d["pttype"] = "gpt".into();
                d["children"] = serde_json::json!([{
                    "name": "sde1", "path": "/dev/sde1", "type": "part",
                    "size": 19_000_000_000_000u64,
                    "parttype": "0fc63daf-8483-4772-8e79-3d69d8477de4",
                    "partlabel": "alp-data", "fstype": "btrfs", "label": "alp-pool",
                    "mountpoints": [null]
                }]);
            }
        }
        let mut m = mock();
        m.list = v.to_string();
        let ctx = Context {
            delete_os: &[],
            destroy_archive: &[],
            ours: alp_hw::inspect::blockdev::Ours::default(),
            boot_disk: Some("sdc"),
            sd_cards: &[],
            limits: limits(),
        };
        let p = plan(&discover(&m.list, &ctx).unwrap(), &p.choice).unwrap();
        let mut unnamed = ids();
        unnamed[5].by_id.clear();
        m.ids = ids_json(&unnamed);
        let e = execute(&p, &unnamed, &cfg(), &mut m, &TestDigest(true), &mut |_| {}).unwrap_err();
        assert_eq!((e.code, e.step), (CODE_NO_IDENTITY, 0));
        assert!(!programs(&m).contains(&"systemd-repart".to_string()));
    }

    #[test]
    fn a_failing_step_stops_everything_after_it() {
        let p = install("sda", &["sde", "sdd"]);
        let mut m = mock();
        m.layout[0].1 = SYSTEM.to_vec();
        m.fail = Some("bootctl");
        let e = run_it(&p, &mut m, &TestDigest(true)).0.unwrap_err();
        assert_eq!((e.code, e.step), (CODE_COPY, 4));
        assert!(e.detail.contains("boom"));
        // Nothing after bootctl but unmounting the new ESP.
        let after: Vec<String> = programs(&m)
            .into_iter()
            .skip_while(|p| p != "bootctl")
            .skip(1)
            .collect();
        assert_eq!(after, ["umount"]);

        let mut m = mock();
        m.fail = Some("systemd-repart");
        let e = run_it(&p, &mut m, &TestDigest(true)).0.unwrap_err();
        assert_eq!((e.code, e.step), (CODE_PARTITION, 1));
        assert_eq!(
            programs(&m)
                .iter()
                .filter(|p| *p == "systemd-repart")
                .count(),
            1
        );
    }

    #[test]
    fn a_failed_seed_write_still_unmounts() {
        let p = install("sda", &["sde", "sdd"]);
        let mut m = mock();
        m.layout[0].1 = SYSTEM.to_vec();
        m.fail = Some("install");
        m.fail_arg = Some("/dev/stdin");
        let e = run_it(&p, &mut m, &TestDigest(true)).0.unwrap_err();
        assert_eq!((e.code, e.step), (CODE_SEED, 5));
        assert_eq!(programs(&m).last().unwrap(), "umount");
    }

    #[test]
    fn a_disk_outside_the_erase_list_is_a_safety_stop() {
        let mut p = install("sda", &["sde", "sdd"]);
        // A plan altered after confirmation (a bug): sdb is not in the erase list.
        p.steps[1] = Step::Partition {
            disk: "sdb".into(),
            layouts: vec![Layout::DataDisk],
        };
        let mut m = mock();
        m.layout[0].1 = SYSTEM.to_vec();
        // recheck catches the altered plan first.
        let e = run_it(&p, &mut m, &TestDigest(true)).0.unwrap_err();
        assert_eq!(e.code, CODE_CHANGED);
        // The guard itself, when reached.
        let mut events = |_: Progress| {};
        let c = cfg();
        let x = Exec {
            plan: &p,
            cfg: &c,
            runner: &mut m,
            progress: &mut events,
            step: 2,
        };
        assert_eq!(x.dev("sdb").unwrap_err().code, CODE_SAFETY);
        assert_eq!(x.dev("nvme0n1").unwrap_err().code, CODE_SAFETY);
        assert_eq!(x.dev("sde").unwrap(), "/dev/sde");
    }

    #[test]
    fn identical_partition_uuids_are_refused() {
        // Two data disks whose alp-data partitions read back with one UUID
        // (a repart seed that is not random): stop before the second disk
        // is used any further.
        let p = install("sda", &["sde", "sdd"]);
        let mut m = mock();
        m.layout[0].1 = SYSTEM.to_vec();
        m.same_uuid = true;
        let e = run_it(&p, &mut m, &TestDigest(true)).0.unwrap_err();
        assert_eq!((e.code, e.step), (CODE_PARTITION, 1));
        assert!(e.detail.contains("same UUID"));
    }

    #[test]
    fn identities_parse_from_lsblk() {
        let ids = parse_identities(
            r#"{"blockdevices":[{"name":"vda","id-link":null,"serial":null,"size":274877906944},
               {"name":"sda","id-link":"ata-WDC_X_123","serial":"123","size":4000787030016}]}"#,
        )
        .unwrap();
        assert_eq!(ids[0].by_id, "");
        assert_eq!(ids[0].serial, None);
        assert_eq!(ids[1].by_id, "ata-WDC_X_123");
        assert_eq!(ids[1].size_bytes, 4_000_787_030_016);
        assert!(parse_identities("{}").is_err());
    }

    #[test]
    fn version_labels_and_start_files() {
        assert!(label_matches("alp-os_@v", "alp-os_0.2.8", "0.2.8"));
        assert!(label_matches("esp", "esp", ""));
        assert!(!label_matches("alp-os_@v", "alp-os_", ""));
        assert!(!label_matches("alp-os_@v", "alp-os_x", "x"));
        assert!(!label_matches("alp-os_@v_verity", "alp-os_0.2.8", "0.2.8"));
        let dir = std::path::PathBuf::from(stick_esp()).join("EFI/Linux");
        assert!(
            pick_uki(&dir, Some("abc"))
                .unwrap()
                .ends_with("alp-os-6.12-1.efi")
        );
        assert!(pick_uki(&dir, Some("zzz")).is_err());
        assert!(pick_uki(&dir, None).is_err(), "two files, no root hash");
        // A needle across the 1 MiB read boundary is still found.
        let big = dir.parent().unwrap().join("big.efi");
        let mut data = vec![b'x'; (1 << 20) - 4];
        data.extend_from_slice(b"roothash=edge");
        std::fs::write(&big, &data).unwrap();
        assert!(file_contains(&big, b"roothash=edge").unwrap());
        assert!(!file_contains(&big, b"roothash=none").unwrap());
    }
}
