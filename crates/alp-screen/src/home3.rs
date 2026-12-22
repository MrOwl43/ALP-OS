// SPDX-License-Identifier: AGPL-3.0-or-later
//! The 0.3 Home tiles (plan 0.3 S13, demo 0.28 "home"), drawn from the
//! pure model [`alp_screen::home_view`]: four tiles (Gallery or Backup
//! Disk, Files, Phones, the ALP-Archive) and the "System information" row
//! (System, Network, Disks). The banner at the top uses the page's own
//! status disc, headline and line (`main.rs`).
//!
//! The tiles are built again only when the model changes, so a state
//! answer every few seconds does not move the keyboard focus.

use std::cell::RefCell;
use std::rc::Rc;

use alp_screen::home_view::{Chip, Go, HomeView, Tile};
use alp_screen::i18n::Texts;
use gtk4::prelude::*;

use crate::style::{self, Tone};

type GoHook = Rc<RefCell<Option<Box<dyn Fn(Go)>>>>;

pub struct Home3 {
    texts: Rc<Texts>,
    /// The four tiles.
    pub tiles: gtk4::FlowBox,
    /// "System information" and its three tiles.
    pub info: gtk4::Box,
    info_row: gtk4::FlowBox,
    last: RefCell<Option<HomeView>>,
    on_go: GoHook,
}

impl Home3 {
    pub fn new(texts: &Rc<Texts>) -> Rc<Self> {
        let flow = |most: u32| {
            gtk4::FlowBox::builder()
                .homogeneous(true)
                .selection_mode(gtk4::SelectionMode::None)
                .min_children_per_line(2)
                .max_children_per_line(most)
                .column_spacing(style::px(14) as u32)
                .row_spacing(style::px(14) as u32)
                .valign(gtk4::Align::Start)
                .build()
        };
        let info = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(8))
            .build();
        // Small capitals over a thin line, as in the demo.
        let heading = style::text(&texts.t("home3.info").to_uppercase(), &["sect"], false);
        heading.set_max_width_chars(-1);
        heading.set_hexpand(true);
        let info_row = flow(3);
        info.append(&heading);
        info.append(&info_row);
        Rc::new(Home3 {
            texts: texts.clone(),
            tiles: flow(4),
            info,
            info_row,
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
        for (flow, tiles) in [(&self.tiles, &v.tiles[..]), (&self.info_row, &v.info[..])] {
            while let Some(c) = flow.first_child() {
                flow.remove(&c);
            }
            for t in tiles {
                flow.append(&self.tile(t));
            }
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
            .css_classes(["glass", edge_of(t.tone)])
            .build();
        let inner = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(6))
            .margin_top(style::px(16))
            .margin_bottom(style::px(16))
            .margin_start(style::px(16))
            .margin_end(style::px(16))
            .vexpand(true)
            .build();
        let title = t.title.text(tx);
        let head = gtk4::Box::builder().spacing(style::px(8)).build();
        head.append(&style::glyph(icon_of(t), icon_tone(t), 24));
        let name = style::text(&title, &["heading"], false);
        name.set_max_width_chars(16);
        name.set_hexpand(true);
        head.append(&name);
        inner.append(&head);
        let mut spoken = vec![title.clone()];
        for (i, l) in t.lines.iter().enumerate() {
            let words = l.text(tx);
            let label = style::text(&words, &["dim-label", "caption"], false);
            // Narrow enough that four tiles fit one row of the 960 px
            // column (demo 0.28); longer lines wrap.
            label.set_max_width_chars(20);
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
                    .css_classes([chip_tone(*c).class(), "home-chip"])
                    .build();
                row.append(&l);
                spoken.push(words);
            }
            inner.append(&row);
        }
        if !t.buttons.is_empty() {
            // At the bottom of the tile, as wide as the tile.
            let row = gtk4::Box::builder()
                .spacing(style::px(8))
                .homogeneous(true)
                .vexpand(true)
                .valign(gtk4::Align::End)
                .margin_top(style::px(4))
                .build();
            for (key, g, main) in &t.buttons {
                let classes: &[&str] = if *main { &["suggested-action"] } else { &[] };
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

fn icon_of(t: &Tile) -> &'static str {
    match t.title.key {
        "home3.gallery.title" => "alp:pics",
        "home3.files.title" => "alp:folder",
        "home3.phones.title" => "alp:phone",
        "home3.backup.title" | "home3.archive.title" | "home3.disks.title" => "alp:disk",
        "home3.system.title" => "alp:chip",
        "home3.network.title" => "alp:wifi",
        _ => "alp:check",
    }
}

/// The demo draws a tile's icon blue, but Files' and Network's in the
/// colour of the tile.
fn icon_tone(t: &Tile) -> Tone {
    match t.tone {
        "warn" => Tone::Warn,
        "files" => Tone::Violet,
        "network" => Tone::Teal,
        _ => Tone::Blue,
    }
}

/// The colour of the tile's border.
fn edge_of(tone: &str) -> &'static str {
    match tone {
        "warn" => "edge-warn",
        "files" => "edge-files",
        "phones" => "edge-phones",
        "system" => "edge-system",
        "network" => "edge-network",
        _ => "edge-ok",
    }
}

fn chip_tone(c: Chip) -> Tone {
    match c {
        Chip::Ok => Tone::Ok,
        Chip::Disconnected => Tone::Warn,
        Chip::Encrypted => Tone::Blue,
        Chip::NotEncrypted => Tone::Lime,
        Chip::CannotCheck => Tone::Grey,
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
