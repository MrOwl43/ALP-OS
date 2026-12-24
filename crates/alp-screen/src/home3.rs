// SPDX-License-Identifier: AGPL-3.0-or-later
//! The 0.3 Home tiles (plan 0.3 S13, demo 0.28 "home"), drawn from the
//! pure model [`alp_screen::home_view`]: four tiles (Gallery or Backup
//! Disk, Files, Phones, the ALP-Archive) and the "System information" row
//! (System, Network, Disks). How things are stands in the status window
//! (`status_window`).
//!
//! The tiles are built again only when the model changes, so a state
//! answer every few seconds does not move the keyboard focus.

use std::cell::RefCell;
use std::rc::Rc;

use alp_screen::home_view::{Chip, Go, HomeView, Tile};
use alp_screen::i18n::Texts;
use gtk4::prelude::*;

use crate::activity::live::{self, What};
use crate::style::{self, Tone};

type GoHook = Rc<RefCell<Option<Rc<dyn Fn(Go)>>>>;

pub struct Home3 {
    texts: Rc<Texts>,
    /// The four tiles.
    pub tiles: gtk4::FlowBox,
    /// "System information" and its three tiles.
    pub info: gtk4::Box,
    info_row: gtk4::FlowBox,
    last: RefCell<Option<(HomeView, Vec<&'static str>)>>,
    on_go: GoHook,
}

impl Home3 {
    pub fn new(texts: &Rc<Texts>) -> Rc<Self> {
        let flow = |least: u32, most: u32| {
            gtk4::FlowBox::builder()
                .homogeneous(true)
                .selection_mode(gtk4::SelectionMode::None)
                .min_children_per_line(least)
                .max_children_per_line(most)
                .column_spacing(style::px(14) as u32)
                .row_spacing(style::px(14) as u32)
                .valign(gtk4::Align::Start)
                .css_classes(["home-tiles"])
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
        let info_row = flow(2, 3);
        info.append(&heading);
        info.append(&info_row);
        // The four tiles go in two pairs: one row of four where there is
        // room, else two rows of two, never three and one left alone below
        // (QA 0.3 layout #1, 150% text and more).
        let tiles = flow(1, 2);
        style::motion::comes_in(&tiles);
        style::motion::comes_in(&info_row);
        Rc::new(Home3 {
            texts: texts.clone(),
            tiles,
            info,
            info_row,
            last: RefCell::new(None),
            on_go: Rc::new(RefCell::new(None)),
        })
    }

    /// What pressing a tile or one of its buttons does.
    pub fn set_on_go(&self, f: impl Fn(Go) + 'static) {
        *self.on_go.borrow_mut() = Some(Rc::new(f));
    }

    /// `shown`: the archive is open (else Home has no tiles).
    /// `elsewhere`: the information items that stand in the status window
    /// instead (Settings > Display, demo 0.36); with none left, "System
    /// information" goes too.
    pub fn show(&self, v: &HomeView, shown: bool, elsewhere: &[&'static str]) {
        let info: Vec<Tile> = v
            .info
            .iter()
            .filter(|t| {
                alp_screen::status_view::item_of_tile(t.title.key)
                    .is_none_or(|i| !elsewhere.contains(&i))
            })
            .cloned()
            .collect();
        self.tiles.set_visible(shown);
        self.info.set_visible(shown && !info.is_empty());
        let now = (v.clone(), elsewhere.to_vec());
        if self.last.borrow().as_ref() == Some(&now) {
            return;
        }
        *self.last.borrow_mut() = Some(now);
        // As many in a row as there are (demo: `repeat(n,1fr)`).
        let n = info.len().max(1) as u32;
        self.info_row.set_min_children_per_line(n.min(2));
        self.info_row.set_max_children_per_line(n.min(3));
        for (flow, tiles) in [(&self.tiles, &v.tiles[..]), (&self.info_row, &info[..])] {
            while let Some(c) = flow.first_child() {
                flow.remove(&c);
            }
            if flow == &self.tiles {
                for two in tiles.chunks(2) {
                    let pair = gtk4::Box::builder()
                        .homogeneous(true)
                        .spacing(style::px(14))
                        .build();
                    for t in two {
                        pair.append(&self.tile(t));
                    }
                    flow.append(&pair);
                }
            } else {
                for t in tiles {
                    flow.append(&self.tile(t));
                }
            }
        }
    }

    fn go(&self, g: Go) -> impl Fn() + 'static {
        let hook = self.on_go.clone();
        move || {
            let f = hook.borrow().clone();
            if let Some(f) = f {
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
            .accessible_role(gtk4::AccessibleRole::Group)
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
        let name = style::text(&title, &["tile-name"], false);
        name.set_max_width_chars(16);
        name.set_hexpand(true);
        head.append(&name);
        inner.append(&head);
        let mut spoken = vec![title.clone()];
        // The numbers that move all the time are the graph's.
        let moving = match t.title.key {
            "home3.system.title" => Some((What::Cpu, "home3.system.cpu", "n")),
            "home3.network.title" if t.tone != "warn" => {
                Some((What::Network, "home3.network.speed", "speed"))
            }
            _ => None,
        };
        let mut moves = None;
        let still = |l: &&alp_screen::home_view::Line| {
            moving.as_ref().is_none_or(|(_, key, _)| l.key != *key)
        };
        // The number that moves ends the first line: "Temperature 41 °C ·
        // CPU 6%", "Wi-Fi · 38 MB/s now".
        let begins = moving.as_ref().and_then(|_| {
            let l = t.lines.iter().find(still)?;
            (l.key != "home3.system.disk").then(|| l.text(tx))
        });
        if let Some((what, key, name)) = moving.clone() {
            let (tx, b) = (self.texts.clone(), begins.clone());
            let (graph, words) = live::graph(what, 44, move |n| {
                let now = tx.fill(key, &[(name, n)]);
                match &b {
                    Some(b) => format!("{b} · {now}"),
                    None => now,
                }
            });
            words.set_css_classes(&["dim-label", "tile-line"]);
            inner.append(&words);
            spoken.extend(begins.clone());
            moves = Some(graph);
        }
        let skip = usize::from(begins.is_some());
        for (i, l) in t.lines.iter().filter(still).skip(skip).enumerate() {
            let words = l.text(tx);
            let label = style::text(&words, &["dim-label", "tile-line"], false);
            if l.key == "home3.network.ip" {
                label.add_css_class("small");
            }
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
        if let Some(graph) = moves {
            inner.append(&graph);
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
            // One below the other where the tile is narrow.
            let row = gtk4::FlowBox::builder()
                .selection_mode(gtk4::SelectionMode::None)
                .max_children_per_line(t.chips.len() as u32)
                .column_spacing(style::px(6) as u32)
                .row_spacing(style::px(4) as u32)
                .halign(gtk4::Align::Start)
                .css_classes(["home-tiles"])
                .can_focus(false)
                .can_target(false)
                .build();
            for c in &t.chips {
                let words = tx.t(c.key());
                let lock = match c {
                    Chip::Encrypted => "alp:lockC",
                    Chip::NotEncrypted => "alp:lockO",
                    _ => "",
                };
                row.append(&style::pill(lock, &words, chip_tone(*c)).root);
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
                .margin_top(style::px(24))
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
        style::say(&frame, &words);
        match t.go {
            // A tile with no buttons is one big button, as in 0.2.87.
            Some(g) if t.buttons.is_empty() => {
                let b = gtk4::Button::builder()
                    .child(&frame)
                    .css_classes(["tile-btn"])
                    .build();
                style::say(&b, &words);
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
