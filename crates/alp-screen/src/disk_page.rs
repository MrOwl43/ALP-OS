// SPDX-License-Identifier: AGPL-3.0-or-later
//! The 0.3 disk choice pages (clickable demo 0.27 "osdisk" and "disk"):
//! one card per disk, grouped as in the demo, from
//! [`alp_screen::disk_cards`]. A plain button reports the choice; a red
//! one first runs the delete wizard ([`crate::delete_page`]) and reports
//! only after LAST CHANCE! is confirmed. Nothing is written here.

use std::rc::Rc;

use alp_screen::disk_cards::{Card, Cards, Chip, Page, Tone, cards};
use alp_screen::i18n::Texts;
use alp_screen::model::install::Disk;
use gtk4::prelude::*;
use serde_json::Value;

use crate::delete_page::DeletePage;
use crate::style;

/// Called with the disk and the action (as alpd sent it) once chosen and,
/// for a delete, confirmed in the wizard.
pub type OnPick = Rc<dyn Fn(&str, &Value)>;

pub struct DiskPage {
    pub root: gtk4::Overlay,
    /// Inside the install page (which has its own title and scrolls):
    /// no step, title or lead line, no scrolling of its own.
    embedded: bool,
    /// Where the delete wizard is drawn: the whole install page when
    /// embedded ([`DiskPage::set_host`]), else this page.
    host: std::cell::RefCell<Option<gtk4::Overlay>>,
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
    style::text(c.text(), &["disk-chip", class], false)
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
            .css_classes(["disk-page"])
            .build();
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
            host: std::cell::RefCell::new(None),
            list,
            texts,
            on_pick,
        })
    }

    /// Draws the cards of `page` for `disks`.
    pub fn show(self: &Rc<Self>, disks: &[Disk], page: Page) {
        self.show_cards(cards(disks, page), page);
    }

    /// Draw the delete wizard over `o` (the whole install page).
    pub fn set_host(&self, o: &gtk4::Overlay) {
        *self.host.borrow_mut() = Some(o.clone());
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

    fn card(self: &Rc<Self>, c: &Card, classes: &[&str]) -> gtk4::Box {
        let row = gtk4::Box::builder()
            .spacing(style::px(16))
            .css_classes(classes.to_vec())
            .build();
        row.append(&drive_icon(&c.kind));
        let names = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .width_request(style::px(220))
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
        row.append(&names);
        let chips = gtk4::Box::builder()
            .spacing(style::px(6))
            .hexpand(true)
            .valign(gtk4::Align::Center)
            .build();
        for ch in &c.chips {
            chips.append(&chip(*ch));
        }
        if let Some(why) = &c.locked {
            chips.append(&style::text(
                &self.texts.t(&format!("install.reason.{why}")),
                &["dim-label"],
                false,
            ));
        }
        row.append(&chips);
        for b in &c.buttons {
            let btn = gtk4::Button::builder()
                .label(&b.label)
                .valign(gtk4::Align::Center)
                .css_classes(match b.tone {
                    Tone::Plain => vec!["suggested-action", "pill"],
                    Tone::Delete => vec!["destructive-action", "pill"],
                    Tone::Restore => vec!["restore-action", "pill"],
                })
                .tooltip_text(b.help)
                .build();
            let me = self.clone();
            let disk = c.disk.clone();
            let title = c.title.clone();
            let action = b.action.clone();
            let deletes = b.deletes();
            btn.connect_clicked(move |_| {
                if deletes {
                    me.confirm_delete(&disk, &title, &action);
                } else {
                    (me.on_pick)(&disk, &action);
                }
            });
            row.append(&btn);
        }
        row
    }

    /// Runs the delete wizard over the cards; reports the pick only once
    /// it is confirmed. A list alpd sent without LAST CHANCE! is refused
    /// by the wizard, and nothing is reported.
    fn confirm_delete(self: &Rc<Self>, disk: &str, title: &str, action: &Value) {
        let Some(w) = alp_screen::delete_wizard::Wizard::from_offer(action, title) else {
            return;
        };
        let shade = gtk4::Box::builder()
            .css_classes(["wiz-shade"])
            .hexpand(true)
            .vexpand(true)
            .build();
        let me = self.clone();
        let disk = disk.to_string();
        let action = action.clone();
        let shade2 = shade.clone();
        let host = self
            .host
            .borrow()
            .clone()
            .unwrap_or_else(|| self.root.clone());
        let host2 = host.clone();
        let page = DeletePage::new(w, self.texts.clone(), move |ok| {
            host2.remove_overlay(&shade2);
            if ok {
                (me.on_pick)(&disk, &action);
            }
        });
        page.root.set_hexpand(true);
        shade.append(&page.root);
        host.add_overlay(&shade);
    }
}
