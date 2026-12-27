// SPDX-License-Identifier: AGPL-3.0-or-later
//! Setup v3 (ADR 0034): the archive of a system just installed from the
//! stick is prepared while still running from the stick, so the password
//! never crosses the restart.
//!
//! `alpctl live target ...` is started by alpd under `unshare --mount
//! --propagation private`: in that private mount namespace the installed
//! disk's `alp-state` partition is mounted over `/var/lib/alp`, and the
//! installed disk stands in for "the system disk" ([`system_disk`]), so the
//! existing code runs unchanged on the installed disk: the index on its
//! `alp-index` partition (with the password, or plain), the TPM key slot
//! (PCR 7, ADR 0012), `pool::create` from the installer's seed (rediscovery,
//! `safety::check_member`, plan digest), the pool record, and the recovery
//! code's key slot. Every run closes what it opened (mounts and LUKS
//! mappings) before it ends; nothing stays open into the restart.
//!
//! Secrets (the password, the recovery secret) come on stdin only, one per
//! line, and are never written to argv, the environment or a log.

use std::fs;
use std::io::Read;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use alp_hw::DiskInfo;
use alp_hw::firstboot::FirstbootSeed;
use alp_hw::inspect;
use zeroize::Zeroizing;

use crate::archive::{FILES_MNT, STATE_DIR, STATE_LABEL};

/// Something in the preparing failed (catalog).
pub const CODE_FAILED: &str = "ALP-INST-409";
/// The installed disk is not in the state this step needs (catalog).
pub const CODE_NOT_READY: &str = "ALP-INST-410";

/// Where the installed disk's `alp-state` is mounted first (inside the
/// helper's own mount namespace), before it is bound over [`STATE_DIR`].
const TARGET_STATE: &str = "/run/alp/target-state";
/// Label of the index partition the install made (`45-index.conf`).
const INDEX_LABEL: &str = "alp-index";
/// What is carried from the stick to the installed system (no archive
/// data): the screen's preferences (time zone, scale) and the remembered
/// Wi-Fi networks (owner, 2026-12-05).
/// So does the archive's name typed in setup (name.rs): the archive on
/// the installed disk gets it when it opens for the first time.
const CARRY_FILES: [&str; 2] = ["live/prefs.json", crate::name::WAITING];
const CARRY_DIR: &str = "iwd";
/// The Wi-Fi firmware installed in setup (ADR 0042), so the installed
/// system has Wi-Fi at its first start without the phone or cable again.
const CARRY_FIRMWARE: &str = "firmware";

static DISK: OnceLock<String> = OnceLock::new();

/// The installed disk this helper works on (kernel name), once set.
pub fn disk() -> Option<&'static str> {
    DISK.get().map(String::as_str)
}

/// "The system disk" for the index and the state partition: the disk ALP-OS
/// runs from, or in the helper the installed disk (never the running one).
pub(crate) fn system_disk(disks: &[DiskInfo]) -> Option<&DiskInfo> {
    pick_system(disks, disk())
}

fn pick_system<'a>(disks: &'a [DiskInfo], target: Option<&str>) -> Option<&'a DiskInfo> {
    match target {
        None => disks.iter().find(|d| d.is_system_disk),
        Some(n) => disks.iter().find(|d| d.id.0 == n && !d.is_system_disk),
    }
}

/// A GPT partition UUID's shape (36 characters, hex and dashes).
pub fn uuid_shape(s: &str) -> bool {
    s.len() == 36
        && s.char_indices().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                c == '-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}

/// The `alp-state` partition UUID of the disk just installed (`name`, the
/// installer's kernel name): alpd reads it right after the install, so the
/// helper finds the same disk later even if kernel names changed (review).
/// Never the disk ALP-OS runs from.
pub fn state_partuuid(disks: &[DiskInfo], name: &str) -> Option<String> {
    disks
        .iter()
        .find(|d| d.id.0 == name && !d.is_system_disk)?
        .partitions
        .iter()
        .find(|p| p.label == STATE_LABEL && uuid_shape(&p.partition_uuid))
        .map(|p| p.partition_uuid.to_ascii_lowercase())
}

/// The installed disk by its `alp-state` partition UUID; never the disk
/// ALP-OS runs from.
pub fn disk_of_state<'a>(disks: &'a [DiskInfo], partuuid: &str) -> Option<&'a DiskInfo> {
    if !uuid_shape(partuuid) {
        return None;
    }
    // A copy of a disk has the same UUIDs, and which of the two is mounted by
    // that name is luck: then none is.
    let same = |p: &&alp_hw::PartitionInfo| p.partition_uuid.eq_ignore_ascii_case(partuuid);
    if disks
        .iter()
        .flat_map(|d| &d.partitions)
        .filter(same)
        .count()
        != 1
    {
        return None;
    }
    disks.iter().find(|d| {
        !d.is_system_disk
            && d.partitions
                .iter()
                .any(|p| p.label == STATE_LABEL && p.partition_uuid.eq_ignore_ascii_case(partuuid))
    })
}

/// The installed disk has its index partition: our label and our type UUID
/// (as the stick's own index is found, review note).
fn has_index_partition(d: &DiskInfo) -> bool {
    d.partitions.iter().any(|p| {
        p.label == INDEX_LABEL
            && !p.name.is_empty()
            && p.type_uuid.eq_ignore_ascii_case(crate::index::TYPE_UUID)
    })
}

/// The protection chosen in setup (ADR 0016 levels).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protection {
    /// Encrypted index and encrypted pool (the recovery words).
    Password,
    /// A password for the system only; files open (ADR 0029).
    Console,
    /// No password; files open.
    None,
}

impl Protection {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "password" => Some(Self::Password),
            "console" => Some(Self::Console),
            "none" => Some(Self::None),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::Console => "console",
            Self::None => "none",
        }
    }
}

/// A refusal or failure with its catalog code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failed {
    pub code: &'static str,
    pub detail: String,
}

fn not_ready(detail: impl Into<String>) -> Failed {
    Failed {
        code: CODE_NOT_READY,
        detail: detail.into(),
    }
}

fn failed(detail: impl Into<String>) -> Failed {
    Failed {
        code: CODE_FAILED,
        detail: detail.into(),
    }
}

/// The secrets on stdin: the password (line 1, may be empty) and the
/// recovery secret (line 2, optional). Never more than two lines.
pub(crate) fn split_secrets(text: &str) -> (Zeroizing<String>, Option<Zeroizing<String>>) {
    let mut lines = text.splitn(3, '\n');
    let pw = Zeroizing::new(
        lines
            .next()
            .unwrap_or("")
            .trim_end_matches('\r')
            .to_string(),
    );
    let secret = lines
        .next()
        .map(|s| s.trim_end_matches('\r'))
        .filter(|s| !s.is_empty())
        .map(|s| Zeroizing::new(s.to_string()));
    (pw, secret)
}

/// The installer's seed on the installed disk is one this step can make an
/// archive from: members, not "choose", not an old archive to open.
fn seed_ok(seed_text: Option<&str>) -> Result<FirstbootSeed, Failed> {
    let text = seed_text.ok_or_else(|| not_ready("the installed disk has no first-start seed"))?;
    let seed = FirstbootSeed::from_toml(text).map_err(|e| not_ready(format!("seed: {e}")))?;
    if seed.choose_archive || seed.members.is_empty() {
        return Err(not_ready("the seed names no disks for the photos"));
    }
    if seed.reopen {
        return Err(not_ready(
            "the seed opens an old archive; that is done after the restart",
        ));
    }
    Ok(seed)
}

/// No member of the seed's pool is a partition of the disk ALP-OS runs
/// from (in the helper: the stick).
fn members_off_stick(seed: &FirstbootSeed, disks: &[DiskInfo]) -> Result<(), Failed> {
    let on_stick = seed.members.iter().any(|m| {
        disks.iter().any(|d| {
            d.is_system_disk
                && d.partitions
                    .iter()
                    .any(|p| p.partition_uuid.eq_ignore_ascii_case(&m.partition_uuid))
        })
    });
    if on_stick {
        return Err(not_ready(
            "the seed names a partition of the disk ALP-OS runs from",
        ));
    }
    Ok(())
}

/// Where a `prepare` starts (a stopped one goes on; review should-fix 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Resume {
    /// Nothing there yet: the index, then the pool.
    Fresh,
    /// The index exists: open it, then the pool (from the seed).
    Index,
    /// The pool exists too: open both (the recovery code, if any, next).
    Pool,
}

/// What `prepare` does on the installed disk: from its seed, whether it has
/// a pool record, and the index's protection when one was set up
/// ([`crate::index::protection`]: `password` / `strong` / `console` /
/// `none`). Never with another protection than the one set up.
pub(crate) fn plan_prepare(
    seed_text: Option<&str>,
    has_record: bool,
    index_level: Option<&str>,
    want: Protection,
) -> Result<Resume, Failed> {
    let Some(level) = index_level else {
        if has_record {
            return Err(not_ready(
                "the installed disk has an archive but no index; install again",
            ));
        }
        seed_ok(seed_text)?;
        return Ok(Resume::Fresh);
    };
    let same = match want {
        Protection::Password => matches!(level, "password" | "strong"),
        Protection::Console => level == "console",
        Protection::None => level == "none",
    };
    if !same {
        return Err(not_ready(
            "the installed disk was prepared with another protection; install again",
        ));
    }
    if has_record {
        return Ok(Resume::Pool);
    }
    seed_ok(seed_text)?;
    Ok(Resume::Index)
}

/// A step's result once its run closed what it opened: a close that fails
/// after the step succeeded is only logged (its private mounts end with the
/// helper; `finish` closes any LUKS mapping left), never a failed step.
fn closed_after(r: Result<(), Failed>, closed: Result<(), String>) -> Result<(), Failed> {
    r?;
    if let Err(e) = closed {
        eprintln!("closing the installed disk (finish closes what is left): {e}");
    }
    Ok(())
}

/// Copy the carried files from the stick's state (`from`) to the installed
/// disk's (`to`): mode 0600, regular files only, never their contents in a
/// message. A missing source is skipped.
pub(crate) fn carry_over(from: &Path, to: &Path) -> Result<(), String> {
    let copy = |src: &Path, dst: &Path| -> Result<(), String> {
        let body = Zeroizing::new(fs::read(src).map_err(|e| format!("{}: {e}", src.display()))?);
        if let Some(dir) = dst.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        // Beside it first: a second try never leaves half of a good copy.
        let mut new = dst.as_os_str().to_owned();
        new.push(".new");
        let new = PathBuf::from(new);
        let gone = match fs::remove_file(&new) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
        gone.and_then(|()| {
            let mut f = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&new)?;
            std::io::Write::write_all(&mut f, &body)?;
            f.sync_all()?;
            fs::rename(&new, dst)?;
            match dst.parent() {
                Some(dir) => fs::File::open(dir)?.sync_all(),
                None => Ok(()),
            }
        })
        .map_err(|e| format!("{}: {e}", dst.display()))
    };
    // Only what is not there is left out, never what cannot be read.
    let there = |r: std::io::Result<fs::Metadata>, at: &Path| match r {
        Ok(m) => Ok(m.is_file()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("{}: {e}", at.display())),
    };
    for rel in CARRY_FILES {
        let file = from.join(rel);
        if there(fs::metadata(&file), &file)? {
            copy(&file, &to.join(rel))?;
        }
    }
    let dir = from.join(CARRY_DIR);
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => Some(entries),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("{}: {e}", dir.display())),
    };
    if let Some(entries) = entries {
        let out = to.join(CARRY_DIR);
        fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
        fs::set_permissions(&out, fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
        for e in entries {
            let e = e.map_err(|e| format!("{}: {e}", dir.display()))?;
            let p = e.path();
            if there(fs::symlink_metadata(&p), &p)? {
                copy(&p, &out.join(e.file_name()))?;
            }
        }
    }
    let (fw, out) = (from.join(CARRY_FIRMWARE), to.join(CARRY_FIRMWARE));
    for k in alp_hw::wifidrivers::KNOWN {
        let mark = alp_hw::wifidrivers::marker(&fw, k.plan);
        if !mark.is_file() {
            continue;
        }
        // Optional: the driver can be downloaded again.
        let entries = match fs::read_dir(fw.join(k.plan)) {
            Ok(entries) => entries,
            Err(e) => {
                eprintln!("alpd: Wi-Fi driver not kept: {e}");
                continue;
            }
        };
        for e in entries.flatten() {
            if e.file_type().is_ok_and(|t| t.is_file()) {
                copy(&e.path(), &out.join(k.plan).join(e.file_name()))?;
            }
        }
        // Last: it says that the files are complete.
        copy(&mark, &alp_hw::wifidrivers::marker(&out, k.plan))?;
    }
    Ok(())
}

fn run(cmd: &str, args: &[&str]) -> Result<(), String> {
    let o = Command::new(cmd)
        .args(args)
        .output()
        .map_err(|e| format!("{cmd}: {e}"))?;
    if o.status.success() {
        Ok(())
    } else {
        Err(format!(
            "{cmd} failed: {}",
            String::from_utf8_lossy(&o.stderr).trim()
        ))
    }
}

/// Not known counts as mounted: nothing goes on, or is called closed, then.
fn mounted(at: &str) -> bool {
    crate::mountinfo().map_or(true, |m| {
        m.lines().any(|l| l.split_whitespace().nth(4) == Some(at))
    })
}

/// This process has its own mount namespace (never the machine's): binding
/// the installed disk's state over `/var/lib/alp` must not hide the stick's
/// state from alpd. Fail closed when it cannot be read.
fn private_mounts() -> bool {
    match (
        fs::read_link("/proc/self/ns/mnt"),
        fs::read_link("/proc/1/ns/mnt"),
    ) {
        (Ok(me), Ok(init)) => me != init,
        _ => false,
    }
}

/// The stick itself has no index, no pool record and no open archive: only
/// then may the helper close every `alp-index` / `alp-pool-*` mapping
/// (review blocker 2; alpd also checks the stick is still in setup).
fn stick_clear(has_index: bool, has_record: bool, archive_open: bool) -> Result<(), Failed> {
    if has_index || has_record || archive_open {
        return Err(not_ready(
            "this stick has its own password or archive; install from a fresh stick",
        ));
    }
    Ok(())
}

/// [`stick_clear`] for the running stick. Called before the installed
/// disk's state is bound over [`STATE_DIR`], so it reads the stick's own.
fn check_stick() -> Result<(), Failed> {
    if mounted(STATE_DIR) && mounted(TARGET_STATE) {
        return Err(not_ready("the installed disk's state is mounted already"));
    }
    stick_clear(
        crate::index::configured().is_some(),
        crate::pool::record().is_some(),
        mounted(FILES_MNT),
    )
}

/// Mount the installed disk's state over [`STATE_DIR`] (after copying the
/// carried files when `carry`). `target`: the installed disk's `alp-state`
/// partition UUID ([`state_partuuid`]). Checks the disk first.
fn enter(target: &str, carry: bool) -> Result<(), Failed> {
    if !private_mounts() {
        return Err(not_ready(
            "the helper must run in its own mount namespace (unshare --mount)",
        ));
    }
    if !uuid_shape(target) {
        return Err(not_ready(
            "that is not the installed disk's state partition",
        ));
    }
    check_stick()?;
    // A run that was killed (power, OOM, alpd stopped) left its LUKS
    // mappings open (its mounts ended with it): close them first, so a
    // resumed prepare can open or make them again. Only ours, and only
    // because the stick has none of its own (check_stick).
    for m in leftover_mappers(&mapper_names().map_err(failed)?) {
        close_leftover(&m).map_err(|e| failed(format!("closing what a stopped run left: {e}")))?;
    }
    let _ = run("udevadm", &["settle", "--timeout=30"]);
    let report = inspect::inspect(&inspect::Roots::system());
    let found = disk_of_state(&report.disks, target)
        .ok_or_else(|| not_ready("the installed disk was not found"))?;
    let name = found.id.0.clone();
    match DISK.get() {
        Some(d) if *d != name => {
            return Err(not_ready("another installed disk was named already"));
        }
        Some(_) => {}
        None => {
            let _ = DISK.set(name);
        }
    }
    let d =
        system_disk(&report.disks).ok_or_else(|| not_ready("the installed disk was not found"))?;
    // The state partition by the UUID it was pinned with, never by a
    // kernel name that may have moved.
    let state = format!("/dev/disk/by-partuuid/{}", target.to_ascii_lowercase());
    if !has_index_partition(d) {
        return Err(not_ready("the installed disk has no alp-index"));
    }
    fs::create_dir_all(TARGET_STATE).map_err(|e| failed(e.to_string()))?;
    run(
        "mount",
        &[
            "-t",
            "ext4",
            "-o",
            "nosuid,nodev,noexec",
            &state,
            TARGET_STATE,
        ],
    )
    .map_err(failed)?;
    // The installed disk's state is new: the folders the stick's own state
    // has (live/ for the index config, the console and admin passwords).
    fs::create_dir_all(Path::new(TARGET_STATE).join("live"))
        .map_err(|e| failed(format!("the installed disk's state: {e}")))?;
    if carry {
        carry_over(Path::new(STATE_DIR), Path::new(TARGET_STATE))
            .map_err(|e| failed(format!("carrying the settings over: {e}")))?;
    }
    run("mount", &["--bind", TARGET_STATE, STATE_DIR]).map_err(failed)?;
    Ok(())
}

/// Close everything this run opened, the archive views first, then any
/// LUKS mapping of ours (also one a failed step left). Best effort on every
/// step; the first error is returned. Only after [`check_stick`] (the stick
/// itself has no index or pool), and alpd runs the helper only while the
/// stick is still in setup.
fn leave() -> Result<(), String> {
    let mut first: Option<String> = None;
    let mut note = |r: Result<(), String>| {
        if let Err(e) = r
            && first.is_none()
        {
            first = Some(e);
        }
    };
    for at in [
        crate::immich::STORE,
        crate::immich::DATA,
        FILES_MNT,
        crate::pool::TOP_MNT,
        crate::index::MNT,
        STATE_DIR,
        TARGET_STATE,
    ] {
        if mounted(at) {
            note(run("umount", &[at]));
        }
    }
    match mapper_names() {
        Ok(names) => {
            for m in leftover_mappers(&names) {
                note(run("cryptsetup", &["close", &m]));
            }
        }
        Err(e) => note(Err(e)),
    }
    let _ = Command::new("sync").status();
    first.map_or(Ok(()), Err)
}

fn mapper_names() -> Result<Vec<String>, String> {
    let read = || -> std::io::Result<Vec<String>> {
        fs::read_dir("/dev/mapper")?
            .map(|e| Ok(e?.file_name().to_string_lossy().into_owned()))
            .collect()
    };
    match read() {
        // No device mapper, so no mapping.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        r => r.map_err(|e| format!("the open disks cannot be listed: {e}")),
    }
}

/// `prepare` (`disk`: the installed disk's `alp-state` partition UUID): the index (with the password, or plain), the TPM slot, the
/// pool from the seed, the pool record; with `secret` also the recovery
/// code's pending key slot (confirmed later with [`commit`]).
pub fn prepare(
    disk: &str,
    protection: Protection,
    password: &str,
    secret: Option<&str>,
    say: &mut dyn FnMut(&str),
) -> Result<(), Failed> {
    match (protection, password.is_empty(), secret.is_some()) {
        (Protection::None, false, _) => return Err(not_ready("no password goes with none")),
        (Protection::Password | Protection::Console, true, _) => {
            return Err(not_ready("this protection needs the password"));
        }
        (Protection::Console | Protection::None, _, true) => {
            return Err(not_ready("open files get no recovery code"));
        }
        _ => {}
    }
    say("Checking the installed disk…");
    enter(disk, true)?;
    let r = prepare_inside(protection, password, secret, say);
    closed_after(r, leave())
}

fn prepare_inside(
    protection: Protection,
    password: &str,
    secret: Option<&str>,
    say: &mut dyn FnMut(&str),
) -> Result<(), Failed> {
    let seed_text = fs::read_to_string(crate::pool::SEED).ok();
    let level = crate::index::configured().map(|_| crate::index::protection());
    let resume = plan_prepare(
        seed_text.as_deref(),
        crate::pool::record().is_some(),
        level,
        protection,
    )?;
    if resume != Resume::Pool
        && let Ok(seed) = seed_ok(seed_text.as_deref())
    {
        let disks = inspect::inspect(&inspect::Roots::system()).disks;
        members_off_stick(&seed, &disks)?;
    }
    let index_failed = |e: crate::fail::Fail| failed(format!("the index: {}", e.message));
    match (resume, protection) {
        (Resume::Fresh, Protection::Password) => {
            crate::index::setup(password, say).map_err(index_failed)?
        }
        (Resume::Fresh, Protection::Console) => {
            crate::index::setup_plain(Some(password), say).map_err(index_failed)?
        }
        (Resume::Fresh, Protection::None) => {
            crate::index::setup_plain(None, say).map_err(index_failed)?
        }
        // Stopped before: open what was made and go on.
        (_, Protection::None) => {
            say("Opening what was prepared before…");
            if !crate::index::is_open() {
                crate::index::tpm_unlock().map_err(|e| failed(format!("the index: {e}")))?;
            }
        }
        (_, Protection::Password | Protection::Console) => {
            say("Opening what was prepared before…");
            crate::index::unlock(password).map_err(index_failed)?;
            if protection == Protection::Password {
                // The TPM slot may not have been made yet.
                crate::index::tpm_refresh(password);
            }
        }
    }
    if protection != Protection::None {
        crate::admin::set_password(password)
            .map_err(|e| failed(format!("the maintenance login: {e}")))?;
    }
    crate::pool::create(false, say).map_err(|e| Failed {
        code: if e.code == "ALP-INST-005" {
            "ALP-INST-005"
        } else {
            CODE_FAILED
        },
        detail: format!("the archive: {}", e.detail),
    })?;
    if let Some(s) = secret {
        say("Adding your recovery code…");
        crate::pool::recovery_bind(s).map_err(|e| failed(format!("the recovery code: {e}")))?;
    }
    if protection != Protection::None {
        // ADR 0041: the password alone also opens an encrypted archive
        // (nothing to do for an unencrypted one).
        say("Adding your password to the archive disks…");
        crate::pool::password_sync(password, true)
            .map_err(|e| failed(format!("the password key: {e}")))?;
    }
    Ok(())
}

/// Open the installed index with the password (encrypted level only).
fn open_index(password: &str) -> Result<(), Failed> {
    crate::index::unlock(password).map_err(|e| failed(format!("the index: {}", e.message)))
}

/// `bind`: a new recovery code's pending key slot (after a [`cancel`]).
pub fn bind(disk: &str, password: &str, secret: &str) -> Result<(), Failed> {
    enter(disk, false)?;
    let r = open_index(password).and_then(|()| {
        crate::pool::open().map_err(|e| failed(format!("the archive: {e}")))?;
        crate::pool::recovery_bind(secret).map_err(|e| failed(format!("the recovery code: {e}")))
    });
    closed_after(r, leave())
}

/// `commit`: the words were typed back; the pending code stays. `words`
/// (the code's words, space-separated, on stdin after the password): the
/// check of the words is kept in the index for a later password change
/// (ADR 0054). It is removed before the commit and written after it, so it
/// never belongs to words that no longer open the archive.
pub fn commit(disk: &str, password: &str, words: Option<&str>) -> Result<(), Failed> {
    enter(disk, false)?;
    let r = open_index(password).and_then(|()| {
        crate::index::words_check_remove().map_err(|e| failed(format!("the words' check: {e}")))?;
        crate::pool::recovery_commit().map_err(|e| failed(format!("the recovery code: {e}")))?;
        if let Some(w) = words {
            let w = Zeroizing::new(crate::recovery::split_words(w));
            // Without the check a password change asks for all 12 words:
            // never a reason to fail the commit that already happened.
            if let Err(e) = crate::index::words_check_write(&w) {
                eprintln!("ALP-OS Live: target: the words' check was not kept: {e}");
            }
        }
        Ok(())
    });
    closed_after(r, leave())
}

/// `cancel`: forget a code that was not confirmed.
pub fn cancel(disk: &str, password: &str) -> Result<(), Failed> {
    enter(disk, false)?;
    let r = open_index(password).map(|()| crate::pool::recovery_cancel());
    closed_after(r, leave())
}

/// Close a mapping a killed run left. Its mount namespace ends a moment
/// after its last process, so the mapping can stay busy for a second or two
/// (T-INST-06): try again for up to 10 s.
fn close_leftover(m: &str) -> Result<(), String> {
    let by = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let last = run("cryptsetup", &["close", m]);
        if last.is_ok() || std::time::Instant::now() >= by {
            return last;
        }
        let _ = run("udevadm", &["settle", "--timeout=2"]);
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
}

/// LUKS mappings a run may have left (a crash in the middle).
fn leftover_mappers(names: &[String]) -> Vec<String> {
    names
        .iter()
        .filter(|n| n.as_str() == "alp-index" || n.starts_with("alp-pool-"))
        .cloned()
        .collect()
}

/// `finish`: before the restart, close any mapping a cut-off run left.
/// alpd calls it only when the stick itself has no index or pool open.
pub fn finish() -> Result<(), Failed> {
    if !private_mounts() {
        return Err(not_ready(
            "the helper must run in its own mount namespace (unshare --mount)",
        ));
    }
    check_stick()?;
    for m in leftover_mappers(&mapper_names().map_err(failed)?) {
        close_leftover(&m).map_err(failed)?;
    }
    if mounted(FILES_MNT) {
        return Err(failed("an archive is still open"));
    }
    Ok(())
}

/// All of it or an error: half a password is another password.
fn read_stdin() -> Result<Zeroizing<String>, Failed> {
    const MOST: u64 = 64 * 1024;
    let mut s = Zeroizing::new(String::with_capacity(MOST as usize + 1));
    let n = std::io::stdin()
        .take(MOST + 1)
        .read_to_string(&mut s)
        .map_err(|e| failed(format!("the input: {e}")))?;
    if n as u64 > MOST {
        return Err(not_ready("the input is too long"));
    }
    Ok(s)
}

/// `alpctl live target prepare <state-partuuid> <password|console|none> | bind <state-partuuid>
/// | commit <state-partuuid> | cancel <state-partuuid> | finish`. Prints `PROGRESS <text>`
/// lines and `RESULT ok` or `RESULT <code>` (the detail on stderr).
pub fn cli(args: &[&str]) -> i32 {
    let mut say = |m: &str| println!("PROGRESS {m}");
    let input = match args {
        ["prepare", ..] | ["bind" | "commit" | "cancel", _] => read_stdin(),
        _ => Ok(Zeroizing::new(String::new())),
    };
    let input = match input {
        Ok(i) => i,
        Err(f) => return said(Err(f)),
    };
    let r = match args {
        ["prepare", disk, level] => match Protection::parse(level) {
            Some(p) => {
                let (pw, secret) = split_secrets(&input);
                prepare(
                    disk,
                    p,
                    &pw,
                    secret.as_deref().map(String::as_str),
                    &mut say,
                )
            }
            None => Err(not_ready("unknown protection")),
        },
        ["bind", disk] => match split_secrets(&input) {
            (pw, Some(secret)) => bind(disk, &pw, &secret),
            _ => Err(not_ready("bind needs the password and the code")),
        },
        ["commit", disk] => {
            let (pw, words) = split_secrets(&input);
            commit(disk, &pw, words.as_deref().map(String::as_str))
        }
        ["cancel", disk] => cancel(disk, &split_secrets(&input).0),
        ["finish"] => finish(),
        _ => {
            eprintln!(
                "usage: alpctl live target prepare <state-partuuid> <password|console|none> | bind <state-partuuid> | commit <state-partuuid> | cancel <state-partuuid> | finish"
            );
            return 2;
        }
    };
    said(r)
}

fn said(r: Result<(), Failed>) -> i32 {
    match r {
        Ok(()) => {
            println!("RESULT ok");
            0
        }
        Err(f) => {
            eprintln!("{}: {}", f.code, f.detail);
            println!("RESULT {}", f.code);
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alp_hw::{DiskId, DiskTransport, PartitionInfo};

    fn uuid_of(name: &str) -> String {
        let n: u32 = name.bytes().map(u32::from).sum();
        format!("{n:08x}-0000-4000-8000-000000000006")
    }

    fn disk(name: &str, system: bool) -> DiskInfo {
        DiskInfo {
            id: DiskId(name.into()),
            model: String::new(),
            serial: None,
            size_bytes: 1 << 36,
            transport: DiskTransport::Virtio,
            rotational: false,
            removable: false,
            is_system_disk: system,
            partitions: vec![PartitionInfo {
                name: format!("{name}6"),
                partition_uuid: uuid_of(name),
                type_uuid: "t".into(),
                label: STATE_LABEL.into(),
                size_bytes: 1 << 31,
            }],
        }
    }

    #[test]
    fn the_installed_disk_stands_in_for_the_system_disk_never_the_stick() {
        let disks = vec![disk("sda", true), disk("vdb", false)];
        // Not in the helper: the disk ALP-OS runs from.
        assert_eq!(pick_system(&disks, None).unwrap().id.0, "sda");
        // In the helper: only the named installed disk.
        assert_eq!(pick_system(&disks, Some("vdb")).unwrap().id.0, "vdb");
        // Naming the running stick finds nothing (fail closed).
        assert!(pick_system(&disks, Some("sda")).is_none());
        assert!(pick_system(&disks, Some("vdc")).is_none());
    }

    #[test]
    fn the_installed_disk_is_pinned_by_its_state_partition() {
        // Review: a kernel name can change (a disk plugged in or out); the
        // alp-state partition's UUID, read right after the install, cannot.
        let disks = vec![disk("sda", true), disk("vdb", false), disk("vdc", false)];
        let u = state_partuuid(&disks, "vdb").unwrap();
        assert_eq!(u, uuid_of("vdb"));
        assert_eq!(disk_of_state(&disks, &u).unwrap().id.0, "vdb");
        assert_eq!(
            disk_of_state(&disks, &u.to_uppercase()).unwrap().id.0,
            "vdb"
        );
        // Never the running stick, by name or by its state partition.
        assert_eq!(state_partuuid(&disks, "sda"), None);
        let stick = state_partuuid(&[disk("sda", false)], "sda").unwrap();
        assert!(disk_of_state(&disks, &stick).is_none());
        assert!(disk_of_state(&disks, "not-a-uuid").is_none());
        // Its copy is connected too: not known which one would be mounted.
        let mut twice = disks.to_vec();
        let mut copy = disk_of_state(&disks, &u).unwrap().clone();
        copy.id.0 = "vdz".into();
        twice.push(copy);
        assert!(disk_of_state(&twice, &u).is_none());
        assert!(uuid_shape(&u));
        for bad in ["", "vdb", "../../x", "0000-0000", &format!("{u}0")] {
            assert!(!uuid_shape(bad), "{bad}");
        }
    }

    #[test]
    fn the_index_partition_is_known_by_label_and_type() {
        let mut d = disk("vdb", false);
        let idx = |t: &str| PartitionInfo {
            name: "vdb5".into(),
            partition_uuid: uuid_of("vdb5"),
            type_uuid: t.into(),
            label: INDEX_LABEL.into(),
            size_bytes: 1 << 30,
        };
        assert!(!has_index_partition(&d));
        d.partitions
            .push(idx("0FC63DAF-8483-4772-8E79-3D69D8477DE4"));
        assert!(!has_index_partition(&d), "a label alone is not enough");
        d.partitions
            .push(idx(&crate::index::TYPE_UUID.to_lowercase()));
        assert!(has_index_partition(&d));
    }

    #[test]
    fn no_member_of_the_new_pool_is_on_the_running_stick() {
        // Review note: in the helper the stick is "the system disk"; a seed
        // member there is refused (the installed system's own alp-data
        // partition stays a valid member on the installed disk).
        let seed = FirstbootSeed::from_toml(&members_seed()).unwrap();
        let u = "1b4e28ba-2fa1-11d2-883f-0016d3cca427";
        let mut target = disk("vdb", false);
        target.partitions[0].partition_uuid = u.to_uppercase();
        assert!(members_off_stick(&seed, &[disk("sda", true), target.clone()]).is_ok());
        let mut stick = disk("sda", true);
        stick.partitions[0].partition_uuid = u.into();
        assert_eq!(
            members_off_stick(&seed, &[stick, disk("vdb", false)])
                .unwrap_err()
                .code,
            CODE_NOT_READY
        );
    }

    #[test]
    fn secrets_come_one_per_line() {
        let (pw, s) = split_secrets("pass word\nsecret-x\n");
        assert_eq!(pw.as_str(), "pass word");
        assert_eq!(s.as_deref().map(String::as_str), Some("secret-x"));
        let (pw, s) = split_secrets("");
        assert!(pw.is_empty() && s.is_none());
        let (pw, s) = split_secrets("pw\n\n");
        assert_eq!(pw.as_str(), "pw");
        assert!(s.is_none());
    }

    fn members_seed() -> String {
        "format_version = 1\ninstaller_version = \"0.2.88\"\nprofile = \"generic-x86_64\"\n\
         protection_tier = \"standard\"\ndata_profile = \"dup\"\nmetadata_profile = \"dup\"\n\
         usable_bytes = 1000\nprotection = \"bit-rot-only\"\nconfirmed_at = \"2026-12-05T09:30:00Z\"\n\
         plan_digest = \"0000000000000000000000000000000000000000000000000000000000000000\"\n\n\
         [[members]]\nby_id = \"virtio-ALPDATA02\"\nserial = \"ALPDATA02\"\nsize_bytes = 1000\n\
         partition_uuid = \"1b4e28ba-2fa1-11d2-883f-0016d3cca427\"\n"
            .into()
    }

    #[test]
    fn only_a_fresh_install_with_disks_is_prepared() {
        let s = members_seed();
        let pw = Protection::Password;
        assert_eq!(plan_prepare(Some(&s), false, None, pw), Ok(Resume::Fresh));
        assert_eq!(
            plan_prepare(None, false, None, pw).unwrap_err().code,
            CODE_NOT_READY
        );
        let choose = "format_version = 1\ninstaller_version = \"0.2.87\"\nprofile = \"generic-x86_64\"\n\
                      protection_tier = \"standard\"\narchive = \"choose\"\nconfirmed_at = \"2026-12-01T09:30:00Z\"\n";
        assert_eq!(
            plan_prepare(Some(choose), false, None, pw)
                .unwrap_err()
                .code,
            CODE_NOT_READY
        );
        let reopen = format!("reopen = true\n{s}");
        assert_eq!(
            plan_prepare(Some(&reopen), false, None, pw)
                .unwrap_err()
                .code,
            CODE_NOT_READY
        );
    }

    #[test]
    fn a_stopped_prepare_resumes_where_it_stopped() {
        // Review should-fix 4: preparing again after a failure goes on
        // with what is there (the index, then the pool), never refuses.
        let s = members_seed();
        let p = Protection::Password;
        assert_eq!(
            plan_prepare(Some(&s), false, Some("password"), p),
            Ok(Resume::Index)
        );
        // The pool exists (the seed is gone): only the recovery code and
        // the closing are left.
        assert_eq!(
            plan_prepare(None, true, Some("password"), p),
            Ok(Resume::Pool)
        );
        assert_eq!(
            plan_prepare(None, true, Some("none"), Protection::None),
            Ok(Resume::Pool)
        );
        assert_eq!(
            plan_prepare(Some(&s), false, Some("console"), Protection::Console),
            Ok(Resume::Index)
        );
        // Never with another protection than the one already set up.
        for (level, want) in [
            ("password", Protection::Console),
            ("none", Protection::Password),
            ("console", Protection::None),
        ] {
            assert_eq!(
                plan_prepare(Some(&s), false, Some(level), want)
                    .unwrap_err()
                    .code,
                CODE_NOT_READY,
                "{level}"
            );
        }
        // A pool record without an index is not ours to touch.
        assert_eq!(
            plan_prepare(None, true, None, p).unwrap_err().code,
            CODE_NOT_READY
        );
    }

    #[test]
    fn closing_after_success_never_fails_the_step() {
        // The private mounts go with the helper; finish closes mappings.
        assert_eq!(closed_after(Ok(()), Err("busy".into())), Ok(()));
        assert_eq!(closed_after(Ok(()), Ok(())), Ok(()));
        let e = failed("the archive: x");
        assert_eq!(closed_after(Err(e.clone()), Err("busy".into())), Err(e));
    }

    #[test]
    fn the_secrets_match_the_protection() {
        let mut say = |_: &str| {};
        // Refused before anything is touched (no namespace needed).
        for (p, pw, secret) in [
            (Protection::None, "pw", None),
            (Protection::Password, "", None),
            (Protection::Console, "", None),
            (Protection::Console, "pw", Some("s")),
            (Protection::None, "", Some("s")),
        ] {
            let e = prepare("vdb", p, pw, secret, &mut say).unwrap_err();
            assert_eq!(e.code, CODE_NOT_READY, "{p:?}");
        }
    }

    #[test]
    fn settings_and_wifi_are_carried_over_private() {
        let base = std::env::temp_dir().join(format!("alp-carry-{}", std::process::id()));
        let (from, to) = (base.join("from"), base.join("to"));
        fs::create_dir_all(from.join("live")).unwrap();
        fs::create_dir_all(from.join("iwd/sub")).unwrap();
        fs::write(from.join("live/prefs.json"), "{\"time_zone\":\"UTC\"}").unwrap();
        fs::write(from.join("live/archive-name-new"), "Family\n").unwrap();
        fs::write(from.join("iwd/Home.psk"), "[Security]\n").unwrap();
        fs::write(from.join("live/admin.pwd"), "not carried").unwrap();
        fs::create_dir_all(from.join("firmware/b43")).unwrap();
        fs::write(from.join("firmware/b43/ucode29_mimo.fw"), "fw").unwrap();
        carry_over(&from, &to).unwrap();
        assert!(!to.join("firmware").exists(), "an unfinished install");
        fs::write(from.join("firmware/.installed-b43"), "").unwrap();
        carry_over(&from, &to).unwrap();
        assert_eq!(
            fs::read_to_string(to.join("live/prefs.json")).unwrap(),
            "{\"time_zone\":\"UTC\"}"
        );
        assert!(to.join("live/archive-name-new").is_file());
        let psk = to.join("iwd/Home.psk");
        assert_eq!(
            fs::metadata(&psk).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(!to.join("live/admin.pwd").exists());
        assert!(to.join("firmware/b43/ucode29_mimo.fw").is_file());
        assert!(to.join("firmware/.installed-b43").is_file());
        assert!(!to.join("iwd/sub").exists());
        // Nothing to carry is fine.
        carry_over(&base.join("none"), &base.join("to2")).unwrap();
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn never_while_the_stick_has_its_own_archive_or_password() {
        // The helper closes every alp-index / alp-pool-* mapping: only
        // while the stick itself has no index, no pool and no open archive.
        assert!(stick_clear(false, false, false).is_ok());
        for (i, r, o) in [
            (true, false, false),
            (false, true, false),
            (false, false, true),
        ] {
            assert_eq!(stick_clear(i, r, o).unwrap_err().code, CODE_NOT_READY);
        }
    }

    #[test]
    fn only_our_mappings_are_closed() {
        let names = ["alp-index", "alp-pool-0", "alp-pool-1", "other", "control"]
            .map(String::from)
            .to_vec();
        assert_eq!(
            leftover_mappers(&names),
            ["alp-index", "alp-pool-0", "alp-pool-1"]
        );
    }

    #[test]
    fn the_helper_refuses_outside_its_own_mount_namespace() {
        // The test runner shares the machine's namespace (or cannot read
        // /proc/1): either way enter refuses before mounting anything.
        if !private_mounts() {
            assert_eq!(enter("vdb", false).unwrap_err().code, CODE_NOT_READY);
        }
    }
}
