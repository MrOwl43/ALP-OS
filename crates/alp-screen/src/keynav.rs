// SPDX-License-Identifier: AGPL-3.0-or-later
//! Use without a mouse (owner, 0.2.95 laptop test). Tab, the arrows, Enter
//! and Space are GTK's own; this adds what was missing for every page at
//! once: a focus when a page leaves none, and Escape for Back and Cancel.
//! A key held down never presses the next button (style/held.rs).

use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

/// For the screen's one window: `over` holds the pages and what lies over
/// them (the delete wizard's shade), `stack` the pages.
pub fn watch(win: &adw::ApplicationWindow, over: &gtk4::Overlay, stack: &gtk4::Stack) {
    let esc = gtk4::EventControllerKey::new();
    // After the focused widget: a list, a popover or a terminal that uses
    // Escape itself keeps it.
    let (w, o, s) = (win.downgrade(), over.downgrade(), stack.downgrade());
    esc.connect_key_pressed(move |_, key, _, _| {
        let (Some(win), Some(over), Some(stack)) = (w.upgrade(), o.upgrade(), s.upgrade()) else {
            return glib::Propagation::Proceed;
        };
        if key != gtk4::gdk::Key::Escape || win.visible_dialog().is_some() {
            return glib::Propagation::Proceed;
        }
        match scope(&over, &stack).and_then(|p| way_back(&p)) {
            Some(b) => {
                b.emit_clicked();
                glib::Propagation::Stop
            }
            None => glib::Propagation::Proceed,
        }
    });
    win.add_controller(esc);
    // When the focused widget goes (a step redrawn, a list rebuilt), GTK
    // picks the next by itself: never one that deletes.
    let last: std::cell::RefCell<Option<glib::WeakRef<gtk4::Widget>>> = Default::default();
    let (o, s) = (over.downgrade(), stack.downgrade());
    win.connect_focus_widget_notify(move |win| {
        let Some(now) = gtk4::prelude::GtkWindowExt::focus(win) else {
            return;
        };
        let was = last.replace(Some(now.downgrade()));
        let gone = was.is_some_and(|w| w.upgrade().is_none_or(|w| !w.is_mapped()));
        if !gone || !deletes(&now) {
            return;
        }
        let (win, o, s) = (win.downgrade(), o.clone(), s.clone());
        glib::idle_add_local_once(move || {
            if let (Some(win), Some(over), Some(stack)) = (win.upgrade(), o.upgrade(), s.upgrade())
                && win.visible_dialog().is_none()
                && let Some(page) = scope(&over, &stack)
            {
                focus_first(&page);
            }
        });
    });
    // Pages are rebuilt, and parts of them hidden, in too many places to
    // hook each: look a few times a second.
    let (w, o, s) = (win.downgrade(), over.downgrade(), stack.downgrade());
    glib::timeout_add_local(std::time::Duration::from_millis(250), move || {
        let (Some(win), Some(over), Some(stack)) = (w.upgrade(), o.upgrade(), s.upgrade()) else {
            return glib::ControlFlow::Break;
        };
        let lost = gtk4::prelude::GtkWindowExt::focus(&win).is_none_or(|f| !f.is_mapped());
        if lost
            && win.visible_dialog().is_none()
            && let Some(page) = scope(&over, &stack)
        {
            focus_first(&page);
        }
        glib::ControlFlow::Continue
    });
}

/// What the keyboard is on: the shade over the window when there is one
/// (the pages behind it then cannot take the focus), else the page.
fn scope(over: &gtk4::Overlay, stack: &gtk4::Stack) -> Option<gtk4::Widget> {
    if over.child().is_some_and(|c| !c.can_focus()) {
        return over.last_child();
    }
    stack.visible_child()
}

/// Every widget of `w` the keyboard can be on, in reading order.
pub(crate) fn reachable(w: &gtk4::Widget, out: &mut Vec<gtk4::Widget>) {
    if !w.is_child_visible() || !w.is_visible() || !w.is_sensitive() || !w.can_focus() {
        return;
    }
    let container = w.is::<gtk4::ScrolledWindow>()
        || w.is::<gtk4::Viewport>()
        || w.is::<gtk4::ListBox>()
        || w.is::<gtk4::FlowBox>()
        // Its header row inside takes the keyboard, not the row itself.
        || w.is::<adw::ExpanderRow>();
    if w.is_focusable() && !container && w.is_mapped() {
        out.push(w.clone());
    }
    let mut c = w.first_child();
    while let Some(x) = c {
        reachable(&x, out);
        c = x.next_sibling();
    }
}

fn is_back(w: &gtk4::Widget) -> bool {
    w.has_css_class("cancel-big")
        // A Back button with words only.
        || w.has_css_class("way-back")
        || w.downcast_ref::<gtk4::Button>()
            .and_then(|b| b.child())
            .and_downcast::<adw::ButtonContent>()
            .is_some_and(|c| c.icon_name() == "go-previous-symbolic")
}

/// The page's Back or Cancel, which Escape presses.
fn way_back(page: &gtk4::Widget) -> Option<gtk4::Button> {
    let mut all = Vec::new();
    reachable(page, &mut all);
    let cancel = all.iter().find(|w| w.has_css_class("cancel-big"));
    cancel
        .or_else(|| all.iter().find(|w| is_back(w)))
        .and_then(|w| w.clone().downcast().ok())
}

fn deletes(w: &gtk4::Widget) -> bool {
    w.has_css_class("destructive-action") || w.has_css_class("guarded")
}

/// Gives the page's focus to the first thing on it. On a page that deletes
/// (a slide, or a button marked as such): the slide, where one press does
/// nothing, else Back or Cancel.
pub fn focus_first(page: &gtk4::Widget) {
    let mut all = Vec::new();
    reachable(page, &mut all);
    let risky = all.iter().any(deletes);
    let slide = all
        .iter()
        .filter(|w| w.has_css_class("slide-knob") || w.has_css_class("hold"));
    // In order of choice; the first that takes the focus wins.
    let _ = slide
        .chain(all.iter().filter(|w| risky && is_back(w)))
        .chain(
            all.iter()
                .filter(|w| !is_back(w) && !deletes(w) && !w.has_css_class("help-btn")),
        )
        .chain(all.iter().filter(|w| !deletes(w)))
        .any(|w| w.grab_focus());
}

#[cfg(test)]
pub fn way_back_of(page: &gtk4::Widget) -> Option<gtk4::Button> {
    way_back(page)
}
