// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the screen lock takes away (audit finding 12). One rule for every
//! window, so a new one is covered without being listed here: every dialog
//! and pop-up of the window closes and every text field in it is emptied.
//! What shows a secret in a label (recovery words, chain words) is wiped by
//! its own page.

use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

/// Stack pages that hold a password typed for them (in their actions or
/// their fields): removed, not just hidden.
pub const FORGOTTEN_PAGES: [&str; 4] = ["danger", "done", "pwchange", "encrypt"];

/// Removes [`FORGOTTEN_PAGES`] from the screen's pages.
pub fn forget_pages(stack: &gtk4::Stack) {
    // The focus would stay on a removed page's button and keep it, and the
    // password its action holds, in memory.
    if let Some(win) = stack.root().and_downcast::<gtk4::Window>() {
        gtk4::prelude::GtkWindowExt::set_focus(&win, None::<&gtk4::Widget>);
    }
    for name in FORGOTTEN_PAGES {
        if let Some(page) = stack.child_by_name(name) {
            stack.remove(&page);
        }
    }
}

/// Call once when the signed-in screen locks, before the lock page's own
/// dialogs can be open.
pub fn forget_session(window: &adw::ApplicationWindow) {
    // First the fields: a closed dialog is no longer in the window's tree.
    empty(window.upcast_ref());
    crate::quicklook::forget_full();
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
    use crate::dialogs::{Confirm, Danger, danger};

    fn run_until(done: impl Fn() -> bool, seconds: u64) {
        let context = gtk4::glib::MainContext::default();
        let start = std::time::Instant::now();
        while !done() && start.elapsed().as_secs() < seconds {
            context.iteration(false);
        }
    }

    /// The GTK checks in one test: GTK must stay on one thread.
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
        a_late_answer_shows_no_page(&win);
        crate::style::a_why_line_stands_in_the_middle(&win);
    }

    /// Pages with a password are removed; one opened after the lock is not
    /// shown; a warning page that is gone frees the password its action held.
    fn a_late_answer_shows_no_page(win: &adw::ApplicationWindow) {
        let stack = gtk4::Stack::new();
        stack.add_named(&gtk4::Label::new(None), Some("lock"));
        win.set_content(Some(&stack));
        let open = std::rc::Rc::new(std::cell::Cell::new(true));
        let ctx = crate::dialogs::Ctx {
            texts: std::rc::Rc::new(alp_screen::i18n::Texts::from_json("{}").unwrap()),
            client: std::sync::Arc::new(alp_screen::api::Client::unix("/nonexistent")),
            stack: stack.clone(),
            tx: std::sync::mpsc::channel().0,
            open_settings: Default::default(),
            local: Default::default(),
            note: std::rc::Rc::new(crate::style::Note::new("bad", "")),
            errs: Default::default(),
            open: open.clone(),
        };
        let held = std::rc::Rc::new(());
        for (kind, confirm) in [
            ("slide", Confirm::Slide("slide".into())),
            ("button", Confirm::Button("go".into())),
        ] {
            let pw = held.clone();
            danger(
                &ctx,
                Danger {
                    step: None,
                    title: String::new(),
                    lead: String::new(),
                    lose: Vec::new(),
                    keep: Vec::new(),
                    warn: None,
                    confirm,
                    working: None,
                    on_cancel: std::rc::Rc::new(|| {}),
                    on_confirm: std::rc::Rc::new(move |_| {
                        let _ = &pw;
                    }),
                    extra: None,
                },
            );
            assert_eq!(stack.visible_child_name().as_deref(), Some("danger"));
            run_until(|| false, 1);
            stack.set_visible_child_name("lock");
            forget_pages(&stack);
            run_until(|| std::rc::Rc::strong_count(&held) == 1, 5);
            assert_eq!(std::rc::Rc::strong_count(&held), 1, "password kept: {kind}");
        }

        // The delete pages before a format hold its password too.
        let pw = held.clone();
        let wizard = crate::delete_page::preview_wizard();
        let page = crate::delete_page::DeletePage::new(wizard, ctx.texts.clone(), move |_| {
            let _ = &pw;
        });
        ctx.show_page("danger", &page.root);
        drop(page);
        run_until(|| false, 1);
        stack.set_visible_child_name("lock");
        forget_pages(&stack);
        run_until(|| std::rc::Rc::strong_count(&held) == 1, 5);
        assert_eq!(std::rc::Rc::strong_count(&held), 1, "password kept: delete");

        crate::messages::the_same_messages_are_not_drawn_again(&ctx, win);
        crate::dialogs::a_closed_question_is_freed(&ctx, win, &|f| run_until(f, 2));
        crate::power::a_refusal_makes_room_for_the_lock(&ctx);
        stack.set_visible_child_name("lock");
        crate::lockalert::the_same_rows_are_not_rebuilt(&ctx);
        crate::termwin::closing_ends_the_pty(&ctx);
        crate::no_message_moves_the_tiles(&ctx, win, &|| run_until(|| false, 1));

        crate::install::a_picture_fits_over_the_title();
        crate::quicklook::full_screen_goes_when_it_locks(&ctx, win);
        win.set_content(Some(&stack));

        crate::keytests::run(&ctx, win);
        crate::files3::checks::run(&ctx, win);
        win.set_content(Some(&stack));

        open.set(false);
        ctx.show_page("danger", &gtk4::Label::new(None));
        ctx.show_page("format", &gtk4::Label::new(None));
        assert_eq!(stack.visible_child_name().as_deref(), Some("lock"));
        assert!(stack.child_by_name("danger").is_none());
        assert!(stack.child_by_name("format").is_some());
        // The pages that are always there: Files, Import, Export, Secret.
        ctx.go("format");
        stack.add_named(&gtk4::Label::new(None), Some("settings"));
        ctx.back_to("disk");
        assert_eq!(stack.visible_child_name().as_deref(), Some("lock"));
        open.set(true);
        ctx.go("format");
        assert_eq!(stack.visible_child_name().as_deref(), Some("format"));
    }
}
