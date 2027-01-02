// SPDX-License-Identifier: AGPL-3.0-or-later
//! The 0.3 disk choice pages (clickable demo 0.27 "osdisk" and "disk"):
//! one card per disk, grouped as in the demo, from
//! [`alp_screen::disk_cards`]. A plain button reports the choice; a red
//! one first runs the delete wizard ([`crate::delete_page`]) and reports
//! only after LAST CHANCE! is confirmed. Nothing is written here.

use std::rc::Rc;

use alp_screen::disk_cards::{Card, Cards, Chip, Page, Tone};
use alp_screen::i18n::Texts;
use alp_screen::pictures::{Computer, Ink};
use gtk4::prelude::*;
use serde_json::Value;

use crate::delete_page::DeletePage;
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
    /// What is drawn now: the same again keeps the page as it is (an open
    /// list, the keyboard).
    drawn: std::cell::RefCell<Option<Drawn>>,
}

/// The cards, the page they are for, and the warnings under them.
type Drawn = (Cards, Page, Vec<(String, String)>);

fn chip(c: Chip) -> gtk4::Box {
    let (class, icon) = match c {
        Chip::Recommended => ("chip-ok", Some(("alp:check", style::Tone::Ok))),
        Chip::Empty | Chip::NotAvailable => ("chip-plain", None),
        Chip::FilesFound => ("chip-warn", Some(("alp:folder", style::Tone::Warn))),
        Chip::Encrypted | Chip::HasWindows | Chip::HasMacOs | Chip::HasAlpOs => ("chip-warn", None),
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
        b.append(&style::glyph(name, tone, 16));
    }
    let l = style::text(words, &[], false);
    l.set_wrap(false);
    b.append(&l);
    b
}

fn drive_icon(c: &Card, size: i32) -> gtk4::Image {
    let i = style::glyph(c.drive.icon(), style::Tone::Blue, size);
    i.add_css_class("disk-blue");
    i.set_valign(gtk4::Align::Center);
    i
}

/// Two photos on a folder: what goes onto the archive's disk (demo 0.28).
fn media(t: &str, paper: &str) -> String {
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 -4 60 60\">\
         <path fill=\"{t}\" d=\"M3 10Q3 6 7 6H20Q22 6 24 8L28 12H43Q47 12 47 16V34Q47 38 43 38H7Q3 38 3 34Z\"/>\
         <path d=\"M3 17H47\" stroke=\"{paper}\" stroke-width=\"2\"/>\
         <g transform=\"translate(25 24)\"><rect x=\"-1\" y=\"-1\" width=\"34\" height=\"26\" rx=\"5\" fill=\"{t}\" \
         stroke=\"{paper}\" stroke-width=\"3\"/><circle cx=\"23\" cy=\"6.5\" r=\"3\" fill=\"{paper}\"/>\
         <path d=\"M3 20L12 8L19 16L23 12L29 20Z\" fill=\"{paper}\"/></g></svg>"
    )
}

/// The small map beside the title: ALP-OS from the stick (or onto the
/// computer), and the photos onto the archive disk. The part this page is
/// not about stands back; a finished first part has a tick.
fn path_map(t: &Texts, page: Page, disks: Option<(&str, &str)>) -> gtk4::Box {
    let map = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .valign(gtk4::Align::Center)
        .css_classes(["path-map"])
        .build();
    let on_os = page == Page::FullSystem;
    let full = matches!(page, Page::FullSystem | Page::FullArchive);
    let pc = match style::motion::computer() {
        Computer::Laptop => "alp:laptoptop",
        Computer::Desktop => "alp:display",
    };
    let drawing = |name: &str, size: i32| {
        let i = style::glyph(name, style::Tone::Blue, size);
        i.add_css_class("in-words");
        i
    };
    let (os, archive) = disks.unwrap_or(("alp:ssd", "alp:exthdd"));
    let photos = gtk4::Image::new();
    let ink = Ink::card(style::dark());
    style::paint_drawing(&photos, &media(ink.text, ink.paper), 54, ink.text);
    let lines = [
        (
            "1",
            drawing(if full { os } else { "alp:usbr" }, 34),
            t.t(if page == Page::LiveArchive {
                "disk.map.live"
            } else {
                "disk.map.os"
            }),
            drawing(pc, 43),
            on_os,
        ),
        (
            "2",
            photos,
            t.t("disk.map.archive"),
            drawing(archive, 34),
            !on_os,
        ),
    ];
    for (n, from, words, to, now) in lines {
        let l = gtk4::Box::builder()
            .spacing(style::px(7))
            .css_classes(["path-line"])
            .build();
        let num = gtk4::Label::builder()
            .label(n)
            .css_classes(["path-no"])
            .valign(gtk4::Align::Center)
            .build();
        let num = gtk4::Overlay::builder().child(&num).build();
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
        let w = style::text(&words, &["path-word"], true);
        w.set_wrap(false);
        // The arrow: a thin line with its point at the end.
        let arrow = gtk4::Box::builder().margin_top(style::px(2)).build();
        let line = gtk4::Separator::builder()
            .hexpand(true)
            .valign(gtk4::Align::Center)
            .margin_start(style::px(7))
            .css_classes(["path-arrow"])
            .build();
        arrow.append(&line);
        let point = style::icon("go-next-symbolic", 11);
        point.add_css_class("path-point");
        arrow.append(&point);
        let track = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .valign(gtk4::Align::Center)
            .hexpand(true)
            .build();
        track.append(&w);
        track.append(&arrow);
        l.append(&track);
        l.append(&to);
        if !now {
            l.set_opacity(if on_os { 0.68 } else { 0.55 });
        }
        map.append(&l);
    }
    // Set, not only left out: the arrows inside ask for all the room.
    map.set_hexpand(false);
    map
}

/// Two short bars before "Step 1: ALP-OS": which of the two disks this is.
fn step_line(step: &str) -> gtk4::Box {
    let b = gtk4::Box::builder().spacing(style::px(10)).build();
    let second = step.starts_with("Step 2");
    if step.starts_with("Step") {
        let bars = gtk4::Box::builder()
            .spacing(style::px(4))
            .valign(gtk4::Align::Center)
            .build();
        for class in if second {
            ["was", "now"]
        } else {
            ["now", "later"]
        } {
            bars.append(
                &gtk4::Box::builder()
                    .css_classes(["pair-bar", class])
                    .build(),
            );
        }
        b.append(&bars);
    }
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
    words.append(&part("disk-bar"));
    b.append(&words);
    b
}

/// A line that opens and closes `inside`, with its arrow at the far end
/// (demo 0.28).
fn folded(name: &str, head: &gtk4::Box, inside: &gtk4::Box) -> gtk4::Box {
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
    let fold = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .css_classes(["disk-fold"])
        .build();
    fold.append(&b);
    fold.append(inside);
    fold
}

/// The map once both of its parts are chosen: the pictures of the disk of
/// ALP-OS (`None`: it stays on the stick) and of the archive's disk.
pub fn chosen_map(t: &Texts, os: Option<&str>, archive: &str) -> gtk4::Box {
    let page = if os.is_some() {
        Page::FullArchive
    } else {
        Page::LiveArchive
    };
    let m = path_map(t, page, Some((os.unwrap_or_default(), archive)));
    m.set_width_request(style::px(380));
    m.add_css_class("disk-page");
    m
}

impl DiskPage {
    /// Part of a page that scrolls (`install.rs`, `add_disk.rs`).
    pub fn embedded(texts: Rc<Texts>, on_pick: OnPick) -> Rc<Self> {
        let list = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(10))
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
        self.drawn.borrow().as_ref().is_some_and(|(c, _, _)| {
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
                "Restore an existing or old ALP-Archive",
                "Choose the hard disk with your old ALP-Archive.",
            ),
            // Demo 0.28: ALP-OS Live stays on the stick.
            Page::LiveArchive => (
                "Step 2: ALP-Archive",
                "Where will your ALP-Archive be created?",
                "Choose ALP-Archive disk. ALP-OS LIVE stays on the USB stick.",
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
        let now = (cards.clone(), page, self.warnings.borrow().clone());
        if self.drawn.borrow().as_ref() == Some(&now) {
            return;
        }
        *self.drawn.borrow_mut() = Some(now);
        self.page.set(page);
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
            words.append(&step_line(step));
            let name = gtk4::Box::builder().spacing(style::px(10)).build();
            let archive = matches!(page, Page::FullArchive | Page::LiveArchive);
            if archive {
                name.append(&style::glyph("alp:pics", style::Tone::Blue, 30));
            }
            let title = style::text(title, &["disk-title"], false);
            title.set_max_width_chars(-1);
            name.append(&title);
            words.append(&name);
            let about = gtk4::Box::builder().spacing(style::px(7)).build();
            let lead = style::text(lead, &["dim-label"], false);
            lead.set_max_width_chars(-1);
            about.append(&lead);
            if archive {
                let tip = self.texts.t("disk.tip");
                about.append(&style::Help::new(&tip, title.label().as_str()).button);
            }
            words.append(&about);
        }
        let head = gtk4::Box::builder().spacing(style::px(20)).build();
        head.append(&words);
        if setup && page != Page::Restore {
            head.append(&path_map(&self.texts, page, None));
        }
        if setup {
            self.list.append(&head);
        }
        let Cards {
            old_archives,
            disks: usable,
            locked,
        } = cards;
        // The disk (or stick) that holds ALP-OS has a line of its own under
        // the title; it is not one of the disks that cannot be used.
        let (holds_os, locked): (Vec<Card>, Vec<Card>) =
            locked.into_iter().partition(|c| match c.locked.as_deref() {
                Some("chosen_for_system") => true,
                Some("start_stick") => page == Page::LiveArchive,
                _ => false,
            });
        for c in &holds_os {
            self.list.append(&self.os_line(c));
        }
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
        let has_rec = usable.iter().any(|c| c.chips.contains(&Chip::Recommended));
        let has_system = usable
            .iter()
            .chain(&locked)
            .any(|c| c.chips.iter().any(|ch| ch.system()));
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
                    .max_children_per_line(2)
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
                if c.half {
                    self.list.append(&self.half_note());
                }
                for (_, w) in self.warnings.borrow().iter().filter(|w| w.0 == c.disk) {
                    self.list.append(&style::Note::new("warn", w).root);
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
                    .css_classes(["disk-count"])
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
                if c.half {
                    rows.append(&self.half_note());
                }
            }
            let fold = folded(&self.texts.t("disk.locked.title"), &head, &rows);
            self.list.append(&fold);
        }
        if page == Page::FullSystem && usable.iter().any(|c| c.chips.iter().any(|ch| ch.system())) {
            let n = style::Note::new("warn", "");
            style::set_strong(&n.label, &self.texts.t("disk.os.deletes"));
            n.root.set_visible(true);
            self.list.append(&n.root);
        }
        self.list
            .append(&self.legend(!holds_os.is_empty(), has_rec, old, has_system, has_locked));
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

    /// What the coloured edge of a card means.
    fn legend(&self, os: bool, rec: bool, old: bool, system: bool, locked: bool) -> gtk4::Box {
        let line = gtk4::Box::builder().css_classes(["disk-legend"]).build();
        let b = gtk4::Box::builder()
            .spacing(style::px(18))
            .hexpand(true)
            .halign(gtk4::Align::Center)
            .build();
        line.append(&b);
        for (class, key, show) in [
            ("leg-rec", "disk.legend.rec", rec),
            ("leg-old", "disk.legend.old", old),
            ("leg-sys", "disk.legend.system", system),
            ("leg-os", "disk.legend.os", os),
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
        line.set_visible(b.first_child().is_some());
        line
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
            names.append(&style::text(
                c.kind_shown.as_str(),
                &["dim-label", "disk-kind"],
                false,
            ));
        }
        names
    }

    fn chips_of(&self, c: &Card) -> gtk4::Box {
        let chips = gtk4::Box::builder().valign(gtk4::Align::Center).build();
        style::wrap(&chips, 6);
        for ch in &c.chips {
            chips.append(&chip(*ch));
        }
        let Some(encrypted) = c.encrypted else {
            return chips;
        };
        let (key, class, icon) = match encrypted {
            true => ("home3.chip.encrypted", "chip-enc", "alp:lockC"),
            false => ("home3.chip.open", "chip-open", "alp:lockO"),
        };
        let lock = pill(&self.texts.t(key), class, Some((icon, style::Tone::Blue)));
        if let Some(i) = lock.first_child() {
            // On a white card in both looks.
            i.add_css_class(if encrypted { "on-sky" } else { "on-lime" });
        }
        // Under the first mark, as in the demo.
        let two = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(6))
            .valign(gtk4::Align::Center)
            .build();
        two.append(&chips);
        lock.set_halign(gtk4::Align::Start);
        two.append(&lock);
        two
    }

    /// A card's button and its "?".
    fn button(self: &Rc<Self>, c: &Card, b: &alp_screen::disk_cards::Button) -> gtk4::Box {
        let (classes, icon) = match b.tone {
            Tone::Plain => (vec!["suggested-action"], "alp:check"),
            Tone::Delete => (vec!["destructive-action"], "alp:trash"),
            Tone::Restore => (vec!["restore-action", "pill"], "alp:recov"),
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
        btn.set_tooltip_text(Some(b.help));
        let me = self.clone();
        let disk = c.disk.clone();
        let card = c.clone();
        let action = b.action.clone();
        let deletes = b.deletes();
        btn.connect_clicked(move |_| {
            if deletes {
                me.confirm_delete(&card, &action);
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
            .spacing(style::px(16))
            .css_classes(classes.to_vec())
            .build();
        card.add_css_class("disk-card-big");
        mark_system(&card, c);
        let head = gtk4::Box::builder().spacing(style::px(10)).build();
        let art = drive_icon(c, 72);
        art.add_css_class("disk-art");
        head.append(&art);
        let names = Self::names(c, "disk-name");
        names.set_hexpand(true);
        head.append(&names);
        card.append(&head);
        card.append(&volume(c, true));
        card.append(&self.chips_of(c));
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
        let row = gtk4::Box::builder()
            .spacing(style::px(14))
            .css_classes(classes.to_vec())
            .build();
        mark_system(&row, c);
        let art = drive_icon(c, 50);
        art.add_css_class("disk-art-row");
        row.append(&art);
        // With large text on a small screen the size and the marks go under
        // the name, so that the buttons stay in the window.
        let words = gtk4::Box::builder().hexpand(true).build();
        style::wrap(&words, 14);
        let names = Self::names(c, "disk-name");
        names.set_width_request(style::px(156));
        words.append(&names);
        // The size and the marks stay together, so that on a narrow line
        // they go under the name as one, at its left edge, instead of
        // falling apart (QA 0.3 layout #2, 150% text and more).
        let facts = gtk4::Box::builder().valign(gtk4::Align::Center).build();
        style::wrap(&facts, 14);
        let size = volume(c, false);
        // One width on every card, so the marks line up.
        size.set_width_request(style::px(182));
        facts.append(&size);
        let chips = self.chips_of(c);
        if let Some(why) = &c.locked {
            chips.append(&style::text(
                &self.texts.t(&format!("install.reason.{why}")),
                &["dim-label"],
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
        for b in &c.buttons {
            buttons.append(&self.button(c, b));
        }
        row.append(&buttons);
        row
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
        let Some(mut w) = alp_screen::delete_wizard::Wizard::from_offer(action, &card.title) else {
            return;
        };
        w.drive = card.drive;
        w.whole_disk = whole_disk;
        w.archive = card.archive_line.clone();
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

/// A disk with Windows or macOS on it has the warning edge.
fn mark_system(card: &gtk4::Box, c: &Card) {
    if c.chips.iter().any(|ch| ch.system()) {
        card.add_css_class("disk-card-system");
    }
}
