// SPDX-License-Identifier: AGPL-3.0-or-later
//! The finder's menus on the screen (demo 0.70): signs, words and keys, at
//! the pointer or under a button.

use std::rc::Rc;

use alp_screen::finder_view::menus::{Act, Entry, Item};
use gtk4::prelude::*;
use gtk4::{gdk, glib};

use super::cell::{column_box, line, row_box};
use super::signs::sign;
use crate::style;

/// An empty menu at `x`, `y` of `over`. It is gone once it closes.
pub fn popover(over: &impl IsA<gtk4::Widget>, x: f64, y: f64) -> (gtk4::Popover, gtk4::Box) {
    let b = column_box(0, &[]);
    let p = gtk4::Popover::builder()
        .child(&b)
        .has_arrow(false)
        .position(gtk4::PositionType::Bottom)
        .halign(gtk4::Align::Start)
        .css_classes(["fi-menu"])
        .build();
    p.set_parent(over);
    p.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
    p.connect_closed(|p| {
        let p = p.clone();
        // After the press that closed it was told.
        glib::idle_add_local_once(move || {
            if p.parent().is_some() {
                p.unparent();
            }
        });
    });
    (p, b)
}

/// Under the button `b`, in the coordinates of `over`.
pub fn under(b: &impl IsA<gtk4::Widget>, over: &impl IsA<gtk4::Widget>) -> (f64, f64) {
    let at = gtk4::graphene::Point::new(0.0, b.height() as f32 + 4.0);
    b.compute_point(over, &at)
        .map_or((0.0, 0.0), |p| (f64::from(p.x()), f64::from(p.y())))
}

pub fn title(words: &str) -> gtk4::Label {
    line(words, &["fi-menu-title"])
}

pub fn divider() -> gtk4::Separator {
    gtk4::Separator::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .css_classes(["fi-menu-line"])
        .build()
}

/// A button of a menu: a sign, its words, and what stands at its end.
pub fn entry(icon: &gtk4::Widget, words: &str, end: Option<&gtk4::Widget>) -> gtk4::Button {
    let inner = row_box(10, &[]);
    icon.set_size_request(style::px(16), -1);
    inner.append(icon);
    let l = line(words, &[]);
    l.set_hexpand(true);
    inner.append(&l);
    if let Some(e) = end {
        inner.append(e);
    }
    gtk4::Button::builder()
        .child(&inner)
        .css_classes(["fi-menu-item", "tile-btn"])
        .build()
}

fn of_item(i: &Item) -> gtk4::Button {
    let icon: gtk4::Widget = if i.icon.is_empty() {
        gtk4::Box::new(gtk4::Orientation::Horizontal, 0).upcast()
    } else {
        sign(i.icon, 16).upcast()
    };
    let keys = (!i.keys.is_empty()).then(|| line(i.keys, &["fi-keys"]));
    let b = entry(&icon, &i.words, keys.as_ref().map(|k| k.upcast_ref()));
    b.set_sensitive(i.on);
    if i.red {
        b.add_css_class("fi-red");
    }
    b
}

/// Shows `entries`; a press closes the menu and is told. Then the keys go on
/// in `after`.
pub fn show(
    over: &impl IsA<gtk4::Widget>,
    after: &impl IsA<gtk4::Widget>,
    (x, y): (f64, f64),
    entries: &[Entry],
    act: impl Fn(Act) + 'static,
) {
    let (p, b) = popover(over, x, y);
    let after = after.as_ref().downgrade();
    p.connect_closed(move |_| {
        if let Some(w) = after.upgrade() {
            w.grab_focus();
        }
    });
    let act = Rc::new(act);
    for e in entries {
        match e {
            Entry::Title(t) => b.append(&title(t)),
            Entry::Line => b.append(&divider()),
            Entry::Item(i) => {
                let w = of_item(i);
                let (p, act, what) = (p.downgrade(), act.clone(), i.act);
                w.connect_clicked(move |_| {
                    if let Some(p) = p.upgrade() {
                        p.popdown();
                    }
                    act(what);
                });
                b.append(&w);
            }
        }
    }
    p.popup();
}
