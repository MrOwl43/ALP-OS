// SPDX-License-Identifier: AGPL-3.0-or-later
//! One partition of an external disk made writable for a short piece of
//! work: files copied out to it, or a new name.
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

/// The partition written now on `disk`, whose id is now `disk_id`.
pub fn allowed_on(disk: &str, disk_id: &str) -> Option<String> {
    allowed_in(Path::new(DIR), disk, disk_id)
}

fn allowed_in(dir: &Path, disk: &str, disk_id: &str) -> Option<String> {
    fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|e| fs::read_to_string(e.path()).ok())
        .find_map(|s| archive::allowed_on(&s, disk, disk_id))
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
/// device with whether it was read-only before. The partition written comes
/// last to open and first to close. A locked disk makes each of its
/// partitions read "read-only", so the others are always locked first. Pure.
fn plan(p: &Part, all: &[Part], ro: &dyn Fn(&str) -> bool) -> (Vec<(String, bool)>, Vec<String>) {
    let others = all
        .iter()
        .filter(|o| o.disk == p.disk && o.name != p.name && o.name != p.disk)
        .map(|o| (o.name.clone(), ro(&o.name)));
    let mut was: Vec<(String, bool)> = vec![(p.name.clone(), ro(&p.name))];
    if p.name != p.disk {
        was.push((p.disk.clone(), ro(&p.disk)));
    }
    let open = was.iter().rev().map(|(n, _)| n.clone()).collect();
    was.extend(others);
    (was, open)
}

/// The partition is writable while this is held.
#[derive(Debug)]
pub struct Hold {
    note: PathBuf,
    /// Each device, and whether it was read-only.
    was: Vec<(String, bool)>,
}

impl Hold {
    /// `p` was looked at just now: external, not the archive's, not in use.
    pub fn take(p: &Part) -> Result<Self, String> {
        if !crate::disks::may_write(&p.disk) {
            return Err("the disk ALP-OS runs from is never written".into());
        }
        if crate::format::formatting(&p.disk) {
            return Err("the disk is being formatted".into());
        }
        let id = archive::disk_key(&p.disk);
        if allowed_on(&p.disk, &id).is_some() {
            return Err("the disk is written already".into());
        }
        fs::create_dir_all(DIR).map_err(|e| format!("{DIR}: {e}"))?;
        let all = archive::partitions();
        let _guard = archive::disk_guard();
        let (was, open) = plan(p, &all, &read_only);
        // From here on the drop puts everything back.
        let hold = Self {
            note: Path::new(DIR).join(&p.name),
            was,
        };
        fs::write(&hold.note, archive::allowance(&p.name, &p.disk)).map_err(|e| e.to_string())?;
        for (n, _) in hold.was.iter().filter(|(n, _)| !open.contains(n)) {
            set(n, true)?;
        }
        for n in &open {
            set(n, false)?;
        }
        if read_only(&p.name) {
            return Err(
                "the disk stays read-only (is it write-protected? If it has a lock switch, slide it to unlocked)"
                    .into(),
            );
        }
        Ok(hold)
    }

    /// Something still writes to it: it stays open, and `protect-disks`
    /// leaves it alone.
    pub fn leave_open(mut self) {
        self.was.clear();
        self.note = PathBuf::new();
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        for (n, ro) in &self.was {
            let _ = set(n, *ro);
        }
        if !self.note.as_os_str().is_empty() {
            let _ = fs::remove_file(&self.note);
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
        let (was, open) = plan(&all[0], &all, &|n| n == "sdb");
        assert_eq!(open, ["sdb", "sdb1"]);
        assert_eq!(
            was,
            [
                ("sdb1".to_string(), false),
                ("sdb".to_string(), true),
                ("sdb2".to_string(), false)
            ]
        );
        // A file system on the disk itself: one device.
        let whole = part("sdd", "sdd");
        let (was, open) = plan(&whole, std::slice::from_ref(&whole), &|_| true);
        assert_eq!(open, ["sdd"]);
        assert_eq!(was, [("sdd".to_string(), true)]);
    }

    #[test]
    fn protect_disks_leaves_only_the_disk_that_is_written_open() {
        let dir = std::env::temp_dir().join(format!("alp-writing-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(allowed_in(&dir, "sdb", "sdb-7"), None);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("sdb1"), "sdb1 sdb-7\n").unwrap();
        assert_eq!(allowed_in(&dir, "sdb", "sdb-7").as_deref(), Some("sdb1"));
        // Another disk under the same name, and another disk.
        assert_eq!(allowed_in(&dir, "sdb", "sdb-8"), None);
        assert_eq!(allowed_in(&dir, "sdc", "sdc-7"), None);
        let _ = fs::remove_dir_all(&dir);
    }
}
