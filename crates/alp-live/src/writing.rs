// SPDX-License-Identifier: AGPL-3.0-or-later
//! Partitions of one disk made writable for a short piece of work: files
//! copied out to it, a new name, or the file manager.
//!
//! The kernel keeps a partition read-only as long as its whole disk is, so
//! the flag on the partition alone is not enough: `protect-disks` locks
//! whole disks, and so does a format when it ends. Both flags are opened
//! here, and put back as they were when the work is over. The other
//! partitions of the disk are read-only meanwhile.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::archive::{self, Part};

/// One file for each partition written now, with its allowance
/// ([`archive::allowance`]): `protect-disks` leaves that disk open while
/// another disk is plugged in.
const DIR: &str = "/run/alp/writing";

/// The partitions written now on `disk`, whose id is now `disk_id`.
pub fn allowed_on(disk: &str, disk_id: &str) -> Vec<String> {
    allowed_in(Path::new(DIR), disk, disk_id)
}

fn allowed_in(dir: &Path, disk: &str, disk_id: &str) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| fs::read_to_string(e.path()).ok())
        .filter_map(|s| archive::allowed_on(&s, disk, disk_id))
        .collect();
    v.sort();
    v
}

/// What is left of an earlier run of alpd goes.
pub fn clear_stale() {
    let _ = crate::media::let_go_of_old();
    for e in fs::read_dir(DIR).into_iter().flatten().flatten() {
        let _ = fs::remove_file(e.path());
    }
}

fn read_only(name: &str) -> bool {
    fs::read_to_string(Path::new("/sys/class/block").join(name).join("ro"))
        .map_or(true, |s| s.trim() != "0")
}

fn set(name: &str, ro: bool) -> Result<(), String> {
    let flag = if ro { "--setro" } else { "--setrw" };
    let o = Command::new("blockdev")
        .args([flag, &format!("/dev/{name}")])
        .output()
        .map_err(|e| format!("blockdev: {e}"))?;
    o.status.success().then_some(()).ok_or_else(|| {
        format!(
            "blockdev {flag}: {}",
            String::from_utf8_lossy(&o.stderr).trim()
        )
    })
}

/// The flags to open, in order, and those to set back at the end: each
/// device with whether it was read-only before. The partitions written come
/// last to open and first to close. A locked disk makes each of its
/// partitions read "read-only", so the others are always locked first. Pure.
fn plan(
    disk: &str,
    written: &[&Part],
    all: &[Part],
    ro: &dyn Fn(&str) -> bool,
) -> (Vec<(String, bool)>, Vec<String>) {
    let ours = |n: &str| written.iter().any(|p| p.name == n);
    let others = all
        .iter()
        .filter(|o| o.disk == disk && !ours(&o.name) && o.name != disk)
        .map(|o| (o.name.clone(), ro(&o.name)));
    let mut was: Vec<(String, bool)> = written
        .iter()
        .map(|p| (p.name.clone(), ro(&p.name)))
        .collect();
    if !ours(disk) {
        was.push((disk.to_string(), ro(disk)));
    }
    let open = was.iter().rev().map(|(n, _)| n.clone()).collect();
    was.extend(others);
    (was, open)
}

/// The partitions are writable while this is held.
#[derive(Debug)]
pub struct Hold {
    notes: Vec<PathBuf>,
    /// Each device, and whether it was read-only.
    was: Vec<(String, bool)>,
}

impl Hold {
    /// `p` was looked at just now: external, not the archive's, not in use.
    pub fn take(p: &Part) -> Result<Self, String> {
        Self::take_all(&[p])
    }

    /// Several partitions, all of one disk: a second hold would lock what
    /// the first one opened.
    pub fn take_all(written: &[&Part]) -> Result<Self, String> {
        let disk = written.first().ok_or("no partition")?.disk.as_str();
        if written.iter().any(|p| p.disk != disk) {
            return Err("partitions of more than one disk".into());
        }
        if !crate::disks::may_write(disk) {
            return Err("the disk ALP-OS runs from is never written".into());
        }
        fs::create_dir_all(DIR).map_err(|e| format!("{DIR}: {e}"))?;
        let all = archive::partitions();
        // Asked under the guard: two that begin at once would both be let in,
        // and the second would lock what the first one writes to.
        let _guard = archive::disk_guard();
        if crate::format::formatting(disk) {
            return Err("the disk is being formatted".into());
        }
        if !allowed_on(disk, &archive::disk_key(disk)).is_empty() {
            return Err("the disk is written already".into());
        }
        let (was, open) = plan(disk, written, &all, &read_only);
        // From here on the drop puts everything back.
        let hold = Self {
            notes: written
                .iter()
                .map(|p| Path::new(DIR).join(&p.name))
                .collect(),
            was,
        };
        for (p, note) in written.iter().zip(&hold.notes) {
            fs::write(note, archive::allowance(&p.name, disk)).map_err(|e| e.to_string())?;
        }
        for (n, _) in hold.was.iter().filter(|(n, _)| !open.contains(n)) {
            set(n, true)?;
        }
        for n in &open {
            set(n, false)?;
        }
        if written.iter().any(|p| read_only(&p.name)) {
            return Err(
                "the disk stays read-only (is it write-protected? If it has a lock switch, slide it to unlocked)"
                    .into(),
            );
        }
        Ok(hold)
    }

    /// Something still writes to the disk: it stays open, and `protect-disks`
    /// leaves it alone.
    pub fn leave_open(mut self) {
        self.was.clear();
        self.notes.clear();
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        for (n, ro) in &self.was {
            let _ = set(n, *ro);
        }
        for n in &self.notes {
            let _ = fs::remove_file(n);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(name: &str, disk: &str) -> Part {
        Part {
            name: name.into(),
            disk: disk.into(),
            ..Part::default()
        }
    }

    #[test]
    fn the_whole_disk_is_opened_too_and_everything_goes_back() {
        let all = [
            part("sdb1", "sdb"),
            part("sdb2", "sdb"),
            part("sdc1", "sdc"),
        ];
        // As `protect-disks` or a finished format leaves it.
        let (was, open) = plan("sdb", &[&all[0]], &all, &|n| n == "sdb");
        assert_eq!(open, ["sdb", "sdb1"]);
        assert_eq!(
            was,
            [
                ("sdb1".to_string(), false),
                ("sdb".to_string(), true),
                ("sdb2".to_string(), false)
            ]
        );
        // Two of its partitions: both open after the disk, none is locked.
        let (was, open) = plan("sdb", &[&all[0], &all[1]], &all, &|_| true);
        assert_eq!(open, ["sdb", "sdb2", "sdb1"]);
        assert_eq!(was.len(), 3);
        // A file system on the disk itself: one device.
        let whole = part("sdd", "sdd");
        let (was, open) = plan("sdd", &[&whole], std::slice::from_ref(&whole), &|_| true);
        assert_eq!(open, ["sdd"]);
        assert_eq!(was, [("sdd".to_string(), true)]);
    }

    #[test]
    fn protect_disks_leaves_only_the_disk_that_is_written_open() {
        let dir = std::env::temp_dir().join(format!("alp-writing-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let none: [&str; 0] = [];
        assert_eq!(allowed_in(&dir, "sdb", "sdb-7"), none);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("sdb1"), "sdb1 sdb-7\n").unwrap();
        fs::write(dir.join("sdb2"), "sdb2 sdb-7\n").unwrap();
        assert_eq!(allowed_in(&dir, "sdb", "sdb-7"), ["sdb1", "sdb2"]);
        // Another disk under the same name, and another disk.
        assert_eq!(allowed_in(&dir, "sdb", "sdb-8"), none);
        assert_eq!(allowed_in(&dir, "sdc", "sdc-7"), none);
        let _ = fs::remove_dir_all(&dir);
    }
}
