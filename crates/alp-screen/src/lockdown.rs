// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the screen lock takes away (audit finding 12). One rule for every
//! window, so a new one is covered without being listed here: every dialog
//! and pop-up of the window closes and every text field in it is emptied.
//! What shows a secret in a label (recovery words, chain words) is wiped by
//! its own page.

use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

/// Call once when the signed-in screen locks, before the lock page's own
/// dialogs can be open.
pub fn forget_session(window: &adw::ApplicationWindow) {
    // First the fields: a closed dialog is no longer in the window's tree.
    empty(window.upcast_ref());
    let open = window.dialogs();
    let open: Vec<adw::Dialog> = (0..open.n_items())
        .filter_map(|i| open.item(i).and_downcast())
        .collect();
    for d in open {
        d.force_close();
    }
}

fn empty(w: &gtk4::Widget) {
    if let Some(p) = w.downcast_ref::<gtk4::Popover>() {
        p.popdown();
    }
    // Typed secrets live in these: passwords, and the plain entries the
    // recovery and chain words are typed into.
    if (w.is::<gtk4::PasswordEntry>() || w.is::<gtk4::Entry>() || w.is::<adw::PasswordEntryRow>())
        && let Some(e) = w.dynamic_cast_ref::<gtk4::Editable>()
    {
        e.set_text("");
    }
    let mut child = w.first_child();
    while let Some(c) = child {
        empty(&c);
        child = c.next_sibling();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_until(done: impl Fn() -> bool, seconds: u64) {
        let context = gtk4::glib::MainContext::default();
        let start = std::time::Instant::now();
        while !done() && start.elapsed().as_secs() < seconds {
            context.iteration(false);
        }
    }

    /// Needs a display (`xvfb-run cargo test ... -- --ignored`).
    #[test]
    #[ignore = "needs a display"]
    fn locking_closes_dialogs_and_empties_typed_secrets() {
        adw::init().unwrap();
        let page = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        let hidden = gtk4::Entry::builder().text("abandon").build();
        page.append(&hidden);
        let stack = gtk4::Stack::new();
        stack.add_child(&gtk4::Label::new(None));
        stack.add_child(&page);
        let win = adw::ApplicationWindow::builder().content(&stack).build();
        win.present();

        // A dialog nobody listed: a word field, a password, a row.
        let words = gtk4::Entry::builder().text("ability").build();
        let pw = gtk4::PasswordEntry::builder().text("secret").build();
        let row = adw::PasswordEntryRow::new();
        row.set_text("secret");
        let col = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        col.append(&words);
        col.append(&pw);
        col.append(&row);
        let dialog = adw::Dialog::builder().child(&col).build();
        dialog.set_can_close(false);
        dialog.present(Some(&win));
        adw::AlertDialog::new(Some("t"), None).present(Some(&win));
        assert_eq!(win.dialogs().n_items(), 2);
        run_until(|| false, 2);

        forget_session(&win);
        // Dialogs leave the list when their closing animation ends.
        run_until(|| win.dialogs().n_items() == 0, 5);
        assert_eq!(win.dialogs().n_items(), 0);
        for text in [hidden.text(), words.text(), pw.text(), row.text()] {
            assert_eq!(text, "");
        }
    }
}
