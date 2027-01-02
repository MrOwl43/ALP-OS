// SPDX-License-Identifier: AGPL-3.0-or-later
//! Read-only access to external disks for Import (T47) and the Files and
//! Disks pages (T49), under the Security and Network Expert's conditions
//! (`docs/security` copy of ux-0.2.4-security-review.md, sections 3 and 4;
//! storage-plan-review-2026-11-03.md):
//!
//! - Only external disks. Never the stick, the computer's internal disks,
//!   or any partition of the disk the archive is on.
//! - Only vfat, exfat, ntfs (ntfs3), ext4, hfsplus and iso9660: every other
//!   kernel file-system driver is attack surface for a malicious disk.
//!   A partition where `blkid -p` finds more than one signature is refused.
//! - The partition is made read-only (`blockdev --setro`) before it is
//!   mounted `ro,nosuid,nodev,noexec,nosymfollow` under
//!   `/run/alp/media/<random id>`; the mount is checked to be that device.
//! - Files are opened one path component at a time with `O_NOFOLLOW`, so a
//!   symbolic link on the disk is never followed; `..`, absolute paths and
//!   special files (devices, FIFOs, sockets) are refused.
//! - Every call checks the partition's role again: disks can be swapped
//!   between calls.
//!
//! Callers name a partition only by the opaque id from [`list`]; ids are
//! random per start and never reveal the device.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::archive::{self, Part};
use crate::fail::Fail;
use crate::{cable, writing};

/// Where external disks are mounted (one folder per random id, 0700).
pub const ROOT: &str = "/run/alp/media";
/// The id map (root only): id → partition, kept for this start only.
const IDS: &str = "/run/alp/media/.ids.toml";

/// File systems that may be mounted, with the kernel driver used.
const ALLOWED_FS: [(&str, &str); 6] = [
    ("vfat", "vfat"),
    ("exfat", "exfat"),
    ("ntfs", "ntfs3"),
    ("ext4", "ext4"),
    ("hfsplus", "hfsplus"),
    ("iso9660", "iso9660"),
];

// Linux x86_64 open(2) flags (the image is x86_64 only; no libc crate and
// no unsafe code in this workspace).
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
const O_NOFOLLOW: i32 = 0o400_000;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
const O_DIRECTORY: i32 = 0o200_000;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
const O_NONBLOCK: i32 = 0o4_000;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
const O_NOCTTY: i32 = 0o400;

/// Longest path accepted below a mount root, and longest single name.
const MAX_PATH: usize = 4096;
const MAX_NAME: usize = 255;

/// One external partition as the API shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Media {
    pub id: String,
    /// What it is, for its picture only: `ssd`, `hdd`, `stick` or `card`.
    pub kind: &'static str,
    pub label: String,
    pub fs_type: String,
    pub size_bytes: u64,
    pub mounted: bool,
    /// `None`: may be mounted read-only. `Some(reason)`: refused.
    pub refused: Option<String>,
}

/// A mounted partition. Paths are always relative to its root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountedMedia {
    pub id: String,
    pub root: PathBuf,
}

/// One lock for the id map and the mounts in this process: two calls at
/// once must not give one disk two ids, or sweep a folder another call is
/// mounting or reading from (review F1).
static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn locked() -> std::sync::MutexGuard<'static, ()> {
    LOCK.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Most entries one [`MountedMedia::walk`] returns (a crafted disk can
/// hold millions in one folder). A page the screen can draw at once: a card
/// with 100 000 photos in one folder must not stop it, and every row costs a
/// look at the disk.
pub const MAX_ENTRIES: usize = 500;

/// A page of a folder listing.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Listing {
    pub entries: Vec<Entry>,
    /// More entries follow: ask again with `offset + entries.len()`.
    pub truncated: bool,
    /// Names left out because they are not valid UTF-8 (they could not be
    /// shown or asked for again).
    pub skipped: usize,
}

/// One entry of a folder listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub dir: bool,
    pub size_bytes: u64,
}

fn refused(msg: impl Into<String>) -> Fail {
    Fail::new("media.refused", msg)
}

fn not_found() -> Fail {
    Fail::new(
        "media.not_found",
        "That disk is not plugged in any more. Plug it in and try again.",
    )
}

/// Kernel driver for a file-system type, or `None` when it is not allowed.
pub fn driver(fs_type: &str) -> Option<&'static str> {
    ALLOWED_FS
        .iter()
        .find(|(t, _)| *t == fs_type)
        .map(|(_, d)| *d)
}

/// Mount options: read-only, no set-uid, no devices, no programs, no
/// symbolic links followed by any path lookup (`nosymfollow`, Linux 5.10+);
/// ext4 never replays a foreign journal (as `archive::mount_options`).
pub fn mount_options(fs_type: &str) -> &'static str {
    if fs_type == "ext4" {
        "ro,noload,nosuid,nodev,noexec,nosymfollow"
    } else {
        "ro,nosuid,nodev,noexec,nosymfollow"
    }
}

/// Why this partition may not be mounted, or `None`. `archive_disks` are
/// the disks the archive is on (Live's folder archive, or every member of
/// a pool; every partition of them is refused); `probe` is `blkid -p`'s verdict ([`probe_verdict`]), `None`
/// while it was not run yet (the cheap checks come first).
pub fn refusal(p: &Part, archive_disks: &[String], probe: Option<ProbeVerdict>) -> Option<String> {
    if !p.external {
        return Some("The computer's own disks are never opened here.".into());
    }
    if archive_disks.contains(&p.disk) {
        return Some("This is your backup disk; its files are in the gallery.".into());
    }
    if p.fs_type == "crypto_LUKS" {
        return Some("This disk is encrypted with another system.".into());
    }
    if driver(&p.fs_type).is_none() {
        return Some(if p.fs_type.is_empty() {
            "No files were found on this part of the disk.".into()
        } else {
            format!(
                "ALPArchive cannot read this kind of disk ({}).",
                crate::fail::display_safe(&p.fs_type, 20)
            )
        });
    }
    match probe {
        Some(ProbeVerdict::Ambiguous) => {
            Some("This disk looks like two kinds of disk at once, so it is not opened.".into())
        }
        Some(ProbeVerdict::Unchecked) => {
            Some("This disk could not be checked, so it is not opened.".into())
        }
        _ => None,
    }
}

/// How long `blkid -p` may take (slow USB 2 sticks can hang it).
const PROBE_SECS: &str = "15";

/// The low-level probe's verdict. `blkid -p` exits 0 with one clear
/// signature and 8 on an ambivalent result (two signatures); any other
/// exit, a time-out or a failure to run it means "could not be checked".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeVerdict {
    Clear,
    Ambiguous,
    Unchecked,
}

/// Fail closed: only exit 0 is [`ProbeVerdict::Clear`].
pub fn probe_verdict(exit_code: Option<i32>) -> ProbeVerdict {
    match exit_code {
        Some(0) => ProbeVerdict::Clear,
        Some(8) => ProbeVerdict::Ambiguous,
        _ => ProbeVerdict::Unchecked,
    }
}

/// One clear kind of file system on it.
pub(crate) fn one_kind(name: &str) -> bool {
    probe(name) == ProbeVerdict::Clear
}

fn probe(name: &str) -> ProbeVerdict {
    let code = Command::new("timeout")
        .args([
            "--kill-after=5",
            PROBE_SECS,
            "blkid",
            "-p",
            "-o",
            "export",
            &format!("/dev/{name}"),
        ])
        .output()
        .ok()
        .and_then(|o| o.status.code());
    probe_verdict(code)
}

/// All checks, the cheap ones first; `blkid` runs only when they pass.
fn verdict(p: &Part, archive_disks: &[String]) -> Option<String> {
    refusal(p, archive_disks, None).or_else(|| refusal(p, &[], Some(probe(&p.name))))
}

/// The disks the archive is on (its record on the stick, or the pool's
/// members), from the partitions now plugged in.
fn archive_disks(parts: &[Part]) -> Vec<String> {
    archive::disks_holding(parts, &archive::archive_partuuids())
}

/// The key that ties an id to a partition: a swapped or re-plugged disk
/// gets another key (`diskseq` is new for every plug-in).
fn part_key(p: &Part) -> String {
    format!(
        "{}|{}|{}",
        archive::disk_key(&p.disk),
        p.partuuid,
        p.fs_uuid
    )
}

/// Only a map that is not there is empty: with one that cannot be read, every
/// open disk would count as nobody's and be let go of (K041-04).
fn load_ids() -> Result<BTreeMap<String, String>, Fail> {
    ids_from(fs::read_to_string(IDS)).map_err(|e| {
        eprintln!("ALP-OS Live: media: {IDS}: {e}");
        Fail::new(
            "media.failed",
            "ALPArchive could not open this disk. Unplug it, plug it in again and try once more.",
        )
    })
}

fn ids_from(text: std::io::Result<String>) -> Result<BTreeMap<String, String>, String> {
    let t: toml::Table = match text {
        Ok(s) => s.parse().map_err(|_| "damaged".to_string())?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(e) => return Err(e.to_string()),
    };
    t.into_iter()
        .map(|(k, v)| Some((k, v.as_str()?.to_string())))
        .collect::<Option<_>>()
        .ok_or_else(|| "damaged".into())
}

fn save_ids(ids: &BTreeMap<String, String>) -> Result<(), String> {
    ensure_root()?;
    let t: toml::Table = ids
        .iter()
        .map(|(k, v)| (k.clone(), toml::Value::String(v.clone())))
        .collect();
    let tmp = format!("{IDS}.tmp");
    let _ = fs::remove_file(&tmp);
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(O_NOFOLLOW)
        .open(&tmp)
        .and_then(|mut f| std::io::Write::write_all(&mut f, t.to_string().as_bytes()))
        .map_err(|e| e.to_string())?;
    fs::rename(&tmp, IDS).map_err(|e| e.to_string())
}

/// `/run/alp/media` exists, is a real folder (not a link), root's, 0700.
fn ensure_root() -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(ROOT)
        .map_err(|e| e.to_string())?;
    let m = fs::symlink_metadata(ROOT).map_err(|e| e.to_string())?;
    if root_ok(m.file_type().is_dir(), m.uid(), m.mode()) {
        Ok(())
    } else {
        Err(format!("{ROOT} is not a folder of root's with mode 0700"))
    }
}

/// The checks of [`ensure_root`], apart for the tests.
pub fn root_ok(is_dir: bool, uid: u32, mode: u32) -> bool {
    is_dir && uid == 0 && mode & 0o7777 == 0o700
}

/// A new opaque id: 12 random bytes as hex.
pub(crate) fn new_id() -> Result<String, String> {
    let mut b = [0u8; 12];
    fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut b))
        .map_err(|e| e.to_string())?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

/// Is `id` a well-formed id (so it can be a folder name)?
pub fn valid_id(id: &str) -> bool {
    id.len() == 24
        && id
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

fn mount_point(id: &str) -> PathBuf {
    Path::new(ROOT).join(id)
}

/// `major:minor` of the file system mounted at `at`, from mountinfo text
/// (field 3; field 5 is the mount point; the last mount there wins).
pub fn mount_dev(mountinfo: &str, at: &str) -> Option<String> {
    mountinfo
        .lines()
        .rev()
        .map(|l| l.split_whitespace().collect::<Vec<_>>())
        .find(|f| {
            f.get(4)
                .is_some_and(|m| crate::immich::unescape_mount(m) == at)
        })
        .and_then(|f| f.get(2).map(|s| s.to_string()))
}

fn is_mounted(at: &Path) -> bool {
    let at = at.to_string_lossy();
    // Not known counts as mounted: then an eject fails, instead of saying
    // that the disk can be unplugged (K041-03).
    crate::mountinfo().map_or(true, |m| {
        m.lines().any(|l| l.split_whitespace().nth(4) == Some(&*at))
    })
}

/// What the disk `name` is, for its picture. A card in a USB reader cannot be
/// told from a stick.
fn kind_of(name: &str, removable: bool, ssd: bool) -> &'static str {
    match () {
        _ if name.starts_with("mmcblk") => "card",
        _ if removable => "stick",
        _ if ssd => "ssd",
        _ => "hdd",
    }
}

/// Every partition of every external disk, with an id and its verdict.
pub fn list() -> Result<Vec<Media>, Fail> {
    let _g = locked();
    let parts = archive::partitions();
    let adisks = archive_disks(&parts);
    let mut ids = load_ids()?;
    let mut out = Vec::new();
    let outside: Vec<&Part> = parts.iter().filter(|p| p.external).collect();
    let removable = |p: &Part| crate::fileman::sys_is(&p.disk, "removable", "1");
    // Only a disk that stays in its case can be an SSD; the look costs time.
    let ssds = if outside.iter().any(|p| !removable(p)) {
        crate::disks::usb_ssds()
    } else {
        Vec::new()
    };
    for p in outside {
        let key = part_key(p);
        let id = match ids.iter().find(|(_, k)| **k == key) {
            Some((id, _)) => id.clone(),
            None => {
                let id = new_id().map_err(|e| Fail::new("media.failed", e))?;
                ids.insert(id.clone(), key);
                id
            }
        };
        let no = verdict(p, &adisks);
        out.push(Media {
            mounted: is_mounted(&mount_point(&id)),
            id,
            kind: kind_of(&p.disk, removable(p), ssds.contains(&p.disk)),
            label: crate::fail::display_safe(&p.label, 64),
            fs_type: p.fs_type.clone(),
            size_bytes: p.size_bytes,
            refused: no,
        });
    }
    // Forget ids of disks that are gone, and let go of their folders: a
    // disk pulled out while mounted leaves a dead mount behind.
    let present: Vec<String> = parts.iter().filter(|p| p.external).map(part_key).collect();
    ids.retain(|_, k| present.contains(k));
    save_ids(&ids).map_err(|e| Fail::new("media.failed", e))?;
    let folders: Vec<String> = fs::read_dir(ROOT)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    for id in orphans(&folders, &ids) {
        let at = mount_point(&id);
        if is_mounted(&at)
            && let Err(e) = run("umount", &["-l", &at.to_string_lossy()])
        {
            eprintln!("ALP-OS Live: media: could not let go of {id}: {e}");
            continue;
        }
        let _ = fs::remove_dir(&at);
    }
    Ok(out)
}

/// Folders under [`ROOT`] that no current id owns (the id map's own files
/// are not ids, so they never count).
pub fn orphans(folders: &[String], ids: &BTreeMap<String, String>) -> Vec<String> {
    folders
        .iter()
        .filter(|f| valid_id(f) && !ids.contains_key(*f))
        .cloned()
        .collect()
}

/// The disk an export writes to: nothing else touches it meanwhile, above
/// all not [`mount_ro`], which makes it read-only.
static WRITTEN: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

fn written() -> std::sync::MutexGuard<'static, Option<String>> {
    WRITTEN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn not_written(id: &str) -> Result<(), Fail> {
    if written().as_deref() == Some(id) {
        return Err(Fail::new(
            "media.busy",
            "Files are being copied to this disk. Wait until that is done, or stop it.",
        ));
    }
    Ok(())
}

/// The partition behind `id`, checked again now (role, file system).
fn resolve(id: &str) -> Result<Part, Fail> {
    not_written(id)?;
    if !valid_id(id) {
        return Err(not_found());
    }
    let key = load_ids()?.get(id).cloned().ok_or_else(not_found)?;
    let parts = archive::partitions();
    let p = parts
        .iter()
        .find(|p| part_key(p) == key)
        .cloned()
        .ok_or_else(not_found)?;
    if let Some(why) = verdict(&p, &archive_disks(&parts)) {
        return Err(refused(why));
    }
    if crate::format::formatting(&p.disk) {
        return Err(refused("This disk is being formatted."));
    }
    // Whoever writes it (an export, the file manager): the look-only way
    // would lock the disk in the middle of it.
    if !writing::allowed_on(&p.disk, &archive::disk_key(&p.disk)).is_empty() {
        return Err(Fail::new(
            "media.busy",
            "This disk is being changed. Wait until that is done, or stop it.",
        ));
    }
    Ok(p)
}

/// The look-only mount of `p` here goes, when it has one: the file manager
/// is to change that disk.
pub(crate) fn let_look_only_go(p: &Part) -> Result<(), Fail> {
    let _g = locked();
    let key = part_key(p);
    let Some(id) = load_ids()?
        .into_iter()
        .find_map(|(id, k)| (k == key).then_some(id))
    else {
        return Ok(());
    };
    let at = mount_point(&id);
    if is_mounted(&at) {
        run("umount", &[&at.to_string_lossy()]).map_err(|e| {
            eprintln!("ALP-OS Live: media: {id}: {e}");
            still_in_use()
        })?;
        let _ = fs::remove_dir(&at);
    }
    Ok(())
}

fn still_in_use() -> Fail {
    Fail::new(
        "media.busy",
        "The disk is still in use. Close what is open on it and try again.",
    )
}

/// The disk's name, and what stays the same when it is plugged in again
/// (an id is new each time): Import keeps its notes by it.
pub fn known_as(id: &str) -> Result<(String, String), Fail> {
    if let Some(p) = cable::find(id) {
        return Ok(p.known_as());
    }
    let _g = locked();
    let p = resolve(id)?;
    let same: String = format!("{}-{}", p.partuuid, p.fs_uuid)
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .take(128)
        .collect();
    Ok((p.label.clone(), same.to_ascii_lowercase()))
}

/// Mount `id` read-only (or return the existing mount).
pub fn mount_ro(id: &str) -> Result<MountedMedia, Fail> {
    if let Some(p) = cable::find(id) {
        return p.open();
    }
    let _g = locked();
    let p = resolve(id)?;
    let at = mount_point(id);
    // The raw cause goes to the log (the (i) window); the screen gets a
    // plain sentence (review S2).
    let failed = |e: String| {
        eprintln!("ALP-OS Live: media: {id}: {e}");
        Fail::new(
            "media.failed",
            "ALPArchive could not open this disk. Unplug it, plug it in again and try once more.",
        )
    };
    if is_mounted(&at) {
        mounted_is(&p, &at).map_err(failed)?;
        return Ok(MountedMedia {
            id: id.into(),
            root: at,
        });
    }
    let plugged = archive::disk_key(&p.disk);
    let dev = format!("/dev/{}", p.name);
    run("blockdev", &["--setro", &dev]).map_err(failed)?;
    if fs::read_to_string(Path::new("/sys/class/block").join(&p.name).join("ro"))
        .map(|s| s.trim() != "1")
        .unwrap_or(true)
    {
        return Err(failed("it could not be made read-only".into()));
    }
    ensure_root().map_err(failed)?;
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&at)
        .or_else(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                Ok(())
            } else {
                Err(e)
            }
        })
        .map_err(|e| failed(e.to_string()))?;
    let drv = driver(&p.fs_type).ok_or_else(|| refused("This kind of disk cannot be read."))?;
    if let Err(e) = run(
        "mount",
        &[
            "-t",
            drv,
            "-o",
            mount_options(&p.fs_type),
            &dev,
            &at.to_string_lossy(),
        ],
    ) {
        let _ = fs::remove_dir(&at);
        return Err(failed(e));
    }
    // The mount really is the device that was checked (review S1): the
    // device name could have moved to another disk in between.
    if let Err(e) = mounted_is(&p, &at).and_then(|()| same_plug(&p, &plugged)) {
        let _ = run("umount", &[&at.to_string_lossy()]);
        let _ = fs::remove_dir(&at);
        return Err(failed(e));
    }
    Ok(MountedMedia {
        id: id.into(),
        root: at,
    })
}

/// The file system mounted at `at` is partition `p` (its `major:minor`).
pub(crate) fn mounted_is(p: &Part, at: &Path) -> Result<(), String> {
    let want = fs::read_to_string(Path::new("/sys/class/block").join(&p.name).join("dev"))
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let got = crate::mountinfo()
        .ok()
        .and_then(|m| mount_dev(&m, &at.to_string_lossy()));
    if want.is_empty() || got.as_deref() != Some(want.as_str()) {
        return Err(format!(
            "mounted device {got:?} is not the checked one {want:?}"
        ));
    }
    Ok(())
}

/// The disk is still the one that was chosen (`plugged`: its key then, new
/// for every plug-in). [`mounted_is`] compares with whatever has the name
/// now, and a quick swap can hand the name on (K041-01).
fn same_plug(p: &Part, plugged: &str) -> Result<(), String> {
    if !plugged.is_empty() && archive::disk_key(&p.disk) == plugged {
        Ok(())
    } else {
        Err(format!("{} is another disk now", p.disk))
    }
}

/// The open (mounted) disk `id`, checked again now (role, file system, and
/// that its mount is still that partition). Never mounts: a disk that was
/// not opened, or was ejected, is refused (stage F review F2).
pub fn opened(id: &str) -> Result<MountedMedia, Fail> {
    if let Some(p) = cable::find(id) {
        return p.opened();
    }
    let _g = locked();
    let p = resolve(id)?;
    let at = mount_point(id);
    if !is_mounted(&at) {
        return Err(Fail::new("media.not_open", "Open this disk first."));
    }
    mounted_is(&p, &at).map_err(|e| {
        eprintln!("ALP-OS Live: media: {id}: {e}");
        Fail::new("media.not_open", "Open this disk first.")
    })?;
    Ok(MountedMedia {
        id: id.into(),
        root: at,
    })
}

/// Unmount `id`, remove its folder and forget the id, so an old link to a
/// file on it stops working (stage F review F4); the next list gives the
/// disk a new id.
pub fn eject(id: &str) -> Result<(), Fail> {
    if let Some(p) = cable::find(id) {
        p.close();
        return Ok(());
    }
    let _g = locked();
    if !valid_id(id) {
        return Err(not_found());
    }
    not_written(id)?;
    let at = mount_point(id);
    if is_mounted(&at) {
        run("umount", &[&at.to_string_lossy()]).map_err(|e| {
            eprintln!("ALP-OS Live: media: {id}: {e}");
            still_in_use()
        })?;
    }
    let _ = fs::remove_dir(&at);
    let mut ids = load_ids()?;
    if ids.remove(id).is_some() {
        save_ids(&ids).map_err(|e| Fail::new("media.failed", e))?;
    }
    Ok(())
}

/// File systems an export may write: what cameras, Windows and Macs read.
/// The others stay read-only for us.
const WRITE_FS: [(&str, &str); 3] = [
    // Names in any alphabet; the clock of files as it is.
    ("vfat", "utf8=1,tz=UTC"),
    ("exfat", "iocharset=utf8"),
    ("ntfs", "iocharset=utf8"),
];

/// Why an export may not write to a disk because of its Windows (pure).
/// `parts`: each NTFS or BitLocker partition of the disk, with its
/// read-only look (`None`: ALP-OS cannot look inside). A Windows that sleeps
/// or used Fast Startup resumes with its old view of every partition of the
/// disk, not only its own, and writes that back over what was added
/// meanwhile. Not known counts as asleep.
pub fn windows_refusal(parts: &[(&Part, Option<Result<archive::Probe, String>>)]) -> Option<Fail> {
    let refuse = |m: &str| Some(Fail::new("export.disk", m));
    if let Some(why) = parts.iter().find_map(|(_, look)| match look {
        Some(Ok(pr)) => archive::volume_refusal(pr),
        _ => None,
    }) {
        return refuse(&why.reason);
    }
    if parts.iter().any(|(_, look)| !matches!(look, Some(Ok(_)))) {
        return refuse(
            "ALP-OS cannot check whether a Windows on this disk is asleep, so it writes nothing to it. Use another disk.",
        );
    }
    None
}

/// Looks at the Windows partitions of the disk `p` is on, read-only, right
/// before an export writes to `p` ([`windows_refusal`]).
pub(crate) fn windows_asleep(p: &Part) -> Option<Fail> {
    let parts = archive::partitions();
    let looks: Vec<_> = parts
        .iter()
        .filter(|x| x.disk == p.disk && matches!(x.fs_type.as_str(), "ntfs" | "BitLocker"))
        .map(|x| (x, (x.fs_type == "ntfs").then(|| archive::probe(x))))
        .collect();
    for (x, look) in &looks {
        if let Some(Err(e)) = look {
            eprintln!("ALP-OS Live: media: {} could not be looked at: {e}", x.name);
        }
    }
    windows_refusal(&looks)
}

/// Where an export's disk is mounted for writing (one folder per id).
const WRITE_ROOT: &str = "/run/alp/export";

pub fn can_write(fs_type: &str) -> bool {
    WRITE_FS.iter().any(|(t, _)| *t == fs_type)
}

/// A disk mounted for writing, until [`Writable::finish`] or the drop.
#[derive(Debug)]
pub struct Writable {
    id: String,
    /// The disk's read-only flags, opened.
    hold: Option<writing::Hold>,
    pub root: PathBuf,
    /// FAT32 holds no file of 4 GiB or more.
    pub fat32: bool,
    done: bool,
}

/// What was left mounted for writing by a run that ended early goes. `false`:
/// one of them is still mounted.
pub(crate) fn let_go_of_old() -> bool {
    let mut free = true;
    for e in fs::read_dir(WRITE_ROOT).into_iter().flatten().flatten() {
        let at = e.path();
        if is_mounted(&at)
            && let Err(e) = run("umount", &[&at.to_string_lossy()])
        {
            eprintln!("ALP-OS Live: media: an old export is still mounted: {e}");
            free = false;
            continue;
        }
        let _ = fs::remove_dir(&at);
    }
    free
}

/// Mount `id` for an export: the same checks as [`mount_ro`], then writable
/// and still without programs, devices or links. One at a time. When that
/// fails, a disk that was open for looking is open again.
pub fn mount_rw(id: &str) -> Result<Writable, Fail> {
    let was = valid_id(id) && is_mounted(&mount_point(id));
    let res = mount_rw_only(id);
    if was
        && res.is_err()
        && !is_mounted(&mount_point(id))
        && let Err(e) = mount_ro(id)
    {
        eprintln!(
            "ALP-OS Live: media: {id}: not open for looking again: {}",
            e.key
        );
    }
    res
}

fn mount_rw_only(id: &str) -> Result<Writable, Fail> {
    let _g = locked();
    let p = resolve(id)?;
    let Some((_, options)) = WRITE_FS.iter().find(|(t, _)| *t == p.fs_type) else {
        return Err(Fail::new(
            "export.disk",
            "ALP-OS cannot copy files to this kind of disk. Use one with exFAT, FAT32 or NTFS.",
        ));
    };
    if written().is_some() {
        return Err(Fail::new("export.busy", "An export is running already."));
    }
    let drv = driver(&p.fs_type).ok_or_else(|| refused("This kind of disk cannot be read."))?;
    let failed = |e: String| {
        eprintln!("ALP-OS Live: media: {id}: {e}");
        Fail::new(
            "export.disk",
            "ALP-OS cannot write to this disk. If it has a lock switch, move it. If it comes from a Windows computer, use \"Safely remove\" there first.",
        )
    };
    let ro = mount_point(id);
    if is_mounted(&ro) {
        run("umount", &[&ro.to_string_lossy()]).map_err(|e| {
            eprintln!("ALP-OS Live: media: {id}: {e}");
            still_in_use()
        })?;
        let _ = fs::remove_dir(&ro);
    }
    if !let_go_of_old() {
        return Err(still_in_use());
    }
    if let Some(f) = windows_asleep(&p) {
        return Err(f);
    }
    let dev = format!("/dev/{}", p.name);
    let at = Path::new(WRITE_ROOT).join(id);
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&at)
        .map_err(|e| failed(e.to_string()))?;
    let plugged = archive::disk_key(&p.disk);
    let hold = writing::Hold::take(&p).map_err(failed)?;
    // From here on the drop puts everything back.
    let mut w = Writable {
        id: id.into(),
        hold: Some(hold),
        root: at.clone(),
        fat32: p.fs_type == "vfat",
        done: false,
    };
    *written() = Some(id.into());
    let res = run(
        "mount",
        &[
            "-t",
            drv,
            "-o",
            &format!("rw,nosuid,nodev,noexec,nosymfollow,{options}"),
            &dev,
            &at.to_string_lossy(),
        ],
    )
    .and_then(|_| mounted_is(&p, &at))
    .and_then(|()| same_plug(&p, &plugged));
    if let Err(e) = res {
        let _ = w.end();
        return Err(failed(e));
    }
    Ok(w)
}

impl Writable {
    fn end(&mut self) -> Result<(), String> {
        if self.done {
            return Ok(());
        }
        self.done = true;
        let at = self.root.to_string_lossy().into_owned();
        let mut res = Ok(());
        let mut gone = true;
        if is_mounted(&self.root) {
            // First everything goes to the disk, whatever the unmount says.
            let sync = run("sync", &["--file-system", &at]).map(|_| ());
            res = run("umount", &[&at]).map(|_| ());
            // Busy for a moment (something still looks at it): again.
            for _ in 0..5 {
                if res.is_ok() || sync.is_err() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_secs(1));
                res = run("umount", &[&at]).map(|_| ());
            }
            gone = res.is_ok();
            if !gone {
                // Unplugged, or still busy: nobody writes there any more.
                let _ = run("umount", &["-l", &at]);
            }
            res = res.and(sync);
        }
        let _ = fs::remove_dir(&self.root);
        // Not under a file system that is still open somewhere: it could
        // not finish writing, and the person's disk would be left damaged.
        match self.hold.take() {
            Some(h) if !gone => h.leave_open(),
            h => drop(h),
        }
        *written() = None;
        res
    }

    /// Everything is on the disk, and it can be unplugged. An error: some
    /// of it may not be.
    pub fn finish(mut self) -> Result<(), String> {
        self.end()
    }

    pub fn id(&self) -> &str {
        &self.id
    }
}

impl Drop for Writable {
    fn drop(&mut self) {
        let _ = self.end();
    }
}

/// Split a path given by the screen into names, refusing anything that
/// could leave the mount root.
pub fn components(rel: &str) -> Result<Vec<&str>, Fail> {
    let bad = || Fail::new("media.path", "That is not a file or folder on this disk.");
    if rel.len() > MAX_PATH || rel.contains('\0') || rel.starts_with('/') {
        return Err(bad());
    }
    let mut out = Vec::new();
    for c in rel.split('/') {
        match c {
            "" | "." => continue,
            ".." => return Err(bad()),
            c if c.len() > MAX_NAME => return Err(bad()),
            c => out.push(c),
        }
    }
    Ok(out)
}

impl MountedMedia {
    /// Open each folder on the way with `O_NOFOLLOW | O_DIRECTORY`, through
    /// the previous folder's own descriptor, so no symbolic link anywhere
    /// on the path is followed.
    fn walk_dirs(&self, names: &[&str]) -> Result<fs::File, Fail> {
        let bad = || Fail::new("media.path", "That is not a file or folder on this disk.");
        let mut dir = open_nofollow(&self.root, true).map_err(|_| bad())?;
        for n in names {
            let next = fd_path(&dir).join(n);
            dir = open_nofollow(&next, true).map_err(|_| bad())?;
        }
        Ok(dir)
    }

    /// Open a regular file for reading. Links and special files are refused.
    pub fn open(&self, rel: &str) -> Result<fs::File, Fail> {
        let bad = || Fail::new("media.path", "That is not a file on this disk.");
        let names = components(rel)?;
        let (last, dirs) = names.split_last().ok_or_else(bad)?;
        let dir = self.walk_dirs(dirs)?;
        let f = open_nofollow(&fd_path(&dir).join(last), false).map_err(|_| bad())?;
        let m = f.metadata().map_err(|_| bad())?;
        if !m.file_type().is_file() {
            return Err(bad());
        }
        Ok(f)
    }

    /// List a folder, at most [`MAX_ENTRIES`] entries from `offset` on, in
    /// the order the disk gives them: regular files and folders only; links,
    /// special files and names that are not valid UTF-8 are left out.
    pub fn walk(&self, rel: &str, offset: usize) -> Result<Listing, Fail> {
        let dir = self.walk_dirs(&components(rel)?)?;
        let mut out = Listing::default();
        let it = fs::read_dir(fd_path(&dir)).map_err(|e| {
            eprintln!("ALP-OS Live: media: {}: {e}", self.id);
            Fail::new("media.failed", "This folder cannot be read.")
        })?;
        let mut seen = 0usize;
        for e in it {
            let e = match e {
                Ok(e) => e,
                // A broken folder can repeat its error for ever.
                Err(e) if out.entries.is_empty() => {
                    eprintln!("ALP-OS Live: media: {}: {e}", self.id);
                    return Err(Fail::new("media.failed", "This folder cannot be read."));
                }
                Err(e) => {
                    eprintln!("ALP-OS Live: media: {}: the rest of a folder: {e}", self.id);
                    break;
                }
            };
            let Ok(t) = e.file_type() else {
                out.skipped += 1;
                continue;
            };
            if t.is_symlink()
                || t.is_block_device()
                || t.is_char_device()
                || t.is_fifo()
                || t.is_socket()
            {
                continue;
            }
            let Some(name) = e.file_name().to_str().map(str::to_string) else {
                out.skipped += 1;
                continue;
            };
            seen += 1;
            if seen <= offset {
                continue;
            }
            if out.entries.len() == MAX_ENTRIES {
                out.truncated = true;
                break;
            }
            let size = if t.is_file() {
                e.metadata().map(|m| m.len()).unwrap_or(0)
            } else {
                0
            };
            out.entries.push(Entry {
                name,
                dir: t.is_dir(),
                size_bytes: size,
            });
        }
        Ok(out)
    }
}

/// `/proc/self/fd/<n>` of an open folder: opening a name below it resolves
/// from that exact folder (the descriptor), not from a path that could
/// have changed.
fn fd_path(f: &fs::File) -> PathBuf {
    use std::os::fd::AsRawFd;
    PathBuf::from(format!("/proc/self/fd/{}", f.as_raw_fd()))
}

fn open_nofollow(p: &Path, dir: bool) -> std::io::Result<fs::File> {
    let mut flags = O_NOFOLLOW | O_NOCTTY | O_NONBLOCK;
    if dir {
        flags |= O_DIRECTORY;
    }
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(flags)
        .open(p)
}

/// Long enough for a sleeping hard disk to wake up and be mounted.
const DISK_WITHIN: std::time::Duration = std::time::Duration::from_secs(60);

fn run(cmd: &str, args: &[&str]) -> Result<String, String> {
    // The media lock is held: a disk that hangs must not hold it for ever.
    let o = crate::within::output(Command::new(cmd).args(args), DISK_WITHIN)
        .map_err(|e| format!("{cmd}: {e}"))?;
    if o.status.success() {
        Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
    } else {
        Err(format!(
            "{cmd} failed: {}",
            String::from_utf8_lossy(&o.stderr).trim()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(external: bool, disk: &str, fs: &str) -> Part {
        Part {
            external,
            name: format!("{disk}1"),
            disk: disk.into(),
            partuuid: "p".into(),
            type_uuid: String::new(),
            fs_type: fs.into(),
            fs_uuid: "u".into(),
            label: "L".into(),
            part_label: String::new(),
            size_bytes: 1,
            read_only: false,
        }
    }

    #[test]
    fn a_disk_is_what_it_says() {
        assert_eq!(kind_of("mmcblk0", false, false), "card");
        assert_eq!(kind_of("sdb", true, false), "stick");
        assert_eq!(kind_of("sdb", false, true), "ssd");
        assert_eq!(kind_of("sdb", false, false), "hdd");
    }

    #[test]
    fn an_export_never_writes_beside_a_sleeping_windows() {
        let awake = || Some(Ok(archive::Probe::default()));
        let asleep = || {
            Some(Ok(archive::Probe {
                hibernated: true,
                ..Default::default()
            }))
        };
        let (c, d) = (part(true, "sdb", "ntfs"), part(true, "sdb", "ntfs"));
        let bl = part(true, "sdb", "BitLocker");
        // No Windows partition at all (exFAT, FAT32), or all of them awake.
        assert!(windows_refusal(&[]).is_none());
        assert!(windows_refusal(&[(&c, awake()), (&d, awake())]).is_none());
        // The disk's other partition counts too.
        let f = windows_refusal(&[(&c, awake()), (&d, asleep())]).unwrap();
        assert_eq!(f.key, "export.disk");
        assert!(f.message.contains("Fast Startup"), "{}", f.message);
        // Known to sleep says so, also when another one is not known.
        let f = windows_refusal(&[(&bl, None), (&d, asleep())]).unwrap();
        assert!(f.message.contains("Fast Startup"));
        // Not known is never "awake".
        for unknown in [None, Some(Err("mount: no".to_string()))] {
            let f = windows_refusal(&[(&c, awake()), (&bl, unknown)]).unwrap();
            assert!(f.message.contains("cannot check"), "{}", f.message);
        }
    }

    #[test]
    fn only_external_allowed_file_systems() {
        for fs in ["vfat", "exfat", "ntfs", "ext4", "hfsplus", "iso9660"] {
            assert_eq!(
                refusal(&part(true, "sdb", fs), &[], Some(ProbeVerdict::Clear)),
                None,
                "{fs}"
            );
        }
        for fs in ["btrfs", "xfs", "squashfs", "crypto_LUKS", "", "zfs_member"] {
            assert!(
                refusal(&part(true, "sdb", fs), &[], Some(ProbeVerdict::Clear)).is_some(),
                "{fs}"
            );
        }
        assert!(
            refusal(
                &part(false, "nvme0n1", "ext4"),
                &[],
                Some(ProbeVerdict::Clear)
            )
            .is_some()
        );
        assert_eq!(driver("ntfs"), Some("ntfs3"));
    }

    #[test]
    fn archive_disk_and_ambiguous_refused() {
        assert!(
            refusal(
                &part(true, "sdb", "exfat"),
                &["sdb".to_string()],
                Some(ProbeVerdict::Clear)
            )
            .is_some()
        );
        assert_eq!(
            refusal(
                &part(true, "sdc", "exfat"),
                &["sdb".to_string()],
                Some(ProbeVerdict::Clear)
            ),
            None
        );
        // A pool (two-disk copy): every member disk is the archive's, and
        // says so, not "encrypted with another system" (owner report 0.2.93).
        let pool = ["sdb".to_string(), "sdd".to_string()];
        let luks = part(true, "sdd", "crypto_LUKS");
        assert_eq!(
            refusal(&luks, &pool, Some(ProbeVerdict::Clear)).as_deref(),
            Some("This is your backup disk; its files are in the gallery.")
        );
        let members = vec!["pu-b".to_string(), "PU-D".to_string()];
        let mut a = part(true, "sdb", "crypto_LUKS");
        a.partuuid = "PU-B".into();
        let mut d = part(true, "sdd", "crypto_LUKS");
        d.partuuid = "pu-d".into();
        let mut d2 = d.clone();
        d2.name = "sdd2".into();
        let other = part(true, "sdc", "exfat");
        assert_eq!(
            archive::disks_holding(&[a, other, d, d2], &members),
            ["sdb", "sdd"]
        );
        for v in [ProbeVerdict::Ambiguous, ProbeVerdict::Unchecked] {
            assert!(
                refusal(&part(true, "sdc", "exfat"), &[], Some(v)).is_some(),
                "{v:?}"
            );
        }
    }

    #[test]
    fn probe_fails_closed() {
        assert_eq!(probe_verdict(Some(0)), ProbeVerdict::Clear);
        assert_eq!(probe_verdict(Some(8)), ProbeVerdict::Ambiguous);
        // 2 = nothing found, 124/137 = time-out, None = killed or not run.
        for c in [Some(1), Some(2), Some(4), Some(124), Some(137), None] {
            assert_eq!(probe_verdict(c), ProbeVerdict::Unchecked, "{c:?}");
        }
    }

    #[test]
    fn orphan_folders_are_found() {
        let a = "0123456789abcdef01234567".to_string();
        let b = "abcdefabcdefabcdefabcdef".to_string();
        let ids: BTreeMap<String, String> = [(a.clone(), "k".to_string())].into();
        let folders = vec![a, b.clone(), ".ids.toml".into(), ".ids.toml.tmp".into()];
        assert_eq!(orphans(&folders, &ids), [b]);
    }

    #[test]
    fn mount_device_is_read_from_mountinfo() {
        let mi = "36 25 8:17 / /run/alp/media/aaa ro,nosuid shared:1 - exfat /dev/sdb1 ro\n\
                  37 25 8:33 / /run/alp/media/bbb ro shared:2 - vfat /dev/sdc1 ro\n";
        assert_eq!(mount_dev(mi, "/run/alp/media/aaa").as_deref(), Some("8:17"));
        assert_eq!(mount_dev(mi, "/run/alp/media/bbb").as_deref(), Some("8:33"));
        assert_eq!(mount_dev(mi, "/run/alp/media/ccc"), None);
        // The kernel writes a space in a name as an escape.
        let mi = "36 35 8:18 / /run/alp-files/disks/USB\\040STICK ro - exfat /dev/sdb2 ro\n";
        assert_eq!(
            mount_dev(mi, "/run/alp-files/disks/USB STICK").as_deref(),
            Some("8:18")
        );
    }

    #[test]
    fn root_folder_must_be_roots_0700() {
        assert!(root_ok(true, 0, 0o40700));
        assert!(!root_ok(true, 1000, 0o40700));
        assert!(!root_ok(true, 0, 0o40755));
        assert!(!root_ok(false, 0, 0o120700));
    }

    #[test]
    fn mount_options_never_writable() {
        for fs in ["vfat", "exfat", "ntfs", "ext4", "hfsplus", "iso9660"] {
            let o = mount_options(fs);
            for need in ["ro", "nosuid", "nodev", "noexec", "nosymfollow"] {
                assert!(o.split(',').any(|x| x == need), "{fs}: {o}");
            }
            assert!(!o.split(',').any(|x| x == "rw"));
        }
        assert!(mount_options("ext4").contains("noload"));
    }

    #[test]
    fn paths_cannot_leave_the_root() {
        assert_eq!(components("a/b/c.jpg").unwrap(), ["a", "b", "c.jpg"]);
        assert_eq!(components("./a//b/").unwrap(), ["a", "b"]);
        assert_eq!(components("").unwrap(), Vec::<&str>::new());
        for bad in ["/etc/passwd", "../x", "a/../../x", "a/..", "a\0b"] {
            assert!(components(bad).is_err(), "{bad:?}");
        }
        assert!(components(&"x".repeat(256)).is_err());
        assert!(components(&"a/".repeat(2049)).is_err());
    }

    #[test]
    fn ids_are_opaque_hex() {
        let id = new_id().unwrap();
        assert!(valid_id(&id), "{id}");
        for bad in [
            "",
            "../x",
            "ABCDEFABCDEFABCDEFABCDEF",
            "abc",
            &"g".repeat(24),
        ] {
            assert!(!valid_id(bad), "{bad}");
        }
    }

    #[test]
    fn walk_and_open_never_follow_links() {
        let root = std::env::temp_dir().join(format!("alp-media-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("photos/2026")).unwrap();
        fs::write(root.join("photos/2026/a.jpg"), b"jpg").unwrap();
        fs::write(root.join("secret.txt"), b"outside").unwrap();
        let disk = root.join("disk");
        fs::create_dir_all(&disk).unwrap();
        fs::rename(root.join("photos"), disk.join("photos")).unwrap();
        std::os::unix::fs::symlink("../secret.txt", disk.join("link.txt")).unwrap();
        std::os::unix::fs::symlink("..", disk.join("up")).unwrap();
        std::os::unix::fs::symlink("photos", disk.join("photos-link")).unwrap();
        let m = MountedMedia {
            id: "t".into(),
            root: disk.clone(),
        };
        let mut s = String::new();
        m.open("photos/2026/a.jpg")
            .unwrap()
            .read_to_string(&mut s)
            .unwrap();
        assert_eq!(s, "jpg");
        assert!(m.open("link.txt").is_err(), "file link followed");
        assert!(m.open("up/secret.txt").is_err(), "folder link followed");
        assert!(
            m.open("photos-link/2026/a.jpg").is_err(),
            "folder link followed"
        );
        assert!(m.open("photos").is_err(), "a folder opened as a file");
        assert!(m.open("../secret.txt").is_err());
        let l = m.walk("", 0).unwrap();
        let names: Vec<String> = l.entries.into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["photos"], "links are left out of listings");
        assert!(!l.truncated);
        assert!(m.walk("up", 0).is_err());
        // Names that are not UTF-8 are counted, not shown.
        use std::os::unix::ffi::OsStrExt;
        fs::write(disk.join(std::ffi::OsStr::from_bytes(b"bad\xff.jpg")), b"x").unwrap();
        let l = m.walk("", 0).unwrap();
        assert_eq!((l.entries.len(), l.skipped), (1, 1));
        // Paging: more than MAX_ENTRIES files come in two pages.
        let many = disk.join("many");
        fs::create_dir(&many).unwrap();
        for i in 0..MAX_ENTRIES + 3 {
            fs::write(many.join(format!("{i}.jpg")), b"").unwrap();
        }
        let p1 = m.walk("many", 0).unwrap();
        assert_eq!((p1.entries.len(), p1.truncated), (MAX_ENTRIES, true));
        let p2 = m.walk("many", MAX_ENTRIES).unwrap();
        assert_eq!((p2.entries.len(), p2.truncated), (3, false));
        let _ = fs::remove_dir_all(&root);
    }
}
