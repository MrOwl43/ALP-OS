// SPDX-License-Identifier: AGPL-3.0-or-later
//! The 0.3 disk choice pages (clickable demo 0.27 "osdisk" and "disk"):
//! one card per disk, grouped as in the demo, from
//! [`alp_screen::disk_cards`]. A plain button reports the choice; a red
//! one first runs the delete wizard ([`crate::delete_page`]) and reports
//! only after LAST CHANCE! is confirmed. Nothing is written here.

mod asks;
mod cards;
mod head;

use std::rc::Rc;

use alp_screen::disk_cards::{Card, Cards, Chip, Page};
use alp_screen::drive_icons::{System, with_system};
use alp_screen::i18n::Texts;
use gtk4::prelude::*;
use serde_json::Value;

use crate::plan::parts;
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
}
