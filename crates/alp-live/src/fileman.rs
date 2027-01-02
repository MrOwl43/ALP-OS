// SPDX-License-Identifier: AGPL-3.0-or-later
//! The disks for the full file manager (ADR 0085): GNOME's Files in its own
//! unit, as the user `alp-files`, shows what is mounted below [`DISKS`] and
//! nothing else of this computer.
//!
//! - Every partition ALP-OS can read, look-only: other disks, the disk
//!   ALP-OS runs from only with its report partition, and the open archive's
//!   folders. Never the archive's disks themselves, keys, the index or the
//!   Secret folder.
//! - The disks the person chose may be changed, after the ALP-OS Password
//!   ([`open`]); FAT32, exFAT and NTFS only, as an export.
//! - The mounts are plain mounts of the computer, so that whoever closes the
//!   archive ([`let_go`], also from `alpctl`) can take its folders away
//!   without alpd. The other disks are let go by alpd, however long one of
//!   them still has to write.
//! - No name of a disk or file goes to the log: only kernel names.

use std::fs;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt, chown};
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::archive::{self, Part};
use crate::fail::{Fail, display_safe};
use crate::{live, media, writing};

/// The file manager's folder: root's, passable for its user.
pub const ROOT: &str = "/run/alp-files";
/// One folder for each disk.
pub const DISKS: &str = "/run/alp-files/disks";
/// What stands at the left of its window: `file://` address and name, GTK's
/// bookmark lines.
pub const PLACES: &str = "/run/alp-files/places";
/// The unit sees this folder as /run/mount: which disk has no recycle bin.
const MOUNT_WORDS: &str = "/run/alp-files/mount";
/// `alp-files` (sysusers.d/alp-files.conf of the installed image).
pub const UID: u32 = 58420;
pub const UNIT: &str = "alp-files.service";
const GATE_FILE: &str = "/run/alp/files-manager.lock";
/// The archive's folder.
const ARCHIVE: &str = "ALP-Archive";

const ESP: &str = "C12A7328-F81F-11D2-BA4B-00A0C93EC93B";
const MS_RESERVED: &str = "E3C9E316-0B5C-4DB8-817D-F92DF00215AE";
const WIN_RECOVERY: &str = "DE94BBA4-06D1-4D40-A16A-BFD50179D6AC";

/// One line of the page: a partition, the report partition or the archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// Names it in `open`; another disk in the same slot has another one.
    pub id: String,
    pub name: String,
    /// `report`, `archive`, `internal` or `external`.
    pub kind: &'static str,
    /// On an SSD in a USB case: for its picture.
    pub ssd: bool,
    /// A stick or a card: its medium can be taken out.
    pub stick: bool,
    pub fs_type: String,
    pub size_bytes: u64,
    /// Why it cannot be shown (`text fileman.why.<word>`).
    pub refused: Option<&'static str>,
    /// Why it stays look-only (`fileman.keep.<word>`).
    pub look_only: Option<&'static str>,
}

fn id_of(p: &Part) -> String {
    let id = format!(
        "{}-{}-{}",
        archive::disk_key(&p.disk),
        p.partuuid,
        p.fs_uuid
    );
    id.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// Why a partition cannot be shown.
fn refusal(p: &Part, archive_disks: &[String]) -> Option<&'static str> {
    if archive_disks.contains(&p.disk) {
        return Some("archive");
    }
    match p.fs_type.as_str() {
        "crypto_LUKS" | "BitLocker" => Some("locked"),
        "" => Some("empty"),
        t if media::driver(t).is_none() => Some("kind"),
        _ => None,
    }
}

/// Parts a system keeps for itself and nobody looks for files in.
fn is_system_part(p: &Part) -> bool {
    [ESP, MS_RESERVED, WIN_RECOVERY]
        .iter()
        .any(|t| p.type_uuid.eq_ignore_ascii_case(t))
        || p.fs_type == "swap"
        // Gaps between partitions that some tools leave as one.
        || (p.fs_type.is_empty() && p.size_bytes < 1 << 30)
}

/// The lines for these partitions (pure).
pub fn places_of(parts: &[Part], archive_disks: &[String]) -> Vec<Place> {
    parts
        .iter()
        .filter(|p| !is_system_part(p))
        .map(|p| {
            let refused = refusal(p, archive_disks);
            Place {
                id: id_of(p),
                name: display_safe(p.label.trim(), 64),
                kind: if p.external { "external" } else { "internal" },
                ssd: false,
                stick: false,
                fs_type: p.fs_type.clone(),
                size_bytes: p.size_bytes,
                refused,
                look_only: if refused.is_some() {
                    None
                } else if p.read_only {
                    Some("switch")
                } else {
                    (!media::can_write(&p.fs_type)).then_some("kind")
                },
            }
        })
        .collect()
}

fn archive_disks(parts: &[Part]) -> Vec<String> {
    archive::disks_holding(parts, &archive::archive_partuuids())
}

pub(crate) fn sys_is(disk: &str, file: &str, value: &str) -> bool {
    fs::read_to_string(format!("/sys/block/{disk}/{file}")).is_ok_and(|s| s.trim() == value)
}

/// Everything the page lists now. Nothing is mounted for it.
pub fn list() -> Vec<Place> {
    let parts = archive::partitions();
    let mut list = list_with(&parts);
    let ssds = crate::disks::usb_ssds();
    for p in &mut list {
        if let Some(x) = parts.iter().find(|x| id_of(x) == p.id) {
            p.ssd =
                ssds.contains(&x.disk) || (!x.external && sys_is(&x.disk, "queue/rotational", "0"));
            p.stick = x.external && sys_is(&x.disk, "removable", "1");
        }
    }
    list
}

fn list_with(parts: &[Part]) -> Vec<Place> {
    let mut out = Vec::new();
    if let Some((_, size)) = live::report_part() {
        out.push(Place {
            id: "report".into(),
            name: live::REPORT_LABEL.into(),
            kind: "report",
            ssd: false,
            stick: false,
            fs_type: "vfat".into(),
            size_bytes: size,
            refused: None,
            look_only: None,
        });
    }
    if archive::is_open() {
        out.push(Place {
            id: "archive".into(),
            name: ARCHIVE.into(),
            kind: "archive",
            ssd: false,
            stick: false,
            fs_type: String::new(),
            size_bytes: 0,
            refused: None,
            look_only: Some("archive"),
        });
    }
    out.extend(places_of(parts, &archive_disks(parts)));
    out
}

/// A folder name for a disk's own name: no separator, not hidden, not taken.
pub fn folder_name(label: &str, size_bytes: u64, taken: &[String]) -> String {
    let clean: String = display_safe(label, 64)
        .replace(['/', '\\'], "-")
        .trim_matches([' ', '.'])
        .to_string();
    let base = if clean.is_empty() {
        format!("Disk {} GB", (size_bytes / 1_000_000_000).max(1))
    } else {
        clean
    };
    let mut name = base.clone();
    let mut n = 1;
    while taken.contains(&name) {
        n += 1;
        name = format!("{base} ({n})");
    }
    name
}

/// The archive's folders that show: what [`archive::FILES_MNT`] has, never a
/// hidden one (the Secret folder's), and of the photo service only the
/// photos. Each with the name it gets here (pure).
pub fn archive_folders(names: &[String]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for n in names {
        if n.starts_with('.') {
            continue;
        }
        if n == "immich" {
            out.push(("immich/upload".into(), "Gallery".into()));
            out.push(("immich/library".into(), "Gallery library".into()));
        } else {
            out.push((n.clone(), n.clone()));
        }
    }
    out
}

/// One disk that is open in the file manager.
#[derive(Debug)]
struct Open {
    id: String,
    folder: String,
    at: PathBuf,
    /// It may be changed.
    change: bool,
    /// The disk it is on ([`archive::disk_key`]); empty: no hold of ours.
    disk: String,
    /// It is plugged in and can be unplugged.
    external: bool,
}

/// What is open, until [`Opened::close`].
#[derive(Debug, Default)]
pub struct Opened {
    disks: Vec<Open>,
    /// One for each disk that is changed, by its [`archive::disk_key`].
    holds: Vec<(String, writing::Hold)>,
    /// Disks that did not open: not tried again until they are plugged in
    /// again. Each try would change the folder the person looks at, and
    /// count as use.
    failed: Vec<String>,
}

/// While this is held no file manager opens: whoever closes the archive
/// keeps it until everything is closed.
#[must_use]
#[derive(Debug)]
pub struct Shut(#[allow(dead_code)] Option<fs::File>);

/// The gate between opening and closing, also between alpd and `alpctl`.
fn gate_file() -> Option<fs::File> {
    fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(GATE_FILE)
        .ok()
}

fn gate() -> Shut {
    Shut(gate_file().filter(|f| f.lock().is_ok()))
}

/// The error says how it ended and nothing else: what the program itself
/// prints has the disk's name in it.
fn run(cmd: &str, args: &[&str]) -> Result<(), String> {
    let o = Command::new(cmd)
        .args(args)
        .output()
        .map_err(|e| format!("{cmd}: {e}"))?;
    if o.status.success() {
        Ok(())
    } else {
        Err(format!("{cmd}: {}", o.status))
    }
}

fn folder(at: &Path, mode: u32) -> Result<(), String> {
    let e = |e: std::io::Error| format!("a folder: {e}");
    if !at.is_dir() {
        fs::DirBuilder::new().mode(mode).create(at).map_err(e)?;
    }
    fs::set_permissions(at, fs::Permissions::from_mode(mode)).map_err(e)
}

/// Mount options of a disk here. Its files are the file manager's user's,
/// where the file system knows no owners.
fn options(fs_type: &str, change: bool) -> String {
    let base = "nosuid,nodev,noexec,nosymfollow";
    let own = format!("uid={UID},gid={UID}");
    let rest = match fs_type {
        "vfat" => format!("{own},umask=0077,utf8=1,tz=UTC,flush"),
        "exfat" | "ntfs" => format!("{own},umask=0077,iocharset=utf8"),
        "iso9660" => own,
        // A foreign journal is never replayed.
        "ext4" => "noload".into(),
        _ => String::new(),
    };
    let mode = if change { "rw" } else { "ro" };
    [mode, base, &rest]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(",")
}

fn mount_part(p: &Part, at: &Path, change: bool) -> Result<(), String> {
    let drv = media::driver(&p.fs_type).ok_or("a kind of disk that cannot be read")?;
    if !media::one_kind(&p.name) {
        return Err(format!(
            "{}: two kinds of disk at once, or it does not answer",
            p.name
        ));
    }
    folder(at, 0o755)?;
    let to = at.to_string_lossy();
    run(
        "mount",
        &[
            "-t",
            drv,
            "-o",
            &options(&p.fs_type, change),
            &format!("/dev/{}", p.name),
            &to,
        ],
    )
    .and_then(|_| {
        media::mounted_is(p, at).inspect_err(|_| {
            let _ = run("umount", &[&to]);
        })
    })
    .map_err(|e| {
        let _ = fs::remove_dir(at);
        format!("{} ({}): {e}", p.name, p.fs_type)
    })
}

/// The report partition. ALP-OS itself writes its log there every minute, so
/// the file system stays writable and only this place of it is look-only.
fn mount_report(at: &Path, change: bool) -> Result<(), String> {
    folder(at, 0o755)?;
    let to = at.to_string_lossy();
    let done = live::while_report_is_free(|dev| {
        run(
            "mount",
            &["-t", "vfat", "-o", &options("vfat", true), dev, &to],
        )?;
        if change {
            return Ok(());
        }
        run(
            "mount",
            &["-o", "remount,bind,ro,nosuid,nodev,noexec,nosymfollow", &to],
        )
    });
    if done.is_err() {
        unmount(at, 0);
    }
    done
}

fn mount_archive(at: &Path) -> Result<(), String> {
    folder(at, 0o755)?;
    let top = Path::new(archive::FILES_MNT);
    let mut names: Vec<String> = fs::read_dir(top)
        .map_err(|e| e.to_string())?
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    names.sort();
    for (from, name) in archive_folders(&names) {
        let (from, to) = (top.join(from), at.join(name));
        if !from.is_dir() {
            continue;
        }
        folder(&to, 0o755)?;
        let to = to.to_string_lossy();
        run("mount", &["--bind", &from.to_string_lossy(), &to])?;
        run(
            "mount",
            &["-o", "remount,bind,ro,nosuid,nodev,noexec,nosymfollow", &to],
        )?;
    }
    Ok(())
}

/// Every mount at or below `at`, the deepest first (pure).
fn below(mountinfo: &str, at: &str) -> Vec<String> {
    let mut v: Vec<String> = crate::immich::mount_points(mountinfo)
        .into_iter()
        .filter(|m| m == at || m.strip_prefix(at).is_some_and(|r| r.starts_with('/')))
        .collect();
    v.sort_by_key(|m| std::cmp::Reverse(m.len()));
    v
}

/// A disk whose last words are being written may be busy for a moment.
const TRIES: u32 = 5;

/// Takes away what is mounted at or below `at`, then the folders. `again`:
/// so often, a second apart, one that is still in use is asked again. False:
/// something was still in use, or gone; nobody uses it any more all the same.
fn unmount(at: &Path, again: u32) -> bool {
    let info = crate::mountinfo().unwrap_or_default();
    let mut clean = true;
    for m in below(&info, &at.to_string_lossy()) {
        let mut res = run("umount", &[&m]);
        for _ in 0..again {
            if res.is_ok() || !is_mounted(Path::new(&m)) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
            res = run("umount", &[&m]);
        }
        if let Err(e) = res {
            eprintln!("alp-live: file manager: {e}");
            clean = false;
            let _ = run("umount", &["-l", &m]);
        }
    }
    // Only folders of ours, and only empty ones: `remove_dir`.
    for e in fs::read_dir(at).into_iter().flatten().flatten() {
        let _ = fs::remove_dir(e.path());
    }
    let _ = fs::remove_dir(at);
    clean
}

/// The archive closes: the program ends and the archive's folders are let
/// go; none opens again while the answer is held. The other disks are not
/// waited for: alpd lets go of them when it sees that the program ended.
pub fn let_go() -> Shut {
    let shut = gate();
    if Path::new(DISKS).exists() {
        end_program();
        for at in archive_places() {
            unmount(&at, TRIES);
        }
    }
    shut
}

/// What an earlier alpd left, all of it.
pub fn let_go_of_all() {
    let _gate = gate();
    end_all();
}

fn end_program() {
    if let Err(e) = run("systemctl", &["stop", UNIT]) {
        eprintln!("alp-live: file manager: {e}");
    }
    let left = crate::leftovers::kill(&|u| u == UID);
    if left > 0 {
        eprintln!("alp-live: file manager: {left} programs of it had to be ended");
    }
}

fn end_all() {
    if !Path::new(DISKS).exists() {
        return;
    }
    end_program();
    for e in fs::read_dir(DISKS).into_iter().flatten().flatten() {
        unmount(&e.path(), TRIES);
    }
}

/// Where the archive's folders are shown. Its name here may have a number
/// behind it; a disk of that name has one mount, not some below it (pure).
fn archive_in(mountinfo: &str) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = crate::immich::mount_points(mountinfo)
        .iter()
        .filter_map(|m| {
            let below = m.strip_prefix(DISKS)?.strip_prefix('/')?;
            let (top, _) = below.split_once('/')?;
            Some(Path::new(DISKS).join(top))
        })
        .collect();
    v.dedup();
    v
}

fn archive_places() -> Vec<PathBuf> {
    archive_in(&crate::mountinfo().unwrap_or_default())
}

/// The lines at the left of the window (GTK bookmarks). `look_only`: the
/// words behind a disk that is not changed.
fn places_file(disks: &[Open], look_only: &str) -> String {
    disks
        .iter()
        .map(|d| {
            let path: String =
                d.at.to_string_lossy()
                    .bytes()
                    .map(|b| match b {
                        b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' => {
                            char::from(b).to_string()
                        }
                        b => format!("%{b:02X}"),
                    })
                    .collect();
            let tail = if d.change {
                String::new()
            } else {
                format!(" ({look_only})")
            };
            format!("file://{path} {}{tail}\n", d.folder)
        })
        .collect()
}

/// Opens every disk there is, look-only but `change` (ids of [`list`]).
/// A disk that does not open is left out and logged; one to change must
/// open, or nothing does: the error's `index` says which of `change`.
pub fn open(change: &[String]) -> Result<Opened, Fail> {
    let file = gate_file();
    if file.as_ref().is_some_and(|f| f.try_lock().is_err()) {
        return Err(Fail::new(
            "fileman.busy",
            "The archive is being closed. Try again in a moment.",
        ));
    }
    let _gate = Shut(file);
    let failed = |e: String| {
        eprintln!("alp-live: file manager: {e}");
        Fail::new("fileman.failed", "The file manager could not open.")
    };
    end_all();
    folder(Path::new(ROOT), 0o750).map_err(failed)?;
    chown(ROOT, Some(0), Some(UID)).map_err(|e| failed(e.to_string()))?;
    folder(Path::new(DISKS), 0o755).map_err(failed)?;
    let mut o = Opened::default();
    let filled = o
        .fill(change)
        .and_then(|()| o.save_places().map_err(failed))
        .and_then(|()| save_mount_words().map_err(failed));
    if let Err(f) = filled {
        o.end();
        return Err(f);
    }
    Ok(o)
}

/// libmount's own list (`utab`) with "no recycle bin" for the disk that may
/// be changed: deleting asks and then deletes. A bin of its own on the disk
/// would be a hidden folder that nobody empties. Written here and not by
/// `mount`, which adds a number that only fits outside the unit (pure).
fn mount_words(mountinfo: &str) -> String {
    let prefix = format!("{DISKS}/");
    mountinfo
        .lines()
        .filter_map(|l| {
            let (place, disk) = l.split_once(" - ")?;
            let place: Vec<_> = place.split(' ').collect();
            let (root, at, opts) = (place.get(3)?, place.get(4)?, place.get(5)?);
            let from = disk.split(' ').nth(1)?;
            (at.starts_with(&prefix) && opts.split(',').any(|o| o == "rw"))
                .then(|| format!("SRC={from} TARGET={at} ROOT={root} OPTS=x-gvfs-notrash\n"))
        })
        .collect()
}

fn save_mount_words() -> Result<(), String> {
    folder(Path::new(MOUNT_WORDS), 0o755)?;
    let info = crate::mountinfo().map_err(|e| e.to_string())?;
    fs::write(format!("{MOUNT_WORDS}/utab"), mount_words(&info)).map_err(|e| e.to_string())
}

fn cannot_change(e: &str) -> Fail {
    eprintln!("alp-live: file manager: no changes: {e}");
    Fail::new(
        "fileman.change",
        "ALP-OS cannot write to this disk. If it has a lock switch, move it. If it comes from a Windows computer, shut Windows down fully there first.",
    )
}

/// The checks before a disk is opened for changes, for each of them before
/// the first one opens.
fn may_change(id: &str, list: &[Place], parts: &[Part]) -> Result<(), Fail> {
    if !list
        .iter()
        .any(|p| p.id == id && p.refused.is_none() && p.look_only.is_none())
    {
        return Err(Fail::new(
            "fileman.gone",
            "That disk is not there any more, or it cannot be changed.",
        ));
    }
    let Some(part) = parts.iter().find(|p| id_of(p) == id) else {
        return Ok(()); // The report partition.
    };
    media::let_look_only_go(part)?;
    media::windows_asleep(part).map_or(Ok(()), |f| Err(Fail::new("fileman.windows", f.message)))
}

impl Opened {
    fn fill(&mut self, change: &[String]) -> Result<(), Fail> {
        let parts = archive::partitions();
        let list = list_with(&parts);
        for (n, id) in change.iter().enumerate() {
            may_change(id, &list, &parts).map_err(|f| f.at(n + 1))?;
        }
        // All partitions of one disk together: a hold locks the others.
        for (n, id) in change.iter().enumerate() {
            let Some(p) = parts.iter().find(|p| id_of(p) == *id) else {
                continue; // The report partition: ALP-OS's own disk.
            };
            let key = archive::disk_key(&p.disk);
            if self.holds.iter().any(|(k, _)| *k == key) {
                continue;
            }
            let same: Vec<&Part> = parts
                .iter()
                .filter(|x| x.disk == p.disk && change.contains(&id_of(x)))
                .collect();
            let hold = writing::Hold::take_all(&same).map_err(|e| cannot_change(&e).at(n + 1))?;
            self.holds.push((key, hold));
        }
        for p in list.iter().filter(|p| p.refused.is_none()) {
            let want = change.iter().position(|id| *id == p.id);
            if let Err(e) = self.add(p, &parts, want.is_some()) {
                if let Some(n) = want {
                    return Err(cannot_change(&e).at(n + 1));
                }
                eprintln!("alp-live: file manager: a disk does not open: {e}");
                self.failed.push(p.id.clone());
            }
        }
        Ok(())
    }

    /// `change`: its disk is held already ([`Self::holds`]). The error is
    /// for the log.
    fn add(&mut self, p: &Place, parts: &[Part], change: bool) -> Result<(), String> {
        let taken: Vec<String> = self.disks.iter().map(|d| d.folder.clone()).collect();
        let name = folder_name(&p.name, p.size_bytes, &taken);
        let at = Path::new(DISKS).join(&name);
        let mut disk = String::new();
        match p.kind {
            "report" => mount_report(&at, change)?,
            "archive" => {
                if let Err(e) = mount_archive(&at) {
                    unmount(&at, 0);
                    return Err(e);
                }
            }
            _ => {
                let part = parts
                    .iter()
                    .find(|x| id_of(x) == p.id)
                    .ok_or("it is gone")?;
                if crate::format::formatting(&part.disk) {
                    return Err("it is being formatted".into());
                }
                mount_part(part, &at, change)?;
                disk = archive::disk_key(&part.disk);
            }
        }
        self.disks.push(Open {
            id: p.id.clone(),
            folder: name,
            at,
            change,
            disk,
            external: p.kind == "external",
        });
        Ok(())
    }

    fn save_places(&self) -> Result<(), String> {
        let tmp = format!("{PLACES}.new");
        fs::write(&tmp, places_file(&self.disks, "read only")).map_err(|e| e.to_string())?;
        fs::rename(&tmp, PLACES).map_err(|e| e.to_string())
    }

    /// Disks that were pulled out go, new ones come. True: one that was
    /// changed is gone.
    pub fn refresh(&mut self) -> bool {
        // Fail closed as `partitions`: nothing found is not "all gone". One
        // look for both: two could differ, and all disks went.
        let parts = archive::partitions();
        if parts.is_empty() && self.disks.iter().any(|d| !fixed(&d.id) && still_there(d)) {
            return false;
        }
        let list = list_with(&parts);
        let (lost, mut changed) = self.let_go_of_pulled(&list);
        for p in &list {
            if p.refused.is_some()
                || fixed(&p.id)
                || self.failed.contains(&p.id)
                || self.disks.iter().any(|d| d.id == p.id)
            {
                continue;
            }
            match self.add(p, &parts, false) {
                Ok(()) => changed = true,
                Err(e) => {
                    eprintln!("alp-live: file manager: a disk does not open: {e}");
                    self.failed.push(p.id.clone());
                }
            }
        }
        if changed && let Err(e) = self.save_places() {
            eprintln!("alp-live: file manager: {e}");
        }
        lost
    }

    /// The program has ended: is one of the disks that were changed gone?
    /// Asked before [`Self::close`], which could only say that the disk did
    /// not take everything.
    pub fn pulled_at_the_end(&mut self) -> bool {
        let parts = archive::partitions();
        !parts.is_empty() && self.let_go_of_pulled(&list_with(&parts)).0
    }

    /// What is not in `list` any more goes. Whether one that was changed was
    /// among it, and whether anything was.
    fn let_go_of_pulled(&mut self, list: &[Place]) -> (bool, bool) {
        let mut lost = false;
        let (stay, gone): (Vec<_>, Vec<_>) = std::mem::take(&mut self.disks)
            .into_iter()
            .partition(|d| fixed(&d.id) || list.iter().any(|p| p.id == d.id));
        self.disks = stay;
        self.failed.retain(|id| list.iter().any(|p| p.id == *id));
        let any = !gone.is_empty();
        for d in gone {
            unmount(&d.at, 0);
            if d.change {
                lost = true;
                // Its disk is gone when nothing else of it is still open.
                if !self.disks.iter().any(|o| o.change && o.disk == d.disk) {
                    self.holds.retain(|(k, _)| *k != d.disk);
                }
            }
        }
        (lost, any)
    }

    /// Its program has ended: everything is written out and let go. False:
    /// a disk that was changed may not have everything.
    pub fn close(mut self) -> bool {
        self.end()
    }

    /// One of the disks that may be changed can be unplugged.
    pub fn changes_external(&self) -> bool {
        self.disks.iter().any(|d| d.change && d.external)
    }

    /// Any disk may be changed, also one inside the computer.
    pub fn changes(&self) -> bool {
        self.disks.iter().any(|d| d.change)
    }

    /// The kernel's names of the disks that may be changed, to see whether
    /// they still work ([`worked`]).
    pub fn changed_disks(&self) -> Vec<String> {
        let mut v: Vec<String> = (self.disks.iter().filter(|d| d.change))
            .filter_map(|d| Some(d.disk.rsplit_once('-')?.0.to_string()))
            .collect();
        // Two partitions of one disk need not stand beside each other.
        v.sort_unstable();
        v.dedup();
        v
    }

    fn end(&mut self) -> bool {
        let mut good = true;
        let mut stuck = Vec::new();
        for d in std::mem::take(&mut self.disks) {
            let mounted = is_mounted(&d.at);
            let synced = !d.change
                || !mounted
                || run("sync", &["--file-system", &d.at.to_string_lossy()]).is_ok();
            let clean = unmount(&d.at, TRIES);
            if d.change {
                good &= synced && clean;
                if !clean {
                    stuck.push(d.disk);
                }
            }
        }
        // Only now: a hold locks all of its disk, and a disk may have had
        // more than one partition open.
        for (key, hold) in self.holds.drain(..) {
            if stuck.contains(&key) {
                hold.leave_open(); // It could not finish writing.
            }
        }
        good
    }
}

/// How much these disks have read and written since they were plugged in: a
/// number that grows as long as they work. One that is gone counts nothing.
pub fn worked(disks: &[String]) -> u64 {
    let stat = |d: &String| fs::read_to_string(format!("/sys/block/{d}/stat"));
    disks
        .iter()
        .map(|d| stat(d).map_or(0, |t| sectors(&t)))
        .sum()
}

/// The sectors read and written in the kernel's `stat` of a disk.
fn sectors(stat: &str) -> u64 {
    let n: Vec<u64> = stat.split_whitespace().flat_map(str::parse).collect();
    n.get(2).copied().unwrap_or(0) + n.get(6).copied().unwrap_or(0)
}

/// Not a disk that comes and goes.
fn fixed(id: &str) -> bool {
    matches!(id, "report" | "archive")
}

fn is_mounted(at: &Path) -> bool {
    let info = crate::mountinfo().unwrap_or_default();
    !below(&info, &at.to_string_lossy()).is_empty()
}

fn still_there(d: &Open) -> bool {
    is_mounted(&d.at)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(external: bool, disk: &str, fs: &str, label: &str) -> Part {
        Part {
            external,
            name: format!("{disk}1"),
            disk: disk.into(),
            partuuid: format!("p-{disk}-{label}"),
            type_uuid: String::new(),
            fs_type: fs.into(),
            fs_uuid: "u".into(),
            label: label.into(),
            part_label: String::new(),
            size_bytes: 64_000_000_000,
            read_only: false,
        }
    }

    #[test]
    fn every_disk_has_its_line_and_the_archives_disk_stays_shut() {
        let mut locked = part(true, "sdc", "vfat", "CARD");
        locked.read_only = true;
        let mut esp = part(false, "sda", "vfat", "EFI");
        esp.type_uuid = ESP.to_lowercase();
        let parts = [
            esp,
            part(false, "sda", "ntfs", "Windows"),
            part(false, "sda", "BitLocker", "Work"),
            part(false, "sdb", "btrfs", "alp-pool"),
            locked,
            part(true, "sdd", "ext4", "linux"),
            part(true, "sde", "hfsplus", "Mac"),
            part(true, "sdf", "apfs", "New Mac"),
        ];
        let l = places_of(&parts, &["sdb".into()]);
        let line = |n: &str| {
            let p = l.iter().find(|p| p.name == n).unwrap();
            (p.refused, p.look_only)
        };
        assert_eq!(l.len(), 7, "the start partition has no line");
        assert_eq!(line("Windows"), (None, None));
        assert_eq!(line("Work").0, Some("locked"));
        assert_eq!(line("alp-pool").0, Some("archive"));
        assert_eq!(line("CARD"), (None, Some("switch")));
        assert_eq!(line("linux"), (None, Some("kind")));
        assert_eq!(line("Mac"), (None, Some("kind")));
        assert_eq!(line("New Mac").0, Some("kind"));
    }

    #[test]
    fn closing_the_archive_takes_only_its_folders() {
        let line = |at: &str| format!("36 35 98:0 / {DISKS}/{at} ro - ext4 /dev/x rw\n");
        let info = [
            "USB\\040STICK",
            "ALP-Archive\\040(2)/Cameras",
            "ALP-Archive\\040(2)/Gallery",
            "ALP-REPORT",
        ]
        .map(line)
        .concat();
        assert_eq!(
            archive_in(&info),
            [Path::new(DISKS).join("ALP-Archive (2)")]
        );
        assert!(archive_in("").is_empty());
    }

    #[test]
    fn what_a_program_says_stays_out_of_the_log() {
        let e = run("ls", &["/no/such/HOLIDAY PICTURES"]).unwrap_err();
        assert!(e.starts_with("ls: ") && !e.contains("HOLIDAY"), "{e}");
    }

    #[test]
    fn the_secret_folder_and_the_databases_never_show() {
        let names = ["Cameras", ".alp-secret", ".alp-secret.new", "immich"].map(String::from);
        let v = archive_folders(&names);
        assert!(v.iter().all(|(from, _)| !from.contains("secret")));
        assert!(
            !v.iter()
                .any(|(from, _)| from == "immich" || from.contains("backups"))
        );
        assert_eq!(v[0], ("Cameras".into(), "Cameras".into()));
        assert_eq!(v.len(), 3);
        assert!(
            crate::secret::DIR.starts_with('.'),
            "a hidden name keeps it out"
        );
    }

    #[test]
    fn what_a_disk_did_is_read_from_the_kernel() {
        assert_eq!(sectors("  10 1 800 5 20 2 1600 9 0 11 14 0 0 0 0\n"), 2400);
        assert_eq!(sectors(""), 0);
        assert_eq!(worked(&["no-such-disk".into()]), 0);
    }

    #[test]
    fn a_name_is_one_folder_and_never_taken_twice() {
        let mut t = Vec::new();
        for (l, want) in [
            ("My disk", "My disk"),
            ("My disk", "My disk (2)"),
            ("../../etc", "-..-etc"),
            ("..", "Disk 64 GB"),
            ("", "Disk 64 GB (2)"),
        ] {
            let n = folder_name(l, 64_000_000_000, &t);
            assert_eq!(n, want);
            assert!(!n.contains('/') && !n.starts_with('.'));
            t.push(n);
        }
    }

    #[test]
    fn nothing_starts_from_a_disk_and_only_one_is_written() {
        for f in ["vfat", "exfat", "ntfs", "ext4", "hfsplus", "iso9660"] {
            for change in [false, true] {
                let o = options(f, change);
                for w in ["nosuid", "nodev", "noexec", "nosymfollow"] {
                    assert!(o.split(',').any(|x| x == w), "{f}: {o}");
                }
                assert!(o.starts_with(if change { "rw," } else { "ro," }));
            }
        }
        assert!(options("ext4", false).contains("noload"));
    }

    #[test]
    fn what_is_mounted_deeper_goes_first() {
        let m = "1 0 0:1 / /run/alp-files/disks/A rw - x x rw\n\
                 2 1 0:2 / /run/alp-files/disks/A/B\\040C ro - x x rw\n\
                 3 1 0:3 / /run/alp-files/disks/AB ro - x x rw\n";
        assert_eq!(
            below(m, "/run/alp-files/disks/A"),
            ["/run/alp-files/disks/A/B C", "/run/alp-files/disks/A"]
        );
    }

    #[test]
    fn the_places_say_what_is_look_only() {
        let d = |f: &str, change| Open {
            id: "x".into(),
            folder: f.into(),
            at: Path::new(DISKS).join(f),
            change,
            disk: String::new(),
            external: true,
        };
        assert_eq!(
            places_file(&[d("My disk", false), d("USB", true)], "read only"),
            "file:///run/alp-files/disks/My%20disk My disk (read only)\n\
             file:///run/alp-files/disks/USB USB\n"
        );
    }

    #[test]
    fn only_the_disk_that_may_be_changed_has_no_bin() {
        let info = "30 2 8:33 / /run/alp-files/disks/USB\\040STICK rw,nosuid shared:9 - exfat /dev/sdc1 rw\n\
                    31 2 8:17 / /run/alp-files/disks/Windows ro,nosuid shared:8 - ntfs3 /dev/sdb1 ro\n\
                    32 2 8:3 / /run/alp-files/disks/ALP-REPORT ro,nosuid shared:7 - vfat /dev/sda3 rw\n\
                    33 2 0:5 / /run rw,nosuid shared:6 - tmpfs tmpfs rw\n";
        assert_eq!(
            mount_words(info),
            "SRC=/dev/sdc1 TARGET=/run/alp-files/disks/USB\\040STICK ROOT=/ OPTS=x-gvfs-notrash\n"
        );
    }
}
