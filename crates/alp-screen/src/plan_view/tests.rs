use super::*;
use crate::delete_wizard::Wizard;

fn t() -> Texts {
    Texts::from_json(include_str!("../../../../ui/live/i18n/en.json")).unwrap()
}

/// alp-installer's home fixture, with where each disk is and its exact size.
fn home() -> Vec<Disk> {
    let mut l = disk_cards::sample();
    for (d, n) in l.iter_mut().zip(1..) {
        d.internal = Some(d.name == "nvme0n1");
        d.size_bytes = n * 1_000_000;
        d.plugged = n.to_string();
        if d.name != "nvme0n1" && d.offers["live_archive"].is_null() {
            d.offers["live_archive"] = d.offers["full_archive"].clone();
        }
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

fn laptop() -> Value {
    advice(&[
        ("internal", "sdc", "nvme0n1"),
        ("full", "nvme0n1", "sda"),
        ("live", "sdc", "sda"),
    ])
}

fn full(system: &str, archive: &str) -> Plan {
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
    assert_eq!(y.note, Some((true, "Windows stays as it is.".into())));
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
    assert_eq!((ask.what, ask.loss), (For::System, Loss::Windows));
    assert!(Wizard::from_offer(&ask.action, "x").is_some());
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
    assert!(matches!(first[3].1, Mark::Off(_)) && !first[3].2);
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
            "size_bytes": d.size_bytes, "contents": c})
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
    let new = erase(one("sdb"), vec!["ext4 \"new\" (4 TB)".into()]);
    assert_eq!(
        full_checked(&l, &p, &agreed, &answer(json!([system, new]))),
        None
    );
}
