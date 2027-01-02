// SPDX-License-Identifier: AGPL-3.0-or-later
//! The cards of one disk and of the two pages of an installation.

use super::*;
use crate::model::install;
use serde_json::json;

pub(super) fn home() -> Vec<Disk> {
    sample()
}

pub(super) fn labels(c: &Card) -> Vec<&str> {
    c.buttons.iter().map(|b| b.label.as_str()).collect()
}

/// The home sample seen from the stick: the two hard disks plugged in
/// (USB) and offered for an archive; the old archive unencrypted or not.
pub(super) fn stick_home(old_encrypted: bool) -> Vec<Disk> {
    let mut d = home();
    for x in d.iter_mut() {
        x.internal = Some(x.name == "nvme0n1");
        x.usb = x.name != "nvme0n1";
        x.usb_drive = x.usb;
        x.size_bytes = 512_000_000_000;
    }
    d[1].offers["live_archive"] = json!({"show": "pick", "group": "disks",
        "actions": [{"do": "use"}]});
    d[2].offers["live_archive"] = json!({"show": "pick", "group": "disks",
        "actions": [{"do": "delete", "loss": "files",
            "confirm": ["popup", "stop", "last_chance"]}]});
    d[2].can_be_data = true;
    d[4].offers["live_archive"] = json!({"show": "pick", "group": "old_archives",
        "actions": [{"do": "restore"}, {"do": "destroy",
            "confirm": ["popup", "stop", "last_chance"]}]});
    d[4].old_encrypted = old_encrypted;
    d
}

/// Demo 0.70: the answer so far stands first and is the only one marked.
#[test]
fn the_chosen_disk_stands_first_and_no_other_is_recommended() {
    let mut c = cards(&home(), Page::FullArchive);
    let names = |c: &Cards| c.disks.iter().map(|c| c.disk.clone()).collect::<Vec<_>>();
    let marked = |c: &Cards, chip| {
        let all = c.disks.iter().filter(|d| d.chips.contains(&chip));
        all.map(|d| d.disk.clone()).collect::<Vec<_>>()
    };
    let before = names(&c);
    assert_eq!(marked(&c, Chip::Recommended).len(), 1);
    let last = before.last().unwrap().clone();
    c.choose(&last);
    assert_eq!(names(&c)[0], last);
    assert_eq!(names(&c)[1..], before[..before.len() - 1]);
    assert_eq!(marked(&c, Chip::YourChoice), [last]);
    assert!(marked(&c, Chip::Recommended).is_empty());
    // A disk that is gone changes nothing.
    let mut c = cards(&home(), Page::FullArchive);
    c.choose("sdz");
    assert_eq!(c, cards(&home(), Page::FullArchive));
}

/// Demo 0.70: an old archive is named as that, then the disk it is on.
#[test]
fn a_card_names_the_old_archive_before_its_disk() {
    let c = cards(&home(), Page::FullArchive);
    let old = c.old_archives[0].names();
    assert_eq!(old.0, "ALP-Archive");
    assert!(old.1.starts_with(&c.old_archives[0].title));
    let (name, kind) = c.disks[0].names();
    assert_eq!(
        (name, kind),
        (c.disks[0].title.clone(), c.disks[0].kind_shown.clone())
    );
}

/// The disk inside with Windows is "Protected", not one that cannot be
/// used; an empty one inside stays with those.
#[test]
fn only_a_disk_inside_with_a_system_is_protected() {
    let mut c = stick_cards(&stick_home(false), StickWay::Live);
    let greyed = c.locked.len();
    let stays = c.take_protected();
    assert_eq!(stays.len(), 1);
    assert_eq!(
        (stays[0].disk.as_str(), stays[0].system),
        ("nvme0n1", Some(System::Windows))
    );
    assert_eq!(c.locked.len(), greyed - 1);
    assert!(c.take_protected().is_empty());
}

/// Owner 2026-12-30: an old ALP-OS is deleted like Windows, by name.
#[test]
fn an_old_alp_os_is_named_and_sent() {
    let del = json!({"do": "delete", "loss": "alp_os",
        "confirm": ["popup", "stop", "last_chance"]});
    let pick = json!({"show": "pick", "group": "disks", "actions": [del]});
    let list = install::disks(&json!({"disks": [
        {"name": "sda", "model": "Old PC disk", "kind": "ssd", "size": "500 GB",
         "usable": false, "contents": [],
         "offers": {"full_system": pick, "full_archive": pick, "live_archive": pick}}]}));
    for page in [Page::FullSystem, Page::FullArchive, Page::LiveArchive] {
        let c = cards(&list, page);
        assert_eq!(c.disks[0].chips, [Chip::HasAlpOs]);
        assert!(labels(&c.disks[0])[0].starts_with("Delete the old ALP-OS and "));
        let p = picked(page, "sda", &c.disks[0].buttons[0].action).unwrap();
        assert_eq!(p.delete_os.as_deref(), Some("sda"));
    }
}

#[test]
fn archive_page_like_the_demo() {
    let c = cards(&home(), Page::FullArchive);
    // Old archive on top: restore, or destroy through the wizard.
    assert_eq!(c.old_archives.len(), 1);
    assert_eq!(
        labels(&c.old_archives[0]),
        ["Restore ALP-Archive", "Destroy ALP-Archive"]
    );
    assert_eq!(c.old_archives[0].chips, [Chip::OldArchive]);
    assert!(c.old_archives[0].buttons[1].deletes());
    // The empty hard disk is recommended and first.
    assert_eq!(c.disks[0].disk, "sda");
    assert_eq!(c.disks[0].chips, [Chip::Recommended, Chip::Empty]);
    assert_eq!(labels(&c.disks[0]), ["Use for ALP-Archive"]);
    // Files: red, through the wizard.
    let of = |n: &str| c.disks.iter().find(|c| c.disk == n).unwrap();
    assert_eq!(of("sdb").chips, [Chip::FilesFound]);
    assert_eq!(labels(of("sdb")), ["Delete files and use"]);
    assert!(of("sdb").buttons[0].deletes());
    // Windows too (owner 2026-12-30).
    assert_eq!(of("nvme0n1").chips, [Chip::Has(System::Windows)]);
    assert_eq!(labels(of("nvme0n1")), ["Delete Windows and use"]);
    assert!(of("nvme0n1").buttons[0].deletes());
    // The stick is greyed with its reason.
    let locked: Vec<_> = c
        .locked
        .iter()
        .map(|c| (c.disk.as_str(), c.locked.as_deref()))
        .collect();
    assert_eq!(locked, [("sdc", Some("start_stick"))]);
    // Only the stick: the page asks for a disk.
    assert!(!c.nothing(false));
    let alone = Cards {
        old_archives: Vec::new(),
        disks: Vec::new(),
        locked: c.locked.clone(),
    };
    assert!(alone.nothing(false) && alone.nothing(true));
}

#[test]
fn an_ssd_on_usb_says_so_and_changes_no_advice() {
    let scan = |ssd: bool| {
        crate::model::install::disks(&json!({"disks": [
            {"name": "sdb", "model": "Adapter", "kind": "usb", "transport": "usb", "ssd": ssd,
             "internal": false, "usable": true, "roles": ["system"], "offers": {"full_system":
             {"show": "pick", "group": "disks", "actions": [{"do": "use"}]}}}]}))
    };
    let (yes, no) = (
        cards(&scan(true), Page::FullSystem),
        cards(&scan(false), Page::FullSystem),
    );
    let (a, b) = (&yes.disks[0], &no.disks[0]);
    assert_eq!(
        (a.kind_shown.as_str(), b.kind_shown.as_str()),
        ("SSD", "USB")
    );
    assert_eq!(
        (&a.kind, &a.buttons, &a.chips),
        (&b.kind, &b.buttons, &b.chips)
    );
}

#[test]
fn system_page_and_the_windows_disk() {
    let c = cards(&home(), Page::FullSystem);
    // No empty SSD: the empty hard disk is recommended.
    assert_eq!(c.disks[0].disk, "sda");
    assert_eq!(labels(&c.disks[0]), ["Use for ALP-OS"]);
    let w = c.disks.iter().find(|c| c.disk == "nvme0n1").unwrap();
    assert_eq!(w.chips, [Chip::Has(System::Windows)]);
    assert_eq!(labels(w), ["Delete Windows and install ALP-OS"]);
    // The button hands the wizard exactly what alpd asked for.
    let wiz = crate::delete_wizard::Wizard::from_offer(&w.buttons[0].action, &w.title).unwrap();
    assert_eq!(wiz.popup().0, "WINDOWS found on this hard disk");
    // The same disk with encrypted Linux on it instead.
    let mut found = home();
    let d = found.iter_mut().find(|d| d.name == "nvme0n1").unwrap();
    d.reason = None;
    let page = &mut d.offers["full_system"];
    page["caution"] = Value::Null;
    page["actions"][0]["loss"] = "encrypted".into();
    let c = cards(&found, Page::FullSystem);
    let e = c.disks.iter().find(|c| c.disk == "nvme0n1").unwrap();
    assert_eq!(e.chips, [Chip::Encrypted]);
    assert_eq!(labels(e), ["Delete everything and install ALP-OS"]);
}

#[test]
fn portable_never_deletes_and_restore_lists_only_old_archives() {
    let p = cards(&home(), Page::Portable);
    assert!(
        p.disks
            .iter()
            .chain(&p.old_archives)
            .flat_map(|c| &c.buttons)
            .all(|b| !b.deletes())
    );
    assert!(
        p.disks
            .iter()
            .any(|c| c.disk == "nvme0n1" && c.chips == [Chip::Has(System::Windows)])
    );
    let r = cards(&home(), Page::Restore);
    assert!(r.disks.is_empty());
    assert_eq!(r.old_archives[0].disk, "sdd");
    assert_eq!(labels(&r.old_archives[0]), ["Restore ALP-Archive"]);
}

#[test]
fn live_internal_delete_starts_with_the_stick_screen() {
    let c = cards(&home(), Page::LiveArchive);
    let w = c.disks.iter().find(|c| c.disk == "nvme0n1").unwrap();
    assert_eq!(labels(w), ["Delete Windows and use"]);
    assert_eq!(w.buttons[0].action["confirm"][0], "live_stick_only");
}

#[test]
fn an_older_alpd_without_offers_shows_nothing_to_pick() {
    let d = install::disks(&json!({"disks": [{"name": "sda", "usable": true}]}));
    assert_eq!(cards(&d, Page::FullSystem), Cards::default());
}

#[test]
fn picks_the_installer_would_refuse_are_greyed() {
    let mut d = home();
    // An empty USB disk the disk rules offer for ALP-OS, but too small
    // or not a system disk for the installer; a locked (encrypted)
    // disk inside offered for deleting.
    let mut usb = d[1].clone();
    usb.name = "sde".into();
    usb.can_be_system = false;
    let mut enc = d[2].clone();
    enc.name = "sdf".into();
    enc.usable = false;
    enc.can_be_data = false;
    enc.reason = Some(("encrypted".into(), "Locked.".into()));
    d.push(usb);
    d.push(enc);
    // The first in the list, and still never the one recommended.
    let mut first = d.clone();
    first.rotate_right(2);
    let sys = cards_for(&first, Page::FullSystem, None);
    assert!(sys.disks.iter().all(|c| c.disk != "sde"));
    assert!(sys.disks[0].chips.contains(&Chip::Recommended));
    let sys = cards_for(&d, Page::FullSystem, None);
    assert!(sys.disks.iter().all(|c| c.disk != "sde"));
    assert!(sys.locked.iter().any(|c| c.disk == "sde"));
    // The Windows disk stays: deleting Windows makes it usable.
    assert!(sys.disks.iter().any(|c| c.disk == "nvme0n1"));
    let arch = cards_for(&d, Page::FullArchive, None);
    let f = arch.locked.iter().find(|c| c.disk == "sdf").unwrap();
    assert_eq!(f.locked.as_deref(), Some("encrypted"));
}

#[test]
fn real_setup_greys_the_system_disk_and_offers_restore_and_destroy() {
    let c = cards_for(&home(), Page::FullArchive, Some("sda"));
    let sda = c.locked.iter().find(|c| c.disk == "sda").unwrap();
    assert_eq!(sda.locked.as_deref(), Some("chosen_for_system"));
    assert!(c.disks.iter().all(|c| c.disk != "sda"));
    assert_eq!(
        labels(&c.old_archives[0]),
        ["Restore ALP-Archive", "Destroy ALP-Archive"]
    );
    // Step 1 itself is unchanged.
    assert_eq!(
        cards_for(&home(), Page::FullSystem, Some("sda")),
        cards(&home(), Page::FullSystem)
    );
}

/// Every way to erase the disk runs from one of these cards.
#[test]
fn a_disk_of_an_archive_of_several_says_so_on_every_page() {
    let mut d = home();
    for disk in &mut d {
        disk.archive_line = Some(format!("with {}", disk.name));
    }
    for page in [
        Page::FullSystem,
        Page::FullArchive,
        Page::LiveArchive,
        Page::SecondDisk,
    ] {
        let c = cards_for(&d, page, None);
        let all: Vec<&Card> = c.old_archives.iter().chain(&c.disks).collect();
        assert!(!all.is_empty(), "{page:?}");
        for c in all {
            assert_eq!(c.archive_line, Some(format!("with {}", c.disk)), "{page:?}");
        }
    }
}

#[test]
fn half_an_old_archive_is_not_restored_over_its_other_half() {
    let mut d = home();
    d[4].same_archive = vec!["sda".into()];
    let c = cards_for(&d, Page::FullArchive, Some("sda"));
    assert!(c.old_archives.is_empty());
    let sdd = c.disks.iter().find(|c| c.disk == "sdd").unwrap();
    assert!(sdd.half);
    assert_eq!(labels(sdd), ["Destroy ALP-Archive"]);
    // ALP-OS on another disk: restored as ever.
    let c = cards_for(&d, Page::FullArchive, Some("sdb"));
    assert_eq!(c.old_archives[0].buttons.len(), 2);
    assert!(!c.old_archives[0].half);
    // Not even a button left: greyed, with why.
    let o = &mut d[4].offers["full_archive"]["actions"];
    o.as_array_mut().unwrap().retain(|a| a["do"] == "restore");
    let c = cards_for(&d, Page::FullArchive, Some("sda"));
    assert!(
        c.locked
            .iter()
            .any(|c| c.disk == "sdd" && c.locked.is_some())
    );
}

/// An old archive on a disk inside the computer, as alp-installer offers
/// it for ALP-OS.
#[test]
fn an_old_archive_can_make_room_for_alp_os() {
    let mut d = home();
    d[4].offers["full_system"] = json!({"show": "pick", "group": "old_archives",
        "actions": [{"do": "destroy", "confirm": ["popup", "stop", "last_chance"]}]});
    let c = cards_for(&d, Page::FullSystem, None);
    let old = &c.old_archives[0];
    assert_eq!(labels(old), ["Destroy ALP-Archive and install ALP-OS"]);
    assert!(old.buttons[0].deletes());
    let action = &old.buttons[0].action;
    assert!(crate::delete_wizard::Wizard::from_offer(action, &old.title).is_some());
    let p = picked(Page::FullSystem, "sdd", action).unwrap();
    assert_eq!(
        (p.system.as_deref(), p.destroy.as_deref()),
        (Some("sdd"), Some("sdd"))
    );
    assert_eq!((p.data, p.delete_os), (None, None));
}

#[test]
fn second_disk_other_internal_disks_the_empty_ones_first() {
    let mut d = home();
    // Another empty hard disk, and an empty USB stick (never offered).
    let mut extra = d[1].clone();
    extra.name = "sde".into();
    let mut usb = d[1].clone();
    usb.name = "sdf".into();
    usb.kind = "usb".into();
    // On USB and not known as a hard disk or SSD: not offered either.
    let mut unknown = d[1].clone();
    unknown.name = "sdg".into();
    unknown.usb = true;
    d.push(unknown);
    // A USB hard disk or SSD is.
    let mut outside = usb.clone();
    outside.name = "sdh".into();
    outside.usb = true;
    outside.usb_drive = true;
    d.push(extra);
    d.push(usb);
    d.push(outside);
    let names = |v: Vec<Card>| v.into_iter().map(|c| c.disk).collect::<Vec<_>>();
    let full = ["sdh", "nvme0n1", "sdb", "sdd"];
    let and = |first: &'static str| [&[first][..], &full].concat();
    assert_eq!(names(second_disks(&d, "sda", None)), and("sde"));
    assert_eq!(names(second_disks(&d, "sde", None)), and("sda"));
    // Beside a stick as the first disk there is no second one.
    assert!(second_disks(&d, "sdf", None).is_empty());
    // Never the disk for ALP-OS.
    assert_eq!(names(second_disks(&d, "sde", Some("sda"))), full);
    assert_eq!(
        names(second_disks(&d, "sde", Some("nvme0n1"))),
        ["sda", "sdh", "sdb", "sdd"]
    );
    let all = second_disks(&d, "sda", None);
    assert!(all[0].chips == [Chip::Empty] && !all[0].buttons[0].deletes());
    // One that is not empty has only the button that deletes, and that
    // one opens the wizard: an old archive is not restored here.
    for c in &all[2..] {
        assert_eq!(c.buttons.len(), 1, "{}", c.disk);
        assert!(c.buttons[0].deletes(), "{}", c.disk);
        let action = &c.buttons[0].action;
        assert!(crate::delete_wizard::Wizard::from_offer(action, &c.title).is_some());
    }
}

#[test]
fn picks_name_only_the_confirmed_os_disk() {
    let wiz = json!(["popup", "stop", "last_chance"]);
    let win = json!({"do": "delete", "loss": "windows", "confirm": wiz});
    let p = picked(Page::FullSystem, "nvme0n1", &win).unwrap();
    assert_eq!(p.system.as_deref(), Some("nvme0n1"));
    assert_eq!(p.delete_os.as_deref(), Some("nvme0n1"));
    // Deleting files is no OS delete.
    let files = json!({"do": "delete", "loss": "files", "confirm": wiz});
    let p = picked(Page::FullArchive, "sdb", &files).unwrap();
    assert_eq!((p.data.as_deref(), p.delete_os), (Some("sdb"), None));
    let p = picked(Page::FullArchive, "sdb", &win).unwrap();
    assert_eq!(p.data.as_deref(), Some("sdb"));
    assert_eq!(p.delete_os.as_deref(), Some("sdb"));
    let p = picked(Page::LiveArchive, "nvme0n1", &win).unwrap();
    assert_eq!(p.delete_os.as_deref(), Some("nvme0n1"));
    let p = picked(Page::FullArchive, "sdd", &json!({"do": "restore"})).unwrap();
    assert_eq!((p.reopen.as_deref(), p.data), (Some("sdd"), None));
    // Destroying: the new archive is made on that very disk.
    let p = picked(Page::FullArchive, "sdd", &json!({"do": "destroy"})).unwrap();
    assert_eq!((p.data.as_deref(), p.reopen), (Some("sdd"), None));
    assert_eq!(p.destroy.as_deref(), Some("sdd"));
    for page in [Page::Restore, Page::Portable] {
        assert!(picked(page, "sdd", &json!({"do": "destroy"})).is_none());
    }
    assert!(picked(Page::Portable, "sdb", &json!({"do": "folder"})).is_none());
    assert!(picked(Page::FullSystem, "sdd", &json!({"do": "restore"})).is_none());
}

#[test]
fn a_reader_without_a_card_has_no_size() {
    let mut d = home();
    for page in ["full_system", "full_archive"] {
        d[1].offers[page] = json!({"show": "locked", "why": "no_medium"});
    }
    let c = card(&d[1], Page::FullSystem);
    assert_eq!((c.size.as_str(), c.drive.icon()), ("", "alp:sd"));
    assert!(!card(&d[2], Page::FullSystem).size.is_empty());
}

#[test]
fn the_open_archive_is_named_where_it_is() {
    let mut d = home();
    d[1].offers["full_system"] = json!({"show": "locked", "why": "this_archive"});
    for (internal, inside) in [(false, false), (true, true)] {
        d[1].internal = Some(internal);
        let c = cards_for(&d, Page::FullSystem, None);
        assert!(c.keeps_archive());
        assert_eq!(c.keeps_archive_inside(), inside);
    }
}
