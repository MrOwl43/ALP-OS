// SPDX-License-Identifier: AGPL-3.0-or-later
//! The 0.3 disk choice pages (clickable demo 0.27 "osdisk" and "disk"):
//! one card per disk, grouped as in the demo, from
//! [`alp_screen::disk_cards`]. A button only reports the choice; a card
//! whose disk would lose something says so. Nothing is written, deleted or
//! confirmed here (UX review 2026-12-22: one confirmation, at the end).

use std::rc::Rc;

use alp_screen::disk_cards::{Card, Cards, Chip, Page, Tone, cards};
use alp_screen::i18n::Texts;
use alp_screen::model::install::Disk;
use gtk4::prelude::*;
use serde_json::Value;

use crate::style;

/// Called with the disk and the action (as alpd sent it) once chosen.
pub type OnPick = Rc<dyn Fn(&str, &Value)>;

pub struct DiskPage {
    pub root: gtk4::Overlay,
    /// Inside the install page (which has its own title and scrolls):
    /// no step, title or lead line, no scrolling of its own.
    embedded: bool,
    list: gtk4::Box,
    texts: Rc<Texts>,
    on_pick: OnPick,
}

fn chip(c: Chip) -> gtk4::Label {
    let class = match c {
        Chip::Recommended => "chip-ok",
        Chip::Empty | Chip::NotAvailable => "chip-plain",
        Chip::FilesFound | Chip::HasWindows | Chip::HasMacOs => "chip-warn",
        Chip::OldArchive => "chip-ok",
    };
    style::chip_label(c.text(), class)
}

fn drive_icon(kind: &str) -> gtk4::Image {
    let name = match kind {
        "USB" | "Card" => "drive-removable-media-symbolic",
        _ => "drive-harddisk-symbolic",
    };
    let i = style::icon(name, 32);
    i.add_css_class("disk-icon");
    i
}

impl DiskPage {
    pub fn new(texts: Rc<Texts>, on_pick: OnPick) -> Rc<Self> {
        Self::build(texts, on_pick, false)
    }

    /// For the real setup's disk page (`install.rs`), which shows the
    /// title and scrolls.
    pub fn embedded(texts: Rc<Texts>, on_pick: OnPick) -> Rc<Self> {
        Self::build(texts, on_pick, true)
    }

    fn build(texts: Rc<Texts>, on_pick: OnPick, embedded: bool) -> Rc<Self> {
        let pad = if embedded { 0 } else { 48 };
        let list = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(10))
            .margin_start(style::px(pad))
            .margin_end(style::px(pad))
            .margin_top(style::px(pad / 2))
            .build();
        if !embedded {
            list.add_css_class("disk-over-wallpaper");
        }
        let root = if embedded {
            gtk4::Overlay::builder().child(&list).build()
        } else {
            let scroll = gtk4::ScrolledWindow::builder()
                .child(&list)
                .hscrollbar_policy(gtk4::PolicyType::Never)
                .vexpand(true)
                .build();
            gtk4::Overlay::builder().child(&scroll).build()
        };
        Rc::new(DiskPage {
            root,
            embedded,
            list,
            texts,
            on_pick,
        })
    }

    /// Draws the cards of `page` for `disks`.
    pub fn show(self: &Rc<Self>, disks: &[Disk], page: Page) {
        self.show_cards(cards(disks, page), page);
    }

    /// The page's demo texts: step line, title, lead.
    pub fn heading(page: Page) -> (&'static str, &'static str, &'static str) {
        match page {
            Page::FullSystem => (
                "Step 1: ALP-OS",
                "Install ALP-OS",
                "Which hard disk should ALP-OS be installed on? A fast disk (SSD) is the best choice.",
            ),
            Page::Restore => (
                "Restore",
                "Restore an ALP-Archive",
                "Choose the hard disk with your old ALP-Archive.",
            ),
            // Demo 0.28: ALP-OS Live stays on the stick.
            Page::LiveArchive => (
                "Step 2: ALP-Archive",
                "Where will your ALP-Archive be created?",
                "Choose ALP-Archive disk. ALP-OS Live stays on the USB stick.",
            ),
            _ => (
                "Step 2: ALP-Archive",
                "Where will your ALP-Archive be created?",
                "Where should your photos be kept?",
            ),
        }
    }

    /// Draws `cards` (from [`alp_screen::disk_cards::cards`] or
    /// [`alp_screen::disk_cards::cards_for`]) for `page`.
    pub fn show_cards(self: &Rc<Self>, cards: Cards, page: Page) {
        while let Some(c) = self.list.first_child() {
            self.list.remove(&c);
        }
        if !self.embedded {
            let (step, title, lead) = Self::heading(page);
            self.list.append(&style::text(step, &["disk-step"], false));
            self.list.append(&style::text(title, &["title-1"], false));
            self.list.append(&style::text(lead, &["dim-label"], false));
        }
        let Cards {
            old_archives,
            disks: usable,
            locked,
        } = cards;
        let section = |s: &str| style::text(s, &["heading", "disk-section"], false);
        if !old_archives.is_empty() {
            self.list.append(&section("ALP-Archive found. Restore it?"));
            for c in &old_archives {
                self.list
                    .append(&self.card(c, &["disk-card", "disk-card-archive"]));
            }
        }
        if !usable.is_empty() {
            self.list.append(&section(if page == Page::FullSystem {
                "Hard disks you can install on"
            } else {
                "Hard disks you can use"
            }));
            for c in &usable {
                let rec = c.chips.first() == Some(&Chip::Recommended);
                let classes: &[&str] = if rec {
                    &["disk-card", "disk-card-rec"]
                } else {
                    &["disk-card"]
                };
                self.list.append(&self.card(c, classes));
            }
        }
        if !locked.is_empty() {
            self.list.append(&section("Not available"));
            for c in &locked {
                let row = self.card(c, &["disk-card", "disk-card-locked"]);
                row.set_sensitive(false);
                self.list.append(&row);
            }
        }
    }

    /// One card; under it, what choosing its disk deletes.
    fn card(self: &Rc<Self>, c: &Card, classes: &[&str]) -> gtk4::Box {
        let card = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(8))
            .css_classes(classes.to_vec())
            .build();
        let row = gtk4::Box::builder().spacing(style::px(16)).build();
        card.append(&row);
        row.append(&drive_icon(&c.kind));
        let names = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(2))
            .hexpand(true)
            .valign(gtk4::Align::Center)
            .build();
        names.append(&style::text(&c.title, &["heading"], false));
        names.append(&style::text(
            &[c.kind.as_str(), c.size.as_str()]
                .iter()
                .filter(|s| !s.is_empty())
                .copied()
                .collect::<Vec<_>>()
                .join(" · "),
            &["dim-label"],
            false,
        ));
        if !c.chips.is_empty() {
            let chips = gtk4::Box::builder()
                .spacing(style::px(6))
                .margin_top(style::px(4))
                .build();
            for ch in &c.chips {
                chips.append(&chip(*ch));
            }
            names.append(&chips);
        }
        if let Some(why) = &c.locked {
            names.append(&style::text(
                &self.texts.t(&format!("install.reason.{why}")),
                &["dim-label"],
                false,
            ));
        }
        row.append(&names);
        for b in &c.buttons {
            let btn = gtk4::Button::builder()
                .label(&b.label)
                .valign(gtk4::Align::Center)
                .css_classes(match b.tone {
                    Tone::Plain => vec!["suggested-action", "pill"],
                    // Only a choice: the page at the end deletes.
                    Tone::Delete => vec!["pill"],
                    Tone::Restore => vec!["restore-action", "pill"],
                })
                .tooltip_text(b.help)
                .build();
            let me = self.clone();
            let disk = c.disk.clone();
            let action = b.action.clone();
            btn.connect_clicked(move |_| (me.on_pick)(&disk, &action));
            row.append(&btn);
        }
        if let Some(l) = &c.loses {
            card.append(&style::text(&l.text(&self.texts), &["disk-loses"], false));
        }
        card
    }
}
