// SPDX-License-Identifier: AGPL-3.0-or-later
//! The read-only look inside a partition (field report 0.3.1): a disk that
//! Windows formatted but that holds no files is offered without the
//! warnings, and an operating system on it is still found by its files.
//!
//! The partition is mounted read-only (`nosuid,nodev,noexec`; ext4 with
//! `noload`, so a foreign journal is never replayed), its top folder is
//! read, and it is unmounted at once. Any doubt is "could not look"
//! (`None`), which the disk list treats as files: the warnings stay.

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

use alp_hw::inspect::blockdev::{Look, Partition};

use crate::run::Runner;

/// Where partitions are looked at; root's alone.
pub const LOOK_DIR: &str = "/run/alp-installer-look";

/// At most this many names are read in one folder.
const MAX_NAMES: usize = 256;

/// Looks inside `p` read-only. `None`: not looked at (mount, read or
/// unmount failed, or nothing was mounted).
pub fn look(r: &mut dyn Runner, p: &Partition) -> Option<Look> {
    if !p.may_look() || p.name.is_empty() || p.name.contains(['/', '.']) {
        return None;
    }
    let base = Path::new(LOOK_DIR);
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
        "ro,noload,nosuid,nodev,noexec"
    } else {
        "ro,nosuid,nodev,noexec"
    };
    let dev = format!("/dev/{}", p.name);
    let args: Vec<String> = ["-t", driver, "-o", opts, &dev, &at_s]
        .iter()
        .map(|s| s.to_string())
        .collect();
    if !r.run("mount", &args, None).is_ok_and(|o| o.ok()) {
        return None;
    }
    // Only what is really mounted there counts (a test runner mounts
    // nothing: the empty folder must not read as an empty disk).
    let mounted = match (fs::metadata(&at), fs::metadata(base)) {
        (Ok(a), Ok(b)) => a.dev() != b.dev(),
        _ => false,
    };
    let seen = if mounted { classify(&at) } else { None };
    let unmounted = r
        .run("umount", std::slice::from_ref(&at_s), None)
        .is_ok_and(|o| o.ok());
    if !unmounted {
        return None;
    }
    let _ = fs::remove_dir(&at);
    seen
}

/// What the file system mounted at `root` holds.
pub fn classify(root: &Path) -> Option<Look> {
    if has_os(root) {
        return Some(Look::System);
    }
    let names = names(root)?;
    let empty = names.iter().all(|n| leftover(root, n));
    Some(if empty { Look::Empty } else { Look::Files })
}

/// Names in one folder, or `None` if it cannot be read or holds too many.
fn names(dir: &Path) -> Option<Vec<String>> {
    let mut v = Vec::new();
    for e in fs::read_dir(dir).ok()? {
        v.push(e.ok()?.file_name().to_string_lossy().into_owned());
        if v.len() > MAX_NAMES {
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
    let Ok(meta) = fs::symlink_metadata(dir) else {
        return false;
    };
    if !meta.is_dir() {
        return false;
    }
    let Some(names) = names(dir) else {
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

/// An installed system: `Windows\System32` (any case), or `os-release`
/// in `etc` or `usr/lib`.
fn has_os(root: &Path) -> bool {
    let child = |dir: &Path, want: &str| -> Option<std::path::PathBuf> {
        names(dir)?
            .into_iter()
            .find(|n| n.eq_ignore_ascii_case(want))
            .map(|n| dir.join(n))
    };
    let windows = child(root, "Windows")
        .and_then(|w| child(&w, "System32"))
        .is_some_and(|s| s.is_dir());
    windows || root.join("etc/os-release").exists() || root.join("usr/lib/os-release").exists()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::Output;
    use alp_hw::inspect::blockdev::PartType;

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("alp-look-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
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
    fn an_installed_system_is_found() {
        let d = dir("win");
        fs::create_dir_all(d.join("WINDOWS/system32")).unwrap();
        assert_eq!(classify(&d), Some(Look::System));
        let d = dir("linux");
        fs::create_dir_all(d.join("etc")).unwrap();
        fs::write(d.join("etc/os-release"), "ID=x").unwrap();
        assert_eq!(classify(&d), Some(Look::System));
    }

    struct Ok0(Vec<String>);
    impl Runner for Ok0 {
        fn run(&mut self, p: &str, _: &[String], _: Option<&[u8]>) -> std::io::Result<Output> {
            self.0.push(p.into());
            Ok(Output {
                status: Some(0),
                ..Output::default()
            })
        }
    }

    #[test]
    fn nothing_really_mounted_is_not_a_look() {
        let p = Partition {
            name: "zz-look-test1".into(),
            size_bytes: 1,
            part_type: PartType::Unknown,
            label: String::new(),
            fstype: "ntfs".into(),
            fs_label: String::new(),
            boot_flag: false,
            mounted: false,
            look: None,
        };
        let mut r = Ok0(Vec::new());
        // Where /run cannot be written, the look stops before mounting.
        assert_eq!(look(&mut r, &p), None);
        let mut q = p.clone();
        q.fstype = "crypto_LUKS".into();
        let mut r2 = Ok0(Vec::new());
        assert_eq!(look(&mut r2, &q), None);
        assert!(r2.0.is_empty(), "never mounts what it cannot read");
        let mut q = p;
        q.mounted = true;
        assert_eq!(look(&mut r2, &q), None);
        assert!(r2.0.is_empty());
    }
}
