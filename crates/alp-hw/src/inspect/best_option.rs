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

use super::blockdev::{
    Assessed, Context, Reason, Role, System, Verdict, find_system, roles_if_os_deleted,
};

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
    /// Files that a new archive there would delete.
    pub has_files: bool,
    /// ALP-OS can be installed on it (once its system is deleted).
    pub system: bool,
    /// It can hold an archive (once its system is deleted).
    pub data: bool,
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

/// The [`Seen`] list from the disk scan: the start stick, and every disk
/// setup could take (usable, or usable once the person confirms deleting
/// its Windows or macOS in the wizard). Every other disk is left out (in
/// use, too small, an old archive, part of a disk group, ...):
/// the advice never names a disk the installer would refuse or that holds
/// an archive.
pub fn seen(list: &[Assessed], ctx: &Context) -> Vec<Seen> {
    list.iter()
        .filter_map(|a| {
            let d = &a.disk;
            let (place, roles) = match &a.verdict {
                Verdict::NotUsable(Reason::BootStick) => (Place::StartStick, Vec::new()),
                Verdict::NotUsable(Reason::HoldsSystem(System::Windows | System::MacOs)) => {
                    (Place::Internal, roles_if_os_deleted(d, ctx)?)
                }
                Verdict::NotUsable(_) => return None,
                Verdict::Usable { roles, .. } if d.is_internal() => {
                    (Place::Internal, roles.clone())
                }
                Verdict::Usable { roles, .. } => (Place::External, roles.clone()),
            };
            let has_os = !matches!(
                find_system(d),
                None | Some(System::AlpOs | System::StartMedia)
            );
            let has_files = match &a.verdict {
                Verdict::Usable { contents, .. } => contents.will_erase_files(),
                Verdict::NotUsable(_) => false,
            };
            Some(Seen {
                name: d.name.clone(),
                place,
                ssd: !d.rotational,
                has_os,
                has_files,
                system: roles.contains(&Role::System) || roles.contains(&Role::SystemAndData),
                data: roles.contains(&Role::Data),
            })
        })
        .collect()
}

/// The advice. `keep_os` is the person's answer to "Keep Windows?" (asked
/// only when the disk inside has a system): `Some(true)` leaves only A.
pub fn advise(disks: &[Seen], keep_os: Option<bool>) -> Advice {
    let stick = disks.iter().find(|d| d.place == Place::StartStick);
    // "The disk inside" is the one with the computer's system on it, else
    // an SSD, else the first; lsblk's order (sda before nvme0n1) says
    // nothing.
    let mut inside: Vec<&Seen> = disks
        .iter()
        .filter(|d| d.place == Place::Internal)
        .collect();
    inside.sort_by_key(|d| (!d.has_os, !d.ssd));
    // An empty disk before one whose files would be deleted.
    let ext = disks
        .iter()
        .filter(|d| d.place == Place::External && d.data && !d.has_os)
        .min_by_key(|d| d.has_files);
    let int = inside.first().copied();
    // A disk inside for the archive, beside `not`: no system on it, and an
    // empty one first.
    let free = |not: Option<&Seen>| {
        inside
            .iter()
            .copied()
            .filter(|d| !d.has_os && d.data && not.is_none_or(|n| n.name != d.name))
            .min_by_key(|d| d.has_files)
    };
    // The one to install on: large enough for ALP-OS.
    let home = inside.iter().copied().find(|d| d.system);
    let deletes = |d: &Seen| d.has_os.then(|| d.name.clone());

    let a = stick.and_then(|s| {
        ext.or_else(|| free(int)).map(|arch| Choice {
            way: Way::Live,
            system: s.name.clone(),
            archive: arch.name.clone(),
            deletes: None,
        })
    });
    let b = home.and_then(|i| {
        // Never a second disk with a system on it: that delete would not
        // be named here.
        free(Some(i)).or(ext).map(|arch| Choice {
            way: Way::Full,
            system: i.name.clone(),
            archive: arch.name.clone(),
            deletes: deletes(i),
        })
    });
    let c = inside
        .iter()
        .copied()
        .find(|d| d.data)
        .zip(stick)
        .map(|(i, s)| Choice {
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
    let ssd_alone = int.is_some_and(|i| i.ssd) && inside.len() == 1;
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
            has_files: false,
            system: place == Place::Internal,
            data: place != Place::StartStick,
        }
    }

    fn ways(a: &Advice) -> (Vec<Way>, Option<Way>) {
        (
            a.main.iter().map(|c| c.way).collect(),
            a.small.as_ref().map(|c| c.way),
        )
    }

    #[test]
    fn the_third_disk_inside_counts_and_a_small_one_is_no_system_disk() {
        let mut l = vec![
            d("sdz", Place::StartStick, false, false),
            d("sda", Place::Internal, true, true),
            d("sdb", Place::Internal, false, true),
            d("sdc", Place::Internal, false, false),
        ];
        let a = advise(&l, Some(true));
        assert_eq!(a.main[0].archive, "sdc", "Windows on two disks is kept");
        // A small SSD takes photos, but not ALP-OS.
        l.truncate(1);
        l.push(d("sda", Place::Internal, true, false));
        l[1].system = false;
        l.push(d("sdb", Place::Internal, false, false));
        let a = advise(&l, None);
        assert_eq!(
            (a.main[0].system.as_str(), a.main[0].way),
            ("sdb", Way::Full)
        );
        assert_eq!(a.main[0].archive, "sda");
    }

    /// Never a disk with files while an empty one is there, whichever the
    /// scan lists first.
    #[test]
    fn an_empty_disk_comes_before_one_with_files() {
        let mut l = [
            d("sdz", Place::StartStick, false, false),
            d("nvme0n1", Place::Internal, true, true),
            d("sda", Place::External, false, false),
            d("sdb", Place::External, false, false),
        ];
        l[2].has_files = true;
        assert_eq!(advise(&l, Some(true)).main[0].archive, "sdb");
        assert_eq!(advise(&l, None).small.unwrap().archive, "sdb");
        // Both have files: the first, and the pages say what is deleted.
        l[3].has_files = true;
        assert_eq!(advise(&l, Some(true)).main[0].archive, "sda");
        // The same between two disks inside.
        l[2].place = Place::Internal;
        l[3].place = Place::Internal;
        l[3].has_files = false;
        assert_eq!(advise(&l, Some(true)).main[0].archive, "sdb");
    }

    #[test]
    fn an_external_disk_with_a_system_is_never_for_the_archive() {
        let mut l = vec![
            d("sdz", Place::StartStick, false, false),
            d("nvme0n1", Place::Internal, true, true),
            d("sda", Place::External, false, true),
        ];
        for keep in [None, Some(true)] {
            let a = advise(&l, keep);
            assert!(
                a.main
                    .iter()
                    .chain(a.small.as_ref())
                    .all(|c| c.archive != "sda"),
                "{a:?}"
            );
        }
        l.push(d("sdb", Place::External, false, false));
        assert_eq!(advise(&l, Some(true)).main[0].archive, "sdb");
    }

    #[test]
    fn of_two_equal_empty_disks_it_is_the_first_every_time() {
        let l = [
            d("sdz", Place::StartStick, false, false),
            d("sda", Place::External, false, false),
            d("sdb", Place::External, false, false),
        ];
        let a = advise(&l, None);
        assert_eq!(
            (ways(&a).0, a.main[0].archive.as_str()),
            (vec![Way::Live], "sda")
        );
        assert_eq!(advise(&l, None), a);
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

    /// lsblk lists the SATA hard disk before the NVMe SSD: the SSD is
    /// still "the disk inside" for ALP-OS, the hard disk takes the photos.
    #[test]
    fn the_ssd_is_the_disk_inside_whatever_the_order() {
        let l = [
            d("sdz", Place::StartStick, false, false),
            d("sda", Place::Internal, false, false),
            d("nvme0n1", Place::Internal, true, false),
        ];
        let a = advise(&l, None);
        assert_eq!(
            (
                a.main[0].way,
                a.main[0].system.as_str(),
                a.main[0].archive.as_str()
            ),
            (Way::Full, "nvme0n1", "sda")
        );
    }

    /// A second disk inside with a system on it is never the photos
    /// disk: its delete would not be named.
    #[test]
    fn a_second_disk_with_a_system_is_not_taken_for_photos() {
        let mut l = vec![
            d("sdz", Place::StartStick, false, false),
            d("sda", Place::Internal, true, true),
            d("sdb", Place::Internal, false, true),
        ];
        let a = advise(&l, None);
        assert!(a.main.iter().all(|c| c.way != Way::Full), "{a:?}");
        assert!(
            a.main
                .iter()
                .chain(a.small.as_ref())
                .all(|c| c.archive != "sdb")
        );
        // With a USB disk, the full install puts the photos there.
        l.push(d("sdc", Place::External, false, false));
        let a = advise(&l, None);
        let full = a.main.iter().find(|c| c.way == Way::Full).unwrap();
        assert_eq!(
            (
                full.system.as_str(),
                full.archive.as_str(),
                full.deletes.as_deref()
            ),
            ("sda", "sdc", Some("sda"))
        );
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
        let ctx = Context {
            boot_disk: Some("sdb"),
            sd_cards: &[],
            limits: Limits {
                system_and_data_bytes: 64_000_000_000,
                system_bytes: 32_000_000_000,
                data_bytes: 2_000_000_000,
            },
            delete_os: &[],
            destroy_archive: &[],
            ours: Default::default(),
        };
        let list = discover(
            include_str!("../../tests/fixtures/lsblk/windows.json"),
            &ctx,
        )
        .unwrap();
        let s = seen(&list, &ctx);
        let win = s.iter().find(|x| x.name == "nvme0n1").unwrap();
        assert_eq!(win.place, Place::Internal);
        assert!(win.has_os && win.ssd);
        // The start stick (sdb) is not in this list; sda and sdc are hard disks inside.
        assert!(s.iter().all(|x| x.place == Place::Internal));
        assert!(!s.iter().find(|x| x.name == "sda").unwrap().ssd);
    }
}
