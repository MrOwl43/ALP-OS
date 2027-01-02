use super::*;
use crate::delete_wizard::Wizard;

pub(super) fn t() -> Texts {
    Texts::from_json(include_str!("../../../../ui/live/i18n/en.json")).unwrap()
}

/// alp-installer's home fixture, with every disk of it on the stick's page.
pub(super) fn home() -> Vec<Disk> {
    let mut l = disk_cards::sample();
    for d in &mut l {
        if d.name != "nvme0n1" && d.offers["live_archive"].is_null() {
            d.offers["live_archive"] = d.offers["full_archive"].clone();
        }
    }
    l
}

/// The home with the archive that is open on sda.
pub(super) fn with_own() -> Vec<Disk> {
    let mut l = home();
    for d in l.iter_mut().filter(|d| d.name == "sda") {
        d.own = true;
        d.usable = false;
        let locked = json!({"show": "locked", "why": "this_archive"});
        d.offers = json!({"full_system": locked, "full_archive": locked, "live_archive": locked});
    }
    l
}

fn advice(list: &[(&str, &str, &str)]) -> Value {
    let all: Vec<Value> = list
        .iter()
        .map(|(way, s, a)| json!({"way": way, "system": s, "archive": a}))
        .collect();
    json!({"advice": {"main": all, "small": null}})
}

pub(super) fn laptop() -> Value {
    advice(&[
        ("internal", "sdc", "nvme0n1"),
        ("full", "nvme0n1", "sda"),
        ("live", "sdc", "sda"),
    ])
}

pub(super) fn full(system: &str, archive: &str) -> Plan {
    Plan::of(Os::Disk(system.into()), archive)
}

/// Every warning gone through.
fn agree_all(disks: &[Disk], p: &Plan) -> Agreed {
    let mut a = Agreed::default();
    while let Some(ask) = ask_for(disks, p, &a) {
        a.add(&ask);
    }
    a
}

#[test]
fn a_computer_with_windows_keeps_it_and_one_without_becomes_the_archive() {
    let mut l = home();
    let f = fits(&l, &laptop());
    assert_eq!((f.recommended(), f.run()), (Use::Keep, Run::Stick));
    assert_eq!(f.os, Some("Windows"));
    assert_eq!(
        f.plan(Use::Keep, Run::Stick),
        Some(Plan::of(Os::Stick, "sda"))
    );
    assert_eq!(
        f.plan(Use::Archive, Run::Inside),
        Some(full("nvme0n1", "sda"))
    );

    let empty = json!({"show": "pick", "group": "disks", "actions": [{"do": "use"}]});
    for page in ["full_system", "full_archive", "live_archive"] {
        l[0].offers[page] = empty.clone();
    }
    l[0].offers["portable"] = Value::Null;
    (l[0].can_be_system, l[0].can_be_data) = (true, true);
    let f = fits(&l, &laptop());
    assert_eq!((f.recommended(), f.os), (Use::Archive, None));
    // A hard disk inside: ALP-OS goes on it.
    l[0].kind = "hdd".into();
    assert_eq!(fits(&l, &laptop()).run(), Run::Inside);
}

#[test]
fn without_a_disk_that_fits_the_person_picks_from_the_list() {
    let l = home();
    let f = fits(&l, &advice(&[("internal", "sdc", "nvme0n1")]));
    assert_eq!(f.plan(Use::Keep, Run::Stick), None);
    assert_eq!(f.plan(Use::Archive, Run::Inside), None);
    // Advice about a disk alpd does not offer is no answer.
    let f = fits(&l, &advice(&[("full", "nvme0n1", "sdc")]));
    assert_eq!(f.plan(Use::Archive, Run::Inside), None);
    let f = fits(&[], &Value::Null);
    assert!(!f.inside);
    assert_eq!((f.recommended(), f.run()), (Use::Keep, Run::Inside));
}

#[test]
fn your_setup_says_what_is_deleted_and_asks_one_disk_after_the_other() {
    let (t, l) = (t(), home());
    let p = full("nvme0n1", "sdb");
    let mut agreed = Agreed::default();
    let y = yours(&t, &l, &p, &agreed).unwrap();
    let s = y.system.as_ref().unwrap();
    assert_eq!(
        (s.name.as_str(), s.line.as_str()),
        ("Internal disk (Windows)", "SSD \u{b7} 512 GB")
    );
    assert_eq!(s.loss.unwrap().chip(&t), "Windows will be deleted.");
    let mac = Loss::Os(System::MacOs);
    assert_eq!(mac.chip(&t), "macOS will be deleted.");
    assert_eq!(Loss::AlpOs.chip(&t), "The old ALP-OS will be deleted.");
    let other = Loss::Os(System::Other);
    assert_eq!(other.will(&t), "The operating system will be deleted");
    assert_eq!(
        y.archive.loss.unwrap().chip(&t),
        "Everything on it will be deleted."
    );
    assert_eq!(y.go, "Delete Windows and install ALP-OS");
    assert_eq!(y.why, "If everything is right, press the red button.");
    assert_eq!(
        y.note,
        Some((false, "Nothing is deleted before the last step.".into()))
    );
    agreed.add(&y.ask.unwrap());
    let y = yours(&t, &l, &p, &agreed).unwrap();
    assert_eq!(y.go, "Delete the files and use this disk");
    agreed.add(&y.ask.unwrap());
    let y = yours(&t, &l, &p, &agreed).unwrap();
    assert_eq!((y.go.as_str(), y.ask), ("Continue", None));
    let gone: Vec<String> = gone(&t, &l, &p).iter().map(|g| g.what(&t)).collect();
    assert_eq!(
        gone,
        [
            "Windows and all files on the internal disk (512 GB)",
            "all files on the WD Elements (4 TB)"
        ]
    );
}

#[test]
fn from_the_stick_windows_stays_as_it_is() {
    let (t, l) = (t(), home());
    let y = yours(&t, &l, &Plan::of(Os::Stick, "sda"), &Agreed::default()).unwrap();
    assert_eq!((y.system, y.ask, y.second), (None, None, None));
    assert_eq!(
        (y.stick.name.as_str(), y.stick.line.as_str()),
        ("SanDisk", "USB \u{b7} 32 GB")
    );
    assert_eq!(y.note, Some((true, "Windows stays as it is.".into())));
    // A stick that is not among the disks.
    let other: Vec<Disk> = l.iter().filter(|d| !start_stick(d)).cloned().collect();
    let y = yours(&t, &other, &Plan::of(Os::Stick, "sda"), &Agreed::default()).unwrap();
    assert_eq!(
        (y.stick.name.as_str(), y.stick.line.as_str()),
        ("ALP-OS USB stick", "")
    );
    let y = yours(&t, &l, &Plan::of(Os::Stick, "sdd"), &Agreed::default()).unwrap();
    assert_eq!(y.go, "Delete the old ALP-Archive and use this disk");
    // The computer's own disk for the archive.
    let y = yours(&t, &l, &Plan::of(Os::Stick, "nvme0n1"), &Agreed::default()).unwrap();
    assert_eq!(y.go, "Delete Windows and use this disk");
}

#[test]
fn a_yes_is_only_for_the_disk_it_was_given_for() {
    let mut l = home();
    let p = full("nvme0n1", "sdb");
    let mut agreed = agree_all(&l, &p);
    assert_eq!(ask_for(&l, &p, &agreed), None);
    // Another disk in its place.
    let i = l.iter().position(|d| d.name == "sdb").unwrap();
    l[i].plugged = "99".into();
    assert_eq!(ask_for(&l, &p, &agreed).unwrap().card.disk, "sdb");
    agreed.keep(&l, &p);
    l[i].plugged = "3".into();
    assert_eq!(
        ask_for(&l, &p, &agreed).unwrap().card.disk,
        "sdb",
        "a yes that went does not come back"
    );
    // A disk that leaves the plan takes its yes with it.
    let mut agreed = agree_all(&l, &p);
    agreed.keep(&l, &full("nvme0n1", "sda"));
    assert_eq!(ask_for(&l, &p, &agreed).unwrap().card.disk, "sdb");
}

#[test]
fn the_warning_pages_are_the_ones_alpd_sent() {
    let l = home();
    let ask = ask_for(&l, &full("nvme0n1", "sda"), &Agreed::default()).unwrap();
    assert_eq!(
        (ask.what, ask.loss),
        (For::System, Loss::Os(System::Windows))
    );
    assert!(Wizard::from_offer(&ask.action, "x").is_some());
}

#[test]
fn a_warning_names_the_disk_as_its_card_does_with_the_size() {
    let (t, l) = (t(), home());
    let mut warned = 0;
    for plan in [full("nvme0n1", "sda"), full("nvme0n1", "sdb")] {
        for (_, mut c) in places(&l, &plan) {
            let d = l.iter().find(|d| d.name == c.disk).unwrap();
            let page = named(&t, &l, d);
            name_card(&t, &l, &mut c);
            assert_eq!(c.title, page.short);
            assert_eq!(c.said, page.whole);
            assert!(c.said.contains(&d.size), "{}", c.said);
            if let Some(w) = Wizard::from_offer(&c.buttons[0].action, &c.said) {
                assert!(w.what().ends_with(&c.said), "{}", w.what());
                warned += 1;
            }
        }
    }
    assert!(warned > 2, "{warned}");
}

#[test]
fn what_is_on_a_second_disk_is_said_in_one_way() {
    let t = t();
    let says = |loss: Loss| loss.holds(&t);
    assert_eq!(says(Loss::Os(System::Windows)).unwrap(), "Windows");
    assert_eq!(says(Loss::Os(System::MacOs)).unwrap(), "macOS");
    assert_eq!(says(Loss::Archive).unwrap(), "An old ALP-Archive");
    assert_eq!(says(Loss::Files), None);
}

#[test]
fn a_second_disk_stands_beside_the_first() {
    let (t, mut l) = (t(), home());
    for d in &mut l {
        d.usb_drive = d.name == "sda" || d.name == "sdb";
    }
    let mut p = full("nvme0n1", "sda");
    let y = yours(&t, &l, &p, &Agreed::default()).unwrap();
    assert_eq!(y.second.as_deref(), Some("+ Add a second hard disk"));
    p.second = Some(("sdb".into(), false));
    let y = yours(&t, &l, &p, &Agreed::default()).unwrap();
    assert_eq!(y.second.as_deref(), Some("Change the second hard disk"));
    assert_eq!(
        y.archive.line,
        "HDD \u{b7} 1 TB and WD Elements, 4 TB (second copy)"
    );
    let agreed = agree_all(&l, &p);
    assert_eq!(ask_for(&l, &p, &agreed), None);
    let body = full_body(&l, &p).unwrap();
    assert_eq!(body["data"], json!(["sda", "sdb"]));
    assert!(body["space"].is_null());
    p.second = Some(("sdb".into(), true));
    assert_eq!(full_body(&l, &p).unwrap()["space"], "all");
    // Never one that the page does not offer.
    p.second = Some(("sdc".into(), false));
    assert_eq!(yours(&t, &l, &p, &Agreed::default()), None);
    assert_eq!(full_body(&l, &p), None);
}

#[test]
fn manual_shows_every_disk_twice_with_what_it_deletes() {
    let (t, l) = (t(), home());
    let m = Manual::default();
    let show = |slot| -> Vec<(String, Mark, bool)> {
        m.rows(&t, &l, slot)
            .into_iter()
            .map(|r| (r.name, r.mark, r.enabled))
            .collect()
    };
    let green = |s: &str| Mark::Green(s.into());
    let red = |s: &str| Mark::Red(s.into());
    assert_eq!(
        show(Slot::Archive),
        [
            (
                "ALP-OS USB stick".into(),
                Mark::Plain("In use by ALP-OS".into()),
                false
            ),
            ("Internal disk".into(), red("Deletes Windows"), true),
            ("Toshiba Canvio".into(), green("Empty"), true),
            ("WD Elements".into(), red("Deletes its files"), true),
            (
                "Seagate Backup".into(),
                red("Deletes an old ALP-Archive"),
                true
            ),
        ]
    );
    let first = show(Slot::System);
    assert_eq!(
        first[0],
        ("ALP-OS USB stick".into(), green("Deletes nothing"), true)
    );
    assert_eq!(
        first[1],
        ("Internal disk".into(), red("Deletes Windows"), true)
    );
    // alpd does not offer this one for ALP-OS: it stays, and says why.
    assert_eq!(
        first[3],
        (
            "WD Elements".into(),
            Mark::Off("Only for disk 2".into()),
            false
        )
    );
    assert_eq!(
        m.rows(&t, &l, Slot::System)[0].line,
        "USB \u{b7} 32 GB",
        "the stick's own size"
    );
}

#[test]
fn a_disk_chosen_twice_changes_places() {
    let l = home();
    let mut m = Manual::default();
    m.pick(&l, Slot::System, Some("nvme0n1"));
    m.pick(&l, Slot::Archive, Some("sda"));
    assert_eq!(m.plan(), Some(full("nvme0n1", "sda")));
    m.pick(&l, Slot::Archive, Some("nvme0n1"));
    assert_eq!(m.plan(), Some(full("sda", "nvme0n1")));
    // The stick cannot take the archive's place.
    let mut m = Manual::default();
    m.pick(&l, Slot::System, None);
    m.pick(&l, Slot::Archive, Some("sda"));
    assert_eq!(m.plan(), Some(Plan::of(Os::Stick, "sda")));
    m.pick(&l, Slot::System, Some("sda"));
    assert_eq!((m.archive.as_ref(), m.plan()), (None, None));
    m.pick(&l, Slot::Archive, None);
    assert_eq!(m.archive, None, "the stick never keeps the archive");
}

#[test]
fn a_refresh_takes_away_a_disk_that_went() {
    let mut l = home();
    let mut m = Manual::default();
    m.pick(&l, Slot::System, Some("nvme0n1"));
    m.pick(&l, Slot::Archive, Some("sda"));
    l.retain(|d| d.name != "sda");
    m.only_possible(&l, Slot::System);
    assert_eq!(m.system, Some(Os::Disk("nvme0n1".into())));
    assert_eq!(m.archive, None);
}

#[test]
fn the_sticks_setup_gets_its_pick() {
    let l = home();
    let p = stick_pick(&l, &Plan::of(Os::Stick, "nvme0n1")).unwrap();
    assert!(p.internal && p.delete_os == ["nvme0n1"]);
    let p = stick_pick(&l, &Plan::of(Os::Stick, "sdd")).unwrap();
    assert!(!p.internal && !p.reopen && p.destroy == ["sdd"]);
    assert!(stick_pick(&l, &full("nvme0n1", "sda")).is_none());
    assert_eq!(full_body(&l, &Plan::of(Os::Stick, "sda")), None);
}

/// R06-2: an installation never opens an old archive again, encrypted or
/// not. It is restored with ALP-OS on the stick, where its secret is asked
/// for and every disk of it is found before anything starts.
#[test]
fn an_installation_never_opens_an_old_archive() {
    for encrypted in [false, true] {
        let mut l = home();
        let i = l.iter().position(|d| d.name == "sdd").unwrap();
        l[i].old_encrypted = encrypted;
        for system in ["nvme0n1", "sda"] {
            let body = full_body(&l, &full(system, "sdd")).unwrap();
            assert_eq!(body["destroy_archive"], json!(["sdd"]));
            assert!(body.get("reopen").is_none());
        }
        let restore = json!({"do": "restore"});
        let way = disk_cards::StickWay::Restore;
        let p = disk_cards::stick_pick(&l, way, "sdd", &restore).unwrap();
        assert_eq!(p.encrypted, encrypted);
        let body = disk_cards::stick_plan_body(&p);
        assert_eq!(
            (&body["system"], &body["keep_running"]),
            (&Value::Null, &json!(true))
        );
    }
}

#[test]
fn an_installation_is_checked_with_alpds_plan() {
    let l = home();
    let p = full("nvme0n1", "sdb");
    assert_eq!(
        full_body(&l, &p).unwrap(),
        json!({"system": "nvme0n1", "data": ["sdb"], "delete_os": ["nvme0n1"]})
    );
    let erase = |d: &Disk, c: Vec<String>| {
        json!({"name": d.name, "model": d.model, "size": d.size,
            "size_bytes": d.size_bytes, "plugged": d.plugged, "contents": c})
    };
    let one = |name: &str| l.iter().find(|d| d.name == name).unwrap();
    let system = erase(one("nvme0n1"), vec!["ntfs \"Windows\" (511 GB)".into()]);
    let data = erase(one("sdb"), one("sdb").contents.clone());
    let answer = |e: Value| install::plan(&json!({"erases": e, "confirm_token": "t"}));
    let all = answer(json!([system, data]));
    let agreed = agree_all(&l, &p);
    assert_eq!(
        full_checked(&l, &p, &agreed, &all),
        Some(vec!["nvme0n1".into(), "sdb".into()])
    );
    // Not before every warning was gone through.
    let mut half = Agreed::default();
    half.add(&ask_for(&l, &p, &half).unwrap());
    assert_eq!(full_checked(&l, &p, &half, &all), None);
    // Something else than the pages showed.
    let other = answer(json!([system]));
    assert_eq!(full_checked(&l, &p, &agreed, &other), None);
    // R06-5: the twin of a disk, plugged in while the warnings were read.
    let mut twin = one("sdb").clone();
    twin.plugged = "99".into();
    let twin = erase(&twin, twin.contents.clone());
    let swapped = answer(json!([system, twin]));
    assert_eq!(full_checked(&l, &p, &agreed, &swapped), None);
    let new = erase(one("sdb"), vec!["ext4 \"new\" (4 TB)".into()]);
    assert_eq!(
        full_checked(&l, &p, &agreed, &answer(json!([system, new]))),
        None
    );
    // A second disk keeps a copy, or adds space: as it was chosen.
    let three = |profile: &str| {
        let second = erase(one("sda"), one("sda").contents.clone());
        install::plan(
            &json!({"erases": [system, data, second], "confirm_token": "t",
            "pool": {"data_profile": profile}}),
        )
    };
    let copy = Plan {
        second: Some(("sda".into(), false)),
        ..p
    };
    let agreed = agree_all(&l, &copy);
    assert!(full_checked(&l, &copy, &agreed, &three("raid1")).is_some());
    assert!(full_checked(&l, &copy, &agreed, &three("single")).is_none());
}

/// G41: the warnings and the plan are about the disk for ALP-OS only.
#[test]
fn an_open_archive_comes_along_untouched() {
    use super::spots::spots;
    let (t, mut l) = (t(), with_own());
    let p = Plan::keeping(&l, "nvme0n1").unwrap();
    let y = yours(&t, &l, &p, &Agreed::default()).unwrap();
    assert!(y.archive.stays && y.archive.loss.is_none() && y.second.is_none());
    assert!(y.archive.line.ends_with("\u{b7} Nothing is deleted"));
    let g: Vec<String> = gone(&t, &l, &p).into_iter().map(|g| g.disk).collect();
    assert_eq!(g, ["nvme0n1"]);
    assert_eq!(
        full_body(&l, &p).unwrap(),
        json!({"system": "nvme0n1", "keep_archive": true, "delete_os": ["nvme0n1"]})
    );
    let s = spots(&t, &l, &p).unwrap();
    assert_eq!((s.archive.disk.as_str(), s.archive_loss()), ("sda", None));
    assert_eq!(s.kept, Some(Vec::new()));

    let d = l.iter().find(|d| d.name == "nvme0n1").unwrap().clone();
    let answer = |reopen: &[&str]| {
        install::plan(&json!({"confirm_token": "t", "reopen": reopen, "erases": [
            {"name": d.name, "model": d.model, "size": d.size, "size_bytes": d.size_bytes,
             "plugged": d.plugged, "contents": ["ntfs \"Windows\" (511 GB)"]}]}))
    };
    let agreed = agree_all(&l, &p);
    let yes = Some(vec!["nvme0n1".to_string()]);
    assert_eq!(full_checked(&l, &p, &agreed, &answer(&["sda"])), yes);
    assert_eq!(
        full_checked(&l, &p, &Agreed::default(), &answer(&["sda"])),
        None
    );
    // Without the archive, or with a disk the page did not show.
    assert_eq!(full_checked(&l, &p, &agreed, &answer(&[])), None);
    assert_eq!(
        full_checked(&l, &p, &agreed, &answer(&["sda", "sdb"])),
        None
    );

    // ALP-OS never goes on a disk of the archive, and an archive of two
    // disks names both.
    assert!(!possible(&l, &Plan::keeping(&l, "sda").unwrap()));
    l.iter_mut().find(|d| d.name == "sdb").unwrap().own = true;
    let y = yours(&t, &l, &p, &agreed).unwrap();
    let other = l.iter().find(|d| d.name == "sdb").unwrap();
    assert!(y.archive.line.contains(&named(&t, &l, other).said));
    assert!(full_checked(&l, &p, &agreed, &answer(&["sdb", "sda"])).is_some());
    assert_eq!(full_checked(&l, &p, &agreed, &answer(&["sda"])), None);
    assert!(Plan::keeping(&home(), "nvme0n1").is_none());
}

#[test]
fn the_pages_after_it_know_the_disks_of_an_answer() {
    use super::spots::spots;
    let (t, l) = (t(), home());
    let s = spots(&t, &l, &full("nvme0n1", "sda")).unwrap();
    let os = s.system.as_ref().unwrap();
    assert_eq!(
        (os.name.as_str(), os.loss),
        ("Internal disk", Some(Loss::Os(System::Windows)))
    );
    assert!(s.has("sda") && s.has("nvme0n1") && !s.has("sdc"));
    assert_eq!(s.gone[0].model, l[0].model);
    assert_eq!(
        s.strip(&t),
        format!("{} \u{b7} {}", s.archive.name, s.archive.size)
    );
    assert!(!s.stick.is_empty());
    assert_eq!(s.archive_loss(), None);

    // Two disks: what each is for, and what the second one loses.
    let p = Plan {
        second: Some(("sdb".into(), false)),
        ..full("nvme0n1", "sda")
    };
    let s = spots(&t, &l, &p).unwrap();
    assert!(s.archive_line(&t).ends_with("(second copy)"));
    assert_eq!(s.archive_loss(), Some(Loss::Files));
    assert_eq!(s.gone.len(), 2);
}

/// Two disks of one model and size: every place that names one of them
/// says which (a wrong one would be deleted).
#[test]
fn two_equal_disks_are_told_apart_in_every_list() {
    let t = t();
    let mut raw = by_serial();
    let disks = crate::model::install::disks(&raw);
    let one = named(&t, &disks, &disks[0]);
    assert_eq!(one.said, "WD Elements (4 TB, serial \u{2026}\u{2060}22A9)");
    let c = disk_cards::cards(&disks, disk_cards::Page::LiveArchive);
    let lines: Vec<_> = c.disks.iter().map(kind_and_size).collect();
    assert_eq!(
        lines,
        [
            "HDD \u{b7} 4 TB, serial \u{2026}\u{2060}22A9",
            "HDD \u{b7} 4 TB, serial \u{2026}\u{2060}1111"
        ]
    );
    // No second one like it: the size alone.
    raw["disks"][0]["serial_end"] = json!("");
    let disks = crate::model::install::disks(&raw);
    assert_eq!(named(&t, &disks, &disks[0]).said, "WD Elements (4 TB)");
}

fn by_serial() -> Value {
    let disk = |name: &str, end: &str| {
        json!({"name": name, "model": "WD Elements", "size": "4 TB", "size_bytes": 4_000_000_000_000u64,
            "transport": "usb", "kind": "usb", "usb_drive": true, "usb_turns": true, "usable": true,
            "internal": false, "roles": ["data"], "contents": [], "plugged": name, "serial_end": end,
            "offers": {"live_archive": {"show": "pick", "group": "disks", "actions": [{"do": "use"}]}}})
    };
    json!({"disks": [disk("sda", "22A9"), disk("sdb", "1111")]})
}
