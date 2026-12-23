// SPDX-License-Identifier: AGPL-3.0-or-later
//! Keyboard-only use (owner, 0.2.95 laptop test). Called from the one test
//! that has a display (lockdown.rs). Keys cannot be typed into GTK from a
//! test, so the controllers get their signals by hand.

use crate::dialogs::{Ctx, Slide};
use gtk4::prelude::*;
use std::cell::Cell;
use std::rc::Rc;

fn spin(ms: u64) {
    let c = gtk4::glib::MainContext::default();
    let start = std::time::Instant::now();
    while start.elapsed().as_millis() < u128::from(ms) {
        c.iteration(false);
    }
}

/// A new press of `key` on the widget's own key controllers.
fn press(w: &gtk4::Widget, key: gtk4::gdk::Key, code: u32) {
    crate::style::held_press(code);
    let all = w.observe_controllers();
    for c in (0..all.n_items()).filter_map(|i| all.item(i).and_downcast::<gtk4::EventControllerKey>())
    {
        let none = gtk4::gdk::ModifierType::empty();
        if c.emit_by_name::<bool>("key-pressed", &[&key, &code, &none]) {
            break;
        }
    }
}

pub fn run(ctx: &Ctx, win: &libadwaita::ApplicationWindow) {
    holding_enter_takes_five_seconds(ctx, win);
}

fn holding_enter_takes_five_seconds(ctx: &Ctx, win: &libadwaita::ApplicationWindow) {
    use libadwaita::prelude::*;
    let done = Rc::new(Cell::new(false));
    let d = done.clone();
    let slide = Slide::new(ctx, "slide", move || d.set(true));
    let col = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    let other = gtk4::Button::with_label("other");
    let scale = gtk4::Scale::with_range(gtk4::Orientation::Horizontal, 0.0, 100.0, 1.0);
    crate::style::hold_to_confirm(&scale);
    col.append(&other);
    col.append(&slide.root);
    col.append(&scale);
    win.set_content(Some(&col));
    spin(500);

    // Opening the slide (the last tick) takes the keyboard to it.
    other.grab_focus();
    slide.set_open(false);
    slide.set_open(true);
    let knob = gtk4::prelude::GtkWindowExt::focus(win).expect("no focus");
    assert!(knob.has_css_class("slide-knob"), "focus stayed on the tick");

    press(&knob, gtk4::gdk::Key::Return, 36);
    spin(3000);
    assert!(!done.get(), "confirmed before five seconds");
    spin(2500);
    assert!(done.get(), "a five second hold did not confirm");

    // The focus leaving ends a hold: it must not go on without the key.
    scale.grab_focus();
    press(scale.upcast_ref(), gtk4::gdk::Key::Return, 37);
    spin(500);
    assert!(scale.value() > 0.0);
    other.grab_focus();
    spin(500);
    assert_eq!(scale.value(), 0.0, "the hold went on without the focus");
}
