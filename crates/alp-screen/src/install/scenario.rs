// SPDX-License-Identifier: AGPL-3.0-or-later
//! The page after an archive disk was chosen (demo 0.28 `scen`): a picture
//! of how this computer works from now on, before the password is asked.
//! It only shows; nothing is sent or changed here.

use alp_screen::i18n::Texts;
use alp_screen::model::install::Disk;
use alp_screen::pictures::{Picture, Stop};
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
    stage: Stage,
    disks: gtk4::Box,
}

fn icon(d: Option<&Disk>) -> &'static str {
    let inside = d.is_some_and(|d| d.internal.unwrap_or(!d.usb));
    match (d.map(|d| d.kind.as_str()), inside) {
        (Some("ssd"), true) => "alp:ssd",
        (Some("ssd"), false) => "alp:extssd",
        (Some("card"), _) => "alp:sd",
        (_, true) => "alp:hdd",
        (_, false) => "alp:exthdd",
    }
}

pub fn kind(d: Option<&Disk>) -> String {
    match d.map(|d| d.kind.as_str()) {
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
        let i = style::glyph("alp:info", style::Tone::Blue, 24);
        i.set_valign(gtk4::Align::Start);
        head.append(&i);
        let words = style::text("", &["lead"], false);
        words.set_hexpand(true);
        head.append(&words);
        card.append(&head);
        let start = gtk4::Box::builder()
            .spacing(style::px(24))
            .halign(gtk4::Align::Center)
            .build();
        start.append(&start_picture(t, On::Page));
        start.append(&disk_page::live_map(t));
        card.append(&start);
        let stage = Stage::new(On::Card, 1.0);
        card.append(&stage.root);
        let disks = gtk4::Box::builder()
            .spacing(style::px(10))
            .halign(gtk4::Align::Center)
            .build();
        card.append(&disks);
        let group = adw::PreferencesGroup::builder().visible(false).build();
        group.add(&card);
        Self {
            group,
            words,
            start,
            stage,
            disks,
        }
    }

    /// The title of the page; the picture and its words are set.
    pub fn show(&self, t: &Texts, s: &Scenario, all: &[Disk]) -> String {
        let find = |n: &str| all.iter().find(|d| d.name == n);
        let [title, d] = s.keys().map(|k| t.t(k));
        self.words.set_label(&d);
        let live = matches!(s, Scenario::Live { .. });
        self.start.set_visible(live);
        self.stage.root.set_visible(!live);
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
        for d in shown.into_iter().filter_map(find) {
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
            self.disks.append(&l);
        }
        title
    }
}
