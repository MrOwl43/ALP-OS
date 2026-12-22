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
use alp_screen::pictures::Computer;
use gtk4::prelude::*;
use serde_json::Value;

use crate::delete_page::DeletePage;
use crate::style;

/// Called with the disk and the action (as alpd sent it) once chosen and,
/// for a delete, confirmed in the wizard.
pub type OnPick = Rc<dyn Fn(&str, &Value)>;

pub struct DiskPage {
    pub root: gtk4::Overlay,
    /// Where the delete wizard is drawn: the whole install page when
    /// embedded ([`DiskPage::set_host`]), else this page.
    host: std::cell::RefCell<Option<gtk4::Overlay>>,
    list: gtk4::Box,
    texts: Rc<Texts>,
    on_pick: OnPick,
}

fn chip(c: Chip) -> gtk4::Box {
    let (class, icon) = match c {
        Chip::Recommended => ("chip-ok", Some(("alp:check", style::Tone::Ok))),
        Chip::Empty | Chip::NotAvailable => ("chip-plain", None),
        Chip::FilesFound => ("chip-warn", Some(("alp:folder", style::Tone::Warn))),
        Chip::HasWindows | Chip::HasMacOs => ("chip-warn", None),
        Chip::OldArchive => ("chip-ok", None),
    };
    pill(c.text(), class, icon)
}

/// A small rounded label, with an icon before its words.
fn pill(words: &str, class: &str, icon: Option<(&str, style::Tone)>) -> gtk4::Box {
    let b = gtk4::Box::builder()
        .spacing(style::px(5))
        .valign(gtk4::Align::Center)
        .css_classes(["disk-chip", class])
        .build();
    if let Some((name, tone)) = icon {
        b.append(&style::glyph(name, tone, 14));
    }
    let l = style::text(words, &[], false);
    l.set_wrap(false);
    b.append(&l);
    b
}

/// The demo's picture of a disk: by kind, with a cable when it is plugged
/// in from outside.
fn drive_name(c: &Card) -> &'static str {
    match (c.kind.as_str(), c.outside) {
        _ if matches!(c.locked.as_deref(), Some("start_stick" | "boot_stick")) => "alp:usb",
        ("Card", _) => "alp:sd",
        ("SSD", true) => "alp:extssd",
        ("SSD", false) => "alp:ssd",
        (_, true) => "alp:exthdd",
        (_, false) => "alp:hdd",
    }
}

fn drive_icon(c: &Card, size: i32) -> gtk4::Image {
    let i = style::glyph(drive_name(c), style::Tone::Blue, size);
    i.set_valign(gtk4::Align::Center);
    i
}

/// The small map beside the title: ALP-OS from the stick (or onto the
/// computer), and the photos onto the archive disk. The part this page is
/// not about stands back; a finished first part has a tick.
fn path_map(t: &Texts, page: Page) -> gtk4::Box {
    let map = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(style::px(2))
        .valign(gtk4::Align::Center)
        .css_classes(["path-map"])
        .build();
    let on_os = page == Page::FullSystem;
    let full = matches!(page, Page::FullSystem | Page::FullArchive);
    let pc = match style::motion::computer() {
        Computer::Laptop => "alp:laptop",
        Computer::Desktop => "alp:display",
    };
    let lines = [
        (
            "1",
            if full { "alp:ssd" } else { "alp:usb" },
            t.t("disk.map.os"),
            pc,
            on_os,
        ),
        (
            "2",
            "alp:folder",
            t.t("disk.map.archive"),
            "alp:exthdd",
            !on_os,
        ),
    ];
    for (n, from, words, to, now) in lines {
        let l = gtk4::Box::builder().spacing(style::px(12)).build();
        let done = !on_os && n == "1";
        let num = gtk4::Label::builder()
            .label(if done { "\u{2713}" } else { n })
            .css_classes(["path-no", if done { "done" } else { "todo" }])
            .valign(gtk4::Align::Center)
            .build();
        l.append(&num);
        l.append(&style::glyph(from, style::Tone::Blue, 30));
        let w = style::text(&words, &["path-word"], true);
        w.set_wrap(false);
        w.set_hexpand(true);
        l.append(&w);
        l.append(&style::icon("go-next-symbolic", 14));
        l.append(&style::glyph(to, style::Tone::Blue, 30));
        if !now {
            l.set_opacity(0.6);
        }
        map.append(&l);
    }
    map
}

/// The map for the stick, once both of its parts are chosen.
pub fn live_map(t: &Texts) -> gtk4::Box {
    let m = path_map(t, Page::LiveArchive);
    m.add_css_class("disk-page");
    m
}

impl DiskPage {
    pub fn new(texts: Rc<Texts>, on_pick: OnPick) -> Rc<Self> {
        Self::build(texts, on_pick, false)
    }

    /// For the real setup's disk page (`install.rs`), which scrolls.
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
        let (step, title, lead) = Self::heading(page);
        let words = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(6))
            .hexpand(true)
            .valign(gtk4::Align::Center)
            .build();
        // Settings' page for a second disk has its own words above.
        let setup = page != Page::SecondDisk;
        if setup {
            words.append(&style::text(step, &["disk-step"], false));
            words.append(&style::text(title, &["title-1"], false));
            words.append(&style::text(lead, &["dim-label"], false));
        }
        let head = gtk4::Box::builder().spacing(style::px(20)).build();
        head.append(&words);
        if setup && page != Page::Restore {
            head.append(&path_map(&self.texts, page));
        }
        if setup {
            self.list.append(&head);
        }
        let Cards {
            old_archives,
            disks: usable,
            locked,
        } = cards;
        let section = |s: &str, icon: &str| {
            let b = gtk4::Box::builder()
                .spacing(style::px(9))
                .css_classes(["disk-section"])
                .build();
            b.append(&style::glyph(icon, style::Tone::Blue, 20));
            b.append(&style::text(s, &["heading"], false));
            b
        };
        let old = !old_archives.is_empty();
        let has_locked = !locked.is_empty();
        if !old_archives.is_empty() {
            self.list
                .append(&section("ALP-Archive found. Restore it?", "alp:recov"));
            for c in &old_archives {
                self.list
                    .append(&self.card(c, &["disk-card", "disk-card-archive"]));
            }
        }
        if !usable.is_empty() {
            self.list.append(&section(
                if page == Page::FullSystem {
                    "Hard disks you can install on"
                } else {
                    "Hard disks you can use"
                },
                "alp:disk",
            ));
            // The disk for ALP-OS: large cards side by side, as in the demo.
            let grid = (page == Page::FullSystem).then(|| {
                let g = gtk4::FlowBox::builder()
                    .homogeneous(true)
                    .selection_mode(gtk4::SelectionMode::None)
                    .max_children_per_line(3)
                    .column_spacing(style::px(16) as u32)
                    .row_spacing(style::px(16) as u32)
                    .build();
                self.list.append(&g);
                g
            });
            for c in &usable {
                let rec = c.chips.first() == Some(&Chip::Recommended);
                let classes: &[&str] = if rec {
                    &["disk-card", "disk-card-rec"]
                } else {
                    &["disk-card"]
                };
                match &grid {
                    Some(g) => {
                        g.append(&self.big_card(c, classes));
                        // The card's button takes the keyboard, not the cell.
                        if let Some(cell) = g.last_child() {
                            cell.set_focusable(false);
                        }
                    }
                    None => self.list.append(&self.card(c, classes)),
                }
            }
        }
        if !locked.is_empty() {
            // Folded away, with their number (demo 0.28).
            let head = gtk4::Box::builder().spacing(style::px(9)).build();
            head.append(&style::glyph("alp:lockC", style::Tone::Grey, 18));
            head.append(&style::text(
                &self.texts.t("disk.locked.title"),
                &["heading"],
                false,
            ));
            head.append(
                &gtk4::Label::builder()
                    .label(locked.len().to_string())
                    .css_classes(["pill-chip"])
                    .valign(gtk4::Align::Center)
                    .build(),
            );
            let rows = gtk4::Box::builder()
                .orientation(gtk4::Orientation::Vertical)
                .spacing(style::px(8))
                .margin_top(style::px(9))
                .build();
            for c in &locked {
                let row = self.card(c, &["disk-card", "disk-card-locked"]);
                row.set_sensitive(false);
                rows.append(&row);
            }
            let fold = gtk4::Expander::builder()
                .label_widget(&head)
                .child(&rows)
                .css_classes(["disk-section"])
                .build();
            self.list.append(&fold);
        }
        self.list.append(&self.legend(old, has_locked));
    }

    /// What the coloured edge of a card means.
    fn legend(&self, old: bool, locked: bool) -> gtk4::Box {
        let b = gtk4::Box::builder()
            .spacing(style::px(18))
            .halign(gtk4::Align::Center)
            .css_classes(["disk-legend"])
            .build();
        for (class, key, show) in [
            ("leg-rec", "disk.legend.rec", true),
            ("leg-old", "disk.legend.old", old),
            ("leg-sys", "disk.legend.system", true),
            ("leg-off", "disk.legend.off", locked),
        ] {
            if !show {
                continue;
            }
            let one = gtk4::Box::builder().spacing(style::px(6)).build();
            one.append(
                &gtk4::Box::builder()
                    .css_classes(["leg", class])
                    .valign(gtk4::Align::Center)
                    .build(),
            );
            one.append(&style::text(
                &self.texts.t(key),
                &["dim-label", "caption"],
                false,
            ));
            b.append(&one);
        }
        b
    }

    /// Name and kind.
    fn names(c: &Card, title: &str) -> gtk4::Box {
        let names = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(3))
            .valign(gtk4::Align::Center)
            .build();
        names.append(&style::text(&c.title, &[title], false));
        if !c.kind.is_empty() {
            names.append(&style::text(&c.kind, &["dim-label", "caption"], false));
        }
        names
    }

    fn chips_of(&self, c: &Card) -> gtk4::Box {
        let chips = gtk4::Box::builder().valign(gtk4::Align::Center).build();
        style::wrap(&chips, 6);
        for ch in &c.chips {
            chips.append(&chip(*ch));
        }
        match c.encrypted {
            Some(true) => chips.append(&pill(
                &self.texts.t("home3.chip.encrypted"),
                "chip-enc",
                None,
            )),
            Some(false) => chips.append(&pill(&self.texts.t("home3.chip.open"), "chip-open", None)),
            None => {}
        }
        chips
    }

    /// A card's button and its "?".
    fn button(self: &Rc<Self>, c: &Card, b: &alp_screen::disk_cards::Button) -> gtk4::Box {
        let (classes, icon) = match b.tone {
            Tone::Plain => (vec!["suggested-action"], "object-select-symbolic"),
            Tone::Delete => (vec!["destructive-action"], "user-trash-symbolic"),
            Tone::Restore => (
                vec!["restore-action", "pill"],
                "document-open-recent-symbolic",
            ),
        };
        let btn = style::button(icon, &b.label, &classes);
        btn.set_valign(gtk4::Align::Center);
        btn.set_width_request(style::px(225));
        btn.set_hexpand(true);
        btn.set_tooltip_text(Some(b.help));
        let me = self.clone();
        let disk = c.disk.clone();
        let title = c.title.clone();
        let action = b.action.clone();
        let deletes = b.deletes();
        let drive = drive_name(c);
        btn.connect_clicked(move |_| {
            if deletes {
                me.confirm_delete(&disk, &title, drive, &action);
            } else {
                (me.on_pick)(&disk, &action);
            }
        });
        let line = gtk4::Box::builder().spacing(style::px(9)).build();
        line.append(&btn);
        line.append(&style::Help::new(b.help, &b.label).button);
        line
    }

    /// Step 1's card: the picture and the name large, the button along the
    /// bottom.
    fn big_card(self: &Rc<Self>, c: &Card, classes: &[&str]) -> gtk4::Box {
        let card = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(14))
            .css_classes(classes.to_vec())
            .build();
        card.add_css_class("disk-card-big");
        mark_system(&card, c);
        let head = gtk4::Box::builder().spacing(style::px(18)).build();
        head.append(&drive_icon(c, 76));
        let names = Self::names(c, "title-3");
        names.set_hexpand(true);
        head.append(&names);
        card.append(&head);
        card.append(&style::text(&c.size, &["heading"], false));
        card.append(&self.chips_of(c));
        let foot = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(8))
            .vexpand(true)
            .valign(gtk4::Align::End)
            .build();
        foot.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));
        for b in &c.buttons {
            foot.append(&self.button(c, b));
        }
        card.append(&foot);
        card
    }

    fn card(self: &Rc<Self>, c: &Card, classes: &[&str]) -> gtk4::Box {
        let row = gtk4::Box::builder()
            .spacing(style::px(14))
            .css_classes(classes.to_vec())
            .build();
        mark_system(&row, c);
        row.append(&drive_icon(c, 46));
        // With large text on a small screen the size and the marks go under
        // the name, so that the buttons stay in the window.
        let words = gtk4::Box::builder().hexpand(true).build();
        style::wrap(&words, 14);
        let names = Self::names(c, "heading");
        names.set_width_request(style::px(210));
        words.append(&names);
        let size = style::text(&c.size, &["heading"], false);
        size.set_wrap(false);
        size.set_valign(gtk4::Align::Center);
        size.set_width_request(style::px(90));
        words.append(&size);
        let chips = self.chips_of(c);
        if let Some(why) = &c.locked {
            chips.append(&style::text(
                &self.texts.t(&format!("install.reason.{why}")),
                &["dim-label"],
                false,
            ));
        }
        words.append(&chips);
        row.append(&words);
        let buttons = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(8))
            .valign(gtk4::Align::Center)
            .hexpand(false)
            .build();
        // Set, not only left out: the button inside asks for all the room.
        buttons.set_hexpand_set(true);
        for b in &c.buttons {
            buttons.append(&self.button(c, b));
        }
        row.append(&buttons);
        row
    }

    /// Runs the delete wizard over the cards; reports the pick only once
    /// it is confirmed. A list alpd sent without LAST CHANCE! is refused
    /// by the wizard, and nothing is reported.
    fn confirm_delete(
        self: &Rc<Self>,
        disk: &str,
        title: &str,
        icon: &'static str,
        action: &Value,
    ) {
        let Some(mut w) = alp_screen::delete_wizard::Wizard::from_offer(action, title) else {
            return;
        };
        w.icon = icon;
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

/// A disk with Windows or macOS on it has the warning edge.
fn mark_system(card: &gtk4::Box, c: &Card) {
    if c.chips
        .iter()
        .any(|ch| matches!(ch, Chip::HasWindows | Chip::HasMacOs))
    {
        card.add_css_class("disk-card-system");
    }
}
