// SPDX-License-Identifier: AGPL-3.0-or-later
//! The page after an archive disk was chosen (demo 0.28 `scen`): a picture
//! of how this computer works from now on, before the password is asked.
//! It only shows; nothing is sent or changed here.

use alp_screen::i18n::Texts;
use alp_screen::model::install::Disk;
use alp_screen::pictures::{Computer, Picture, Stop};
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

use crate::delete_page::start_picture;
use crate::disk_page;
use crate::style;
use crate::style::motion::{self, On, Stage};

/// How ALP-OS and the archive stand to each other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scenario {
    /// Installed; the archive on the disk of ALP-OS.
    Shared { disk: String },
    /// Installed; the archive on a disk of its own (or two).
    Apart { system: String, data: Vec<String> },
    /// From the stick, the archive on these disks.
    Live { disks: Vec<String> },
    /// From the stick, an old archive comes back from these disks; `lost`:
    /// without one of them, only to look and to copy out.
    Restore { disks: Vec<String>, lost: bool },
}

impl Scenario {
    fn keys(&self) -> [&'static str; 2] {
        match self {
            Scenario::Shared { .. } => ["scene.shared", "scene.shared.d"],
            Scenario::Apart { .. } => ["scene.apart", "scene.apart.d"],
            Scenario::Live { .. } => ["scene.live", "scene.live.d"],
            Scenario::Restore { lost: true, .. } => ["scene.left", "restored.without"],
            Scenario::Restore { .. } => ["scene.restore", "scene.restore.d"],
        }
    }
}

pub struct Page {
    pub group: adw::PreferencesGroup,
    words: gtk4::Label,
    /// The computer that starts from the stick, and the map beside it.
    start: gtk4::Box,
    map: gtk4::Box,
    boot: gtk4::Box,
    stage: Stage,
    disks: gtk4::Box,
}

fn icon(d: Option<&Disk>) -> &'static str {
    let inside = d.is_some_and(|d| d.internal.unwrap_or(!d.usb));
    match (d.map(|d| d.kind.as_str()), inside) {
        _ if d.is_some_and(|d| d.usb_ssd) => "alp:extssd",
        (Some("ssd"), true) => "alp:ssd",
        (Some("ssd"), false) => "alp:extssd",
        (Some("card"), _) => "alp:sd",
        (Some("usb"), _) if d.is_some_and(|d| d.removable) => "alp:usb",
        (_, true) => "alp:hdd",
        (_, false) => "alp:exthdd",
    }
}

/// What these disks are called in a sentence: "drive" when it is not known,
/// or when they are not the same.
fn word(disks: &[Option<&Disk>]) -> &'static str {
    let one = |d: &Option<&Disk>| match d {
        Some(d) if d.usb_ssd => "scene.drive.ssd",
        Some(d) => match d.kind.as_str() {
            "ssd" => "scene.drive.ssd",
            "hdd" => "scene.drive.hdd",
            "card" => "scene.drive.card",
            "usb" if d.removable => "scene.drive.stick",
            _ => "scene.drive.any",
        },
        None => "scene.drive.any",
    };
    let first = disks.first().map_or("scene.drive.any", one);
    if disks.iter().all(|d| one(d) == first) {
        first
    } else {
        "scene.drive.any"
    }
}

pub fn kind(d: Option<&Disk>) -> String {
    match d.map(|d| d.kind.as_str()) {
        _ if d.is_some_and(|d| d.usb_ssd) => "SSD".into(),
        Some("ssd") => "SSD".into(),
        Some("usb" | "card") => "USB".into(),
        _ => "HDD".into(),
    }
}

impl Page {
    pub fn new(t: &Texts) -> Self {
        let card = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(18))
            .css_classes(["scene-card"])
            .build();
        let head = gtk4::Box::builder().spacing(style::px(12)).build();
        head.append(&style::chip("alp:info", style::Tone::Blue, 22));
        let words = style::text("", &["scene-words"], false);
        words.set_max_width_chars(-1);
        words.set_hexpand(true);
        head.append(&words);
        head.add_css_class("scene-head");
        card.append(&head);
        let start = gtk4::Box::builder()
            .spacing(style::px(24))
            .halign(gtk4::Align::Center)
            .build();
        let boot = start_picture(t, On::Page);
        start.append(&boot);
        let map = gtk4::Box::builder().valign(gtk4::Align::Center).build();
        start.append(&map);
        card.append(&start);
        let stage = Stage::new(On::Card, 1.0);
        card.append(&stage.root);
        let disks = gtk4::Box::builder()
            .spacing(style::px(22))
            .halign(gtk4::Align::Center)
            .build();
        card.append(&disks);
        let group = adw::PreferencesGroup::builder().visible(false).build();
        group.add(&card);
        Self {
            group,
            words,
            start,
            map,
            boot,
            stage,
            disks,
        }
    }

    /// The title of the page; the picture and its words are set.
    pub fn show(&self, t: &Texts, s: &Scenario, all: &[Disk]) -> String {
        let find = |n: &str| all.iter().find(|d| d.name == n);
        let archive: Vec<_> = match s {
            Scenario::Shared { disk } => vec![find(disk)],
            Scenario::Apart { data: disks, .. }
            | Scenario::Live { disks }
            | Scenario::Restore { disks, .. } => disks.iter().map(|d| find(d)).collect(),
        };
        let drive = t.t(word(&archive));
        let [title, d] = s.keys().map(|k| t.fill(k, &[("drive", &drive)]));
        self.words.set_label(&style::whole(&d));
        // A laptop shows the map of the disk pages, a desktop the way of
        // the photos (demo 0.28); from the stick both show how it starts.
        let laptop = motion::computer() == Computer::Laptop;
        let map = match s {
            Scenario::Live { disks } => disks.first().map(|d| (None, d)),
            Scenario::Shared { disk } if laptop => Some((Some(disk), disk)),
            Scenario::Apart { system, data } if laptop => data.first().map(|d| (Some(system), d)),
            _ => None,
        };
        self.start.set_visible(map.is_some());
        self.stage.root.set_visible(map.is_none());
        self.boot.set_visible(matches!(s, Scenario::Live { .. }));
        while let Some(c) = self.map.first_child() {
            self.map.remove(&c);
        }
        if let Some((os, archive)) = map {
            self.map.append(&disk_page::chosen_map(
                t,
                os.map(|d| icon(find(d))),
                icon(find(archive)),
            ));
        }
        let phone = Stop::Phone(t.t("scene.phone"));
        let computer = |stick: bool, bays: Vec<String>, name: &str| Stop::Computer {
            on: motion::computer(),
            stick,
            bays,
            name: t.t(name),
        };
        let disk = |n: &str, name: &str, folder: &'static str| Stop::Disk {
            icon: icon(find(n)).into(),
            folder,
            name: t.t(name),
        };
        let mut shown: Vec<&str> = Vec::new();
        match s {
            Scenario::Shared { disk: d } => {
                self.stage.show(Picture::Flow {
                    stops: vec![phone, computer(false, vec![kind(find(d))], "scene.both")],
                    back: false,
                });
                shown.push(d);
            }
            Scenario::Apart { system, data } => {
                let to = data.first().map_or("", String::as_str);
                self.stage.show(Picture::Flow {
                    stops: vec![
                        phone,
                        computer(false, vec![kind(find(system))], "scene.this"),
                        disk(to, "disk.map.archive", "#62a0ea"),
                    ],
                    back: false,
                });
                shown.push(system);
                shown.extend(data.iter().map(String::as_str));
            }
            Scenario::Live { disks } => shown.extend(disks.iter().map(String::as_str)),
            Scenario::Restore { disks, .. } => {
                let d = disks.first().map_or("", String::as_str);
                self.stage.show(Picture::Flow {
                    stops: vec![
                        disk(d, "scene.old", "#f5c211"),
                        computer(true, vec![], "scene.fromstick"),
                    ],
                    back: true,
                });
                shown.extend(disks.iter().map(String::as_str));
            }
        }
        while let Some(c) = self.disks.first_child() {
            self.disks.remove(&c);
        }
        for (i, d) in shown.into_iter().filter_map(find).enumerate() {
            let name = if d.model.is_empty() {
                &d.name
            } else {
                &d.model
            };
            let l = gtk4::Label::builder()
                .label(format!("{name} · {}", d.size))
                .css_classes(["scene-disk"])
                .ellipsize(gtk4::pango::EllipsizeMode::End)
                .build();
            let one = gtk4::Box::builder().spacing(style::px(8)).build();
            if i > 0 {
                one.add_css_class("scene-next");
            }
            one.append(
                &gtk4::Label::builder()
                    .label((i + 1).to_string())
                    .css_classes(["scene-no"])
                    .valign(gtk4::Align::Center)
                    .build(),
            );
            one.append(&l);
            self.disks.append(&one);
        }
        title
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_disk_is_called_what_it_is() {
        let disk = |kind: &str, removable| Disk {
            kind: kind.into(),
            removable,
            usb: kind == "usb",
            ..Disk::default()
        };
        // Field report 0.3.65: "its own hard disk" for a USB stick.
        let stick = disk("usb", true);
        assert_eq!(word(&[Some(&stick)]), "scene.drive.stick");
        assert_eq!(icon(Some(&stick)), "alp:usb");
        for (kind, key) in [
            ("ssd", "scene.drive.ssd"),
            ("hdd", "scene.drive.hdd"),
            ("card", "scene.drive.card"),
            // A disk in a USB case says nothing about itself.
            ("usb", "scene.drive.any"),
            ("", "scene.drive.any"),
        ] {
            assert_eq!(word(&[Some(&disk(kind, false))]), key, "{kind}");
        }
        let (a, b) = (disk("hdd", false), disk("ssd", false));
        assert_eq!(word(&[Some(&a), Some(&a)]), "scene.drive.hdd");
        assert_eq!(word(&[Some(&a), Some(&b)]), "scene.drive.any");
        assert_eq!(word(&[None]), "scene.drive.any");
    }
}
