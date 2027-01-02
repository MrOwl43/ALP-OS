// SPDX-License-Identifier: AGPL-3.0-or-later
//! The page "Ready to set up." (demo 0.70 `summary`): what Continue
//! deletes, and every answer on a line of its own. A press on a line opens
//! its question again.

use crate::i18n::{Texts, escaped};
use crate::pictures::Computer;
use crate::plan_view::spots::Spots;
use crate::start::Net;

/// The question a line opens again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Network,
    Zone,
    /// Where ALP-OS runs.
    Way,
    System,
    Archive,
    Lock,
    Password,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tag {
    /// Deleted by Continue.
    Red,
    /// Still to be done or looked at.
    Yellow,
    Green,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub change: Change,
    pub icon: &'static str,
    pub name: String,
    pub value: String,
    pub tag: Option<(Tag, String)>,
    pub tick: bool,
    /// Can still be changed.
    pub open: bool,
}

/// What is known when the page shows.
pub struct Facts<'a> {
    /// `None`: the archive's disks were prepared before this ALP-OS started.
    pub spots: Option<&'a Spots>,
    pub net: &'a Net,
    /// "Portugal, Lisbon · English".
    pub zone: String,
    /// The time zone was looked at; else the line asks for it.
    pub zone_seen: bool,
    pub encrypt: bool,
    /// The password is saved already, and with it the protection.
    pub saved: bool,
    pub computer: Computer,
}

/// "Continue deletes <b>Windows …</b> and <b>all files …</b>.", as markup.
pub fn warning(t: &Texts, s: &Spots) -> Option<String> {
    if s.gone.is_empty() {
        return None;
    }
    let what: Vec<String> = s
        .gone
        .iter()
        .map(|g| format!("<b>{}</b>", escaped(&g.what(t))))
        .collect();
    let last = what.len() - 1;
    let all = match last {
        0 => what[0].clone(),
        _ => t.fill(
            "summary.and",
            &[("a", &what[..last].join(", ")), ("b", &what[last])],
        ),
    };
    Some(t.fill("summary.deletes", &[("what", &all)]))
}

fn line(t: &Texts, change: Change, icon: &'static str, key: &str, value: String) -> Line {
    Line {
        change,
        icon,
        name: t.t(key),
        value,
        tag: None,
        tick: true,
        open: true,
    }
}

pub fn lines(t: &Texts, f: &Facts) -> Vec<Line> {
    let net = match f.net {
        Net::Cable => t.t("summary.net.cable"),
        Net::Wifi(name) => name.clone(),
        Net::Waiting | Net::None { .. } => t.t("summary.net.none"),
    };
    let online = matches!(f.net, Net::Cable | Net::Wifi(_));
    let wifi = match f.net {
        Net::Cable => "alp:cable",
        _ => "alp:wifi",
    };
    let (lock_icon, lock) = match f.encrypt {
        true => ("alp:lockC", "summary.encrypted"),
        false => ("alp:lockO", "summary.open"),
    };
    let mut all = vec![
        Line {
            tag: (!online).then(|| (Tag::Yellow, t.t("summary.net.off"))),
            tick: online,
            ..line(t, Change::Network, wifi, "summary.net", net)
        },
        Line {
            tag: (!f.zone_seen).then(|| (Tag::Yellow, t.t("summary.zone.look"))),
            tick: f.zone_seen,
            ..line(t, Change::Zone, "alp:globe", "summary.zone", f.zone.clone())
        },
    ];
    if let Some(s) = f.spots {
        all.extend(disk_lines(t, s, f.computer));
    }
    all.push(Line {
        open: !f.saved && f.spots.is_some(),
        tag: f.encrypt.then(|| (Tag::Yellow, t.t("summary.words.next"))),
        tick: !f.encrypt,
        ..line(t, Change::Lock, lock_icon, "summary.protection", t.t(lock))
    });
    all.push(Line {
        open: !f.saved,
        ..line(
            t,
            Change::Password,
            "alp:pwd",
            "summary.password",
            t.t("summary.password.set"),
        )
    });
    all
}

/// Where ALP-OS runs, and the disks.
fn disk_lines(t: &Texts, s: &Spots, computer: Computer) -> Vec<Line> {
    let red = |l: crate::plan_view::Loss| (Tag::Red, l.will(t));
    let way = match s.system {
        None => "summary.way.stick",
        Some(_) => "summary.way.full",
    };
    let icon = match computer {
        Computer::Laptop => "alp:laptop",
        Computer::Desktop => "alp:display",
    };
    let system = match &s.system {
        Some(d) => Line {
            tag: Some(d.loss.map_or_else(|| empty(t), red)),
            ..line(
                t,
                Change::System,
                d.drive.icon(),
                "summary.osdisk",
                d.line(),
            )
        },
        None => {
            let value = match s.stick.is_empty() {
                false => t.fill("summary.stick.named", &[("name", &s.stick)]),
                true => t.t("summary.stick"),
            };
            line(t, Change::Way, "alp:usb", "summary.osdisk", value)
        }
    };
    let untouched = || match s.kept {
        Some(_) => (Tag::Green, t.t("plan.kept")),
        None => empty(t),
    };
    let archive = Line {
        tag: Some(s.archive_loss().map_or_else(untouched, red)),
        ..line(
            t,
            Change::Archive,
            s.archive.drive.icon(),
            "summary.photos",
            s.archive_line(t),
        )
    };
    vec![
        line(t, Change::Way, icon, "summary.system", t.t(way)),
        system,
        archive,
    ]
}

/// Only what happens to the disks, for an installation from Settings: its
/// lines are read, not changed.
pub fn disks(t: &Texts, s: &Spots, computer: Computer) -> Vec<Line> {
    let mut all = disk_lines(t, s, computer);
    for l in &mut all {
        l.open = false;
    }
    all
}

fn empty(t: &Texts) -> (Tag, String) {
    (Tag::Green, t.t("summary.empty"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drive_icons::{Drive, Kind, System};
    use crate::plan_view::spots::Spot;
    use crate::plan_view::{Gone, Loss};

    fn t() -> Texts {
        Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap()
    }

    fn spot(name: &str, size: &str, loss: Option<Loss>) -> Spot {
        Spot {
            disk: name.into(),
            drive: Drive::new(Kind::Ssd, false),
            name: name.into(),
            size: size.into(),
            loss,
        }
    }

    fn gone(loss: Loss, name: &str) -> Gone {
        Gone {
            disk: "x".into(),
            model: String::new(),
            loss,
            name: name.into(),
        }
    }

    fn full() -> Spots {
        Spots {
            stick: "SanDisk Cruzer".into(),
            system: Some(spot(
                "Internal disk",
                "512 GB",
                Some(Loss::Os(System::Windows)),
            )),
            archive: spot("WD Elements", "4 TB", Some(Loss::Files)),
            second: None,
            kept: None,
            gone: vec![
                gone(Loss::Os(System::Windows), "internal disk (512 GB)"),
                gone(Loss::Files, "WD <Elements> (4 TB)"),
            ],
        }
    }

    fn of(s: &Spots, net: &Net, saved: bool) -> Vec<(String, String, String, bool)> {
        let f = Facts {
            spots: Some(s),
            net,
            zone: "Portugal, Lisbon \u{b7} English".into(),
            zone_seen: true,
            encrypt: false,
            saved,
            computer: Computer::Laptop,
        };
        lines(&t(), &f)
            .into_iter()
            .map(|l| {
                let tag = l.tag.map(|(_, w)| w).unwrap_or_default();
                (l.name, l.value, tag, l.open)
            })
            .collect()
    }

    #[test]
    fn an_installation_says_what_both_disks_lose() {
        let s = full();
        let w = warning(&t(), &s).unwrap();
        assert_eq!(
            w,
            "Continue deletes <b>Windows and all files on the internal disk (512 GB)</b> and \
             <b>all files on the WD &lt;Elements&gt; (4 TB)</b>."
        );
        let rows = of(&s, &Net::Waiting, false);
        let row = |i: usize| {
            let (a, b, c, _) = &rows[i];
            (a.as_str(), b.as_str(), c.as_str())
        };
        assert_eq!(row(0), ("Network", "No internet yet", "Not connected"));
        assert_eq!(
            row(2),
            ("ALP-OS goes on", "This computer, full installation", "")
        );
        assert_eq!(
            row(3),
            (
                "ALP-OS disk",
                "Internal disk, 512 GB",
                "Windows will be deleted"
            )
        );
        assert_eq!(
            row(4),
            (
                "ALP-Archive disk",
                "WD Elements, 4 TB",
                "Everything will be deleted"
            )
        );
        assert_eq!(row(5), ("Protection", "Not encrypted", ""));
        assert_eq!(row(6), ("ALP-OS Password", "Set", ""));
    }

    #[test]
    fn from_the_stick_an_empty_disk_loses_nothing() {
        let mut s = full();
        s.system = None;
        s.gone.clear();
        s.archive.loss = None;
        assert_eq!(warning(&t(), &s), None);
        let rows = of(&s, &Net::Wifi("Home".into()), true);
        assert_eq!(rows[0].1, "Home");
        assert_eq!(rows[2].1, "USB stick, Live OS (ALP-Archive)");
        assert_eq!(rows[3].1, "The USB stick (SanDisk Cruzer)");
        assert_eq!(rows[4].2, "Empty disk");
        // The password is saved: it and the protection stay as they are.
        assert_eq!((rows[5].3, rows[6].3), (false, false));
    }

    /// The words are made after this page, so their line is not done yet.
    #[test]
    fn an_encrypted_archive_still_needs_its_recovery_words() {
        let s = full();
        let all = lines(
            &t(),
            &Facts {
                spots: Some(&s),
                net: &Net::Cable,
                zone: String::new(),
                zone_seen: true,
                encrypt: true,
                saved: false,
                computer: Computer::Laptop,
            },
        );
        let l = all.iter().find(|l| l.change == Change::Lock).unwrap();
        assert_eq!(l.tag, Some((Tag::Yellow, "Recovery words next".into())));
        assert!(!l.tick && l.value == "Encrypted");
    }

    #[test]
    fn from_settings_only_the_disks_are_told() {
        let rows = disks(&t(), &full(), Computer::Laptop);
        let names: Vec<&str> = rows.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["ALP-OS goes on", "ALP-OS disk", "ALP-Archive disk"]);
        assert!(rows.iter().all(|l| !l.open));
        // The archive that is open comes along.
        let mut s = full();
        s.archive.loss = None;
        s.kept = Some(vec!["WD Red (4 TB)".into()]);
        let last = disks(&t(), &s, Computer::Laptop).pop().unwrap();
        assert_eq!(last.value, "WD Elements, 4 TB \u{b7} WD Red (4 TB)");
        assert_eq!(last.tag, Some((Tag::Green, "Stays as it is".into())));
    }
}
