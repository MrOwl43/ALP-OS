// SPDX-License-Identifier: AGPL-3.0-or-later
//! Format an external disk (T49, Advanced > Disks), quick or secure
//! (owner, 2026-11-03), under the Security and Network Expert's conditions
//! (ux-0.2.4-security-review.md section 4; review of patch 0005):
//!
//! - Any disk but the one ALP-OS runs from or the disk the archive is on
//!   (owner 2026-12-12: a computer's own disks too, from Settings >
//!   Advanced, after the same warnings): the server checks this again at
//!   the call, by disk id (`diskseq`) and PARTUUID, whatever the screen
//!   sent. A disk with anything mounted (an open Import or Files view) is
//!   refused until it is ejected.
//! - **Quick:** a new partition table and one exFAT partition. Fast; the
//!   old files can often still be recovered with special tools.
//! - **Secure:** `blkdiscard` where the disk supports it, then every byte
//!   overwritten with zeros ([`crate::wipe`]), then the same new partition
//!   table and exFAT. On USB flash and SSDs, wear-levelling can keep old
//!   copies in spare blocks: very hard to recover, not impossible. If only
//!   the edges could be overwritten, the job fails with "only partly
//!   erased" and never says Done (review W2). Can be stopped; the disk is
//!   then partly erased and has no file system.
//! - The disk is writable only while the job runs, through its own
//!   allowance file ([`ALLOWED_FORMAT`]), so the archive's allowance
//!   ([`archive::ALLOWED`]) is never touched while an archive is open.

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use crate::archive::{self, Part, PrepareRefusal};
use crate::job::{End, Progress, Update};
use crate::wipe::{self, Method, Mode};

/// The disk being formatted, as its disk id ([`archive::disk_key`]: kernel
/// name and `diskseq`, so a disk plugged in later under the same name never
/// matches; review G1); `protect-disks` leaves it writable while this file
/// names it. Removed when the job ends (also on a panic, [`Allowance`]) and
/// when alpd starts ([`clear_stale`]).
pub const ALLOWED_FORMAT: &str = "/run/alp/allowed-format";

/// Does the allowance text `stored` name the disk whose id is now
/// `disk_id`? Exact match of the whole id only.
pub fn allowance_matches(stored: &str, disk_id: &str) -> bool {
    let s = stored.trim();
    !s.is_empty() && archive::disk_of_id(s).is_some() && s == disk_id
}

/// Is `disk` (kernel name) the disk a format job is writing now?
/// (`protect-disks` leaves it alone; Import and Files refuse it.)
pub fn formatting(disk: &str) -> bool {
    fs::read_to_string(ALLOWED_FORMAT)
        .is_ok_and(|s| allowance_matches(&s, &archive::disk_key(disk)))
}

/// At alpd start no format job runs: an allowance left by a crash goes.
pub fn clear_stale() {
    if fs::remove_file(ALLOWED_FORMAT).is_ok() {
        eprintln!("ALP-OS Live: removed a format allowance left from an earlier run");
    }
}

/// The allowance while a format job runs. Dropped (also on a panic): the
/// disk is made read-only again and the file removed.
struct Allowance {
    disk: String,
    disk_id: String,
    /// Read-only again at the end, if it was before (a disk left locked
    /// takes no export and no new archive until it is plugged in again).
    /// Not a disk that is now the archive's.
    lock: bool,
}

impl Allowance {
    fn take(disk: &str, disk_id: &str) -> Result<Self, String> {
        fs::create_dir_all("/run/alp").map_err(|e| e.to_string())?;
        fs::write(ALLOWED_FORMAT, disk_id).map_err(|e| e.to_string())?;
        Ok(Self {
            disk: disk.into(),
            disk_id: disk_id.into(),
            lock: fs::read_to_string(Path::new("/sys/block").join(disk).join("ro"))
                .map_or(true, |s| s.trim() != "0"),
        })
    }
}

impl Drop for Allowance {
    fn drop(&mut self) {
        // Not another disk that got the name meanwhile.
        if self.lock && archive::disk_key(&self.disk) == self.disk_id {
            let o = Command::new("blockdev")
                .args(["--setro", &format!("/dev/{}", self.disk)])
                .output();
            if !o.is_ok_and(|o| o.status.success()) {
                eprintln!(
                    "{} disk.format: /dev/{} was not set read-only again",
                    crate::job::LOG_PREFIX,
                    self.disk
                );
            }
        }
        let _ = fs::remove_file(ALLOWED_FORMAT);
    }
}

/// Formatting failed or was only partly done.
pub const CODE_FORMAT_FAILED: &str = "ALP-STO-122";
/// The disk may not be formatted (refused at the check).
pub const CODE_NO_FORMAT: &str = "ALP-STO-123";

/// Shown before the user chooses (API text; the screen may shorten it but
/// must not promise more).
pub const QUICK_TEXT: &str = "Quick format makes a new, empty disk in a few seconds. The old files are not overwritten: they can often be brought back with special tools.";
pub const SECURE_TEXT: &str = "Secure format first overwrites the whole disk with zeros, then makes a new, empty disk. Old files are then very hard to recover. On USB sticks and SSDs a small part of the old data can stay in spare blocks the disk keeps for itself, so this is not a guarantee.";

/// The mode named by the API (`"quick"` or `"secure"`).
pub fn mode(name: &str) -> Option<Mode> {
    match name {
        "quick" => Some(Mode::Quick),
        "secure" => Some(Mode::Secure),
        _ => None,
    }
}

/// A volume label from the screen: 1 to 11 characters of A-Z, a-z, 0-9,
/// space, `-` and `_` (fits exFAT and FAT; nothing a shell or `mkfs` could
/// read as an option). Empty gives the default.
pub fn label(given: &str) -> Option<String> {
    let t = given.trim();
    if t.is_empty() {
        return Some("USB".into());
    }
    let ok = t.len() <= 11
        && !t.starts_with('-')
        && t.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_'));
    ok.then(|| t.to_string())
}

/// The decision of [`check`] (pure, for the tests): `now` = the disk's
/// current id (None: gone), `parts` = its partitions now, `archive` = the
/// archive's partitions (Live's record, or every pool member: owner report
/// 0.2.93), `in_use` = something of the disk is mounted, `shown` = the
/// PARTUUIDs the user saw.
pub fn decision(
    disk_id: &str,
    now: Option<&str>,
    parts: &[&Part],
    archive: &[String],
    in_use: bool,
    shown: &[String],
    system_disk: bool,
) -> Result<(), PrepareRefusal> {
    if now != Some(disk_id) || parts.is_empty() {
        return Err(PrepareRefusal::NotFound);
    }
    let mut have: Vec<&str> = parts.iter().map(|p| p.partuuid.as_str()).collect();
    let mut want: Vec<&str> = shown.iter().map(String::as_str).collect();
    have.sort_unstable();
    want.sort_unstable();
    if have != want {
        return Err(PrepareRefusal::Changed);
    }
    let no = |m: &str| Err(PrepareRefusal::Refused(m.into()));
    if system_disk {
        return no("ALP-OS runs from this disk. It is never formatted here.");
    }
    if parts
        .iter()
        .any(|p| archive.iter().any(|a| p.partuuid.eq_ignore_ascii_case(a)))
    {
        return no("This is your backup disk. It is never formatted here.");
    }
    if parts.iter().any(|p| p.read_only) {
        return no("This disk is write-protected. If it has a lock switch, slide it to unlocked.");
    }
    if in_use {
        return no("This disk is open. Eject it first, then format it.");
    }
    Ok(())
}

/// Look at disk `disk_id` now and decide whether it may be formatted with
/// the partitions `shown`. Returns the disk's kernel name.
pub fn check(disk_id: &str, shown: &[String]) -> Result<String, PrepareRefusal> {
    check_with(disk_id, shown, &archive::archive_partuuids())
}

/// [`check`] with the archive's partitions given: Start over erases the
/// pool's own members ([`erase_for_start_over`]) once the pool is closed.
fn check_with(
    disk_id: &str,
    shown: &[String],
    archive_parts: &[String],
) -> Result<String, PrepareRefusal> {
    let name = archive::disk_of_id(disk_id).ok_or(PrepareRefusal::NotFound)?;
    let now = Path::new("/sys/block")
        .join(name)
        .is_dir()
        .then(|| archive::disk_key(name));
    let all = archive::partitions();
    let parts: Vec<&Part> = all.iter().filter(|p| p.disk == name).collect();
    decision(
        disk_id,
        now.as_deref(),
        &parts,
        archive_parts,
        archive::disk_in_use(name) || archive::disk_held(name),
        shown,
        crate::disks::is_system(name),
    )?;
    Ok(name.to_string())
}

/// What the screen shows before the user chooses: size, and the minutes a
/// secure format will take ("about": from a read of the disk, nothing is
/// written; the running job switches to the measured speed).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Estimate {
    pub size_bytes: u64,
    pub bytes_per_second: u64,
    pub secure_secs: u64,
    /// What the last screen must name before the slide (review G3):
    /// [`WARN_BITLOCKER`], [`WARN_WINDOWS`], [`WARN_ALPARCHIVE`].
    pub warnings: Vec<&'static str>,
    /// Bytes in use on the partitions that could be looked at (read-only),
    /// None when none could.
    pub bytes_used: Option<u64>,
}

/// A BitLocker-encrypted part: its data is lost for good.
pub const WARN_BITLOCKER: &str = "bitlocker";
/// Windows or another system's partitions (EFI, Microsoft reserved or
/// recovery, Windows dynamic disk / LDM): the disk may start a computer.
pub const WARN_WINDOWS: &str = "windows";
/// An ALPArchive folder (an archive of another stick, or an old one).
pub const WARN_ALPARCHIVE: &str = "alparchive_folder";
/// An installed ALPArchive's archive disk (a pool member: partition
/// `alp-data`, or a filesystem labelled `alp-pool`): its photos are lost
/// for good (review of the unencrypted pool, ADR 0029).
pub const WARN_ALP_POOL: &str = "alp_pool";
/// A Linux system (root, /usr or swap partition) or another installed
/// operating system: the disk may start a computer (review R3).
pub const WARN_SYSTEM: &str = "system";

/// Partition types of a Linux system disk (Discoverable Partitions
/// Specification; x86-64 root and /usr, and swap).
const LINUX_SYSTEM_TYPES: [&str; 3] = [
    "4F68BCE3-E8CD-4DB1-96E7-FBCAF984B709", // root (x86-64)
    "8484680C-9521-48C6-9C11-B0720656F69E", // /usr (x86-64)
    "0657FD6D-A4AB-43C4-84E5-0933C84B4F4F", // swap
];

/// Warnings from the partition types alone (nothing mounted or read): a
/// computer's own disks are never probed, so this is all that is known
/// about them. Windows or macOS data (NTFS, BitLocker, APFS, HFS+, the
/// Windows/EFI types) counts as Windows; Linux types as a system.
pub fn type_warnings(parts: &[&Part]) -> Vec<&'static str> {
    let mut w = Vec::new();
    let mut add = |x| {
        if !w.contains(&x) {
            w.push(x);
        }
    };
    for p in parts {
        let t = p.type_uuid.to_ascii_uppercase();
        let fs = p.fs_type.to_ascii_lowercase();
        if LINUX_SYSTEM_TYPES.contains(&t.as_str()) {
            add(WARN_SYSTEM);
        } else if archive::OS_TYPES.contains(&t.as_str())
            || matches!(fs.as_str(), "ntfs" | "apfs" | "hfsplus" | "hfs")
        {
            add(WARN_WINDOWS);
        }
        if fs == "bitlocker" {
            add(WARN_BITLOCKER);
        }
        if archive::pool_member(p) {
            add(WARN_ALP_POOL);
        }
    }
    w
}

/// Warnings for a disk from its candidates (read-only looks, as in
/// `archive/candidates`). Formatting such a disk is allowed; the user
/// must only see what is on it.
pub fn warnings(
    entries: &[&(Part, Result<archive::Probe, archive::Refusal>)],
) -> Vec<&'static str> {
    let mut w = Vec::new();
    let mut add = |x| {
        if !w.contains(&x) {
            w.push(x);
        }
    };
    for (p, v) in entries {
        match v {
            Err(r) if r.code == archive::CODE_BITLOCKER => add(WARN_BITLOCKER),
            Err(r) if r.code == archive::CODE_OS => add(WARN_WINDOWS),
            // Both are said: the one about the system asks for more.
            Ok(pr) => {
                if pr.has_archive {
                    add(WARN_ALPARCHIVE);
                }
                if pr.os {
                    add(WARN_SYSTEM);
                }
            }
            _ => {}
        }
        if LINUX_SYSTEM_TYPES.contains(&p.type_uuid.to_ascii_uppercase().as_str()) {
            add(WARN_SYSTEM);
        }
        if p.fs_type.eq_ignore_ascii_case("BitLocker") {
            add(WARN_BITLOCKER);
        }
        if archive::pool_member(p) {
            add(WARN_ALP_POOL);
        }
    }
    w
}

/// Warnings that mean the disk holds (or held) an operating system: a
/// format then needs the red confirm (`os_erase`) and the password in the
/// same request (flow diagram 5, owner 2026-12-12).
pub fn needs_os_confirm(warnings: &[&str]) -> bool {
    warnings
        .iter()
        .any(|w| matches!(*w, WARN_SYSTEM | WARN_WINDOWS | WARN_BITLOCKER))
}

/// The warnings of a disk as `estimate` gives them, without the speed
/// guess (cheap enough for the format request itself).
pub fn disk_warnings(disk_id: &str, shown: &[String]) -> Result<Vec<&'static str>, PrepareRefusal> {
    let name = check(disk_id, shown)?;
    Ok(all_warnings(&name))
}

/// The candidates' warnings plus those of the partition types (the
/// computer's own disks are candidates too since ADR 0046, proposed).
fn all_warnings(name: &str) -> Vec<&'static str> {
    let all = archive::candidates();
    let mine: Vec<_> = all.iter().filter(|(p, _)| p.disk == name).collect();
    warnings_of(name, &mine)
}

fn warnings_of(
    name: &str,
    mine: &[&(Part, Result<archive::Probe, archive::Refusal>)],
) -> Vec<&'static str> {
    let mut w = warnings(mine);
    let parts = archive::partitions();
    let own: Vec<&Part> = parts.iter().filter(|p| p.disk == name).collect();
    for x in type_warnings(&own) {
        if !w.contains(&x) {
            w.push(x);
        }
    }
    w
}

/// Bytes in use, from the read-only looks of the candidates (pure).
pub fn bytes_used(entries: &[&(Part, Result<archive::Probe, archive::Refusal>)]) -> Option<u64> {
    let seen: Vec<u64> = entries
        .iter()
        .filter_map(|(p, v)| {
            v.as_ref()
                .ok()
                .map(|pr| p.size_bytes.saturating_sub(pr.free_bytes))
        })
        .collect();
    (!seen.is_empty()).then(|| seen.iter().sum())
}

/// Write speed assumed when the read sample failed (a slow USB 2 stick).
pub const FALLBACK_BPS: u64 = 10_000_000;

pub fn estimate(disk_id: &str, shown: &[String]) -> Result<Estimate, PrepareRefusal> {
    let name = check(disk_id, shown)?;
    let dev = Path::new("/dev").join(&name);
    let size_bytes = wipe::size_of(&dev).map_err(|_| PrepareRefusal::NotFound)?;
    let bytes_per_second = wipe::guess_write_speed(&dev).unwrap_or(FALLBACK_BPS);
    let all = archive::candidates();
    let mine: Vec<_> = all.iter().filter(|(p, _)| p.disk == name).collect();
    Ok(Estimate {
        size_bytes,
        bytes_per_second,
        secure_secs: wipe::estimate_secs(size_bytes, bytes_per_second),
        warnings: warnings_of(&name, &mine),
        bytes_used: bytes_used(&mine),
    })
}

/// Progress text during the overwrite, e.g. "Overwriting with zeros… 42%
/// (about 7 min left)".
pub fn overwrite_text(done: u64, total: u64, bps: u64) -> (String, u8) {
    // Never above 100 %, also if a size estimate was low (and the 5..85 %
    // step range below cannot overflow).
    let pct = (done.saturating_mul(100) / total.max(1)).min(100);
    let left = total.saturating_sub(done) / bps.max(1);
    (
        format!(
            "Overwriting with zeros… {pct}% (about {} min left)",
            left.div_ceil(60).max(1)
        ),
        // 5..85 % of the job.
        5 + u8::try_from(pct * 80 / 100).unwrap_or(80),
    )
}

/// The job `disk.format`: check again, (secure: overwrite), new partition
/// table and exFAT, read-only again. Returns the method used.
pub fn format(
    disk_id: &str,
    shown: &[String],
    mode: Mode,
    fs_kind: Fs,
    label: &str,
    cancel: &AtomicBool,
    say: Progress,
) -> Result<Method, End> {
    format_with(
        disk_id,
        shown,
        &archive::archive_partuuids(),
        mode,
        fs_kind,
        label,
        false,
        cancel,
        say,
    )
}

/// Start over with a pool (owner report 0.2.93): one member disk of the
/// closed pool becomes a plain, empty exFAT disk, as a quick format does.
/// `shown`: its partitions as [`crate::pool::reset_plan`] found them. Every
/// other check of a format applies (same disk, not the system's, not
/// write-protected, nothing mounted or held), and the disk must not hold
/// Live's folder archive (review N1: a second guard besides the plan).
/// `encrypted`: the pool is LUKS2; its key slots are destroyed first
/// (`cryptsetup erase`, review S2), so the photos left on the disk after
/// the quick format can never be decrypted again, with any key or the
/// recovery words.
pub fn erase_for_start_over(
    disk_id: &str,
    shown: &[String],
    encrypted: bool,
    cancel: &AtomicBool,
    say: Progress,
) -> Result<Method, End> {
    let folder: Vec<String> = archive::record()
        .map(|r| vec![r.partuuid.to_ascii_lowercase()])
        .unwrap_or_default();
    format_with(
        disk_id,
        shown,
        &folder,
        Mode::Quick,
        Fs::Exfat,
        START_OVER_LABEL,
        encrypted,
        cancel,
        say,
    )
}

/// The disk layout of a photos disk (contract `disk-layout.md`).
const MEMBER_LAYOUT: &str = "/usr/lib/alp/install-layout/data-disk";

/// The disk a person chose as the archive's second one (ADR 0058): erased,
/// with one empty `alp-data` partition over all of it, as the installer
/// makes it. The same checks as a format: the disk `disk_id` with exactly
/// the partitions `shown`, not the system's, not the archive's, nothing on
/// it open; the disk is looked at once more right before it is written.
/// Returns the new partition.
pub fn make_member(disk_id: &str, shown: &[String], say: Progress) -> Result<Part, End> {
    let refuse = |m: String| End::failed(CODE_NO_FORMAT, "checking", m);
    let fail = |m: String| End::failed(CODE_FORMAT_FAILED, "erasing", m);
    let disk = check(disk_id, shown).map_err(|r| {
        refuse(match r {
            PrepareRefusal::NotFound => "the disk is not plugged in any more".into(),
            PrepareRefusal::Changed => "the disk's partitions changed".into(),
            PrepareRefusal::Refused(m) => m,
        })
    })?;
    let mut allowance = Allowance::take(&disk, disk_id).map_err(fail)?;
    say(&Update::step("erasing", "Preparing the new disk…", 15));
    let dev = format!("/dev/{disk}");
    let never = AtomicBool::new(false);
    let limit = Some(Duration::from_secs(5 * 60));
    let run = |cmd: &str, args: &[&str]| {
        crate::job::run(cmd, args, &never, limit, &mut || ()).map_err(|e| e.to_string())
    };
    // Not between a protect run's look at the allowance and its `--setro`.
    let guard = archive::disk_guard();
    same_disk(&disk, disk_id).map_err(fail)?;
    run("blockdev", &["--setrw", &dev]).map_err(fail)?;
    drop(guard);
    same_disk(&disk, disk_id).map_err(fail)?;
    eprintln!(
        "{} disk.add: erasing {disk_id} (password checked, last warning confirmed)",
        crate::job::LOG_PREFIX
    );
    let layout = format!("--definitions={MEMBER_LAYOUT}");
    run(
        "systemd-repart",
        &[
            "--dry-run=no",
            "--no-pager",
            "--empty=force",
            "--seed=random",
            &layout,
            &dev,
        ],
    )
    .map_err(fail)?;
    run("udevadm", &["settle", "--timeout=30"]).map_err(fail)?;
    same_disk(&disk, disk_id).map_err(fail)?;
    let mut parts: Vec<Part> = archive::partitions()
        .into_iter()
        .filter(|p| p.disk == disk)
        .collect();
    let part = match (parts.pop(), parts.is_empty()) {
        (Some(p), true)
            if p.name != disk && p.part_label == "alp-data" && !p.partuuid.is_empty() =>
        {
            p
        }
        _ => return Err(fail(format!("{dev} does not have the one new partition"))),
    };
    let part_dev = format!("/dev/{}", part.name);
    run("blockdev", &["--setrw", &part_dev]).map_err(fail)?;
    // What stood at this place before is not looked at as something new.
    run("wipefs", &["-a", &part_dev]).map_err(fail)?;
    allowance.lock = false;
    Ok(part)
}

/// The disk the person confirmed, still, and not the one ALP-OS runs from.
fn same_disk(disk: &str, disk_id: &str) -> Result<(), String> {
    (archive::disk_key(disk) == disk_id && !crate::disks::is_system(disk))
        .then_some(())
        .ok_or_else(|| "the disk was unplugged; nothing was erased on another disk".to_string())
}

/// What destroys a LUKS partition's keys before Start over formats its
/// disk (pure): `cryptsetup erase` (luksErase: every key slot wiped, no
/// passphrase needed, cannot be undone) while the partition is still LUKS,
/// then `wipefs -a` (the signatures). A partition no longer LUKS (a Start
/// over cut short after this step) gets `wipefs` only.
fn key_wipe_steps(part_dev: &str, luks: bool) -> Vec<(&'static str, Vec<String>)> {
    let mut steps = Vec::new();
    if luks {
        steps.push((
            "cryptsetup",
            vec!["erase".into(), "-q".into(), part_dev.to_string()],
        ));
    }
    steps.push(("wipefs", vec!["-a".into(), part_dev.to_string()]));
    steps
}

/// Destroy the LUKS key slots on every partition of `disk` ([`key_wipe_steps`]).
/// The disk and its partitions are made writable first (the format's
/// allowance keeps `protect-disks` off them; the format sets them read-only
/// again after).
fn destroy_keys(disk: &str) -> Result<(), String> {
    let sys = Path::new("/sys/block").join(disk);
    let parts = partitions_of(&sys)?;
    let guard = archive::disk_guard();
    for d in std::iter::once(disk.to_string()).chain(parts.iter().cloned()) {
        let o = Command::new("blockdev")
            .args(["--setrw", &format!("/dev/{d}")])
            .output()
            .map_err(|e| e.to_string())?;
        if !o.status.success() {
            return Err(format!(
                "the disk stays read-only: {}",
                String::from_utf8_lossy(&o.stderr).trim()
            ));
        }
    }
    drop(guard);
    for p in &parts {
        let dev = format!("/dev/{p}");
        // `isLuks` says "no" too when the header cannot be read.
        read_start(Path::new(&dev)).map_err(|e| format!("{dev} could not be read: {e}"))?;
        let luks = Command::new("cryptsetup")
            .args(["isLuks", &dev])
            .output()
            .map_err(|e| format!("cryptsetup: {e}"))
            .and_then(|o| {
                is_luks(o.status.code()).ok_or_else(|| {
                    format!(
                        "{dev} could not be read: {}",
                        String::from_utf8_lossy(&o.stderr).trim()
                    )
                })
            })?;
        for (cmd, args) in key_wipe_steps(&dev, luks) {
            let o = Command::new(cmd)
                .args(&args)
                .output()
                .map_err(|e| format!("{cmd}: {e}"))?;
            if !o.status.success() {
                return Err(format!(
                    "the encryption keys on {dev} could not be destroyed ({cmd}: {})",
                    String::from_utf8_lossy(&o.stderr).trim()
                ));
            }
        }
        eprintln!(
            "{} disk.format: {dev}: {}",
            crate::job::LOG_PREFIX,
            if luks {
                "key slots destroyed (cryptsetup erase), signatures removed"
            } else {
                "no LUKS header left; signatures removed"
            }
        );
    }
    Ok(())
}

/// The partitions the kernel lists for the disk at `sys`, in order. A list
/// that cannot be read is an error, never "no partitions": the keys on them
/// would stay.
fn partitions_of(sys: &Path) -> Result<Vec<String>, String> {
    let why = |e: std::io::Error| format!("the disk's partitions could not be listed: {e}");
    let mut parts = Vec::new();
    for e in fs::read_dir(sys).map_err(why)? {
        let e = e.map_err(why)?;
        if e.path().join("partition").is_file() {
            parts.push(e.file_name().to_string_lossy().into_owned());
        }
    }
    parts.sort();
    Ok(parts)
}

/// Reads where a LUKS header would be.
fn read_start(dev: &Path) -> std::io::Result<()> {
    use std::io::Read;
    std::io::copy(
        &mut fs::File::open(dev)?.take(1 << 20),
        &mut std::io::sink(),
    )
    .map(drop)
}

/// What `cryptsetup isLuks` said: 0 is yes, 1 is no; anything else (no such
/// device, out of memory) is no answer.
fn is_luks(code: Option<i32>) -> Option<bool> {
    match code {
        Some(0) => Some(true),
        Some(1) => Some(false),
        _ => None,
    }
}

/// The name a pool's disk gets at Start over (exFAT: 11 characters).
pub const START_OVER_LABEL: &str = "Photos";

#[allow(clippy::too_many_arguments)]
fn format_with(
    disk_id: &str,
    shown: &[String],
    archive_parts: &[String],
    mode: Mode,
    fs_kind: Fs,
    label: &str,
    destroy_luks: bool,
    cancel: &AtomicBool,
    say: Progress,
) -> Result<Method, End> {
    let fail = |step, e: String| End::failed(CODE_FORMAT_FAILED, step, e);
    say(&Update::step("checking", "Checking the disk…", 2));
    let disk = check_with(disk_id, shown, archive_parts).map_err(|r| {
        End::failed(
            CODE_NO_FORMAT,
            "checking",
            match r {
                PrepareRefusal::NotFound => "the disk is not plugged in any more".into(),
                PrepareRefusal::Changed => "the disk's partitions changed".into(),
                PrepareRefusal::Refused(m) => m,
            },
        )
    })?;
    eprintln!(
        "{} disk.format: {disk_id} ({}) (password checked, list confirmed)",
        crate::job::LOG_PREFIX,
        if mode == Mode::Secure {
            "secure"
        } else {
            "quick"
        }
    );
    let allowance = Allowance::take(&disk, disk_id).map_err(|e| fail("checking", e))?;
    let res = run(
        &disk,
        disk_id,
        mode,
        fs_kind,
        label,
        destroy_luks,
        cancel,
        say,
    );
    // Read-only again in every case, partitions first, then the disk.
    let mut back: Vec<String> = archive::partitions()
        .into_iter()
        .filter(|p| p.disk == disk && p.name != disk)
        .map(|p| p.name)
        .collect();
    back.push(disk.clone());
    if archive::disk_key(&disk) != disk_id {
        // Another disk has the name now: it stays as it is.
        back.clear();
    }
    for d in &back {
        if let Err(e) = Command::new("blockdev")
            .args(["--setro", &format!("/dev/{d}")])
            .output()
            .map_err(|e| e.to_string())
            .and_then(|o| {
                o.status
                    .success()
                    .then_some(())
                    .ok_or_else(|| String::from_utf8_lossy(&o.stderr).trim().to_string())
            })
        {
            eprintln!(
                "{} disk.format: {d} stays writable: {e}",
                crate::job::LOG_PREFIX
            );
        }
    }
    drop(allowance);
    let _ = Command::new("udevadm")
        .args(["trigger", "--action=change", &format!("/dev/{disk}")])
        .output();
    let _ = Command::new("udevadm")
        .args(["settle", "--timeout=30"])
        .output();
    let m = match res {
        Ok(m) => m,
        Err(e) if e == wipe::CANCELLED => return Err(End::Cancelled),
        Err(e) => return Err(fail("formatting", e)),
    };
    eprintln!(
        "{} disk.format: {disk_id}: {}",
        crate::job::LOG_PREFIX,
        m.describe()
    );
    if !m.complete() {
        // Review W2: never "Done" after an edges-only overwrite.
        return Err(fail(
            "erasing",
            format!(
                "the disk was only partly erased ({}); it has a new, empty file system, but old files may still be found",
                m.describe()
            ),
        ));
    }
    say(&Update::step("done", "The disk is formatted.", 100));
    Ok(m)
}

#[allow(clippy::too_many_arguments)]
fn run(
    disk: &str,
    disk_id: &str,
    mode: Mode,
    fs_kind: Fs,
    label: &str,
    destroy_luks: bool,
    cancel: &AtomicBool,
    say: Progress,
) -> Result<Method, String> {
    let dev = Path::new("/dev").join(disk);
    // The same disk, still external (review R2), before each write.
    let same = || {
        (archive::disk_key(disk) == disk_id && !crate::disks::is_system(disk))
            .then_some(())
            .ok_or_else(|| "the disk was unplugged; nothing was erased on another disk".to_string())
    };
    if destroy_luks {
        same()?;
        say(&Update::step(
            "erasing",
            "Destroying the disk's encryption keys…",
            5,
        ));
        destroy_keys(disk)?;
    }
    let m = match mode {
        // Quick: no discard (that would already destroy data the user may
        // want back from a "quick" format), no overwrite.
        Mode::Quick => Method::Quick { discarded: false },
        Mode::Secure => {
            // Not between a protect run's look at the allowance and its
            // `--setro` (archive::disk_guard).
            let guard = archive::disk_guard();
            same()?;
            let o = Command::new("blockdev")
                .args(["--setrw", &dev.to_string_lossy()])
                .output()
                .map_err(|e| e.to_string())?;
            drop(guard);
            if !o.status.success() {
                return Err(format!(
                    "the disk stays read-only: {}",
                    String::from_utf8_lossy(&o.stderr).trim()
                ));
            }
            say(&Update::step("erasing", "Overwriting with zeros…", 5));
            wipe::wipe(&dev, Mode::Secure, cancel, &mut |done, total, bps| {
                let (text, pct) = overwrite_text(done, total, bps);
                let mut u = Update::step("erasing", text, pct);
                u.done_bytes = Some(done);
                u.total_bytes = Some(total);
                u.bytes_per_second = Some(bps);
                say(&u);
            })?
        }
    };
    same()?;
    say(&Update::step("formatting", "Making a new, empty disk…", 88));
    archive::erase_and_format(disk, disk_id, ALLOWED_FORMAT, label, fs_kind, 92, say)?;
    Ok(m)
}

/// The file system a format makes: exFAT (the default; every computer and
/// camera reads it) or ext4 (Linux).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fs {
    Exfat,
    Ext4,
}

impl Fs {
    pub fn name(self) -> &'static str {
        match self {
            Fs::Exfat => "exfat",
            Fs::Ext4 => "ext4",
        }
    }
}

/// The file system named by the API (`"exfat"`, `"ext4"`; absent = exFAT).
pub fn fs_named(name: &str) -> Option<Fs> {
    match name {
        "exfat" => Some(Fs::Exfat),
        "ext4" => Some(Fs::Ext4),
        _ => None,
    }
}

/// A label for `fs`: [`label`]'s characters, up to 11 (exFAT) or 16 (ext4).
pub fn label_for(given: &str, fs: Fs) -> Option<String> {
    let t = given.trim();
    let max = match fs {
        Fs::Exfat => 11,
        Fs::Ext4 => 16,
    };
    if t.is_empty() {
        return Some("USB".into());
    }
    let ok = t.len() <= max
        && !t.starts_with('-')
        && t.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_'));
    ok.then(|| t.to_string())
}

/// How long a confirmation from `disks/format/estimate` stays good.
pub const CONFIRM_TTL: Duration = Duration::from_secs(5 * 60);

/// One-time confirmations (review R4): `disks/format/estimate` issues one
/// per disk, bound to what the person saw (disk id with diskseq, size,
/// PARTUUIDs, a whole-disk file system); `disks/format` must bring it back
/// within [`CONFIRM_TTL`], and any attempt uses it up. This guards against
/// races (the disk changed between the screens), not against an attacker:
/// the password is the access control. Kept in memory only, never logged,
/// all dropped when the console locks or a new sign-in starts.
#[derive(Default)]
pub struct Confirms {
    by_disk: HashMap<String, ([u8; 16], String, Instant)>,
}

impl Confirms {
    /// A new confirmation for `disk_id` with `binding` (replaces an older
    /// one for the same disk). None if the kernel gave no random bytes.
    pub fn issue(&mut self, disk_id: &str, binding: String) -> Option<String> {
        let mut b = [0u8; 16];
        fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut b))
            .ok()?;
        if b.iter().all(|x| *x == 0) {
            return None;
        }
        let hex = b.iter().map(|x| format!("{x:02x}")).collect();
        self.by_disk
            .insert(disk_id.to_string(), (b, binding, Instant::now()));
        Some(hex)
    }

    /// Use up the confirmation for `disk_id`: true only if `given` is the
    /// one issued, for the same `binding`, and not older than the limit.
    pub fn take(&mut self, disk_id: &str, binding: &str, given: &str) -> bool {
        self.take_at(disk_id, binding, given, Instant::now())
    }

    fn take_at(&mut self, disk_id: &str, binding: &str, given: &str, now: Instant) -> bool {
        let Some((want, bound, at)) = self.by_disk.remove(disk_id) else {
            return false;
        };
        let Some(got) = unhex16(given) else {
            return false;
        };
        // Constant time over the 16 bytes (review R4).
        let same = want
            .iter()
            .zip(got.iter())
            .fold(0u8, |a, (x, y)| a | (x ^ y))
            == 0;
        same && bound == binding && now.duration_since(at) <= CONFIRM_TTL
    }

    /// Forget every confirmation (console lock, new sign-in).
    pub fn clear(&mut self) {
        self.by_disk.clear();
    }
}

fn unhex16(s: &str) -> Option<[u8; 16]> {
    if s.len() != 32 || !s.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0u8; 16];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

/// What a confirmation is bound to (pure): the disk id (name and
/// diskseq), its size, its sorted PARTUUIDs and, for a disk without a
/// partition table, the file system written straight onto it.
pub fn binding_of(disk_id: &str, size_bytes: u64, parts: &[&Part]) -> String {
    let mut ids: Vec<String> = parts
        .iter()
        .map(|p| p.partuuid.to_ascii_lowercase())
        .collect();
    ids.sort();
    let whole = match parts {
        [p] if p.name == p.disk => format!("{}:{}", p.fs_type, p.fs_uuid),
        _ => String::new(),
    };
    format!("{disk_id}|{size_bytes}|{}|{whole}", ids.join(","))
}

/// [`binding_of`] for the disk `name` as it is now.
pub fn binding(disk_id: &str, name: &str) -> String {
    let size = wipe::size_of(&Path::new("/dev").join(name)).unwrap_or(0);
    let all = archive::partitions();
    let parts: Vec<&Part> = all.iter().filter(|p| p.disk == name).collect();
    binding_of(disk_id, size, &parts)
}

#[cfg(test)]
mod tests {
    /// Review S2: a LUKS member's key slots are wiped before its signatures
    /// and before the format; a partition already without LUKS (a run cut
    /// short) only gets its signatures removed.
    #[test]
    fn start_over_destroys_the_key_slots_first() {
        use super::*;
        let steps = key_wipe_steps("/dev/vdb1", true);
        let cmds: Vec<String> = steps
            .iter()
            .map(|(c, a)| format!("{c} {}", a.join(" ")))
            .collect();
        assert_eq!(
            cmds,
            ["cryptsetup erase -q /dev/vdb1", "wipefs -a /dev/vdb1"]
        );
        let steps = key_wipe_steps("/dev/vdb1", false);
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].0, "wipefs");
    }

    #[test]
    fn an_operating_system_needs_the_red_confirm() {
        use super::*;
        assert!(needs_os_confirm(&[WARN_SYSTEM]));
        assert!(needs_os_confirm(&[WARN_ALPARCHIVE, WARN_WINDOWS]));
        assert!(needs_os_confirm(&[WARN_BITLOCKER]));
        assert!(!needs_os_confirm(&[]));
        assert!(!needs_os_confirm(&[WARN_ALPARCHIVE, WARN_ALP_POOL]));
    }

    use super::*;

    fn part(name: &str, uuid: &str, external: bool) -> Part {
        Part {
            external,
            name: name.into(),
            disk: "sdb".into(),
            partuuid: uuid.into(),
            type_uuid: String::new(),
            fs_type: "exfat".into(),
            fs_uuid: String::new(),
            label: String::new(),
            part_label: String::new(),
            size_bytes: 1 << 30,
            read_only: false,
        }
    }

    fn shown(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn only_an_external_unused_non_archive_disk_as_seen() {
        let a = part("sdb1", "aaaa", true);
        let b = part("sdb2", "bbbb", true);
        let ps = [&a, &b];
        let ok = |arch: &[&str], used, s: &[&str]| {
            decision(
                "sdb-7",
                Some("sdb-7"),
                &ps,
                &shown(arch),
                used,
                &shown(s),
                false,
            )
        };
        assert_eq!(ok(&[], false, &["bbbb", "aaaa"]), Ok(()));
        // Swapped or re-plugged disk, or partitions changed since the list.
        assert_eq!(
            decision(
                "sdb-7",
                Some("sdb-8"),
                &ps,
                &[],
                false,
                &shown(&["aaaa", "bbbb"]),
                false,
            ),
            Err(PrepareRefusal::NotFound)
        );
        assert_eq!(ok(&[], false, &["aaaa"]), Err(PrepareRefusal::Changed));
        // The archive's disk, by PARTUUID of any of its partitions.
        assert!(matches!(
            ok(&["BBBB"], false, &["aaaa", "bbbb"]),
            Err(PrepareRefusal::Refused(m)) if m.contains("backup disk")
        ));
        // Any member of a pool (two-disk copy) is the archive's disk too.
        assert!(matches!(
            ok(&["zzzz", "aaaa"], false, &["aaaa", "bbbb"]),
            Err(PrepareRefusal::Refused(m)) if m.contains("backup disk")
        ));
        // Mounted (Import / Files open).
        assert!(matches!(
            ok(&[], true, &["aaaa", "bbbb"]),
            Err(PrepareRefusal::Refused(m)) if m.contains("Eject")
        ));
        // A computer's own disk may be formatted (owner 2026-12-12); the
        // disk ALP-OS runs from never.
        let i = part("sda1", "iiii", false);
        assert_eq!(
            decision(
                "sda-1",
                Some("sda-1"),
                &[&i],
                &[],
                false,
                &shown(&["iiii"]),
                false
            ),
            Ok(())
        );
        assert!(matches!(
            decision("sda-1", Some("sda-1"), &[&i], &[], false, &shown(&["iiii"]), true),
            Err(PrepareRefusal::Refused(m)) if m.contains("ALP-OS runs from")
        ));
        let mut r = part("sdb1", "rrrr", true);
        r.read_only = true;
        assert!(matches!(
            decision("sdb-7", Some("sdb-7"), &[&r], &[], false, &shown(&["rrrr"]), false),
            Err(PrepareRefusal::Refused(m)) if m.contains("write-protected")
        ));
        assert_eq!(
            decision("sdb-7", Some("sdb-7"), &[], &[], false, &[], false),
            Err(PrepareRefusal::NotFound)
        );
    }

    #[test]
    fn an_own_disk_is_warned_about_from_its_types_alone() {
        let mut win = part("sda3", "w", false);
        win.fs_type = "ntfs".into();
        let mut esp = part("sda1", "e", false);
        esp.type_uuid = "c12a7328-f81f-11d2-ba4b-00a0c93ec93b".into();
        let mut root = part("sda2", "r", false);
        root.type_uuid = "4F68BCE3-E8CD-4DB1-96E7-FBCAF984B709".into();
        let mut mac = part("sdc1", "m", false);
        mac.fs_type = "apfs".into();
        let data = part("sdd1", "d", false);
        assert_eq!(type_warnings(&[&win]), [WARN_WINDOWS]);
        assert_eq!(type_warnings(&[&esp]), [WARN_WINDOWS]);
        assert_eq!(type_warnings(&[&root]), [WARN_SYSTEM]);
        assert_eq!(type_warnings(&[&mac]), [WARN_WINDOWS]);
        assert!(type_warnings(&[&data]).is_empty());
        assert!(needs_os_confirm(&type_warnings(&[&win, &data])));
    }

    #[test]
    fn a_disk_that_cannot_be_read_never_counts_as_without_keys() {
        assert!(partitions_of(Path::new("/nonexistent/sys/block/sdz")).is_err());
        let d = std::env::temp_dir().join(format!("alp-parts-{}", std::process::id()));
        for p in ["sdz2", "sdz1"] {
            fs::create_dir_all(d.join(p)).unwrap();
            fs::write(d.join(p).join("partition"), "1").unwrap();
        }
        fs::create_dir_all(d.join("queue")).unwrap();
        assert_eq!(partitions_of(&d).unwrap(), ["sdz1", "sdz2"]);
        let _ = fs::remove_dir_all(&d);
        assert!(read_start(Path::new("/nonexistent/dev/sdz1")).is_err());
        assert!(read_start(Path::new("/dev/null")).is_ok());
        assert_eq!(is_luks(Some(0)), Some(true));
        assert_eq!(is_luks(Some(1)), Some(false));
        assert_eq!(is_luks(Some(4)), None);
        assert_eq!(is_luks(None), None);
    }

    #[test]
    fn warnings_name_what_is_on_the_disk() {
        let refused = |code| {
            Err(archive::Refusal {
                code,
                reason: String::new(),
            })
        };
        let esp = (part("sdb1", "e", true), refused(archive::CODE_OS));
        let bl = (part("sdb2", "b", true), refused(archive::CODE_BITLOCKER));
        let alp = (
            part("sdb3", "a", true),
            Ok(archive::Probe {
                has_archive: true,
                ..Default::default()
            }),
        );
        let plain = (part("sdb4", "p", true), Ok(archive::Probe::default()));
        assert_eq!(
            warnings(&[&esp, &bl, &alp, &plain, &esp]),
            vec![WARN_WINDOWS, WARN_BITLOCKER, WARN_ALPARCHIVE]
        );
        assert!(warnings(&[&plain]).is_empty());
        // An archive beside a system: the system still asks for its yes.
        let both = (
            part("sdb7", "o", true),
            Ok(archive::Probe {
                has_archive: true,
                os: true,
                ..Default::default()
            }),
        );
        let w = warnings(&[&both]);
        assert_eq!(w, vec![WARN_ALPARCHIVE, WARN_SYSTEM]);
        assert!(needs_os_confirm(&w));
        // An installed ALPArchive's archive disk: named before the slide.
        let mut member = part("sdb5", "m", true);
        member.part_label = "alp-data".into();
        let member = (member, refused(archive::CODE_FORMAT));
        assert_eq!(warnings(&[&member]), vec![WARN_ALP_POOL]);
        let mut pool = part("sdb6", "q", true);
        pool.fs_type = "btrfs".into();
        pool.label = "alp-pool".into();
        let pool = (pool, refused(archive::CODE_FORMAT));
        assert_eq!(warnings(&[&pool]), vec![WARN_ALP_POOL]);
    }

    #[test]
    fn bytes_used_counts_only_what_could_be_read() {
        let entry = |size, free: Option<u64>| {
            let mut p = part("sdb1", "x", true);
            p.size_bytes = size;
            let v = match free {
                Some(free_bytes) => Ok(archive::Probe {
                    free_bytes,
                    ..Default::default()
                }),
                None => Err(archive::Refusal {
                    code: archive::CODE_OS,
                    reason: String::new(),
                }),
            };
            (p, v)
        };
        let (a, b) = (entry(100, Some(30)), entry(200, Some(50)));
        assert_eq!(bytes_used(&[&a, &b]), Some(220));
        // More free than the size (a stale look): 0, not a wrap.
        assert_eq!(bytes_used(&[&entry(50, Some(100)), &b]), Some(150));
        // A refused partition adds nothing.
        let refused = entry(500, None);
        assert_eq!(bytes_used(&[&a, &refused]), Some(70));
        assert_eq!(bytes_used(&[&refused]), None);
        assert_eq!(bytes_used(&[]), None);
        assert_eq!(bytes_used(&[&entry(100, Some(100))]), Some(0));
    }

    #[test]
    fn the_allowance_names_one_plug_in_of_one_disk() {
        assert!(allowance_matches("sdb-17\n", "sdb-17"));
        // Same name, plugged in later (new diskseq): not allowed.
        assert!(!allowance_matches("sdb-17", "sdb-18"));
        // A bare kernel name (old format) or anything else never matches.
        assert!(!allowance_matches("sdb", "sdb-"));
        assert!(!allowance_matches("sdb", "sdb"));
        assert!(!allowance_matches("", "sdb-17"));
        assert!(!allowance_matches("sdb-1", "sdb-17"));
    }

    #[test]
    fn modes_and_labels_from_the_screen() {
        assert_eq!(mode("quick"), Some(Mode::Quick));
        assert_eq!(mode("secure"), Some(Mode::Secure));
        assert_eq!(mode("Secure"), None);
        assert_eq!(label("").as_deref(), Some("USB"));
        assert_eq!(label(" Photos 2026 ").as_deref(), Some("Photos 2026"));
        assert_eq!(label("-L x"), None);
        assert_eq!(label("a;rm -rf"), None);
        assert_eq!(label("twelve chars"), None);
        assert_eq!(label("Fotos-ü"), None);
    }

    #[test]
    fn overwrite_progress_text() {
        let (t, p) = overwrite_text(50, 100, 1);
        assert_eq!(p, 45);
        assert!(t.starts_with("Overwriting with zeros… 50% (about 1 min left)"));
        let (t, p) = overwrite_text(0, 32_000_000_000, 20_000_000);
        assert_eq!(p, 5);
        assert!(t.contains("about 27 min left"), "{t}");
        assert_eq!(overwrite_text(100, 100, 0).1, 85);
        for (done, total) in [(100, 100), (150, 100), (315, 100), (123, 0), (u64::MAX, 1)] {
            let (t, p) = overwrite_text(done, total, 1);
            assert_eq!(p, 85, "{done}/{total}");
            assert!(t.contains("100% (about 1 min left)"), "{t}");
        }
        assert_eq!(overwrite_text(0, 0, 0).1, 5);
    }

    #[test]
    fn the_texts_do_not_promise_too_much() {
        assert!(QUICK_TEXT.contains("can often be brought back"));
        assert!(SECURE_TEXT.contains("not a guarantee"));
        assert!(!SECURE_TEXT.to_lowercase().contains("impossible"));
    }

    #[test]
    fn file_systems_and_their_labels() {
        assert_eq!(fs_named("exfat"), Some(Fs::Exfat));
        assert_eq!(fs_named("ext4"), Some(Fs::Ext4));
        assert_eq!(fs_named("ntfs"), None);
        assert_eq!(label_for("", Fs::Ext4).as_deref(), Some("USB"));
        assert_eq!(
            label_for("Sixteen chars ok", Fs::Ext4).as_deref(),
            Some("Sixteen chars ok")
        );
        assert_eq!(label_for("Sixteen chars ok", Fs::Exfat), None);
        assert_eq!(label_for("Seventeen chars!!", Fs::Ext4), None);
        assert_eq!(label_for("-L", Fs::Ext4), None);
        assert_eq!(label_for("a;b", Fs::Ext4), None);
    }

    #[test]
    fn a_confirmation_is_bound_single_use_and_short_lived() {
        let mut c = Confirms::default();
        let t = c.issue("sdb-7", "b1".into()).unwrap();
        assert_eq!(t.len(), 32);
        assert!(c.take("sdb-7", "b1", &t));
        assert!(!c.take("sdb-7", "b1", &t), "used up");
        // Another disk, another binding, a wrong token: refused, and used up.
        let t = c.issue("sdb-7", "b1".into()).unwrap();
        assert!(!c.take("sdc-1", "b1", &t));
        assert!(!c.take("sdb-7", "b2", &t));
        let t = c.issue("sdb-7", "b1".into()).unwrap();
        assert!(!c.take("sdb-7", "b1", "00000000000000000000000000000000"));
        assert!(!c.take("sdb-7", "b1", &t), "a wrong try used it up");
        assert!(!c.take("sdb-7", "b1", "zz"));
        // A newer one replaces the older one for the same disk.
        let old = c.issue("sdb-7", "b1".into()).unwrap();
        let new = c.issue("sdb-7", "b1".into()).unwrap();
        assert_ne!(old, new);
        assert!(!c.take("sdb-7", "b1", &old));
        // Too old.
        let t = c.issue("sdb-7", "b1".into()).unwrap();
        let later = Instant::now() + CONFIRM_TTL + Duration::from_secs(1);
        assert!(!c.take_at("sdb-7", "b1", &t, later));
        // Cleared on lock.
        let t = c.issue("sdb-7", "b1".into()).unwrap();
        c.clear();
        assert!(!c.take("sdb-7", "b1", &t));
    }

    #[test]
    fn the_binding_names_size_partitions_and_a_whole_disk_fs() {
        let a = part("sdb1", "AAAA", true);
        let b = part("sdb2", "bbbb", true);
        assert_eq!(binding_of("sdb-7", 100, &[&b, &a]), "sdb-7|100|aaaa,bbbb|");
        assert_ne!(
            binding_of("sdb-7", 100, &[&a]),
            binding_of("sdb-7", 200, &[&a])
        );
        let mut w = part("sdb", "", true);
        w.fs_uuid = "1234".into();
        assert_eq!(binding_of("sdb-7", 100, &[&w]), "sdb-7|100||exfat:1234");
    }

    #[test]
    fn format_helpers_edges() {
        // mode parsing
        assert!(
            matches!(mode("quick"), Some(Mode::Quick)),
            "mode(\"quick\")"
        );
        assert!(
            matches!(mode("secure"), Some(Mode::Secure)),
            "mode(\"secure\")"
        );
        assert!(mode("QUICK").is_none(), "mode(\"QUICK\")");
        assert!(mode("").is_none(), "mode(\"\")");
        assert!(mode(" quick").is_none(), "mode(\" quick\")");

        // label checks
        let l = |s: &str| label(s);
        assert_eq!(l(""), Some("USB".into()), "empty label");
        assert_eq!(l("   "), Some("USB".into()), "whitespace only");
        assert_eq!(l("abc"), Some("abc".into()), "short label");
        assert_eq!(l("a b-c_d"), Some("a b-c_d".into()), "mixed chars");
        assert!(l("-abc").is_none(), "starts with dash");
        assert!(l("abc*").is_none(), "invalid char");
        assert!(l(&"a".repeat(12)).is_none(), "too long");
        assert_eq!(l(&"a".repeat(11)), Some("aaaaaaaaaaa".into()), "max len");

        // fs_named mapping
        assert_eq!(fs_named("exfat"), Some(Fs::Exfat));
        assert_eq!(fs_named("ext4"), Some(Fs::Ext4));
        assert!(fs_named("EXT4").is_none());
        assert!(fs_named("").is_none());

        // label_for checks
        let lf = |s: &str, f: Fs| label_for(s, f);
        assert_eq!(lf("", Fs::Exfat), Some("USB".into()));
        assert_eq!(lf("", Fs::Ext4), Some("USB".into()));
        assert_eq!(lf("abc", Fs::Exfat), Some("abc".into()));
        assert_eq!(lf("abc", Fs::Ext4), Some("abc".into()));
        assert!(lf(&"a".repeat(12), Fs::Exfat).is_none());
        assert!(lf(&"a".repeat(17), Fs::Ext4).is_none());
        assert!(lf("-abc", Fs::Exfat).is_none());
        assert!(lf("abc*", Fs::Ext4).is_none());

        // overwrite_text calculation
        let ot = |done: u64, total: u64, bps: u64| overwrite_text(done, total, bps);
        let (txt0, pct0) = ot(0, 100, 10_000);
        assert_eq!(pct0, 5);
        assert!(txt0.contains("0%"));
        let (txt50, pct50) = ot(50, 100, 10_000);
        assert_eq!(pct50, 45);
        assert!(txt50.contains("50%"));
        let (txt100, pct100) = ot(200, 100, 10_000);
        assert_eq!(pct100, 85);
        assert!(txt100.contains("100%"));
        let (txt_bps0, pct_bps0) = ot(10, 100, 0);
        assert_eq!(pct_bps0, 13);
        assert!(txt_bps0.contains("about 2 min left"));
    }
}
