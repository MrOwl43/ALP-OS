// SPDX-License-Identifier: AGPL-3.0-or-later
//! "Find the best option for me" (0.3, demo 0.27 S5): from the disks the
//! scan saw, which way of using ALP-OS to recommend first, which next, and
//! the small "Run from the USB stick" choice under them. Pure; shared by
//! the installer and the Live system. It only recommends: every delete
//! still goes through [`super::disk_rules`] and its warning screens.
//!
//! The demo's rules:
//! - Keep the other operating system: only "Run from the USB stick" (A).
//! - Otherwise the main aim is ALP-OS on the disk inside and another disk
//!   for the photos (B, full installation).
//! - When the disk inside is an SSD and there is no second disk inside,
//!   the archive on that SSD comes first (C, Live with the archive on the
//!   internal disk; the computer then starts only from the stick).
//! - A is offered small, under the main options.

use super::blockdev::{Assessed, Reason, Role, System, Verdict, find_system};

/// Where a disk is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// The USB stick ALP-OS runs from.
    StartStick,
    Internal,
    External,
}

/// What the assistant needs to know about one disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    pub name: String,
    pub place: Place,
    pub ssd: bool,
    /// Another operating system on it (Windows, macOS, Linux, ...).
    pub has_os: bool,
    /// An external disk that can hold an archive.
    pub available: bool,
}

/// One way to set up, as the demo names them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// A: run from the USB stick, archive on another disk.
    Live,
    /// B: ALP-OS on the disk inside, archive on another disk.
    Full,
    /// C: run from the USB stick, archive on the disk inside.
    LiveInternal,
}

impl Way {
    pub fn key(self) -> &'static str {
        match self {
            Way::Live => "live",
            Way::Full => "full",
            Way::LiveInternal => "internal",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub way: Way,
    /// Disk ALP-OS runs from (the stick, or the disk it is installed on).
    pub system: String,
    /// Disk the archive goes on.
    pub archive: String,
    /// The disk whose operating system this choice deletes, if any.
    pub deletes: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Advice {
    /// Recommended first, then the other main option.
    pub main: Vec<Choice>,
    /// "Run from the USB stick", shown small under the main options.
    pub small: Option<Choice>,
}

/// The [`Seen`] list from the disk scan. Disks the scan refuses for good
/// (in use, no medium, write-protected) are left out.
pub fn seen(list: &[Assessed]) -> Vec<Seen> {
    list.iter()
        .filter_map(|a| {
            let d = &a.disk;
            let place = match &a.verdict {
                Verdict::NotUsable(Reason::BootStick) => Place::StartStick,
                Verdict::NotUsable(
                    Reason::InUse | Reason::NoMedium | Reason::ReadOnly | Reason::TooSmall { .. },
                ) => return None,
                _ if d.is_internal() => Place::Internal,
                _ => Place::External,
            };
            let has_os = !matches!(
                find_system(d),
                None | Some(System::AlpOs | System::StartMedia)
            );
            let available = place == Place::External
                && matches!(&a.verdict, Verdict::Usable { roles, .. } if roles.contains(&Role::Data));
            Some(Seen {
                name: d.name.clone(),
                place,
                ssd: !d.rotational,
                has_os,
                available,
            })
        })
        .collect()
}

/// The advice. `keep_os` is the person's answer to "Keep Windows?" (asked
/// only when the disk inside has a system): `Some(true)` leaves only A.
pub fn advise(disks: &[Seen], keep_os: Option<bool>) -> Advice {
    let stick = disks.iter().find(|d| d.place == Place::StartStick);
    let mut inside = disks.iter().filter(|d| d.place == Place::Internal);
    let int = inside.next();
    let int2 = inside.next();
    let ext = disks.iter().find(|d| d.available);
    let free2 = int2.filter(|d| !d.has_os);
    let deletes = |d: &Seen| d.has_os.then(|| d.name.clone());

    let a = stick.and_then(|s| {
        ext.or(free2).map(|arch| Choice {
            way: Way::Live,
            system: s.name.clone(),
            archive: arch.name.clone(),
            deletes: None,
        })
    });
    let b = int.and_then(|i| {
        int2.or(ext).map(|arch| Choice {
            way: Way::Full,
            system: i.name.clone(),
            archive: arch.name.clone(),
            deletes: deletes(i),
        })
    });
    let c = int.zip(stick).map(|(i, s)| Choice {
        way: Way::LiveInternal,
        system: s.name.clone(),
        archive: i.name.clone(),
        deletes: deletes(i),
    });
    if keep_os == Some(true) {
        return Advice {
            main: a.into_iter().collect(),
            small: None,
        };
    }
    let ssd_alone = int.is_some_and(|i| i.ssd) && int2.is_none();
    let main: Vec<Choice> = if ssd_alone { [c, b] } else { [b, c] }
        .into_iter()
        .flatten()
        .collect();
    if main.is_empty() {
        return Advice {
            main: a.into_iter().collect(),
            small: None,
        };
    }
    Advice { main, small: a }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(name: &str, place: Place, ssd: bool, has_os: bool) -> Seen {
        Seen {
            name: name.into(),
            place,
            ssd,
            has_os,
            available: place == Place::External,
        }
    }

    fn ways(a: &Advice) -> (Vec<Way>, Option<Way>) {
        (
            a.main.iter().map(|c| c.way).collect(),
            a.small.as_ref().map(|c| c.way),
        )
    }

    #[test]
    fn windows_laptop_with_an_ssd_only() {
        let l = [
            d("sdz", Place::StartStick, false, false),
            d("nvme0n1", Place::Internal, true, true),
        ];
        // No disk for photos besides the SSD: the archive inside first.
        let a = advise(&l, None);
        assert_eq!(ways(&a), (vec![Way::LiveInternal], None));
        assert_eq!(a.main[0].deletes.as_deref(), Some("nvme0n1"));
        // Keep Windows: nothing fits (no other disk), nothing offered.
        assert_eq!(advise(&l, Some(true)), Advice::default());
    }

    #[test]
    fn windows_laptop_ssd_plus_usb_disk() {
        let l = [
            d("sdz", Place::StartStick, false, false),
            d("nvme0n1", Place::Internal, true, true),
            d("sdb", Place::External, false, false),
        ];
        let a = advise(&l, None);
        assert_eq!(
            ways(&a),
            (vec![Way::LiveInternal, Way::Full], Some(Way::Live))
        );
        assert_eq!(a.main[1].archive, "sdb");
        assert_eq!(a.small.as_ref().unwrap().archive, "sdb");
        assert_eq!(a.small.as_ref().unwrap().deletes, None);
        // Keep Windows: only the stick, archive on the USB disk.
        let k = advise(&l, Some(true));
        assert_eq!(ways(&k), (vec![Way::Live], None));
    }

    #[test]
    fn desktop_with_hdd_inside_and_a_second_disk() {
        let l = [
            d("sdz", Place::StartStick, false, false),
            d("sda", Place::Internal, false, false),
            d("sdb", Place::Internal, false, false),
        ];
        let a = advise(&l, None);
        // Full install first: ALP-OS on sda, photos on sdb.
        assert_eq!(
            ways(&a),
            (vec![Way::Full, Way::LiveInternal], Some(Way::Live))
        );
        assert_eq!(
            (a.main[0].system.as_str(), a.main[0].archive.as_str()),
            ("sda", "sdb")
        );
        assert_eq!(a.main[0].deletes, None);
        // The free second disk inside also serves the stick option.
        assert_eq!(a.small.as_ref().unwrap().archive, "sdb");
    }

    #[test]
    fn no_disk_inside() {
        let l = [
            d("sdz", Place::StartStick, false, false),
            d("sdb", Place::External, false, false),
        ];
        assert_eq!(ways(&advise(&l, None)), (vec![Way::Live], None));
    }

    #[test]
    fn the_scan_feeds_the_assistant() {
        use super::super::blockdev::{Context, Limits, discover};
        let list = discover(
            include_str!("../../tests/fixtures/lsblk/windows.json"),
            &Context {
                boot_disk: Some("sdb"),
                limits: Limits {
                    system_and_data_bytes: 64_000_000_000,
                    system_bytes: 32_000_000_000,
                    data_bytes: 2_000_000_000,
                },
                delete_os: None,
            },
        )
        .unwrap();
        let s = seen(&list);
        let win = s.iter().find(|x| x.name == "nvme0n1").unwrap();
        assert_eq!(win.place, Place::Internal);
        assert!(win.has_os && win.ssd);
        // The start stick (sdb) is not in this list; sda and sdc are hard disks inside.
        assert!(s.iter().all(|x| x.place == Place::Internal));
        assert!(!s.iter().find(|x| x.name == "sda").unwrap().ssd);
    }
}
