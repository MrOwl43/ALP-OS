// SPDX-License-Identifier: AGPL-3.0-or-later
//! Is the open archive still on a disk that is there (ADR 0092)? A disk that
//! was unplugged leaves its mount behind, dead: nothing can be read from it or
//! saved to it, also when the same disk is plugged in again. Only opening the
//! archive again helps. All of this is in RAM, like the mount and the plug-in.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::{archive, pool};

/// The archive's partitions with their disks as plugged in when it was opened
/// ([`archive::disk_key`]): "<PARTUUID> <key>", one per line.
const OPENED: &str = "/run/alp/archive-opened-disks";

/// There once every disk of the open archive went away, until the archive is
/// closed or opened again. The photo service's unit does not start while it is
/// there.
pub const GONE: &str = "/run/alp/archive-disk-gone";

type Plugs = BTreeMap<String, String>;

/// What a look at the disks means for the open archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Disk {
    /// One of its disks is there as it was opened.
    Alive,
    /// No disk is there now.
    Away,
    /// Every disk that is there was plugged in again.
    Anew,
    /// There, and nobody noted how it was opened.
    Unknown,
}

fn judge(opened: &Plugs, now: &Plugs) -> Disk {
    if now.iter().any(|(part, key)| opened.get(part) == Some(key)) {
        Disk::Alive
    } else if now.is_empty() {
        Disk::Away
    } else if now.keys().all(|part| opened.contains_key(part)) {
        Disk::Anew
    } else {
        Disk::Unknown
    }
}

/// How the archive's disk with partition `part` is plugged in now.
fn plugged(part: &str) -> Option<String> {
    let disk = pool::disk_of_part(pool::by_partuuid(part)?.strip_prefix("/dev/")?)?;
    Some(archive::disk_key(&disk))
}

fn now() -> Plugs {
    archive::archive_partuuids()
        .into_iter()
        .filter_map(|p| plugged(&p).map(|k| (p, k)))
        .collect()
}

fn opened() -> Plugs {
    from_text(&fs::read_to_string(OPENED).unwrap_or_default())
}

fn from_text(t: &str) -> Plugs {
    t.lines()
        .filter_map(|l| l.split_once(' '))
        .map(|(p, k)| (p.to_string(), k.to_string()))
        .collect()
}

fn to_text(p: &Plugs) -> String {
    p.iter().map(|(p, k)| format!("{p} {k}\n")).collect()
}

fn note(p: &Plugs) {
    if let Err(e) = fs::write(OPENED, to_text(p)) {
        eprintln!("ALP-OS: {OPENED}: {e}");
    }
}

/// The archive was opened just now, on the disks that are there.
pub(crate) fn archive_opened() {
    archive_closed();
    note(&now());
}

/// The archive is closed: no mount is left that could be dead.
pub(crate) fn archive_closed() {
    for f in [GONE, OPENED] {
        if let Err(e) = fs::remove_file(f)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!("ALP-OS: {f}: {e}");
        }
    }
}

/// The disks went away while the archive was open, and it was not opened
/// again since.
pub fn gone() -> bool {
    archive::is_open() && Path::new(GONE).exists()
}

/// A look at the disks, for alpd's watcher. `away`: how many looks in a row
/// saw no disk; the answer is the new number.
pub fn look(away: u32) -> u32 {
    if !archive::is_open() {
        return 0;
    }
    let (was, is) = (opened(), now());
    let disk = judge(&was, &is);
    let away = if disk == Disk::Away { away + 1 } else { 0 };
    match next(disk, away, Path::new(GONE).exists()) {
        Next::Nothing => {}
        Next::Gone => {
            if let Err(e) = fs::write(GONE, "") {
                eprintln!("alpd: {GONE}: {e}");
            }
        }
        Next::Back => {
            if let Err(e) = fs::remove_file(GONE) {
                eprintln!("alpd: {GONE}: {e}");
            }
        }
        // An archive made since the last start, or a disk that joined it.
        Next::Note => {
            let new = is.into_iter().filter(|(p, _)| !was.contains_key(p));
            let new: Plugs = new.collect();
            if !new.is_empty() {
                note(&was.clone().into_iter().chain(new).collect());
            }
        }
    }
    away
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    Nothing,
    /// The mount is dead from now on.
    Gone,
    /// The disk never left: only its links were away for a moment.
    Back,
    /// Keep how the disks are plugged in that nobody noted yet.
    Note,
}

fn next(disk: Disk, away: u32, gone: bool) -> Next {
    match disk {
        Disk::Alive if gone => Next::Back,
        Disk::Alive | Disk::Unknown if !gone => Next::Note,
        // At the second look: a disk that only resets stops nothing.
        Disk::Away if !gone && away >= 2 => Next::Gone,
        Disk::Anew if !gone => Next::Gone,
        _ => Next::Nothing,
    }
}

/// The only disk of a pool was away and is back, while the archive is open on
/// what is gone. The answer is the disk as plugged in now.
pub(crate) fn plugged_anew(part: &str) -> Option<String> {
    let part = part.to_ascii_lowercase();
    another_plug(opened().get(&part)?, plugged(&part))
}

fn another_plug(opened: &str, now: Option<String>) -> Option<String> {
    now.filter(|n| opened != n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plugs(p: &[(&str, &str)]) -> Plugs {
        p.iter()
            .map(|(p, k)| ((*p).to_string(), (*k).to_string()))
            .collect()
    }

    #[test]
    fn a_disk_plugged_in_again_is_another_plug() {
        let now = |k: &str| Some(k.to_string());
        assert_eq!(another_plug("sdb-7", now("sdb-7")), None);
        assert_eq!(another_plug("sdb-7", None), None);
        assert_eq!(another_plug("sdb-7", now("sdb-9")), now("sdb-9"));
        assert_eq!(another_plug("sdb-7", now("sdc-9")), now("sdc-9"));
    }

    #[test]
    fn the_mount_is_dead_without_any_disk_it_was_opened_on() {
        let two = plugs(&[("a", "sdb-7"), ("b", "sdc-8")]);
        assert_eq!(judge(&two, &two), Disk::Alive);
        assert_eq!(judge(&two, &plugs(&[("b", "sdc-8")])), Disk::Alive);
        assert_eq!(judge(&two, &plugs(&[])), Disk::Away);
        assert_eq!(judge(&two, &plugs(&[("a", "sdb-9")])), Disk::Anew);
        // Only one of two was plugged in again.
        let one = plugs(&[("a", "sdb-9"), ("b", "sdc-8")]);
        assert_eq!(judge(&two, &one), Disk::Alive);
        // The new disk took the place of the old one, or nothing was noted.
        assert_eq!(judge(&two, &plugs(&[("c", "sdd-4")])), Disk::Unknown);
        assert_eq!(judge(&plugs(&[]), &two), Disk::Unknown);
    }

    #[test]
    fn a_dead_mount_stays_dead_until_the_archive_opens_again() {
        // One look without the disk is no reason yet.
        assert_eq!(next(Disk::Away, 1, false), Next::Nothing);
        assert_eq!(next(Disk::Away, 2, false), Next::Gone);
        // Out and in again between two looks.
        assert_eq!(next(Disk::Anew, 0, false), Next::Gone);
        for d in [Disk::Away, Disk::Anew, Disk::Unknown] {
            assert_eq!(next(d, 3, true), Next::Nothing, "{d:?}");
        }
        assert_eq!(next(Disk::Alive, 0, true), Next::Back);
        assert_eq!(next(Disk::Unknown, 0, false), Next::Note);
    }

    #[test]
    fn what_was_noted_is_read_again() {
        let p = plugs(&[("0a-1", "sdb-7"), ("0b-2", "nvme0n1-3")]);
        assert_eq!(from_text(&to_text(&p)), p);
        assert!(from_text("").is_empty());
    }

    /// The unit's condition names the same file.
    #[test]
    fn the_photo_service_waits_for_the_same_file() {
        let unit = include_str!("../../../image/units/alp-immich.service");
        assert!(unit.contains(&format!("\nConditionPathExists=!{GONE}\n")));
    }
}
