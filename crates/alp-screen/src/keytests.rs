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
    for c in
        (0..all.n_items()).filter_map(|i| all.item(i).and_downcast::<gtk4::EventControllerKey>())
    {
        let none = gtk4::gdk::ModifierType::empty();
        if c.emit_by_name::<bool>("key-pressed", &[&key, &code, &none]) {
            break;
        }
    }
}

pub fn run(ctx: &Ctx, win: &libadwaita::ApplicationWindow) {
    only_a_full_hold_of_enter_confirms(ctx, win);
    a_page_without_focus_gets_a_safe_one(win);
    crate::pairing::tests::run(ctx);
    crate::keywalk::the_whole_setup_by_keyboard(ctx);
}

fn a_page_without_focus_gets_a_safe_one(win: &libadwaita::ApplicationWindow) {
    use crate::style;
    use libadwaita::prelude::*;
    let back = style::button("go-previous-symbolic", "back", &["pill"]);
    let entry = gtk4::Entry::new();
    let go = style::button("go-next-symbolic", "go", &["suggested-action", "pill"]);
    let page = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    page.append(&back);
    page.append(&entry);
    page.append(&go);
    let stack = gtk4::Stack::new();
    stack.add_child(&page);
    let over = gtk4::Overlay::new();
    over.set_child(Some(&stack));
    win.set_content(Some(&over));
    gtk4::prelude::GtkWindowExt::set_focus(win, None::<&gtk4::Widget>);
    // GTK picks a first widget of its own when content appears; the app
    // clears the focus on a page change.
    spin(100);
    gtk4::prelude::GtkWindowExt::set_focus(win, None::<&gtk4::Widget>);
    spin(100);
    crate::keynav::watch(win, &over, &stack);
    let focused = || gtk4::prelude::GtkWindowExt::focus(win).expect("no focus");
    spin(600);
    assert!(focused().is_ancestor(&entry), "not the first field");

    // A page that deletes starts on Back.
    go.add_css_class("destructive-action");
    gtk4::prelude::GtkWindowExt::set_focus(win, None::<&gtk4::Widget>);
    spin(600);
    assert_eq!(
        focused(),
        back,
        "started on the deleting button's page elsewhere"
    );
    assert_eq!(
        crate::keynav::way_back_of(page.upcast_ref()),
        Some(back.clone())
    );

    // With no way back, still not on the deleting button.
    page.remove(&back);
    page.reorder_child_after(&entry, Some(&go));
    // GTK moves the focus itself once its holder is removed, to the first
    // widget: here the deleting one.
    spin(600);
    assert!(
        focused().is_ancestor(&entry),
        "started on the deleting button"
    );
    page.prepend(&back);

    // Under a shade (the delete wizard) the keyboard stays on the shade.
    let close = gtk4::Button::with_label("close");
    let shade = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    shade.append(&close);
    over.add_overlay(&shade);
    stack.set_can_focus(false);
    gtk4::prelude::GtkWindowExt::set_focus(win, None::<&gtk4::Widget>);
    spin(600);
    assert_eq!(focused(), close, "the focus is behind the shade");
    over.remove_overlay(&shade);
    stack.set_can_focus(true);
    back.grab_focus();

    // Escape is Back.
    let pressed = Rc::new(Cell::new(false));
    let p = pressed.clone();
    back.connect_clicked(move |_| p.set(true));
    let all = win.observe_controllers();
    for c in
        (0..all.n_items()).filter_map(|i| all.item(i).and_downcast::<gtk4::EventControllerKey>())
    {
        let none = gtk4::gdk::ModifierType::empty();
        c.emit_by_name::<bool>("key-pressed", &[&gtk4::gdk::Key::Escape, &9u32, &none]);
    }
    assert!(pressed.get(), "Escape did not go back");

    // Enter still down does not press the button it lands on.
    style::held_watch();
    style::held_press(36);
    let all = win.observe_controllers();
    let stopped = (0..all.n_items())
        .filter_map(|i| all.item(i).and_downcast::<gtk4::EventControllerKey>())
        .any(|c| {
            let none = gtk4::gdk::ModifierType::empty();
            // The second press of the same key without a release.
            c.emit_by_name::<bool>("key-pressed", &[&gtk4::gdk::Key::Return, &36u32, &none])
        });
    assert!(stopped, "a held Enter reaches the button");
}

fn only_a_full_hold_of_enter_confirms(ctx: &Ctx, win: &libadwaita::ApplicationWindow) {
    use libadwaita::prelude::*;
    let done = Rc::new(Cell::new(false));
    let d = done.clone();
    let slide = Slide::new(ctx, "slide", move || d.set(true));
    let col = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    let other = gtk4::Button::with_label("other");
    let held = gtk4::Button::with_label("held");
    let filled = Rc::new(Cell::new(0.0));
    let (a, b) = (filled.clone(), filled.clone());
    crate::style::hold_keys(&held, move || a.get() >= 100.0, move |v| b.set(v));
    col.append(&other);
    col.append(&slide.root);
    col.append(&held);
    win.set_content(Some(&col));
    spin(500);

    // Opening the slide (the last tick) takes the keyboard to it.
    other.grab_focus();
    slide.set_open(false);
    slide.set_open(true);
    let knob = gtk4::prelude::GtkWindowExt::focus(win).expect("no focus");
    assert!(knob.has_css_class("slide-knob"), "focus stayed on the tick");

    press(&knob, gtk4::gdk::Key::Return, 36);
    let hold = alp_screen::holdkey::HOLD_MS;
    spin(hold / 2);
    assert!(!done.get(), "confirmed too early");
    spin(hold / 2 + 500);
    assert!(done.get(), "a full hold did not confirm");

    // The focus leaving ends a hold: it must not go on without the key.
    held.grab_focus();
    press(held.upcast_ref(), gtk4::gdk::Key::Return, 37);
    spin(500);
    assert!(filled.get() > 0.0);
    other.grab_focus();
    spin(500);
    assert_eq!(filled.get(), 0.0, "the hold went on without the focus");
}
