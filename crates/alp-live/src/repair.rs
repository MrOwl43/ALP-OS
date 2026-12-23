// SPDX-License-Identifier: AGPL-3.0-or-later
//! A mirror's disk that dropped out while the pool was written to (ADR
//! 0063). Btrfs goes on with the other disk and never copies by itself what
//! the first one missed, also not after it is back. So the drop is noted in
//! a file beside the pool record ([`look`], every few seconds and at each
//! open), and after the next start with every disk [`run`] scrubs the pool
//! (`alp-pool-repair.service`); the note goes only when that made both
//! copies whole. Checked on kernel 7.0 with btrfs-progs 6.17.1.

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

use crate::pool::{self, Record, TOP_MNT};

/// The note: `needed`, or `failed` after a repair that did not work.
pub const MARK: &str = "/var/lib/alp/pool-repair";
/// Runs [`run`] after each open of the archive while [`MARK`] exists;
/// systemd stops it before the archive closes.
pub const UNIT: &str = "alp-pool-repair.service";

/// What the screen says about a noted drop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Repair {
    /// Repaired after the next start with every disk.
    Needed,
    Running,
    Failed,
}

fn state_of(mark: Option<&str>, running: bool) -> Option<Repair> {
    let mark = mark?;
    Some(if running {
        Repair::Running
    } else if mark.trim() == "failed" {
        Repair::Failed
    } else {
        Repair::Needed
    })
}

/// Does a mirror wait for its repair? Without a mirror the note is a
/// leftover and says nothing; without a disk that is lost for good, nothing
/// can be repaired.
pub fn noted() -> bool {
    Path::new(MARK).exists() && pool::record().is_some_and(|r| r.can_lose() > 0 && r.lost == 0)
}

/// systemd is asked only while there is a note.
pub fn state() -> Option<Repair> {
    if !noted() {
        return None;
    }
    state_of(fs::read_to_string(MARK).ok().as_deref(), running())
}

fn running() -> bool {
    Command::new("systemctl")
        .args(["is-active", UNIT])
        .output()
        .is_ok_and(|o| {
            matches!(
                String::from_utf8_lossy(&o.stdout).trim(),
                "active" | "activating" | "deactivating"
            )
        })
}

/// End a running repair and wait for it: it holds the pool's mount.
pub fn stop() {
    if running() {
        let _ = pool::run("systemctl", &["stop", UNIT]);
    }
}

/// Btrfs' error counters, summed over the pool's disks. They are kept in
/// the file system, so they survive a restart.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Errors {
    /// Writes that did not reach a disk.
    write: u64,
    all: u64,
}

impl Errors {
    /// One disk's `error_stats` (lines `write_errs 0`).
    fn add(&mut self, stats: &str) {
        for l in stats.lines() {
            let mut w = l.split_whitespace();
            if let (Some(name), Some(Ok(n))) = (w.next(), w.next().map(str::parse::<u64>)) {
                self.all += n;
                if matches!(name, "write_errs" | "flush_errs") {
                    self.write += n;
                }
            }
        }
    }
}

/// From sysfs: no program to start every few seconds, no disk woken.
fn errors(rec: &Record) -> Option<Errors> {
    let dir = Path::new("/sys/fs/btrfs")
        .join(&rec.fs_uuid)
        .join("devinfo");
    let mut e = Errors::default();
    for d in fs::read_dir(dir).ok()?.flatten() {
        e.add(&fs::read_to_string(d.path().join("error_stats")).ok()?);
    }
    Some(e)
}

/// Did a disk of a mirror miss something? `opened_full`: opened with every
/// disk, so writes go on without the one that dropped out (a pool opened
/// with a disk missing is read-only: nothing to miss). `checked`: the damage
/// check reads everything now or is owed (`poolcheck`, ADR 0058). It counts
/// what it puts right, so only a write that did not arrive says more then.
fn dropped(
    mirror: bool,
    opened_full: bool,
    missing: bool,
    errors: Option<Errors>,
    checked: bool,
) -> bool {
    let counted = errors.is_some_and(|e| if checked { e.write > 0 } else { e.all > 0 });
    mirror && opened_full && (missing || counted)
}

/// Note a disk that dropped out. The counters also show a drop shorter
/// than the time between two looks.
pub fn look() {
    if Path::new(MARK).exists() {
        return;
    }
    let Some(rec) = pool::record() else {
        return;
    };
    if !dropped(
        rec.can_lose() > 0,
        pool::opened_full(),
        !pool::missing_disks().is_empty(),
        errors(&rec),
        rec.adding.is_some() || crate::poolcheck::unfinished(&rec.fs_uuid),
    ) {
        return;
    }
    match pool::write_atomic(Path::new(MARK), b"needed\n", 0o644) {
        Ok(()) => eprintln!("alp-live: a disk of the mirror dropped out; repair noted"),
        Err(e) => eprintln!("alp-live: a mirror repair could not be noted: {e}"),
    }
}

/// Did the scrub make every copy whole? Its exit code alone does not say:
/// it is 0 ("corrected") also when none of the corrections could be
/// written to the disk (seen with a disk that refuses writes).
fn repaired(code: Option<i32>, before: Option<Errors>, after: Option<Errors>) -> bool {
    code == Some(0) && matches!((before, after), (Some(b), Some(a)) if a.write == b.write)
}

/// The service's work: scrub the pool. A power cut or a stop leaves the
/// note, so it runs again after the next start.
// shortcut: from the beginning each time; `btrfs scrub resume` when a
// server that is turned off daily has disks too big to finish in one go.
pub fn run() -> Result<(), String> {
    let Some(rec) = pool::record() else {
        return Ok(());
    };
    if !Path::new(MARK).exists()
        || !pool::opened_full()
        || pool::is_degraded()
        || !pool::missing_disks().is_empty()
    {
        return Ok(());
    }
    eprintln!("alp-live: mirror repair started");
    let before = errors(&rec);
    let code = Command::new("btrfs")
        .args(["scrub", "start", "-B", TOP_MNT])
        .stdout(Stdio::null())
        .status()
        .ok()
        .and_then(|s| s.code());
    if !repaired(code, before, errors(&rec)) {
        eprintln!("alp-live: mirror repair failed (scrub exit code {code:?})");
        return pool::write_atomic(Path::new(MARK), b"failed\n", 0o644);
    }
    // The counters first: cut off between the two, it only runs once more.
    pool::run("btrfs", &["device", "stats", "-z", TOP_MNT])?;
    fs::remove_file(MARK).map_err(|e| e.to_string())?;
    eprintln!("alp-live: mirror repair done");
    pool::sync_parent(Path::new(MARK))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drop_is_noted_only_on_a_mirror_that_is_written_to() {
        let none = Some(Errors::default());
        let some = Some(Errors { write: 0, all: 1 });
        assert!(!dropped(true, true, false, none, false));
        assert!(dropped(true, true, true, none, false), "gone now");
        assert!(dropped(true, true, false, some, false), "back already");
        assert!(dropped(true, true, true, None, false));
        assert!(!dropped(true, false, true, some, false), "opened read-only");
        assert!(
            !dropped(false, true, true, some, false),
            "one disk: no copy"
        );
        // The damage check put something right; that is no drop, but a write
        // that did not arrive meanwhile, or a disk that is gone, is.
        let lost = Some(Errors { write: 1, all: 1 });
        assert!(!dropped(true, true, false, some, true));
        assert!(dropped(true, true, false, lost, true));
        assert!(dropped(true, true, true, none, true));
    }

    #[test]
    fn a_repair_counts_only_when_its_writes_arrived() {
        let mut before = Errors::default();
        before.add(
            "write_errs 35\nread_errs 2\nflush_errs 1\ncorruption_errs 0\ngeneration_errs 0\n",
        );
        assert_eq!(before, Errors { write: 36, all: 38 });
        // What a good scrub finds and corrects is counted as corruption.
        let mut after = before;
        after.add("corruption_errs 25600\ngeneration_errs 12\n");
        assert!(repaired(Some(0), Some(before), Some(after)));
        assert!(!repaired(Some(3), Some(before), Some(after)));
        assert!(!repaired(None, Some(before), Some(after)));
        assert!(!repaired(Some(0), None, Some(after)));
        after.add("write_errs 13658\n");
        assert!(!repaired(Some(0), Some(before), Some(after)));
    }

    #[test]
    fn the_note_stays_until_repaired() {
        assert_eq!(state_of(None, true), None);
        assert_eq!(state_of(Some("needed\n"), false), Some(Repair::Needed));
        assert_eq!(state_of(Some("failed\n"), false), Some(Repair::Failed));
        assert_eq!(state_of(Some("failed\n"), true), Some(Repair::Running));
        // A file cut short is still a note.
        assert_eq!(state_of(Some(""), false), Some(Repair::Needed));
    }
}
