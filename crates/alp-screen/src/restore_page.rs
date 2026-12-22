// SPDX-License-Identifier: AGPL-3.0-or-later
//! The widgets of the restore pages (ADR 0041, demo 0.28 `rpw`, `existing`,
//! `restoring`, `restored`, `restorefail`); the logic is in
//! [`alp_screen::restore_view`], the flow in `setup.rs`.
//!
//! Demo 0.28 order (owner 2026-12-22), for an encrypted old archive picked
//! on the stick:
//! - The restore page (`setup-words`): two tabs, the ALP-OS Password or the
//!   12 recovery words, checked against the disks without changing them;
//!   while it is checked and later opened, the three steps.
//! - Opened with the words: `setup-rpw`, "Do you remember your ALP-OS
//!   Password?" (Yes: the old one, checked too; No: a new one, which goes to
//!   the disks only once the archive is open).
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
    /// The rpw page: the "remember?" question, the old password (Yes) or
    /// the new one twice (No), its line and Continue.
    pub remember: gtk4::Box,
    pub remember_yes: gtk4::ToggleButton,
    pub remember_no: gtk4::ToggleButton,
    pub rpw_old_box: gtk4::Box,
    pub rpw_old: gtk4::PasswordEntry,
    pub rpw_new_box: gtk4::Box,
    pub rpw_new1: gtk4::PasswordEntry,
    pub rpw_new2: gtk4::PasswordEntry,
    pub rpw_note: style::Note,
    pub rpw_go: gtk4::Button,
    /// The restore page's Back (to the stick's cards), before any password.
    pub back: gtk4::Button,
    /// The rpw page's Back (to the restore page, the words kept).
    pub rpw_back: gtk4::Button,
    /// Before this system has a password (the stick's cards): the restore
    /// page checks the secret with `archive/test-old`; nothing is set up yet.
    pub pre: Cell<bool>,
    /// The old archive's disk (kernel name) while `pre`.
    pub disk: std::cell::RefCell<String>,
    /// Once alpd asks for the old archive (Step::Words), open it at once
    /// with what was checked.
    pub auto: Cell<bool>,
    /// Opened with the words and "Yes, I remember it": the old password
    /// stays the one (the restored page says so).
    pub kept_old: Cell<bool>,
    /// The restore's `password/setup` got no answer (alpd may have saved
    /// it): the next state read decides (review of 75d3f3c, item 5).
    pub lost: Cell<bool>,
    /// The restore page's "No way back" line (hidden while `pre`).
    pub why: std::cell::OnceCell<gtk4::Widget>,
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
    pub words_intro: gtk4::Label,
    /// The three steps while the archive opens.
    pub steps: gtk4::Box,
    ms: crate::setup::milestones::Milestones,
    /// The restored page's password line and its Continue.
    pub done_pw: gtk4::Box,
    pub done_go: gtk4::Button,
    /// The failed page's reason and its Try again.
    pub fail_line: style::Note,
    pub fail_retry: gtk4::Button,
    /// "Open without that disk" (ADR 0041): on the restore page, the failed
    /// page and the page of an archive without encryption; shown only when
    /// a disk of the archive is not connected.
    pub without_go: [gtk4::Button; 3],
    /// The person said that this disk is lost for good.
    pub without_lost: Cell<bool>,
    /// What was right although a disk is missing, until they say so.
    pub without_held: std::cell::RefCell<Option<Held>>,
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

/// `archive/test-old`'s answer, the tab and the typed password.
pub type Held = (serde_json::Value, Tab, zeroize::Zeroizing<String>);

fn toggle(label: &str, icon: &str) -> gtk4::ToggleButton {
    let b = gtk4::ToggleButton::builder()
        .css_classes(["pill", "tab-btn"])
        .build();
    let row = gtk4::Box::builder()
        .spacing(style::px(7))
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
        // The demo's two cards; the choice shows as the lock page's does.
        let card = |key: &str| {
            let words = style::text(&t.t(key), &["heading"], true);
            gtk4::ToggleButton::builder()
                .child(&words)
                .css_classes(["opt"])
                .hexpand(true)
                .build()
        };
        let remember_yes = card("rpw.yes");
        let remember_no = card("rpw.no");
        let remember = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(8))
            .build();
        let two = pair(&remember_yes, &remember_no);
        two.set_halign(gtk4::Align::Fill);
        remember.append(&two);
        remember_yes.set_active(true);
        let rpw_old = gtk4::PasswordEntry::builder()
            .show_peek_icon(true)
            .hexpand(true)
            .build();
        let rpw_old_box = style::field(&text(t, "rpw.old.label", "Old ALP-OS Password"), &rpw_old);
        let rpw_new1 = gtk4::PasswordEntry::builder()
            .show_peek_icon(true)
            .hexpand(true)
            .build();
        let rpw_new2 = gtk4::PasswordEntry::builder()
            .show_peek_icon(true)
            .hexpand(true)
            .build();
        let rpw_new_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(12))
            .visible(false)
            .build();
        rpw_new_box.append(&style::field(
            &text(t, "rpw.new1", "New ALP-OS Password"),
            &rpw_new1,
        ));
        rpw_new_box.append(&style::field(
            &text(t, "rpw.new2", "Type the new password again"),
            &rpw_new2,
        ));
        rpw_new_box.append(
            &style::Note::new(
                "",
                &text(
                    t,
                    "rpw.new.hint",
                    "The new password replaces the old one in the restored archive.",
                ),
            )
            .root,
        );
        let rpw_note = style::Note::new("", "");
        let rpw_go = style::button(
            "go-next-symbolic",
            &t.t("common.continue"),
            &["suggested-action", "pill"],
        );
        let back = style::button("go-previous-symbolic", &t.t("restore.other"), &["pill"]);
        back.set_halign(gtk4::Align::Start);
        back.set_visible(false);
        let rpw_back = style::button("go-previous-symbolic", &t.t("common.back"), &["pill"]);
        rpw_back.set_halign(gtk4::Align::Start);

        let tab_pw = toggle(
            &text(t, "restore.tab.pw", "ALP-OS Password"),
            "dialog-password-symbolic",
        );
        let tab_words = toggle(
            &text(t, "restore.tab.words", "Your 12 recovery words"),
            "accessories-text-editor-symbolic",
        );
        let tabs = pair(&tab_pw, &tab_words);
        tabs.set_homogeneous(false);
        tabs.set_spacing(style::px(6));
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

        let words_intro = style::text(&t.t("restore.words.intro"), &["dim-label"], true);

        let ms = crate::setup::milestones::Milestones::new(
            &restore_view::MILESTONES.map(|(key, fallback)| text(t, key, fallback)),
        );
        let steps = ms.root.clone();
        steps.set_visible(false);

        let done_pw =
            crate::setup::answer_row("alp:pwd", crate::style::Tone::Warn, &t.t("pw.label"), "");
        let done_go = style::button(
            "go-next-symbolic",
            &t.t("common.continue"),
            &["suggested-action", "pill"],
        );
        let fail_line = style::Note::new("bad", "");
        let fail_retry = style::button(
            "go-next-symbolic",
            &t.t("common.tryagain"),
            &["suggested-action", "pill"],
        );
        let without_go = std::array::from_fn(|_| {
            let b = style::button(
                "folder-open-symbolic",
                &text(t, "restore.without", "Open without that disk"),
                &["pill"],
            );
            b.set_halign(gtk4::Align::Center);
            b.set_visible(false);
            b
        });
        RestoreUi {
            without_go,
            without_lost: Cell::new(false),
            without_held: std::cell::RefCell::new(None),
            remember,
            remember_yes,
            remember_no,
            rpw_old_box,
            rpw_old,
            rpw_new_box,
            rpw_new1,
            rpw_new2,
            rpw_note,
            rpw_go,
            back,
            rpw_back,
            pre: Cell::new(false),
            disk: std::cell::RefCell::new(String::new()),
            auto: Cell::new(false),
            kept_old: Cell::new(false),
            lost: Cell::new(false),
            why: std::cell::OnceCell::new(),
            tabs,
            tab_pw,
            tab_words,
            pw_box,
            pw_field,
            pw,
            pw_line,
            words_intro,
            steps,
            ms,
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

    /// Hides "Open without that disk", and what was kept for it.
    pub fn no_offer(&self) {
        for b in &self.without_go {
            b.set_visible(false);
        }
        self.without_held.borrow_mut().take();
    }

    /// The three steps: those before `at` ticked, `at` working.
    pub fn show_step(&self, at: usize) {
        self.ms.at(Some(at));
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

    /// Empties the typed passwords.
    pub fn wipe(&self) {
        self.wipe_rpw();
        self.pw.set_text("");
    }

    /// Empties the rpw page's passwords.
    pub fn wipe_rpw(&self) {
        for e in [&self.rpw_old, &self.rpw_new1, &self.rpw_new2] {
            e.set_text("");
        }
    }
}
