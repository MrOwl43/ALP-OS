// SPDX-License-Identifier: AGPL-3.0-or-later
//! "Do you want to lock your ALP-Archive?" and "Pay Attention!" (demo
//! 0.70). Two cards to choose from, for the disk that the strip over them
//! names; an encrypted archive is only chosen after the second page.

use std::rc::Weak;

use alp_screen::i18n::Texts;
use alp_screen::plan_view::spots::Spots;
use gtk4::prelude::*;

use super::SetupUi;
use super::page::{Head, band, gold};
use crate::plan::parts::{self, Foot, act};
use crate::style::{self, Tone};

pub struct Page {
    pub root: gtk4::Box,
    head: Head,
    foot: Foot,
    strip: gtk4::Box,
    drive: gtk4::Box,
    disk: gtk4::Label,
    /// What happens to the disk, with an open or a shut padlock.
    says: gtk4::Stack,
    open: gtk4::Button,
    encrypt: gtk4::Button,
    line: gtk4::Label,
}

/// Blue for encrypted, olive for open: the strip and the cards.
fn colour(w: &impl IsA<gtk4::Widget>, encrypt: bool) {
    for (class, on) in [("is-enc", encrypt), ("is-open", !encrypt)] {
        if on {
            w.add_css_class(class);
        } else {
            w.remove_css_class(class);
        }
    }
}

fn card(icon: &str, name: &str, line: &str, encrypt: bool) -> gtk4::Button {
    let inside = parts::column(5);
    let i = parts::in_words(icon, 38);
    i.set_halign(gtk4::Align::Center);
    i.add_css_class(if encrypt { "in-enc" } else { "in-open" });
    inside.append(&i);
    inside.append(&style::text(name, &["lock-name"], true));
    inside.append(&style::text(line, &["lock-line"], true));
    let b = gtk4::Button::builder()
        .child(&inside)
        .css_classes(["flat", "lock-card"])
        .accessible_role(gtk4::AccessibleRole::Radio)
        .build();
    b.update_property(&[gtk4::accessible::Property::Label(&format!(
        "{name}. {line}"
    ))]);
    colour(&b, encrypt);
    b
}

fn says(icon: &str, words: &str, ink: &str) -> gtk4::Box {
    let b = gtk4::Box::builder()
        .spacing(style::px(7))
        .halign(gtk4::Align::End)
        .build();
    let i = parts::in_words(icon, 16);
    i.add_css_class(ink);
    b.append(&i);
    // On one line beside the disk's name.
    b.append(&gtk4::Label::new(Some(words)));
    b
}

impl Page {
    pub fn new(t: &Texts, me: &Weak<SetupUi>) -> Self {
        let title = t.t("lockp.title");
        let head = Head::new(&title, "").more("", &title);

        let drive = gtk4::Box::builder().width_request(style::px(52)).build();
        let words = parts::column(1);
        words.set_hexpand(true);
        words.set_valign(gtk4::Align::Center);
        words.append(&style::text(&t.t("lockp.strip"), &["strip-name"], false));
        let disk = style::text("", &["strip-disk"], false);
        words.append(&disk);
        let state = gtk4::Stack::builder()
            .valign(gtk4::Align::Center)
            .css_classes(["strip-says"])
            .build();
        state.add_named(
            &says("alp:lockO", &t.t("lockp.strip.open"), "in-open"),
            Some("open"),
        );
        state.add_named(
            &says("alp:lockC", &t.t("lockp.strip.enc"), "in-enc"),
            Some("enc"),
        );
        let strip = gtk4::Box::builder()
            .spacing(style::px(12))
            .margin_top(style::px(16))
            .margin_bottom(style::px(16))
            .css_classes(["lock-strip"])
            .build();
        strip.append(&parts::number("2"));
        strip.append(&drive);
        strip.append(&words);
        strip.append(&state);

        let open = card("alp:lockO", &t.t("lockp.open"), &t.t("lockp.open.d"), false);
        let encrypt = card("alp:lockC", &t.t("lockp.enc"), &t.t("lockp.enc.d"), true);
        let two = gtk4::Box::builder()
            .spacing(style::px(18))
            .homogeneous(true)
            .build();
        two.append(&open);
        two.append(&encrypt);
        let line = style::text("", &["dim-label"], true);
        line.set_margin_top(style::px(14));
        line.set_margin_bottom(style::px(18));
        let inside = parts::column(0);
        inside.append(&head.root);
        inside.append(&strip);
        inside.append(&two);
        inside.append(&line);

        for (b, enc) in [(&open, false), (&encrypt, true)] {
            let pick = act(me, move |u| u.lock_picked(enc));
            b.connect_clicked(move |_| pick());
        }
        let foot = Foot::new(t, &[]);
        let go = act(me, |u| u.lock_answered());
        foot.go.connect_clicked(move |_| go());
        let back = act(me, |u| u.back());
        foot.back.connect_clicked(move |_| back());
        Page {
            root: parts::page_wide(&inside, &foot),
            head,
            foot,
            strip,
            drive,
            disk,
            says: state,
            open,
            encrypt,
            line,
        }
    }

    /// `spots`: the disks that are locked, for an ALP-OS that asked for them.
    pub fn show(&self, t: &Texts, spots: Option<&Spots>, encrypt: bool) {
        let mut help = format!("{}\n\n{}", t.t("lockp.what.open"), t.t("lockp.what.enc"));
        self.strip.set_visible(spots.is_some());
        if let Some(s) = spots {
            parts::clear(&self.drive);
            self.drive
                .append(&parts::in_words(s.archive.drive.icon(), 40));
            self.disk.set_label(&s.strip(t));
            if s.system.is_none() {
                help = format!("{help}\n\n{}", t.t("lockp.live"));
            }
        }
        if let Some(h) = &self.head.help {
            h.set(&help, &t.t("lockp.title"));
        }
        self.says
            .set_visible_child_name(if encrypt { "enc" } else { "open" });
        colour(&self.strip, encrypt);
        for (b, on) in [(&self.open, !encrypt), (&self.encrypt, encrypt)] {
            parts::mark(b, on);
            b.update_state(&[gtk4::accessible::State::Checked(if on {
                gtk4::AccessibleTristate::True
            } else {
                gtk4::AccessibleTristate::False
            })]);
        }
        self.line.set_label(&t.t(match encrypt {
            true => "lockp.line.enc",
            false => "lockp.line.open",
        }));
    }

    pub fn focus(&self) {
        self.foot.go.grab_focus();
    }
}

/// "Pay Attention!": what opens an encrypted archive.
pub fn attention(t: &Texts, me: &Weak<SetupUi>) -> gtk4::Box {
    let head = Head::new(&t.t("lockp.att.title"), &t.t("lockp.att.sub"))
        .over(&style::hero("alp:lockC", Tone::Teal));
    head.lead.add_css_class("strong");
    let way = |icon: &str, key: &str| {
        let b = parts::column(8);
        b.add_css_class("att-card");
        b.append(&gold(icon, 30, 46));
        b.append(&style::text(&t.t(key), &["heading"], true));
        b
    };
    let ways = gtk4::Box::builder()
        .spacing(style::px(18))
        .halign(gtk4::Align::Center)
        .margin_top(style::px(18))
        .margin_bottom(style::px(16))
        .build();
    ways.append(&way("alp:pwd", "lockp.att.pw"));
    let or = style::text(&t.t("lockp.att.or"), &[], true);
    or.set_wrap(false);
    ways.append(&or);
    ways.append(&way("alp:rcode", "lockp.att.words"));
    let unlocked = gtk4::Button::builder()
        .label(t.t("lockp.att.back"))
        .css_classes(["pill", "big-btn"])
        .build();
    let understood = gtk4::Button::builder()
        .label(t.t("lockp.att.go"))
        .css_classes(["suggested-action", "pill", "big-btn"])
        .build();
    let buttons = gtk4::Box::builder()
        .spacing(style::px(8))
        .halign(gtk4::Align::Center)
        .margin_top(style::px(22))
        .build();
    buttons.append(&unlocked);
    buttons.append(&understood);
    let inside = parts::column(0);
    inside.append(&head.root);
    inside.append(&ways);
    inside.append(&band(Some("alp:warn"), &t.t("lockp.att.lose"), "warn"));
    inside.append(&buttons);

    let go = act(me, |u| u.choose_lock(false));
    unlocked.connect_clicked(move |_| go());
    let go = act(me, |u| u.choose_lock(true));
    understood.connect_clicked(move |_| go());
    let foot = Foot::new(t, &[]);
    foot.go.set_visible(false);
    let back = act(me, |u| u.back());
    foot.back.connect_clicked(move |_| back());
    parts::page(&inside, &foot, style::SETUP_W, false)
}
