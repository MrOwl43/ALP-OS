// SPDX-License-Identifier: AGPL-3.0-or-later
//! "Do you want to lock your ALP-Archive?" and "Pay Attention!" as in demo
//! 0.28: two cards to choose from with what happens next under them, then,
//! for an encrypted archive, one page that says what can open it. Nothing
//! is saved or sent here; the password comes after it.

use alp_screen::i18n::Texts;
use alp_screen::model::setup::LockView;
use gtk4::prelude::*;

use crate::style::{self, Tone};

/// The page's body and its controls; setup.rs owns the footer.
pub struct LockPage {
    pub root: gtk4::Box,
    choose: gtk4::Box,
    attention: gtk4::Box,
    /// "Encrypt my files" (the other card of the group is "Keep my files
    /// unlocked", the default).
    pub encrypt: gtk4::ToggleButton,
    pub open: gtk4::ToggleButton,
    /// Why encrypting is not possible, or what it erases.
    pub reason: style::Note,
    /// "Go back to unlocked files".
    pub unlocked: gtk4::Button,
    /// "I understand. Continue".
    pub understood: gtk4::Button,
}

impl LockPage {
    pub fn new(t: &Texts) -> Self {
        let root = column(0);
        let choose = column(12);
        let attention = column(8);
        root.append(&choose);
        root.append(&attention);

        // What does this mean? (?)
        let what = gtk4::Box::builder()
            .spacing(style::px(8))
            .halign(gtk4::Align::Center)
            .css_classes(["infobox"])
            .build();
        let label = style::text(&t.t("lockp.what"), &["heading"], false);
        label.set_wrap(false);
        what.append(&label);
        let more = format!("{}\n\n{}", t.t("lockp.what.open"), t.t("lockp.what.enc"));
        what.append(&style::Help::new(&more, &t.t("lockp.what")).button);
        choose.append(&what);

        let reason = style::Note::new("", "");
        choose.append(&reason.root);

        let open = card(
            "alp:lockO",
            Tone::Lime,
            &t.t("lockp.open"),
            &t.t("lockp.open.d"),
        );
        let encrypt = card(
            "alp:lockC",
            Tone::Blue,
            &t.t("lockp.enc"),
            &t.t("lockp.enc.d"),
        );
        encrypt.set_group(Some(&open));
        open.set_active(true);
        let two = gtk4::Box::builder()
            .spacing(style::px(14))
            .homogeneous(true)
            .build();
        two.append(&open);
        two.append(&encrypt);
        choose.append(&two);

        let next_open = next_box(
            t,
            true,
            &[
                ("alp:pwd", "lockp.next.open.1"),
                ("alp:lockO", "lockp.next.open.2"),
            ],
        );
        let next_enc = next_box(
            t,
            false,
            &[
                ("alp:pwd", "lockp.next.enc.1"),
                ("alp:rcode", "lockp.next.enc.2"),
                ("alp:lockC", "lockp.next.enc.3"),
                ("alp:warn", "lockp.next.enc.4"),
            ],
        );
        next_enc.set_visible(false);
        choose.append(&next_open);
        choose.append(&next_enc);
        encrypt.connect_toggled(move |b| {
            next_enc.set_visible(b.is_active());
            next_open.set_visible(!b.is_active());
        });

        for (icon, tone, title, line) in [
            ("alp:lockC", Tone::Blue, "lockp.att.1", "lockp.att.1.d"),
            ("alp:warn", Tone::Warn, "lockp.att.2", "lockp.att.2.d"),
            ("alp:rcode", Tone::Blue, "", "lockp.att.3.d"),
            ("alp:list", Tone::Ok, "lockp.att.4", "lockp.att.4.d"),
        ] {
            let title = if title.is_empty() {
                String::new()
            } else {
                t.t(title)
            };
            attention.append(&super::answer_row(icon, tone, &title, &t.t(line)));
        }
        let unlocked = gtk4::Button::builder()
            .label(t.t("lockp.att.back"))
            .css_classes(["pill", "big-btn"])
            .build();
        let understood = gtk4::Button::builder()
            .label(t.t("lockp.att.go"))
            .css_classes(["suggested-action", "pill", "big-btn"])
            .build();
        let acts = gtk4::Box::builder()
            .spacing(style::px(12))
            .halign(gtk4::Align::Center)
            .margin_top(style::px(8))
            .build();
        acts.append(&unlocked);
        acts.append(&understood);
        attention.append(&acts);
        attention.set_visible(false);
        // Narrower than the page, as in the demo.
        attention.set_margin_start(style::px(80));
        attention.set_margin_end(style::px(80));

        LockPage {
            root,
            choose,
            attention,
            encrypt,
            open,
            reason,
            unlocked,
            understood,
        }
    }

    /// The cards, or "Pay Attention!".
    pub fn show(&self, view: LockView) {
        self.choose.set_visible(view == LockView::Choose);
        self.attention.set_visible(view == LockView::Attention);
    }
}

fn column(space: i32) -> gtk4::Box {
    gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(style::px(space))
        .build()
}

/// One of the two cards: a large icon, the choice, a short line.
fn card(icon: &str, tone: Tone, title: &str, line: &str) -> gtk4::ToggleButton {
    let b = column(6);
    let i = style::glyph(icon, tone, 40);
    i.set_halign(gtk4::Align::Center);
    b.append(&i);
    b.append(&style::text(title, &["heading"], true));
    b.append(&style::text(line, &["dim-label"], true));
    let c = gtk4::ToggleButton::builder()
        .child(&b)
        .css_classes(["opt"])
        .build();
    c.update_property(&[
        gtk4::accessible::Property::Label(title),
        gtk4::accessible::Property::Description(line),
    ]);
    c
}

/// "What happens next": a stripe in the choice's colour and short lines.
fn next_box(t: &Texts, open: bool, lines: &[(&str, &str)]) -> gtk4::Box {
    let b = column(6);
    b.add_css_class("next-box");
    if open {
        b.add_css_class("open");
    }
    b.append(&style::text(&t.t("lockp.next"), &["heading"], false));
    for (icon, key) in lines {
        let line = gtk4::Box::builder().spacing(style::px(12)).build();
        line.set_margin_top(style::px(12));
        let i = style::glyph(icon, if open { Tone::Lime } else { Tone::Blue }, 18);
        i.add_css_class("next-dot");
        i.set_valign(gtk4::Align::Center);
        line.append(&i);
        let words = style::text(&t.t(key), &[], false);
        words.set_hexpand(true);
        line.append(&words);
        b.append(&line);
    }
    b
}
