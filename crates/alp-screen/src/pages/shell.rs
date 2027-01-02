// SPDX-License-Identifier: AGPL-3.0-or-later
//! The frame of Settings as in demo 0.39 (`.set`): the whole window, the
//! list of tabs 270 wide at the left edge on its own green, the open page in a
//! column in the middle, and the bottom bar with Back. The pages
//! themselves come from their own files; `main.rs` fills the list.

use alp_screen::i18n::Texts;
use gtk4::prelude::*;
use libadwaita as adw;

use crate::style::{self, Tone};

const SIDE: i32 = 270;
/// The column of a page, in the middle of what is left (demo 0.70).
const PANE: i32 = 650;

/// Room between a page and its scroll bar at the right edge.
const RIGHT: i32 = 16;

/// What stands over a tab's page: its name, or the demo's own words for it.
pub fn heading(texts: &Texts, id: &str, name: &str) -> String {
    match id {
        "time" => texts.t("set3.head.time"),
        "disks" => texts.t("alldisks.title"),
        _ => name.to_string(),
    }
}

/// The icon of a tab and its colour (demo: `SETTABS` and `COL`).
pub fn tab_icon(id: &str) -> gtk4::Image {
    let (icon, tone) = match id {
        "display" => ("alp:sun", Tone::Blue),
        "time" => ("alp:globe", Tone::Blue),
        "network" => ("alp:wifi", Tone::Ok),
        "sound" => ("alp:vol", Tone::Teal),
        "power" => ("alp:power", Tone::Blue),
        "mouse" => ("alp:pc", Tone::Blue),
        "phones" => ("alp:phone", Tone::Blue),
        "gallery" => ("alp:pics", Tone::Blue),
        "password" => ("alp:pwd", Tone::Warn),
        "notes" => ("alp:bell", Tone::Blue),
        "disk" | "disks" => ("alp:disk", Tone::Blue),
        "advanced" => ("alp:gear", Tone::Blue),
        _ => ("alp:info", Tone::Blue),
    };
    let i = style::glyph(icon, tone, 20);
    i.add_css_class("chip");
    i
}

/// Puts the frame together; `done` leads back to Home.
pub fn frame(
    texts: &Texts,
    side: &gtk4::ScrolledWindow,
    pages: &impl IsA<gtk4::Widget>,
    done: impl Fn() + 'static,
) -> gtk4::Box {
    style::wide(side, SIDE);
    side.set_margin_start(0);
    style::no_bar(side);
    let pane = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(style::px(8))
        .hexpand(true)
        .css_classes(["settings-pane"])
        .build();
    let mut c = pages.first_child();
    while let Some(w) = c {
        c = w.next_sibling();
        if let Some(p) = w.downcast_ref::<adw::PreferencesPage>() {
            style::widen_beside(p, PANE, RIGHT);
        } else {
            w.set_margin_end(style::px(RIGHT));
        }
    }
    pages.set_vexpand(true);
    pane.append(pages);
    let both = gtk4::Box::builder().vexpand(true).build();
    both.append(side);
    both.append(&pane);

    let go = style::button("go-previous-symbolic", &texts.t("common.back"), &["pill"]);
    go.connect_clicked(move |_| done());
    style::sheet_window(&both, &go, &[])
}
