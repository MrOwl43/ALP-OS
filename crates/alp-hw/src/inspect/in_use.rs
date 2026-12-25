// SPDX-License-Identifier: AGPL-3.0-or-later
//! Is a disk in use right now? The one answer for the installer, the disk
//! list and the archive. The mount list alone is not enough: an archive on
//! two disks shows a mount point on its first disk only, an open encryption
//! shows only a holder, and a file system can outlive its mount.

use std::fs;
use std::path::Path;

/// Is `dev` the disk `disk` or one of its partitions? By the kernel's own
/// naming (`sda1`, `nvme0n1p2`), so that `sdaa` is never taken for `sda`.
pub fn is_of_disk(dev: &str, disk: &str) -> bool {
    if disk.is_empty() {
        return false;
    }
    let Some(rest) = dev.strip_prefix(disk) else {
        return false;
    };
    if rest.is_empty() {
        return true;
    }
    let number = if disk.ends_with(|c: char| c.is_ascii_digit()) {
        rest.strip_prefix('p').unwrap_or("")
    } else {
        rest
    };
    !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())
}

/// The disk or one of its partitions is held by another block device (an
/// open LUKS mapping, RAID or LVM).
pub fn held(sys: &Path, disk: &str) -> bool {
    let base = sys.join("block").join(disk);
    let has = |dir: &Path| fs::read_dir(dir.join("holders")).is_ok_and(|mut r| r.next().is_some());
    has(&base)
        || fs::read_dir(&base).is_ok_and(|r| {
            r.flatten()
                .any(|e| is_of_disk(&e.file_name().to_string_lossy(), disk) && has(&e.path()))
        })
}

/// The disk is part of a mounted Btrfs, as any of its disks.
pub fn in_btrfs(sys: &Path, disk: &str) -> bool {
    fs::read_dir(sys.join("fs/btrfs")).is_ok_and(|r| {
        r.flatten()
            .filter_map(|fs_dir| fs::read_dir(fs_dir.path().join("devices")).ok())
            .flat_map(|devs| devs.flatten())
            .any(|d| is_of_disk(&d.file_name().to_string_lossy(), disk))
    })
}

/// [`held`] or [`in_btrfs`]: never erase this disk now.
pub fn busy(sys: &Path, disk: &str) -> bool {
    held(sys, disk) || in_btrfs(sys, disk)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_belongs_only_to_its_own_disk() {
        for (dev, disk) in [
            ("sda", "sda"),
            ("sda12", "sda"),
            ("nvme0n1", "nvme0n1"),
            ("nvme0n1p3", "nvme0n1"),
            ("mmcblk0p1", "mmcblk0"),
        ] {
            assert!(is_of_disk(dev, disk), "{dev} {disk}");
        }
        for (dev, disk) in [
            ("sdaa", "sda"),
            ("sdaa1", "sda"),
            ("nvme0n10", "nvme0n1"),
            ("nvme0n1p", "nvme0n1"),
            ("sdb", "sda"),
            ("sda", ""),
        ] {
            assert!(!is_of_disk(dev, disk), "{dev} {disk}");
        }
    }

    #[test]
    fn both_disks_of_an_open_archive_are_busy() {
        let sys = std::env::temp_dir().join(format!("alp-in-use-{}", std::process::id()));
        let _ = fs::remove_dir_all(&sys);
        for d in [
            "fs/btrfs/features",
            "fs/btrfs/8c6d/devices/sdb1",
            "fs/btrfs/8c6d/devices/sdc1",
            "block/sda/sda1/holders",
            "block/sdd/sdd1/holders/dm-0",
            "block/sde/holders/md0",
        ] {
            fs::create_dir_all(sys.join(d)).unwrap();
        }
        let got: Vec<bool> = ["sda", "sdb", "sdc", "sdd", "sde", "sdf"]
            .iter()
            .map(|d| busy(&sys, d))
            .collect();
        assert_eq!(got, [false, true, true, true, true, false]);
        fs::remove_dir_all(&sys).unwrap();
    }
}
