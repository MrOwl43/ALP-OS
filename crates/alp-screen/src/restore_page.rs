// SPDX-License-Identifier: AGPL-3.0-or-later
//! The widgets of the restore pages (ADR 0041, demo 0.28 `rpw`, `existing`,
//! `restoring`, `restored`, `restorefail`); the logic is in
//! [`alp_screen::restore_view`], the flow in `setup.rs`.
//!
//! - On the password page, for an encrypted old archive picked on the
//!   stick: "Do you remember your ALP-OS Password?" (Yes, I remember it /
//!   No, set a new one).
//! - The restore page (`setup-words`): two tabs, the ALP-OS Password or the
//!   12 recovery words; while the archive opens, the three steps.
//! - `setup-restored` and `setup-restorefail`: the end, good or not.
//!
//! No password or word is kept here: the entries are emptied once sent.

use std::cell::Cell;

use alp_screen::i18n::Texts;
use alp_screen::restore_view::{self, Tab};
use gtk4::prelude::*;

use crate::setup::text;
use crate::style;

/// The restore page's parts and what the person chose there.
pub struct RestoreUi {
    /// Password page: the "remember?" question.
    pub remember: gtk4::Box,
    pub remember_yes: gtk4::ToggleButton,
    pub remember_no: gtk4::ToggleButton,
    /// Restore page: the two tabs.
    pub tabs: gtk4::Box,
    pub tab_pw: gtk4::ToggleButton,
    pub tab_words: gtk4::ToggleButton,
    /// The password tab: the field (hidden while the screen still holds
    /// the password set a moment ago) and its line.
    pub pw_box: gtk4::Box,
    pub pw_field: gtk4::Box,
    pub pw: gtk4::PasswordEntry,
    pub pw_line: style::Note,
    /// The words tab's first line.
    pub words_intro: style::Note,
    /// The three steps while the archive opens.
    pub steps: gtk4::Box,
    steps_rows: Vec<(gtk4::Image, gtk4::Label)>,
    /// The restored page's password line and its Continue.
    pub done_pw: style::Note,
    pub done_go: gtk4::Button,
    /// The failed page's reason and its Try again.
    pub fail_line: style::Note,
    pub fail_retry: gtk4::Button,
    /// "Do you remember your ALP-OS Password?" (`None`: not asked).
    pub remembers: Cell<Option<bool>>,
    /// The tab shown.
    pub tab: Cell<Tab>,
    /// How the last try opened it, and whether this system's password went
    /// with the words (the restored page says which password opens it).
    pub sent: Cell<(Tab, bool)>,
    /// An `archive.reopen` job ran in this setup: the restored page shows
    /// once it is done, until Continue.
    pub ran: Cell<bool>,
    pub acked: Cell<bool>,
    /// The restore page's "Lost the words?" line, hidden while it opens.
    pub foot: std::cell::OnceCell<gtk4::Widget>,
}

fn toggle(label: &str, icon: &str) -> gtk4::ToggleButton {
    let b = gtk4::ToggleButton::builder().css_classes(["pill"]).build();
    let row = gtk4::Box::builder()
        .spacing(style::px(8))
        .halign(gtk4::Align::Center)
        .build();
    row.append(&gtk4::Image::from_icon_name(icon));
    row.append(&gtk4::Label::new(Some(label)));
    b.set_child(Some(&row));
    b
}

fn pair(a: &gtk4::ToggleButton, b: &gtk4::ToggleButton) -> gtk4::Box {
    b.set_group(Some(a));
    let row = gtk4::Box::builder()
        .spacing(style::px(12))
        .halign(gtk4::Align::Center)
        .homogeneous(true)
        .build();
    row.append(a);
    row.append(b);
    row
}

impl RestoreUi {
    pub fn new(t: &Texts) -> Self {
        let remember_yes = toggle(
            &text(t, "rpw.yes", "Yes, I remember it"),
            "object-select-symbolic",
        );
        let remember_no = toggle(
            &text(t, "rpw.no", "No, set a new one"),
            "view-refresh-symbolic",
        );
        let remember = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(8))
            .visible(false)
            .build();
        remember.append(&pair(&remember_yes, &remember_no));
        for b in [&remember_yes, &remember_no] {
            b.connect_toggled(|b| {
                if b.is_active() {
                    b.add_css_class("suggested-action");
                } else {
                    b.remove_css_class("suggested-action");
                }
            });
        }
        remember_yes.set_active(true);

        let tab_pw = toggle(
            &text(t, "restore.tab.pw", "ALP-OS Password"),
            "dialog-password-symbolic",
        );
        let tab_words = toggle(
            &text(t, "restore.tab.words", "Your 12 recovery words"),
            "accessories-text-editor-symbolic",
        );
        let tabs = pair(&tab_pw, &tab_words);
        tab_pw.set_active(true);

        let pw = gtk4::PasswordEntry::builder()
            .show_peek_icon(true)
            .hexpand(true)
            .build();
        let pw_field = style::field(&text(t, "restore.pw.label", "ALP-OS Password"), &pw);
        let pw_line = style::Note::new(
            "",
            &text(
                t,
                "restore.pw.held",
                "We use the ALP-OS Password you typed a moment ago.",
            ),
        );
        let pw_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(12))
            .build();
        pw_box.append(&pw_line.root);
        pw_box.append(&pw_field);

        let words_intro = style::Note::new(
            "",
            &text(
                t,
                "restore.words.intro",
                "You received your 12 recovery words when you first set up this ALP-Archive.",
            ),
        );

        let steps = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(12))
            .halign(gtk4::Align::Center)
            .visible(false)
            .build();
        let steps_rows = restore_view::MILESTONES
            .iter()
            .map(|(key, fallback)| {
                let row = gtk4::Box::builder().spacing(style::px(12)).build();
                let img = gtk4::Image::from_icon_name("radio-symbolic");
                img.set_pixel_size(style::px(20));
                let l = style::text(&text(t, key, fallback), &["heading"], false);
                row.append(&img);
                row.append(&l);
                steps.append(&row);
                (img, l)
            })
            .collect();

        let done_pw = style::Note::new("", "");
        let done_go = style::button(
            "go-next-symbolic",
            &t.t("common.continue"),
            &["suggested-action", "pill"],
        );
        let fail_line = style::Note::new("bad", "");
        let fail_retry = style::button(
            "view-refresh-symbolic",
            &t.t("common.tryagain"),
            &["suggested-action", "pill"],
        );
        RestoreUi {
            remember,
            remember_yes,
            remember_no,
            tabs,
            tab_pw,
            tab_words,
            pw_box,
            pw_field,
            pw,
            pw_line,
            words_intro,
            steps,
            steps_rows,
            done_pw,
            done_go,
            fail_line,
            fail_retry,
            remembers: Cell::new(None),
            tab: Cell::new(Tab::Password),
            sent: Cell::new((Tab::Words, false)),
            ran: Cell::new(false),
            acked: Cell::new(false),
            foot: std::cell::OnceCell::new(),
        }
    }

    /// The three steps: those before `at` ticked, `at` working.
    pub fn show_step(&self, at: usize) {
        for (i, (img, l)) in self.steps_rows.iter().enumerate() {
            let name = match i.cmp(&at) {
                std::cmp::Ordering::Less => "object-select-symbolic",
                std::cmp::Ordering::Equal => "content-loading-symbolic",
                std::cmp::Ordering::Greater => "radio-symbolic",
            };
            img.set_icon_name(Some(name));
            l.set_opacity(if i > at { 0.6 } else { 1.0 });
        }
    }

    /// Which tabs exist (after "No, set a new one", only the words).
    pub fn sync_tabs(&self) {
        let tabs = restore_view::tabs(self.remembers.get());
        self.tab_pw.set_visible(tabs.contains(&Tab::Password));
        if !tabs.contains(&self.tab.get()) {
            self.tab.set(tabs[0]);
        }
        let words = self.tab.get() == Tab::Words;
        self.tab_words.set_active(words);
        self.tab_pw.set_active(!words);
        // The chosen tab in the main colour, like the demo's tabs.
        for (b, on) in [(&self.tab_words, words), (&self.tab_pw, !words)] {
            if on {
                b.add_css_class("suggested-action");
            } else {
                b.remove_css_class("suggested-action");
            }
        }
        // One tab only: no tab row.
        self.tabs.set_visible(tabs.len() > 1);
    }

    /// Empties the typed password.
    pub fn wipe(&self) {
        self.pw.set_text("");
    }
}
