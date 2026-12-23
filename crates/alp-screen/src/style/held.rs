// SPDX-License-Identifier: AGPL-3.0-or-later
//! Which keys are down, over every window: a key that was already down when
//! a page opened (Enter on the password box, not let go) repeats, and its
//! repeats must not count as a new press on the page's slide. A key let go
//! while another program has the keyboard stays noted as down until its next
//! release: the slide then asks for one press more, never for one less.

use alp_screen::holdkey::Down;
use gtk4::prelude::*;
use std::cell::RefCell;

thread_local! {
    static DOWN: RefCell<Down> = RefCell::default();
}

#[cfg(test)]
pub fn press(code: u32) {
    DOWN.with_borrow_mut(|d| {
        d.release(code);
        d.press(code);
    });
}

/// Watches the keys of every window, those made later too.
pub fn watch() {
    let windows = gtk4::Window::toplevels();
    let on_all = |l: &gtk4::gio::ListModel, from: u32, n: u32| {
        for w in (from..from + n).filter_map(|i| l.item(i).and_downcast::<gtk4::Window>()) {
            on(&w);
        }
    };
    on_all(&windows, 0, windows.n_items());
    windows.connect_items_changed(move |l, at, _, added| on_all(l, at, added));
}

fn on(w: &gtk4::Window) {
    let keys = gtk4::EventControllerKey::new();
    keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let weak = w.downgrade();
    keys.connect_key_pressed(move |_, key, code, _| {
        DOWN.with_borrow_mut(|d| d.press(code));
        // Enter held down on one page must not press its way through the
        // next ones.
        use gtk4::gdk::Key;
        let held = matches!(key, Key::Return | Key::KP_Enter | Key::space) && !fresh();
        let on_button = weak
            .upgrade()
            .and_then(|w| gtk4::prelude::GtkWindowExt::focus(&w))
            .is_some_and(|f| f.is::<gtk4::Button>() || f.is::<gtk4::ListBoxRow>());
        if held && on_button {
            gtk4::glib::Propagation::Stop
        } else {
            gtk4::glib::Propagation::Proceed
        }
    });
    keys.connect_key_released(|_, _, code, _| DOWN.with_borrow_mut(|d| d.release(code)));
    w.add_controller(keys);
}

/// Whether the press being handled is a new one, not the repeat of a key
/// that is still down.
pub fn fresh() -> bool {
    DOWN.with_borrow(Down::fresh)
}
