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
    pub tiles: gtk4::Box,
    /// "System information" and its three tiles.
    pub info: gtk4::Box,
    info_row: gtk4::Box,
    last: RefCell<Option<Drawn>>,
    on_go: GoHook,
}

/// What the tiles were built from.
type Drawn = (HomeView, Vec<&'static str>, Place);
/// The screen's width, the text size in percent, and the width left for the
/// tiles in pixels at 100%.
type Place = (i32, i32, i32);

fn room() -> Place {
    let (screen, scale) = (style::screen_size().0, style::scale());
    let side = alp_screen::status_view::room(screen, scale);
    // The page's own edges, and its most.
    let left = (f64::from(screen - side.start - side.end) / scale).min(1000.0) - 40.0;
    (screen, (scale * 100.0).round() as i32, left as i32)
}

impl Home3 {
    pub fn new(texts: &Rc<Texts>) -> Rc<Self> {
        // As high as its tiles, however high the screen is.
        let rows = || {
            gtk4::Box::builder()
                .orientation(gtk4::Orientation::Vertical)
                .spacing(style::px(14))
                .valign(gtk4::Align::Start)
                .vexpand(false)
                .build()
        };
        let info = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(8))
            .vexpand(false)
            .build();
        // Small capitals over a thin line, as in the demo.
        let heading = style::text(&texts.t("home3.info").to_uppercase(), &["sect"], false);
        heading.set_max_width_chars(-1);
        heading.set_hexpand(true);
        let info_row = rows();
        info.append(&heading);
        info.append(&info_row);
        let tiles = rows();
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
        // Built again too when the text size or the screen changes.
        let place = room();
        let now = (v.clone(), elsewhere.to_vec(), place);
        if self.last.borrow().as_ref() == Some(&now) {
            return;
        }
        *self.last.borrow_mut() = Some(now);
        // The four tiles stand in one row where there is room, else in two
        // rows of two, never three and one left alone below (QA 0.3 layout
        // #1). Counted, not left to a flow box: that kept the height of two
        // rows free under the one.
        let room = place.2;
        let four = if room >= 900 { 4 } else { 2 };
        let three = if room >= 600 { 3 } else { 2 };
        for (rows, tiles, most) in [
            (&self.tiles, &v.tiles[..], four),
            (&self.info_row, &info[..], three),
        ] {
            while let Some(c) = rows.first_child() {
                rows.remove(&c);
            }
            let most = most.min(tiles.len().max(1));
            let n = most as i32;
            let inside = (room - 14 * (n - 1)) / n - 32;
            for some in tiles.chunks(most) {
                let row = gtk4::Box::builder()
                    .homogeneous(true)
                    .spacing(style::px(14))
                    .build();
                for t in some {
                    row.append(&self.tile(t, inside));
                }
                for _ in some.len()..most {
                    row.append(&gtk4::Box::new(gtk4::Orientation::Vertical, 0));
                }
                rows.append(&row);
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

    /// `inside`: the width for its words, in pixels at 100%.
    fn tile(&self, t: &Tile, inside: i32) -> gtk4::Widget {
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
            // One below the other where they are too long for one line.
            let letters: usize = t.chips.iter().map(|c| tx.t(c.key()).chars().count()).sum();
            let row = gtk4::Box::builder()
                .orientation(if letters as i32 * 7 + 60 > inside {
                    gtk4::Orientation::Vertical
                } else {
                    gtk4::Orientation::Horizontal
                })
                .spacing(style::px(6))
                .build();
            for c in &t.chips {
                let words = tx.t(c.key());
                let lock = match c {
                    Chip::Encrypted => "alp:lockC",
                    Chip::NotEncrypted => "alp:lockO",
                    _ => "",
                };
                let chip = style::pill(lock, &words, chip_tone(*c)).root;
                chip.set_halign(gtk4::Align::Start);
                row.append(&chip);
                spoken.push(words);
            }
            inner.append(&row);
        }
        if !t.buttons.is_empty() {
            // At the bottom of the tile, as wide as the tile. Two that do
            // not fit side by side stand one above the other: next to each
            // other they made all four tiles wider, and the whole screen
            // with them (owner, 2026-12-26).
            let row = gtk4::Box::builder()
                .vexpand(true)
                .valign(gtk4::Align::End)
                .margin_top(style::px(24))
                .build();
            style::wrap(&row, 8);
            for (key, g, main) in &t.buttons {
                let classes: &[&str] = if *main { &["suggested-action"] } else { &[] };
                let b = gtk4::Button::builder()
                    .label(tx.t(key))
                    .css_classes(classes.to_vec())
                    .hexpand(true)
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
