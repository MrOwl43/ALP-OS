// SPDX-License-Identifier: AGPL-3.0-or-later
//! The 0.3 Home, photos first (UX review 2026-12-22, proposal 2), drawn
//! from the pure model [`alp_screen::home_view`]: the photos with their
//! gallery and files, one line for each phone, the room left, and one line
//! for the computer that opens its figures (System, Network, Disks).
//! There is no strip of recent photos: alpd has no route that gives the
//! screen any (docs/plans/0.3-ux-review.md), and none are invented. The
//! banner at the top uses the page's own
//! status disc, headline and line (`main.rs`).
//!
//! The tiles are built again only when the model changes, so a state
//! answer every few seconds does not move the keyboard focus.

use std::cell::RefCell;
use std::rc::Rc;

use alp_screen::home_view::{Chip, Go, HomeView, Line, Tile};
use alp_screen::i18n::Texts;
use gtk4::prelude::*;
use libadwaita as adw;

use crate::style::{self, Tone};

type GoHook = Rc<RefCell<Option<Box<dyn Fn(Go)>>>>;

pub struct Home3 {
    texts: Rc<Texts>,
    /// Photos, phones and the room left.
    pub tiles: gtk4::Box,
    /// "Computer and disks: good", and its three tiles behind it.
    pub info: gtk4::Box,
    photos: gtk4::Box,
    phones: gtk4::Box,
    room: gtk4::Box,
    info_row: gtk4::FlowBox,
    info_btn: gtk4::ToggleButton,
    last: RefCell<Option<HomeView>>,
    on_go: GoHook,
}

/// The parts of Home that main.rs owns.
#[expect(
    dead_code,
    reason = "main.rs calls layout: docs/plans/0.3-ux-review.md"
)]
pub struct Parts<'a> {
    pub badge: &'a gtk4::Image,
    pub title: &'a gtk4::Label,
    pub line: &'a gtk4::Label,
    /// The buttons beside the status (Settings; the gallery's button is on
    /// the photos card and the lock is in the top bar).
    pub buttons: &'a [&'a gtk4::Button],
    /// The orange rows: something important changed.
    pub alert: &'a gtk4::Box,
    pub open_banner: &'a gtk4::Box,
    /// Things still to do; under the photos, never above them.
    pub reminders: &'a gtk4::Box,
}

/// The home page (UX review proposal 2): the status in one line on top, so
/// that the photos and the phones are in view on a 768-pixel-high screen.
#[expect(dead_code, reason = "main.rs calls it: docs/plans/0.3-ux-review.md")]
pub fn layout(p: &Parts, tiles: &Home3) -> gtk4::ScrolledWindow {
    p.badge.set_pixel_size(style::px(24));
    p.badge.add_css_class("small");
    p.badge.set_valign(gtk4::Align::Center);
    let words = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(style::px(2))
        .valign(gtk4::Align::Center)
        .hexpand(true)
        .build();
    for l in [p.title, p.line] {
        l.set_xalign(0.0);
        l.set_justify(gtk4::Justification::Left);
        l.set_halign(gtk4::Align::Start);
        words.append(l);
    }
    let head = gtk4::Box::builder()
        .spacing(style::px(16))
        .css_classes(["on-wallpaper"])
        .build();
    head.append(p.badge);
    head.append(&words);
    for b in p.buttons {
        b.set_valign(gtk4::Align::Center);
        head.append(*b);
    }
    let page = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(style::px(20))
        .margin_top(style::px(24))
        .margin_bottom(style::px(32))
        .margin_start(style::px(48))
        .margin_end(style::px(48))
        .build();
    page.append(&head);
    page.append(p.alert);
    page.append(p.open_banner);
    page.append(&tiles.tiles);
    page.append(p.reminders);
    page.append(&tiles.info);
    style::scroll(
        // sp: follows the screen scale by itself (see the lock page).
        &adw::Clamp::builder()
            .maximum_size(1200)
            .tightening_threshold(1000)
            .child(&page)
            .build(),
    )
}

impl Home3 {
    pub fn new(texts: &Rc<Texts>) -> Rc<Self> {
        let glass = |expand: bool| {
            gtk4::Box::builder()
                .orientation(gtk4::Orientation::Vertical)
                .spacing(style::px(10))
                .css_classes(["glass", "home-card"])
                .hexpand(expand)
                .build()
        };
        let photos = glass(true);
        let phones = glass(false);
        phones.set_width_request(style::px(380));
        let row = gtk4::Box::builder().spacing(style::px(18)).build();
        row.append(&photos);
        row.append(&phones);
        let room = gtk4::Box::builder()
            .spacing(style::px(12))
            .css_classes(["on-wallpaper"])
            .build();
        let tiles = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(16))
            .build();
        tiles.append(&row);
        tiles.append(&room);
        let info_row = gtk4::FlowBox::builder()
            .homogeneous(true)
            .selection_mode(gtk4::SelectionMode::None)
            .min_children_per_line(2)
            .max_children_per_line(3)
            .column_spacing(style::px(18) as u32)
            .row_spacing(style::px(18) as u32)
            .valign(gtk4::Align::Start)
            .visible(false)
            .build();
        let info_btn = gtk4::ToggleButton::builder()
            .css_classes(["pill", "glass-btn"])
            .halign(gtk4::Align::Start)
            .build();
        {
            let r = info_row.clone();
            info_btn.connect_toggled(move |b| r.set_visible(b.is_active()));
        }
        let info = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(12))
            .css_classes(["on-wallpaper"])
            .build();
        info.append(&info_btn);
        info.append(&info_row);
        Rc::new(Home3 {
            texts: texts.clone(),
            tiles,
            info,
            photos,
            phones,
            room,
            info_row,
            info_btn,
            last: RefCell::new(None),
            on_go: Rc::new(RefCell::new(None)),
        })
    }

    /// What pressing a tile or one of its buttons does.
    pub fn set_on_go(&self, f: impl Fn(Go) + 'static) {
        *self.on_go.borrow_mut() = Some(Box::new(f));
    }

    /// `shown`: the archive is open (else only the banner is on Home).
    pub fn show(&self, v: &HomeView, shown: bool) {
        self.tiles.set_visible(shown);
        self.info.set_visible(shown);
        if self.last.borrow().as_ref() == Some(v) {
            return;
        }
        *self.last.borrow_mut() = Some(v.clone());
        for b in [&self.photos, &self.phones, &self.room] {
            while let Some(c) = b.first_child() {
                b.remove(&c);
            }
        }
        let [gallery, files, phones, archive] = &v.tiles;
        self.show_photos(gallery, files, archive);
        self.show_phones(v, phones);
        self.show_room(archive);
        // The computer: one line; its figures open by themselves only when
        // one of them needs a look.
        let t = &self.texts;
        self.info_btn.set_label(&t.t(if v.computer_ok {
            "home3.computer.ok"
        } else {
            "home3.computer.look"
        }));
        if !v.computer_ok {
            self.info_btn.set_active(true);
        }
        while let Some(c) = self.info_row.first_child() {
            self.info_row.remove(&c);
        }
        for t in &v.info {
            self.info_row.append(&self.tile(t));
        }
    }

    fn buttons(&self, list: &[(&'static str, Go, bool)]) -> gtk4::Box {
        let row = gtk4::Box::builder().spacing(style::px(10)).build();
        for (key, g, main) in list {
            let classes: &[&str] = if *main {
                &["suggested-action", "pill", "light-btn"]
            } else {
                &["pill", "glass-btn"]
            };
            let b = gtk4::Button::builder()
                .label(self.texts.t(key))
                .css_classes(classes.to_vec())
                .build();
            let f = self.go(*g);
            b.connect_clicked(move |_| f());
            row.append(&b);
        }
        row
    }

    /// The photos: how many are here, then the gallery and the files.
    fn show_photos(&self, gallery: &Tile, files: &Tile, archive: &Tile) {
        let tx = &self.texts;
        let head = gtk4::Box::builder().spacing(style::px(14)).build();
        head.append(&style::chip(icon_of(gallery), tone_of(gallery.tone), 28));
        let words = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .valign(gtk4::Align::Center)
            .hexpand(true)
            .build();
        let no_disk = gallery.title.key == "home3.backup.title";
        let kept = archive.lines.first().filter(|_| !no_disk);
        words.append(&style::text(
            &kept.unwrap_or(&gallery.title).text(tx),
            &["title-2"],
            false,
        ));
        // "Ready" says nothing the button does not; anything else does.
        for l in gallery
            .lines
            .iter()
            .filter(|l| l.key != "home3.gallery.ready")
        {
            words.append(&style::text(&l.text(tx), &["dim-label"], false));
        }
        head.append(&words);
        if gallery.spinner {
            head.append(&gtk4::Spinner::builder().spinning(true).build());
        }
        self.photos.append(&head);
        let mut list = gallery.buttons.clone();
        if !no_disk {
            list.extend(files.buttons.iter().map(|(k, g, _)| (*k, *g, false)));
        }
        let row = self.buttons(&list);
        row.set_vexpand(true);
        row.set_valign(gtk4::Align::End);
        self.photos.append(&row);
    }

    /// One line for each phone; the first phone's button while there is none.
    fn show_phones(&self, v: &HomeView, tile: &Tile) {
        let tx = &self.texts;
        let title = gtk4::Box::builder().spacing(style::px(12)).build();
        title.append(&style::icon("phone-symbolic", 20));
        title.append(&style::text(&tile.title.text(tx), &["heading"], false));
        self.phones.append(&title);
        if v.phones.is_empty() {
            for l in &tile.lines {
                self.phones
                    .append(&style::text(&l.text(tx), &["dim-label"], false));
            }
        }
        for p in &v.phones {
            let row = gtk4::Box::builder().spacing(style::px(10)).build();
            let words = gtk4::Box::builder()
                .orientation(gtk4::Orientation::Vertical)
                .hexpand(true)
                .build();
            words.append(&style::text(&p.name, &["row-title"], false));
            words.append(&style::text(&p.line.text(tx), &["dim-label"], false));
            row.append(&words);
            let i = style::icon(
                if p.quiet {
                    "dialog-warning-symbolic"
                } else {
                    "object-select-symbolic"
                },
                18,
            );
            i.set_valign(gtk4::Align::Center);
            row.append(&i);
            self.phones.append(&row);
        }
        if v.more_phones > 0 {
            self.phones.append(&style::text(
                &tx.fill("home3.more_phones", &[("n", &v.more_phones.to_string())]),
                &["dim-label"],
                false,
            ));
        }
        let open = tile
            .go
            .filter(|_| tile.buttons.is_empty())
            .map(|g| ("home3.phones.title", g, false));
        let list: Vec<_> = tile.buttons.iter().copied().chain(open).collect();
        let row = self.buttons(&list);
        row.set_vexpand(true);
        row.set_valign(gtk4::Align::End);
        self.phones.append(&row);
    }

    /// The room left and what protects the photos, in one quiet line.
    fn show_room(&self, archive: &Tile) {
        let tx = &self.texts;
        if let Some(l) = archive.lines.get(1) {
            let words = home_room(l).text(tx);
            self.room.append(&style::text(&words, &["heading"], false));
        }
        for c in archive.chips.iter().filter(|c| **c != Chip::Ok) {
            self.room.append(
                &gtk4::Label::builder()
                    .label(tx.t(c.key()))
                    .css_classes(["pill-chip", chip_tone(*c).class()])
                    .valign(gtk4::Align::Center)
                    .build(),
            );
        }
    }

    fn go(&self, g: Go) -> impl Fn() + 'static {
        let hook = self.on_go.clone();
        move || {
            if let Some(f) = hook.borrow().as_ref() {
                f(g);
            }
        }
    }

    fn tile(&self, t: &Tile) -> gtk4::Widget {
        let tx = &self.texts;
        let frame = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(8))
            .css_classes(["glass"])
            .build();
        let inner = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(6))
            .margin_top(style::px(16))
            .margin_bottom(style::px(16))
            .margin_start(style::px(18))
            .margin_end(style::px(18))
            .vexpand(true)
            .build();
        let title = t.title.text(tx);
        let head = gtk4::Box::builder().spacing(style::px(12)).build();
        head.append(&style::chip(icon_of(t), tone_of(t.tone), 20));
        let name = style::text(&title, &["heading"], false);
        name.set_max_width_chars(24);
        name.set_hexpand(true);
        head.append(&name);
        inner.append(&head);
        let mut spoken = vec![title.clone()];
        for (i, l) in t.lines.iter().enumerate() {
            let words = l.text(tx);
            let label = style::text(&words, &[if i == 0 { "body" } else { "dim-label" }], false);
            // Narrow enough that four tiles fit one row of the 1200 px
            // column (demo 0.28); longer lines wrap.
            label.set_max_width_chars(24);
            if i == 0 && t.spinner {
                let line = gtk4::Box::builder().spacing(style::px(8)).build();
                let sp = gtk4::Spinner::builder().spinning(true).build();
                line.append(&sp);
                line.append(&label);
                inner.append(&line);
            } else {
                inner.append(&label);
            }
            spoken.push(words);
        }
        if let Some(pct) = t.bar {
            let bar = gtk4::LevelBar::builder()
                .min_value(0.0)
                .max_value(100.0)
                .value(f64::from(pct))
                .build();
            bar.update_property(&[gtk4::accessible::Property::Label(&title)]);
            inner.append(&bar);
        }
        if !t.chips.is_empty() {
            let row = gtk4::Box::builder().spacing(style::px(6)).build();
            for c in &t.chips {
                let words = tx.t(c.key());
                let l = gtk4::Label::builder()
                    .label(&words)
                    .css_classes(["chip", chip_tone(*c).class(), "home-chip"])
                    .build();
                row.append(&l);
                spoken.push(words);
            }
            inner.append(&row);
        }
        if !t.buttons.is_empty() {
            let row = gtk4::Box::builder()
                .spacing(style::px(8))
                .margin_top(style::px(4))
                .build();
            for (key, g, main) in &t.buttons {
                let classes: &[&str] = if *main {
                    &["suggested-action", "pill", "light-btn"]
                } else {
                    &["pill", "glass-btn"]
                };
                let b = gtk4::Button::builder()
                    .label(tx.t(key))
                    .css_classes(classes.to_vec())
                    .build();
                let f = self.go(*g);
                b.connect_clicked(move |_| f());
                row.append(&b);
            }
            inner.append(&row);
        }
        frame.append(&inner);
        let words = spoken.join(", ");
        frame.set_tooltip_text(Some(&words));
        match t.go {
            // A tile with no buttons is one big button, as in 0.2.87.
            Some(g) if t.buttons.is_empty() => {
                let b = gtk4::Button::builder()
                    .child(&frame)
                    .css_classes(["tile-btn"])
                    .build();
                b.update_property(&[gtk4::accessible::Property::Label(&words)]);
                let f = self.go(g);
                b.connect_clicked(move |_| f());
                b.upcast()
            }
            // With buttons: the buttons take the keyboard; a click on the
            // rest of the tile does what the tile does.
            Some(g) => {
                let click = gtk4::GestureClick::new();
                let f = self.go(g);
                click.connect_released(move |_, _, _, _| f());
                frame.add_controller(click);
                frame.upcast()
            }
            None => frame.upcast(),
        }
    }
}

/// "Room for about 144,000 more photos (620 GB)" from the archive tile's
/// room figures.
fn home_room(l: &Line) -> Line {
    Line {
        key: "home3.room",
        ..l.clone()
    }
}

fn icon_of(t: &Tile) -> &'static str {
    match t.title.key {
        "home3.gallery.title" => "image-x-generic-symbolic",
        "home3.backup.title" => "drive-harddisk-symbolic",
        "home3.files.title" => "folder-symbolic",
        "home3.phones.title" => "phone-symbolic",
        "home3.archive.title" if t.chips.contains(&Chip::Encrypted) => "channel-secure-symbolic",
        "home3.archive.title" => "channel-insecure-symbolic",
        "home3.system.title" => "computer-symbolic",
        "home3.network.title" => "network-wired-symbolic",
        "home3.disks.title" => "drive-multidisk-symbolic",
        _ => "object-select-symbolic",
    }
}

/// A tile's colour.
fn tone_of(tone: &str) -> Tone {
    match tone {
        "warn" => Tone::Warn,
        // Colour means something: green is good, amber needs a look, the
        // rest is neutral.
        "ok" => Tone::Ok,
        _ => Tone::Grey,
    }
}

fn chip_tone(c: Chip) -> Tone {
    match c {
        Chip::Ok => Tone::Ok,
        Chip::Disconnected => Tone::Warn,
        Chip::Encrypted => Tone::Blue,
        Chip::NotEncrypted | Chip::CannotCheck => Tone::Grey,
    }
}

/// The 0.3 Files page (S16). The archive has no file list for the screen
/// yet (alpd endpoint, plan T73), so the page shows its empty state and
/// what Files is for; `files_view` fills it once that list exists.
pub fn files_page(texts: &Texts, on_back: impl Fn() + 'static) -> gtk4::Widget {
    let title = style::text(&texts.t("files3.title"), &["title-1"], true);
    let icon = style::hero("folder-symbolic", Tone::Violet);
    let empty = style::text(&texts.t("files3.nothing"), &["lead"], true);
    let note = style::Note::new("", &texts.t("files3.note"));
    let back = style::button("go-previous-symbolic", &texts.t("common.back"), &["pill"]);
    back.set_halign(gtk4::Align::Center);
    back.connect_clicked(move |_| on_back());
    let page = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .build();
    page.append(&style::window(
        &style::panel(
            &[
                icon.upcast_ref(),
                title.upcast_ref(),
                empty.upcast_ref(),
                note.root.upcast_ref(),
                back.upcast_ref(),
            ],
            640,
        ),
        800,
    ));
    page.upcast()
}
