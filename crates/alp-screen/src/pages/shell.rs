// SPDX-License-Identifier: AGPL-3.0-or-later
//! The frame of Settings as in demo 0.39 (`.set`): the whole window, the
//! list of tabs 260 wide at the left edge, the open page in all the room
//! that is left, and the bottom bar with Done. The pages
//! themselves come from their own files; `main.rs` fills the list.

use std::cell::Cell;

use alp_screen::i18n::Texts;
use gtk4::prelude::*;
use libadwaita as adw;

use crate::style::{self, Tone};

#[allow(dead_code)] // for main.rs: docs/plans/0.3-demo-same-main.patch
const SIDE: i32 = 260;
#[allow(dead_code)] // for main.rs: docs/plans/0.3-demo-same-main.patch
/// No real limit: the page takes the window's width (demo 0.39).
const PANE: i32 = 8000;
#[allow(dead_code)] // for main.rs: docs/plans/0.3-demo-same-main.patch
const GAP: i32 = 24;

/// Room between a page and its scroll bar at the right edge.
const RIGHT: i32 = 16;

thread_local! {
    /// Set once the frame with Done stands: the top bar then needs no way
    /// home of its own on Settings.
    static HAS_DONE: Cell<bool> = const { Cell::new(false) };
}

/// Whether Settings has its Done button.
pub fn has_done() -> bool {
    HAS_DONE.get()
}

/// What stands over a tab's page: its name, or the demo's own words for it.
#[allow(dead_code)] // for main.rs: docs/plans/0.3-demo-same-main.patch
pub fn heading(texts: &Texts, id: &str, name: &str) -> String {
    match id {
        "time" => texts.t("set3.head.time"),
        "disks" => texts.t("alldisks.title"),
        _ => name.to_string(),
    }
}

/// The icon of a tab and its colour (demo: `SETTABS` and `COL`).
#[allow(dead_code)] // for main.rs: docs/plans/0.3-demo-same-main.patch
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

/// Puts the frame together. `head` is what stands over every page (its
/// name, the message line); `done` leads back to Home.
#[allow(dead_code)] // for main.rs: docs/plans/0.3-demo-same-main.patch
pub fn frame(
    texts: &Texts,
    side: &gtk4::ScrolledWindow,
    head: &[&gtk4::Widget],
    pages: &gtk4::Stack,
    done: impl Fn() + 'static,
) -> gtk4::Box {
    side.set_width_request(style::px(SIDE));
    side.set_margin_start(0);
    style::no_bar(side);
    let pane = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(style::px(8))
        .hexpand(true)
        .css_classes(["settings-pane"])
        .build();
    for w in head {
        w.set_margin_start(0);
        w.set_margin_end(style::px(RIGHT));
        w.set_margin_top(0);
        w.set_margin_bottom(0);
        pane.append(*w);
    }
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
    let both = gtk4::Box::builder()
        .spacing(style::px(GAP))
        .vexpand(true)
        .build();
    both.append(side);
    both.append(&pane);

    let go = style::button(
        "go-next-symbolic",
        &texts.t("common.done"),
        &["suggested-action", "pill"],
    );
    go.connect_clicked(move |_| done());
    let page = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .build();
    let window = style::window(&both, SIDE + GAP + PANE + 4);
    window.set_margin_top(style::px(18));
    window.set_margin_bottom(style::px(12));
    // The list stands at the window's left edge (demo 0.39: 20 px).
    window.set_margin_start(style::px(20));
    // The page's scroll bar is at the right edge of the screen.
    window.set_margin_end(0);
    page.append(&window);
    page.append(&style::foot_bar(go.upcast_ref()));
    HAS_DONE.set(true);
    page
}
