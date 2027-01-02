// SPDX-License-Identifier: AGPL-3.0-or-later
//! The read-only look inside a partition (field report 0.3.1, ADR 0064): a
//! disk that Windows formatted but that holds no files is offered without
//! the warnings, and an operating system on it is still found by its files.
//!
//! The partition is mounted read-only (`nosuid,nodev,noexec,nosymfollow`;
//! ext4 with `noload`, so a foreign journal is never replayed), under a
//! time limit, its top folder is read, and it is unmounted at once. Every
//! doubt goes the safe way: "could not look" (`None`) counts as files and
//! keeps a Windows disk a Windows disk; a volume that was not closed
//! cleanly (power cut, pulled out, Windows Fast Startup) is never "empty",
//! because what a read-only mount shows of it may be old.

use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use alp_hw::inspect::blockdev::{Look, Partition};

use crate::run::Runner;

/// Where partitions are looked at; root's alone.
pub const LOOK_DIR: &str = "/run/alp-installer-look";

/// At most this many names count as "only a fresh file system's own".
const MAX_NAMES: usize = 256;

/// Seconds a mount may take before it is stopped (a failing disk).
const MOUNT_SECONDS: &str = "20";

/// Looks inside `p` read-only, under [`LOOK_DIR`].
pub fn look(r: &mut dyn Runner, p: &Partition) -> Option<Look> {
    look_in(
        r,
        p,
        Path::new(LOOK_DIR),
        Path::new("/dev"),
        Path::new("/proc/fs/ntfs3"),
    )
}

/// The lock every installer run holds while it cleans up and looks, so
/// one run never unmounts another's look (review of ADR 0064). Waits for
/// [`LOCK_WAIT`] at most; `None` if it cannot be taken (then do not look):
/// a run that hangs in a dying disk keeps it, and every later list of the
/// disks waited for ever.
pub fn lock() -> Option<fs::File> {
    let f = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(format!("{LOOK_DIR}.lock"))
        .ok()?;
    locked(f, LOCK_WAIT)
}

const LOCK_WAIT: Duration = Duration::from_secs(60);

fn locked(f: fs::File, wait: Duration) -> Option<fs::File> {
    let start = Instant::now();
    loop {
        match f.try_lock() {
            Ok(()) => return Some(f),
            Err(fs::TryLockError::WouldBlock) if start.elapsed() < wait => {
                std::thread::sleep(Duration::from_millis(200));
            }
            Err(_) => return None,
        }
    }
}

/// Unmounts what an earlier, interrupted look left behind (run once per
/// installer start, before any look).
pub fn clean_up(r: &mut dyn Runner) {
    clean_up_in(r, Path::new(LOOK_DIR));
}

fn clean_up_in(r: &mut dyn Runner, base: &Path) {
    let Ok(list) = fs::read_dir(base) else {
        return;
    };
    for e in list.flatten() {
        let at = e.path();
        if let Some(s) = at.to_str() {
            let _ = r.run("umount", &["-l".to_string(), s.to_string()], None);
        }
        let _ = fs::remove_dir(&at);
    }
}

/// [`look`] with its folders given (tests).
fn look_in(
    r: &mut dyn Runner,
    p: &Partition,
    base: &Path,
    dev_dir: &Path,
    ntfs3: &Path,
) -> Option<Look> {
    if !p.may_look() || p.name.is_empty() || p.name.contains(['/', '.']) {
        return None;
    }
    let dev = dev_dir.join(&p.name);
    // Read before the mount, from the device itself (nothing is written).
    let clean_before = match p.fstype.as_str() {
        "ext4" => read_at(&dev, 1024, 1024).and_then(|sb| ext4_needs_recovery(&sb).map(|n| !n)),
        "exfat" => read_at(&dev, 0, 512).and_then(|b| exfat_dirty(&b).map(|d| !d)),
        "vfat" => read_at(&dev, 0, 512).and_then(|b| fat_dirty(&b).map(|d| !d)),
        _ => Some(true),
    };
    if fs::symlink_metadata(base).is_ok_and(|m| !m.is_dir()) {
        return None;
    }
    fs::create_dir_all(base).ok()?;
    fs::set_permissions(base, fs::Permissions::from_mode(0o700)).ok()?;
    let at = base.join(&p.name);
    fs::create_dir_all(&at).ok()?;
    let at_s = at.to_str()?.to_string();
    let driver = if p.fstype == "ntfs" {
        "ntfs3"
    } else {
        p.fstype.as_str()
    };
    let opts = if p.fstype == "ext4" {
        "ro,noload,nosuid,nodev,noexec,nosymfollow"
    } else {
        "ro,nosuid,nodev,noexec,nosymfollow"
    };
    let args: Vec<String> = [
        "--kill-after=5",
        MOUNT_SECONDS,
        "mount",
        "-t",
        driver,
        "-o",
        opts,
        dev.to_str()?,
        &at_s,
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    if !r.run("timeout", &args, None).is_ok_and(|o| o.ok()) {
        let _ = fs::remove_dir(&at);
        return None;
    }
    // Only what is really mounted there counts (a test runner mounts
    // nothing: the empty folder must not read as an empty disk).
    let mounted = match (fs::metadata(&at), fs::metadata(base)) {
        (Ok(a), Ok(b)) => a.dev() != b.dev(),
        _ => false,
    };
    let mut seen = if mounted { classify(&at) } else { None };
    // Still mounted after the read: a mount taken away meanwhile must not
    // read as an empty folder.
    let still = match (fs::metadata(&at), fs::metadata(base)) {
        (Ok(a), Ok(b)) => a.dev() != b.dev(),
        _ => false,
    };
    if !still {
        seen = None;
    }
    // ntfs3 reads the volume's dirty flag at mount time.
    let clean = clean_before.and_then(|c| {
        if p.fstype == "ntfs" {
            let info = fs::read_to_string(ntfs3.join(&p.name).join("volinfo")).ok()?;
            ntfs_volinfo_dirty(&info).map(|d| c && !d)
        } else {
            Some(c)
        }
    });
    if seen == Some(Look::Empty) && clean != Some(true) {
        seen = Some(Look::Files);
    }
    let unmounted = r
        .run("umount", std::slice::from_ref(&at_s), None)
        .is_ok_and(|o| o.ok())
        || r.run("umount", &["-l".to_string(), at_s.clone()], None)
            .is_ok_and(|o| o.ok());
    if !unmounted {
        return None;
    }
    let _ = fs::remove_dir(&at);
    seen
}

fn read_at(dev: &Path, offset: u64, len: usize) -> Option<Vec<u8>> {
    let mut f = fs::File::open(dev).ok()?;
    f.seek(SeekFrom::Start(offset)).ok()?;
    let mut buf = vec![0u8; len];
    f.read_exact(&mut buf).ok()?;
    Some(buf)
}

/// ext4: the journal still holds changes (`needs_recovery`, incompat 0x4).
fn ext4_needs_recovery(sb: &[u8]) -> Option<bool> {
    if u16::from_le_bytes([*sb.get(0x38)?, *sb.get(0x39)?]) != 0xEF53 {
        return None;
    }
    let incompat = u32::from_le_bytes([
        *sb.get(0x60)?,
        *sb.get(0x61)?,
        *sb.get(0x62)?,
        *sb.get(0x63)?,
    ]);
    Some(incompat & 0x4 != 0)
}

/// exFAT: VolumeFlags bit 1 (VolumeDirty).
fn exfat_dirty(boot: &[u8]) -> Option<bool> {
    if boot.len() < 108 || &boot[3..11] != b"EXFAT   " {
        return None;
    }
    Some(u16::from_le_bytes([boot[106], boot[107]]) & 0b10 != 0)
}

/// FAT: the state byte Linux and Windows set while mounted (bit 0), at
/// 0x41 on FAT32 (0 sectors per FAT in the old field), else at 0x25.
fn fat_dirty(boot: &[u8]) -> Option<bool> {
    if boot.len() < 512 || boot[510..512] != [0x55, 0xAA] {
        return None;
    }
    let fat32 = u16::from_le_bytes([boot[0x16], boot[0x17]]) == 0;
    Some(boot[if fat32 { 0x41 } else { 0x25 }] & 1 != 0)
}

/// ntfs3's `volinfo`: line 6 is "dirty" or "clean" (Linux 6.12
/// fs/ntfs3/super.c, as alp-live's archive probe reads it).
fn ntfs_volinfo_dirty(volinfo: &str) -> Option<bool> {
    match volinfo.lines().nth(5)?.trim() {
        "dirty" => Some(true),
        "clean" => Some(false),
        _ => None,
    }
}

/// What the file system mounted at `root` holds; `None` when it cannot be
/// read.
pub fn classify(root: &Path) -> Option<Look> {
    if let Some(os) = os_at(root)? {
        return Some(os);
    }
    // Too many names, or unreadable: files.
    let empty = names(root, MAX_NAMES).is_some_and(|n| n.iter().all(|n| leftover(root, n)));
    Some(if empty { Look::Empty } else { Look::Files })
}

/// Names in one folder; `None` if it cannot be read or holds more than
/// `max`.
fn names(dir: &Path, max: usize) -> Option<Vec<String>> {
    let mut v = Vec::new();
    for e in fs::read_dir(dir).ok()? {
        v.push(e.ok()?.file_name().to_string_lossy().into_owned());
        if v.len() > max {
            return None;
        }
    }
    Some(v)
}

/// A name a freshly formatted disk holds at its top: the file system's
/// own and the system's index folders. A trash folder or `lost+found`
/// counts only while nothing but folders and `desktop.ini` is in it
/// (deleted files are still files).
fn leftover(root: &Path, name: &str) -> bool {
    match name {
        "System Volume Information" | ".fseventsd" | ".Spotlight-V100" => true,
        "$RECYCLE.BIN" | ".Trashes" | "lost+found" => holds_nothing(&root.join(name), 3),
        n if n.starts_with(".Trash-") => holds_nothing(&root.join(n), 3),
        _ => false,
    }
}

/// Only folders (at most `depth` deep) and `desktop.ini` files.
fn holds_nothing(dir: &Path, depth: u32) -> bool {
    if !is_dir(dir) {
        return false;
    }
    let Some(names) = names(dir, MAX_NAMES) else {
        return false;
    };
    names.iter().all(|n| {
        let p = dir.join(n);
        match fs::symlink_metadata(&p) {
            Ok(m) if m.is_dir() => depth > 0 && holds_nothing(&p, depth - 1),
            Ok(m) if m.is_file() => n.eq_ignore_ascii_case("desktop.ini"),
            _ => false,
        }
    })
}

/// The entry of `dir` named `want` in any case; `None` when `dir` cannot
/// be read (`Some(None)`: not there).
fn child(dir: &Path, want: &str) -> Option<Option<PathBuf>> {
    for e in fs::read_dir(dir).ok()? {
        let e = e.ok()?;
        if e.file_name().to_string_lossy().eq_ignore_ascii_case(want) {
            return Some(Some(e.path()));
        }
    }
    Some(None)
}

/// Not following links.
fn is_dir(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())
}

fn is_file(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.is_file())
}

/// An installed system: `Windows\System32` (any case), or `os-release`
/// in `etc` or `usr/lib` (no link followed). `None`: could not tell.
fn os_at(root: &Path) -> Option<Option<Look>> {
    if let Some(w) = child(root, "Windows")?.filter(|w| is_dir(w))
        && child(&w, "System32")?.is_some_and(|s| is_dir(&s))
    {
        return Some(Some(Look::Windows));
    }
    if is_file(&root.join("etc/os-release")) || is_file(&root.join("usr/lib/os-release")) {
        return Some(Some(Look::Linux));
    }
    Some(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::Output;
    use alp_hw::inspect::blockdev::PartType;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("alp-look-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_look_that_hangs_does_not_keep_the_next_one_for_ever() {
        let at = std::env::temp_dir().join(format!("alp-looklock-{}", std::process::id()));
        let open = || fs::File::create(&at).unwrap();
        let first = locked(open(), Duration::ZERO).unwrap();
        assert!(locked(open(), Duration::from_millis(300)).is_none());
        drop(first);
        assert!(locked(open(), Duration::ZERO).is_some());
        fs::remove_file(&at).unwrap();
    }

    #[test]
    fn a_fresh_windows_disk_is_empty() {
        let d = dir("fresh");
        fs::create_dir_all(d.join("System Volume Information")).unwrap();
        fs::write(d.join("System Volume Information/IndexerVolumeGuid"), "x").unwrap();
        fs::create_dir_all(d.join("$RECYCLE.BIN/S-1-5-21")).unwrap();
        fs::write(d.join("$RECYCLE.BIN/S-1-5-21/desktop.ini"), "x").unwrap();
        assert_eq!(classify(&d), Some(Look::Empty));
        assert_eq!(classify(&dir("blank")), Some(Look::Empty));
    }

    #[test]
    fn deleted_files_and_any_other_name_are_files() {
        let d = dir("trash");
        fs::create_dir_all(d.join("$RECYCLE.BIN/S-1-5-21")).unwrap();
        fs::write(d.join("$RECYCLE.BIN/S-1-5-21/$R1.jpg"), "x").unwrap();
        assert_eq!(classify(&d), Some(Look::Files));
        let d = dir("photo");
        fs::write(d.join("photo.jpg"), "x").unwrap();
        assert_eq!(classify(&d), Some(Look::Files));
        let d = dir("lost");
        fs::create_dir_all(d.join("lost+found")).unwrap();
        fs::write(d.join("lost+found/#123"), "x").unwrap();
        assert_eq!(classify(&d), Some(Look::Files));
    }

    #[test]
    fn an_installed_system_is_found_however_full_it_is() {
        let d = dir("win");
        fs::create_dir_all(d.join("WINDOWS/system32")).unwrap();
        for i in 0..300 {
            fs::create_dir_all(d.join(format!("WINDOWS/dir{i}"))).unwrap();
            fs::write(d.join(format!("file{i}")), "x").unwrap();
        }
        assert_eq!(classify(&d), Some(Look::Windows));
        let d = dir("linux");
        fs::create_dir_all(d.join("etc")).unwrap();
        fs::write(d.join("etc/os-release"), "ID=x").unwrap();
        assert_eq!(classify(&d), Some(Look::Linux));
        // A link pointing out of the disk is not followed.
        let d = dir("link");
        fs::create_dir_all(d.join("etc")).unwrap();
        std::os::unix::fs::symlink("/etc/os-release", d.join("etc/os-release")).unwrap();
        assert_eq!(classify(&d), Some(Look::Files));
    }

    #[test]
    fn too_many_names_are_files() {
        let d = dir("many");
        for i in 0..300 {
            fs::create_dir_all(d.join(format!(".Trash-{i}"))).unwrap();
        }
        assert_eq!(classify(&d), Some(Look::Files));
    }

    #[test]
    fn dirty_flags() {
        let mut sb = vec![0u8; 1024];
        assert_eq!(ext4_needs_recovery(&sb), None);
        sb[0x38] = 0x53;
        sb[0x39] = 0xEF;
        assert_eq!(ext4_needs_recovery(&sb), Some(false));
        sb[0x60] |= 0x4;
        assert_eq!(ext4_needs_recovery(&sb), Some(true));
        let mut boot = vec![0u8; 512];
        assert_eq!(exfat_dirty(&boot), None);
        boot[3..11].copy_from_slice(b"EXFAT   ");
        assert_eq!(exfat_dirty(&boot), Some(false));
        boot[106] = 0b10;
        assert_eq!(exfat_dirty(&boot), Some(true));
        let mut fat = vec![0u8; 512];
        assert_eq!(fat_dirty(&fat), None);
        fat[510] = 0x55;
        fat[511] = 0xAA;
        assert_eq!(fat_dirty(&fat), Some(false)); // FAT32
        fat[0x41] = 1;
        assert_eq!(fat_dirty(&fat), Some(true));
        fat[0x16] = 9; // FAT16: the byte at 0x25
        assert_eq!(fat_dirty(&fat), Some(false));
        assert_eq!(ntfs_volinfo_dirty("a\nb\nc\nd\ne\ndirty\n"), Some(true));
        assert_eq!(ntfs_volinfo_dirty("a\nb\nc\nd\ne\nclean\n"), Some(false));
        assert_eq!(ntfs_volinfo_dirty("short"), None);
    }

    struct Ok0(Vec<String>);
    impl Runner for Ok0 {
        fn run(&mut self, p: &str, a: &[String], _: Option<&[u8]>) -> std::io::Result<Output> {
            self.0.push(format!("{p} {}", a.join(" ")));
            Ok(Output {
                status: Some(0),
                ..Output::default()
            })
        }

        fn free(&mut self, _: &str) -> std::io::Result<()> {
            Ok(())
        }

        fn is_on(&mut self, _: &str, _: &str) -> std::io::Result<bool> {
            Ok(true)
        }
    }

    fn part(fstype: &str) -> Partition {
        Partition {
            name: "zz1".into(),
            size_bytes: 1,
            part_type: PartType::Unknown,
            label: String::new(),
            partuuid: String::new(),
            fstype: fstype.into(),
            fs_label: String::new(),
            fs_uuid: String::new(),
            boot_flag: false,
            mounted: false,
            look: None,
            archive_disks: None,
        }
    }

    #[test]
    fn nothing_really_mounted_is_not_a_look() {
        let base = dir("base").join("look");
        let d = dir("dev");
        let mut r = Ok0(Vec::new());
        assert_eq!(look_in(&mut r, &part("ntfs"), &base, &d, &d), None);
        assert!(
            r.0[0].starts_with("timeout --kill-after=5 20 mount -t ntfs3 -o ro,"),
            "{:?}",
            r.0
        );
        assert!(r.0[0].contains("nosymfollow"));
        assert!(r.0[1].starts_with("umount "));
        // Never mounts what it cannot read, what is in use, or a strange name.
        let mut r2 = Ok0(Vec::new());
        assert_eq!(look_in(&mut r2, &part("crypto_LUKS"), &base, &d, &d), None);
        let mut q = part("ntfs");
        q.mounted = true;
        assert_eq!(look_in(&mut r2, &q, &base, &d, &d), None);
        let mut q = part("ntfs");
        q.name = "../sda".into();
        assert_eq!(look_in(&mut r2, &q, &base, &d, &d), None);
        assert!(r2.0.is_empty());
    }

    #[test]
    fn leftovers_are_unmounted_and_removed() {
        let base = dir("left");
        fs::create_dir_all(base.join("sdb1")).unwrap();
        let mut r = Ok0(Vec::new());
        clean_up_in(&mut r, &base);
        assert_eq!(r.0.len(), 1);
        assert!(r.0[0].starts_with("umount -l "));
        assert!(!base.join("sdb1").exists());
    }
}
