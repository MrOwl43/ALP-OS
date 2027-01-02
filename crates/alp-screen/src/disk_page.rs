// SPDX-License-Identifier: AGPL-3.0-or-later
//! The 0.3 disk choice pages (clickable demo 0.27 "osdisk" and "disk"):
//! one card per disk, grouped as in the demo, from
//! [`alp_screen::disk_cards`]. A plain button reports the choice; a red
//! one first runs the delete wizard ([`crate::delete_page`]) and reports
//! only after LAST CHANCE! is confirmed. Nothing is written here.

use std::rc::Rc;

use alp_screen::delete_wizard::Wizard;
use alp_screen::disk_cards::{Button, Card, Cards, Chip, Page, Tone};
use alp_screen::drive_icons::{System, with_system};
use alp_screen::i18n::Texts;
use gtk4::prelude::*;
use serde_json::Value;

use crate::delete_page::DeletePage;
use crate::plan::parts::{self, in_words};
use crate::style;

/// Called with the disk and the action (as alpd sent it) once chosen and,
/// for a delete, confirmed in the wizard.
pub type OnPick = Rc<dyn Fn(&str, &Value)>;

pub struct DiskPage {
    pub root: gtk4::Overlay,
    /// Where the delete wizard is drawn: the whole install page
    /// ([`DiskPage::set_host`]), else this page.
    host: std::cell::RefCell<Option<gtk4::Overlay>>,
    /// What the disks are shown for.
    page: std::cell::Cell<Page>,
    list: gtk4::Box,
    texts: Rc<Texts>,
    on_pick: OnPick,
    /// Warnings shown right under a disk's card, by disk name.
    warnings: std::cell::RefCell<Vec<(String, String)>>,
    /// The disk in the small map.
    about: std::cell::RefCell<Option<gtk4::Image>>,
    /// What is drawn now: the same again keeps the page as it is (an open
    /// list, the keyboard).
    drawn: std::cell::RefCell<Option<Drawn>>,
}

/// The cards, the page they are for, the warnings under them and the text
/// size they were drawn for.
type Drawn = (Cards, Page, Vec<(String, String)>, f64);

fn chip(c: Chip) -> gtk4::Box {
    let (class, icon) = match c {
        Chip::Recommended | Chip::YourChoice => ("chip-ok", Some(("alp:check", style::Tone::Ok))),
        Chip::Empty | Chip::NotAvailable => ("chip-plain", None),
        Chip::FilesFound => ("chip-warn", Some(("alp:folder", style::Tone::Warn))),
        Chip::Encrypted | Chip::Has(_) | Chip::HasAlpOs => ("chip-warn", None),
        Chip::OldArchive => ("chip-ok", None),
    };
    pill(&c.text(), class, icon)
}

/// A small rounded label, with an icon before its words.
fn pill(words: &str, class: &str, icon: Option<(&str, style::Tone)>) -> gtk4::Box {
    let b = gtk4::Box::builder()
        .spacing(style::px(5))
        .valign(gtk4::Align::Center)
        .css_classes(["disk-chip", class])
        .build();
    if let Some((name, tone)) = icon {
        b.append(&style::glyph(name, tone, 16));
    }
    let l = style::text(words, &[], false);
    l.set_wrap(false);
    b.append(&l);
    b
}

/// The disk, or the computer with the logo of the system on it.
fn drive_icon(c: &Card, size: i32) -> gtk4::Image {
    let name = with_system(c.drive, c.system, style::motion::computer());
    let i = style::glyph(name, style::Tone::Blue, size);
    i.add_css_class("disk-blue");
    i.set_valign(gtk4::Align::Center);
    i
}

/// The small map beside the title: ALP-OS from the stick (or onto the
/// computer), and the photos onto the archive's disk, or back from it. The
/// part this page is not about stands back; a finished first part has a
/// tick. The second part is the picture of the disk it is about, `disk` at
/// first and then the one the pointer or the keyboard is on.
fn path_map(t: &Texts, page: Page, os: &str, disk: &str) -> (gtk4::Box, gtk4::Image) {
    let map = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .valign(gtk4::Align::Center)
        .css_classes(["path-map"])
        .build();
    let on_os = page == Page::FullSystem;
    let full = matches!(page, Page::FullSystem | Page::FullArchive);
    let computer = || in_words(parts::computer_top(), 45);
    let about = in_words(disk, 43);
    let first = match (on_os, full) {
        (true, _) => about.clone(),
        (_, true) => in_words(os, 41),
        _ => in_words("alp:usbr", 43),
    };
    let (from, to) = match page {
        Page::Restore => (about.clone(), computer()),
        Page::FullSystem => (parts::media(54), in_words("alp:exthdd", 43)),
        _ => (parts::media(54), about.clone()),
    };
    let os_words = t.t(if page == Page::LiveArchive {
        "disk.map.live"
    } else {
        "disk.map.os"
    });
    let lines = [
        ("1", first, os_words, computer(), on_os),
        ("2", from, t.t("disk.map.archive"), to, !on_os),
    ];
    for (n, from, words, to, now) in lines {
        let l = gtk4::Box::builder()
            .spacing(style::px(7))
            .css_classes(["path-line"])
            .build();
        let num = gtk4::Overlay::builder().child(&parts::number(n)).build();
        num.set_valign(gtk4::Align::Center);
        if !on_os && n == "1" {
            num.add_overlay(
                &gtk4::Label::builder()
                    .label("\u{2713}")
                    .css_classes(["path-done"])
                    .halign(gtk4::Align::End)
                    .valign(gtk4::Align::End)
                    .build(),
            );
        }
        l.append(&num);
        from.set_width_request(style::px(54));
        to.set_width_request(style::px(54));
        l.append(&from);
        l.append(&parts::track(&words, now));
        l.append(&to);
        if !now {
            l.set_opacity(if on_os { 0.68 } else { 0.55 });
        }
        map.append(&l);
    }
    // Set, not only left out: the arrows inside ask for all the room.
    map.set_hexpand(false);
    (map, about)
}

/// Two short bars before "Step 1: ALP-OS": which of the two disks this is.
fn step_line(step: &str, second: bool) -> gtk4::Box {
    let b = gtk4::Box::builder().spacing(style::px(10)).build();
    let bars = gtk4::Box::builder()
        .spacing(style::px(4))
        .valign(gtk4::Align::Center)
        .build();
    let of = if second {
        ["was", "now"]
    } else {
        ["now", "later"]
    };
    for class in of {
        let bar = gtk4::Box::builder().css_classes(["pair-bar", class]);
        bars.append(&bar.build());
    }
    b.append(&bars);
    let words = style::text(step, &["disk-step"], false);
    words.set_wrap(false);
    b.append(&words);
    b
}

/// The ring, the free space and the bar of an empty disk; the size alone
/// for a disk whose free space nobody knows before it is opened.
fn volume(c: &Card, big: bool) -> gtk4::Box {
    let b = gtk4::Box::builder()
        .spacing(style::px(12))
        .valign(gtk4::Align::Center)
        .css_classes(["disk-volume"])
        .build();
    if c.size.is_empty() {
        return b;
    }
    if !c.chips.contains(&Chip::Empty) {
        let size = style::text(&c.size, &["heading"], false);
        size.set_wrap(false);
        b.append(&size);
        return b;
    }
    let part = |class: &str| {
        gtk4::Box::builder()
            .css_classes(if big { vec![class, "big"] } else { vec![class] })
            .valign(gtk4::Align::Center)
            .build()
    };
    b.append(&part("disk-ring"));
    let words = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(style::px(6))
        .hexpand(big)
        .valign(gtk4::Align::Center)
        .build();
    let size = gtk4::glib::markup_escape_text(&c.size);
    let l = style::text("", &["disk-free"], false);
    l.set_markup(&format!(
        "<b>{size}</b> <span alpha=\"73%\">free of {size}</span>"
    ));
    l.set_wrap(false);
    words.append(&l);
    let bar = part("disk-bar");
    bar.set_width_request(style::px(if big { 145 } else { 125 }));
    words.append(&bar);
    b.append(&words);
    b
}

/// A line that opens and closes `inside`, with its arrow at the far end
/// (demo 0.28).
fn folded(name: &str, head: &gtk4::Box, inside: &gtk4::Box, open: bool) -> gtk4::Box {
    let arrow = style::icon("pan-down-symbolic", 16);
    arrow.set_hexpand(true);
    arrow.set_halign(gtk4::Align::End);
    head.append(&arrow);
    let b = gtk4::ToggleButton::builder()
        .child(head)
        .css_classes(["flat", "disk-fold-head"])
        .build();
    b.update_property(&[gtk4::accessible::Property::Label(name)]);
    b.update_state(&[gtk4::accessible::State::Expanded(Some(false))]);
    inside.set_visible(false);
    let rows = inside.clone();
    b.connect_toggled(move |b| {
        let open = b.is_active();
        rows.set_visible(open);
        arrow.set_icon_name(Some(if open {
            "pan-up-symbolic"
        } else {
            "pan-down-symbolic"
        }));
        b.update_state(&[gtk4::accessible::State::Expanded(Some(open))]);
    });
    b.set_active(open);
    let fold = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .css_classes(["disk-fold"])
        .build();
    fold.append(&b);
    fold.append(inside);
    fold
}

impl DiskPage {
    /// Part of a page that scrolls (`install.rs`, `add_disk.rs`).
    pub fn embedded(texts: Rc<Texts>, on_pick: OnPick) -> Rc<Self> {
        let list = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(8))
            .css_classes(["disk-page"])
            .build();
        let root = gtk4::Overlay::builder().child(&list).build();
        Rc::new(DiskPage {
            root,
            host: std::cell::RefCell::new(None),
            page: std::cell::Cell::new(Page::FullSystem),
            list,
            texts,
            on_pick,
            warnings: Default::default(),
            about: Default::default(),
            drawn: Default::default(),
        })
    }

    /// Set before the cards are drawn.
    pub fn set_warnings(&self, w: Vec<(String, String)>) {
        *self.warnings.borrow_mut() = w;
    }

    /// Whether the card `was` still stands for the very same disk, and still
    /// offers `action`.
    fn offers(&self, was: &Card, action: &Value) -> bool {
        self.drawn.borrow().as_ref().is_some_and(|(c, ..)| {
            [&c.old_archives, &c.disks].into_iter().flatten().any(|c| {
                (&c.disk, &c.which, &c.title) == (&was.disk, &was.which, &was.title)
                    && c.buttons.iter().any(|b| b.action == *action)
            })
        })
    }

    /// For a page made anew each time: its buttons keep it, so they go once
    /// it is off the screen.
    pub fn for_one_use(self: &Rc<Self>) {
        let me = Rc::downgrade(self);
        self.root.connect_unrealize(move |_| {
            let Some(me) = me.upgrade() else { return };
            gtk4::glib::idle_add_local_once(move || {
                me.drawn.take();
                while let Some(c) = me.list.first_child() {
                    me.list.remove(&c);
                }
            });
        });
    }

    /// Draw the delete wizard over `o` (the whole install page).
    pub fn set_host(&self, o: &gtk4::Overlay) {
        *self.host.borrow_mut() = Some(o.clone());
    }

    /// The page's words: step line, title, lead.
    fn heading(page: Page) -> (&'static str, &'static str, &'static str) {
        match page {
            Page::FullSystem => ("disk.step.os", "disk.title.os", "disk.lead.os"),
            Page::Restore => (
                "disk.step.archive",
                "disk.title.restore",
                "disk.lead.restore",
            ),
            Page::LiveArchive => ("disk.step.archive", "disk.title.archive", "disk.lead.live"),
            _ => (
                "disk.step.archive",
                "disk.title.archive",
                "disk.lead.archive",
            ),
        }
    }

    /// Draws `cards` (from [`alp_screen::disk_cards::cards`] or
    /// [`alp_screen::disk_cards::cards_for`]) for `page`.
    pub fn show_cards(self: &Rc<Self>, mut cards: Cards, page: Page) {
        let now = (
            cards.clone(),
            page,
            self.warnings.borrow().clone(),
            style::scale(),
        );
        if self.drawn.borrow().as_ref() == Some(&now) {
            return;
        }
        *self.drawn.borrow_mut() = Some(now);
        self.page.set(page);
        parts::clear(&self.list);
        let protected = match page {
            Page::LiveArchive => cards.take_protected(),
            _ => Vec::new(),
        };
        // The disk (or stick) that holds ALP-OS has a line of its own under
        // the title; it is not one of the disks that cannot be used.
        let (holds_os, locked): (Vec<Card>, Vec<Card>) =
            cards
                .locked
                .drain(..)
                .partition(|c| match c.locked.as_deref() {
                    Some("chosen_for_system") => true,
                    Some("start_stick") => matches!(page, Page::LiveArchive | Page::Restore),
                    _ => false,
                });
        cards.locked = locked;
        self.about.take();
        // Settings' page for a second disk has its own words above.
        if page != Page::SecondDisk {
            self.list.append(&self.head(page, &cards, holds_os.first()));
        }
        for c in &holds_os {
            self.list.append(&self.os_line(c));
        }
        for c in &protected {
            self.list.append(&self.protected_line(c));
        }
        self.show_old(&cards.old_archives, page);
        self.show_usable(&cards.disks, page);
        self.show_locked(&cards.locked, cards.only_locked());
        if page == Page::FullSystem && cards.disks.iter().any(Card::holds_system) {
            let n = style::Note::new("warn", "");
            style::set_strong(&n.label, &self.texts.t("disk.os.deletes"));
            n.root.set_visible(true);
            self.list.append(&n.root);
        }
        if page != Page::Restore {
            self.list
                .append(&self.legend(&cards, &protected, !holds_os.is_empty()));
        }
    }

    /// The page's words, and the small map beside them.
    fn head(&self, page: Page, cards: &Cards, holds_os: Option<&Card>) -> gtk4::Box {
        let t = &self.texts;
        let (step, title, lead) = Self::heading(page);
        let words = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(6))
            .hexpand(true)
            .valign(gtk4::Align::Center)
            .build();
        // The archive that is open comes along: one disk is asked for, not
        // the first of two.
        let only = page == Page::FullSystem && cards.keeps_archive();
        if !only {
            words.append(&step_line(&t.t(step), page != Page::FullSystem));
        }
        let name = gtk4::Box::builder().spacing(style::px(10)).build();
        if page != Page::FullSystem {
            name.append(&style::glyph("alp:pics", style::Tone::Blue, 30));
        }
        let title = style::text(&t.t(title), &["disk-title"], false);
        title.set_max_width_chars(-1);
        name.append(&title);
        words.append(&name);
        let about = gtk4::Box::builder().spacing(style::px(7)).build();
        // Nothing is asked where there is nothing to choose.
        let lead = match () {
            () if only && cards.only_locked() && cards.keeps_archive_inside() => "disk.lead.kept",
            () if only && cards.only_locked() => "disk.lead.kept_out",
            () => lead,
        };
        let lead = style::text(&t.t(lead), &["dim-label"], false);
        lead.set_max_width_chars(-1);
        about.append(&lead);
        if matches!(page, Page::FullArchive | Page::LiveArchive) {
            let tip = t.t("disk.tip");
            about.append(&style::Help::new(&tip, title.label().as_str()).button);
        }
        words.append(&about);
        let first = match page {
            Page::Restore => cards.old_archives.first(),
            _ => cards.disks.first(),
        };
        // With no disk to choose: the kind this page is for.
        let none = match page {
            Page::FullSystem => "alp:ssd",
            _ => "alp:exthdd",
        };
        let (map, about) = path_map(
            t,
            page,
            holds_os.map_or("alp:ssd", |c| c.drive.icon()),
            first.map_or(none, |c| c.drive.icon()),
        );
        self.about.replace(Some(about));
        let head = gtk4::Box::builder()
            .spacing(style::px(20))
            .margin_bottom(style::px(5))
            .build();
        head.append(&words);
        if !only {
            head.append(&map);
        }
        head
    }

    fn section(&self, key: &str, icon: &str) {
        let b = gtk4::Box::builder()
            .spacing(style::px(9))
            .css_classes(["disk-section"])
            .build();
        b.append(&style::glyph(icon, style::Tone::Blue, 20));
        b.append(&style::text(&self.texts.t(key), &["heading"], false));
        self.list.append(&b);
    }

    fn show_old(self: &Rc<Self>, old: &[Card], page: Page) {
        if old.is_empty() {
            return;
        }
        let title = match page {
            Page::Restore => "disk.old.title",
            _ => "disk.old.found",
        };
        self.section(title, "alp:recov");
        for c in old {
            self.list
                .append(&self.card(c, &["disk-card", "disk-card-archive"]));
        }
    }

    fn show_usable(self: &Rc<Self>, disks: &[Card], page: Page) {
        if disks.is_empty() {
            return;
        }
        let title = match page {
            Page::FullSystem => "disk.use.os",
            _ => "disk.use",
        };
        self.section(title, "alp:disk");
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
        for c in disks {
            let classes: &[&str] = match c.chips.first() {
                Some(Chip::Recommended) => &["disk-card", "disk-card-rec"],
                _ => &["disk-card"],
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
            if c.half {
                self.list.append(&self.half_note());
            }
            for (_, w) in self.warnings.borrow().iter().filter(|w| w.0 == c.disk) {
                self.list.append(&style::Note::new("warn", w).root);
            }
        }
    }

    /// Folded away, with their number (demo 0.28).
    /// `open`: nothing else is there, so the reasons show at once.
    fn show_locked(self: &Rc<Self>, locked: &[Card], open: bool) {
        if locked.is_empty() {
            return;
        }
        let title = self.texts.t("disk.locked.title");
        let head = gtk4::Box::builder().spacing(style::px(9)).build();
        head.append(&style::glyph("alp:lockC", style::Tone::Grey, 18));
        head.append(&style::text(&title, &["heading"], false));
        head.append(
            &gtk4::Label::builder()
                .label(locked.len().to_string())
                .css_classes(["disk-count"])
                .valign(gtk4::Align::Center)
                .build(),
        );
        let rows = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(8))
            .margin_top(style::px(9))
            .build();
        for c in locked {
            let row = self.card(c, &["disk-card", "disk-card-locked"]);
            row.set_sensitive(false);
            rows.append(&row);
            if c.half {
                rows.append(&self.half_note());
            }
        }
        self.list.append(&folded(&title, &head, &rows, open));
    }

    /// Why an old archive is not offered to restore beside ALP-OS's disk.
    fn half_note(&self) -> gtk4::Box {
        style::Note::new("info", &self.texts.t("disk.half")).root
    }

    /// "Already chosen for ALP-OS": which disk, in one line.
    fn os_line(&self, c: &Card) -> gtk4::Box {
        let t = &self.texts;
        let (words, tip) = if c.locked.as_deref() == Some("start_stick") {
            ("disk.os.stick", "disk.os.stick.tip")
        } else {
            ("disk.os.chosen", "disk.os.tip")
        };
        let words = t.t(words);
        let b = gtk4::Box::builder()
            .spacing(style::px(10))
            .css_classes(["os-line"])
            .build();
        b.append(&style::glyph("alp:check", style::Tone::Blue, 17));
        let l = style::text(&words, &["dim-label"], false);
        l.set_wrap(false);
        b.append(&l);
        let name = style::text(
            &format!("{} \u{b7} {}", c.title, c.size),
            &["os-name"],
            false,
        );
        name.set_hexpand(true);
        b.append(&name);
        b.append(&style::Help::new(&t.t(tip), &words).button);
        b
    }

    /// The disk inside that stays as it is, in one line.
    fn protected_line(&self, c: &Card) -> gtk4::Box {
        let b = gtk4::Box::builder()
            .spacing(style::px(10))
            .css_classes(["os-line", "protected"])
            .build();
        let name = with_system(c.drive, c.system, style::motion::computer());
        b.append(&style::glyph(name, style::Tone::Blue, 38));
        b.append(&style::glyph("alp:lockC", style::Tone::Blue, 18));
        let os = c.system.map_or("", System::name);
        let words = self.texts.fill("disk.protected", &[("os", os)]);
        for (words, class) in [
            (words, "os-name"),
            (self.texts.t("disk.protected.d"), "dim-label"),
        ] {
            let l = style::text(&words, &[class], false);
            l.set_wrap(false);
            b.append(&l);
        }
        b
    }

    /// What the coloured edge of a card means; `os`: a disk holds ALP-OS.
    fn legend(&self, cards: &Cards, protected: &[Card], os: bool) -> gtk4::Box {
        let line = gtk4::Box::builder().css_classes(["disk-legend"]).build();
        let b = gtk4::Box::builder()
            .spacing(style::px(18))
            .hexpand(true)
            .halign(gtk4::Align::Center)
            .build();
        line.append(&b);
        let t = &self.texts;
        let rec = cards
            .disks
            .iter()
            .any(|c| c.chips.contains(&Chip::Recommended));
        let systems: std::collections::BTreeSet<&str> = cards
            .disks
            .iter()
            .chain(&cards.locked)
            .chain(protected)
            .filter_map(|c| c.system.map(System::name))
            .collect();
        let names = systems.iter().copied().collect::<Vec<_>>().join(", ");
        let installed = t.fill("disk.legend.system", &[("os", &names)]);
        for (class, words, show) in [
            ("leg-rec", t.t("disk.legend.rec"), rec),
            (
                "leg-old",
                t.t("disk.legend.old"),
                !cards.old_archives.is_empty(),
            ),
            ("leg-os", t.t("disk.legend.os"), os),
            ("leg-off", t.t("disk.legend.off"), !cards.locked.is_empty()),
            ("leg-sys", installed, !systems.is_empty()),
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
            one.append(&style::text(&words, &["dim-label", "caption"], false));
            b.append(&one);
        }
        line.set_visible(b.first_child().is_some());
        line
    }

    /// Name and kind.
    fn names(c: &Card, class: &str) -> gtk4::Box {
        let names = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(3))
            .valign(gtk4::Align::Center)
            .build();
        let (name, kind) = c.names();
        let name = style::text(&style::disk_name(&name), &[class], false);
        name.set_max_width_chars(18);
        names.append(&name);
        if !kind.is_empty() {
            names.append(&style::text(&kind, &["dim-label", "disk-kind"], false));
        }
        names
    }

    /// The marks of a card: what is on the disk, and for an old archive
    /// whether it is locked.
    fn chips_of(&self, c: &Card, narrow: bool) -> gtk4::Box {
        let t = &self.texts;
        let chips = gtk4::Box::builder().valign(gtk4::Align::Center).build();
        style::wrap(&chips, 6);
        for ch in &c.chips {
            let (mark, more) = match ch.system_name() {
                // It can be used, once the system on it is deleted.
                Some(os) if c.locked.is_none() => {
                    let words = t.fill("disk.caution", &[("os", os)]);
                    let mark = pill(&words, "chip-red", Some(("alp:warn", style::Tone::Warn)));
                    // In a row's narrow column it stands on two lines.
                    if narrow && let Some(l) = mark.last_child().and_downcast::<gtk4::Label>() {
                        l.set_wrap(true);
                        l.set_hexpand(true);
                        l.set_max_width_chars(20);
                        // Its own width, not all there is.
                        mark.set_hexpand(false);
                    }
                    let more = match os {
                        "Windows" | "macOS" => "disk.caution.why",
                        _ => "disk.caution.other",
                    };
                    (mark, Some(t.fill(more, &[("os", os)])))
                }
                _ if *ch == Chip::FilesFound && c.locked.is_none() => {
                    (chip(*ch), Some(t.t("disk.files.more")))
                }
                _ => (chip(*ch), None),
            };
            match more {
                None => chips.append(&mark),
                Some(more) => {
                    let b = gtk4::Box::builder().spacing(style::px(6)).build();
                    b.append(&mark);
                    b.append(&style::Help::new(&more, &ch.text()).button);
                    chips.append(&b);
                }
            }
        }
        let Some(encrypted) = c.encrypted else {
            return chips;
        };
        // Under the first mark, as in the demo.
        let two = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(6))
            .valign(gtk4::Align::Center)
            .build();
        two.append(&chips);
        two.append(&self.lock_mark(encrypted));
        two
    }

    /// "Encrypted" or "Not encrypted", which says more when it is pressed.
    fn lock_mark(&self, encrypted: bool) -> gtk4::Button {
        let t = &self.texts;
        let (key, more, class, icon, ink) = match encrypted {
            true => (
                "home3.chip.encrypted",
                "disk.old.locked",
                "chip-enc",
                "alp:lockC",
                "on-sky",
            ),
            false => (
                "home3.chip.open",
                "disk.old.open",
                "chip-open",
                "alp:lockO",
                "on-lime",
            ),
        };
        let words = t.t(key);
        let inside = gtk4::Box::builder().spacing(style::px(6)).build();
        // On a white card in both looks.
        let mark = |name: &str, size| {
            let i = style::glyph(name, style::Tone::Blue, size);
            i.add_css_class(ink);
            i
        };
        inside.append(&mark(icon, 16));
        inside.append(&gtk4::Label::new(Some(&words)));
        inside.append(&mark("alp:info", 15));
        let b = style::Help::new(&t.t(more), &words).button;
        b.set_child(Some(&inside));
        b.set_css_classes(&["flat", "lock-mark", class]);
        b.set_halign(gtk4::Align::Start);
        b
    }

    /// A card's button and its "?".
    fn button(self: &Rc<Self>, c: &Card, b: &Button) -> gtk4::Box {
        let (classes, icon) = match b.tone {
            Tone::Plain => (vec!["suggested-action"], "alp:check"),
            Tone::Delete => (vec!["destructive-action"], "alp:trash"),
            Tone::Restore => (vec!["restore-action"], "alp:recov"),
        };
        let btn = style::button(icon, &b.label, &classes);
        btn.add_css_class("disk-do");
        if b.tone == Tone::Restore
            && let Some(i) = btn.child().and_then(|c| c.first_child())
        {
            i.remove_css_class("in-words");
            i.add_css_class("on-yellow");
        }
        btn.set_valign(gtk4::Align::Center);
        btn.set_width_request(style::px(198));
        btn.set_hexpand(true);
        let (me, card, what) = (self.clone(), c.clone(), b.clone());
        btn.connect_clicked(move |_| me.press(&card, &what));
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
            .spacing(style::px(16))
            .css_classes(classes.to_vec())
            .build();
        card.add_css_class("disk-card-big");
        self.mark(&card, c);
        let head = gtk4::Box::builder().spacing(style::px(10)).build();
        let art = drive_icon(c, 72);
        art.add_css_class("disk-art");
        head.append(&art);
        let names = Self::names(c, "disk-name");
        names.set_hexpand(true);
        head.append(&names);
        card.append(&head);
        card.append(&volume(c, true));
        card.append(&self.chips_of(c, false));
        let foot = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(14))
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
        let card = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .css_classes(classes.to_vec())
            .build();
        self.mark(&card, c);
        let row = gtk4::Box::builder().spacing(style::px(14)).build();
        let art = drive_icon(c, 50);
        art.add_css_class("disk-art-row");
        row.append(&art);
        // With large text on a small screen the size and the marks go under
        // the name, so that the buttons stay in the window. Otherwise every
        // row keeps its columns.
        let stacks = style::narrow() || !style::roomy();
        let words = gtk4::Box::builder().hexpand(true).build();
        match stacks {
            true => style::wrap(&words, 14),
            false => words.set_spacing(style::px(14)),
        }
        let names = Self::names(c, "disk-name");
        names.set_width_request(style::px(226));
        words.append(&names);
        // The size and the marks stay together, so that on a narrow line
        // they go under the name as one, at its left edge, instead of
        // falling apart (QA 0.3 layout #2, 150% text and more).
        let facts = gtk4::Box::builder().valign(gtk4::Align::Center).build();
        match stacks {
            true => style::wrap(&facts, 14),
            false => facts.set_spacing(style::px(14)),
        }
        facts.set_hexpand(true);
        let size = volume(c, false);
        // One width on every card, so the marks line up.
        size.set_width_request(style::px(172));
        facts.append(&size);
        let chips = self.chips_of(c, true);
        if let Some(why) = &c.locked {
            chips.append(&style::text(
                &self.texts.t(&format!("install.reason.{why}")),
                &["disk-why"],
                false,
            ));
        }
        facts.append(&chips);
        words.append(&facts);
        row.append(&words);
        let buttons = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(8))
            .valign(gtk4::Align::Center)
            .hexpand(false)
            .build();
        // Set, not only left out: the button inside asks for all the room.
        buttons.set_hexpand_set(true);
        // An archive that can be restored: to destroy it stands one step
        // further away.
        let restores = c.buttons.iter().any(|b| b.tone == Tone::Restore);
        let (away, here): (Vec<&Button>, Vec<&Button>) = c
            .buttons
            .iter()
            .partition(|b| restores && b.tone == Tone::Delete);
        for b in here {
            buttons.append(&self.button(c, b));
        }
        row.append(&buttons);
        card.append(&row);
        if !away.is_empty() {
            let more = self.details(c, &away);
            row.append(&more_button(
                &self.texts.fill("disk.more", &[("name", &c.names().0)]),
                &more,
            ));
            card.append(&more);
        }
        card
    }

    /// What is behind "⋯" of an old archive.
    fn details(self: &Rc<Self>, c: &Card, away: &[&Button]) -> gtk4::Box {
        let b = gtk4::Box::builder()
            .spacing(style::px(14))
            .css_classes(["disk-details"])
            .visible(false)
            .build();
        let words = style::text(&self.texts.t("disk.first"), &["dim-label"], false);
        words.set_hexpand(true);
        b.append(&words);
        for a in away {
            let line = self.button(c, a);
            line.set_hexpand(false);
            line.set_hexpand_set(true);
            b.append(&line);
        }
        b
    }

    /// A disk with a system on it has the warning edge, the chosen one a
    /// frame. A click anywhere on a card is its button's, and the small map
    /// shows the disk the pointer or the keyboard is on.
    fn mark(self: &Rc<Self>, card: &gtk4::Box, c: &Card) {
        if c.chips.iter().any(|ch| ch.system()) {
            card.add_css_class("disk-card-system");
        }
        if c.chips.contains(&Chip::YourChoice) {
            card.add_css_class("disk-card-chosen");
        }
        let Some(first) = c.buttons.first().filter(|_| c.locked.is_none()) else {
            return;
        };
        let click = gtk4::GestureClick::new();
        let (me, of, what) = (Rc::downgrade(self), c.clone(), first.clone());
        click.connect_released(move |_, _, _, _| {
            if let Some(me) = me.upgrade() {
                me.press(&of, &what);
            }
        });
        card.add_controller(click);
        let icon = c.drive.icon();
        let show = {
            let me = Rc::downgrade(self);
            move || {
                let about = me.upgrade().and_then(|me| me.about.borrow().clone());
                if let Some(i) = about {
                    style::set_icon(&i, icon);
                }
            }
        };
        let over = gtk4::EventControllerMotion::new();
        let now = show.clone();
        over.connect_enter(move |_, _, _| now());
        card.add_controller(over);
        let keys = gtk4::EventControllerFocus::new();
        keys.connect_enter(move |_| show());
        card.add_controller(keys);
    }

    /// What a card's button does: a delete asks first.
    fn press(self: &Rc<Self>, c: &Card, b: &Button) {
        if b.deletes() {
            self.confirm_delete(c, &b.action);
        } else {
            (self.on_pick)(&c.disk, &b.action);
        }
    }

    /// Runs the delete wizard over the cards; reports the pick only once
    /// it is confirmed.
    fn confirm_delete(self: &Rc<Self>, card: &Card, action: &Value) {
        let me = self.clone();
        let was = card.clone();
        let what = action.clone();
        // ALP-OS goes only on the disk of the first step.
        let whole = self.page.get() != Page::FullSystem;
        self.ask_delete(card, action, whole, self.root.upcast_ref(), move |ok| {
            // Not for a disk that went, or changed, behind the wizard.
            if ok && me.offers(&was, &what) {
                (me.on_pick)(&was.disk, &what);
            }
        });
    }

    /// The delete wizard for `card`, over the whole window; `done` gets the
    /// answer. It goes, with nothing confirmed, once `under`, the page that
    /// asked, is off the screen. A list alpd sent without LAST CHANCE! is
    /// refused by the wizard, and nothing is reported.
    pub fn ask_delete(
        &self,
        card: &Card,
        action: &Value,
        whole_disk: bool,
        under: &gtk4::Widget,
        done: impl Fn(bool) + 'static,
    ) {
        let Some(mut w) = Wizard::from_offer(action, &card.said) else {
            return;
        };
        w.drive = card.drive;
        w.whole_disk = whole_disk;
        w.archive = card.archive_line.clone();
        self.ask(w, under, done);
    }

    /// The pages of `w` over the whole window, as [`DiskPage::ask_delete`].
    pub fn ask(&self, w: Wizard, under: &gtk4::Widget, done: impl Fn(bool) + 'static) {
        let shade = gtk4::Box::builder().hexpand(true).vexpand(true).build();
        let shade2 = shade.clone();
        let host = self
            .host
            .borrow()
            .clone()
            .unwrap_or_else(|| self.root.clone());
        let host2 = host.clone();
        let window = under.root();
        let before = window.as_ref().and_then(|w| w.focus());
        let page = DeletePage::new(w, self.texts.clone(), move |ok| {
            host2.remove_overlay(&shade2);
            behind(&host2, true);
            // Back to the button that was pressed. Left alone, the keyboard
            // went to the first button of the window, Power, and an Enter
            // still held on Cancel pressed that.
            if let Some(w) = &window {
                w.set_focus(before.as_ref().filter(|b| b.is_mapped()));
            }
            done(ok);
        });
        if let Some(s) = outermost_stack(under, &host) {
            page.stand_over(&s);
        }
        page.root.set_hexpand(true);
        shade.append(&page.root);
        host.add_overlay(&shade);
        behind(&host, false);
        // It lies over the whole window: when this page goes (the screen
        // locks), it goes too, and nothing was confirmed.
        let (host, shade) = (host.downgrade(), shade.downgrade());
        let gone = Rc::new(std::cell::RefCell::new(None));
        let gone2 = gone.clone();
        let id = under.connect_unmap(move |page| {
            if let (Some(h), Some(s)) = (host.upgrade(), shade.upgrade())
                && s.parent().as_ref() == Some(h.upcast_ref())
            {
                h.remove_overlay(&s);
                behind(&h, true);
            }
            if let Some(id) = gone2.take() {
                page.disconnect(id);
            }
        });
        *gone.borrow_mut() = Some(id);
    }
}

/// "⋯", which opens and closes `inside`.
fn more_button(name: &str, inside: &gtk4::Box) -> gtk4::ToggleButton {
    let b = gtk4::ToggleButton::builder()
        .child(&style::icon("view-more-horizontal-symbolic", 20))
        .css_classes(["flat", "disk-more"])
        .valign(gtk4::Align::Center)
        .build();
    b.update_property(&[gtk4::accessible::Property::Label(name)]);
    b.update_state(&[gtk4::accessible::State::Expanded(Some(false))]);
    let inside = inside.clone();
    b.connect_toggled(move |b| {
        let open = b.is_active();
        inside.set_visible(open);
        b.update_state(&[gtk4::accessible::State::Expanded(Some(open))]);
    });
    b
}

/// Whether what lies under the wizard's shade can take the keyboard: Tab
/// must not reach the cards and Power behind it.
fn behind(host: &gtk4::Overlay, on: bool) {
    if let Some(c) = host.child() {
        c.set_can_focus(on);
    }
}

/// The window's pages, when `host` covers the whole window.
fn outermost_stack(w: &gtk4::Widget, host: &gtk4::Overlay) -> Option<gtk4::Widget> {
    let mut found = None;
    let mut at = w.parent();
    while let Some(p) = at.filter(|p| p != host) {
        if p.is::<gtk4::Stack>() {
            found = Some(p.clone());
        }
        at = p.parent();
    }
    found
}
