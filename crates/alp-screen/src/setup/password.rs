// SPDX-License-Identifier: AGPL-3.0-or-later
//! "Create your ALP-OS Password" (demo 0.70): two fields side by side, two
//! ticks that follow the typing, and Show. Nothing is sent here: the
//! password is held in memory until "Ready to set up" is left.

use std::rc::{Rc, Weak};

use alp_screen::i18n::Texts;
use alp_screen::password_rules;
use gtk4::prelude::*;
use zeroize::Zeroizing;

use super::SetupUi;
use super::page::{Head, Tick, gold, password};
use crate::plan::parts::{self, Foot, act};
use crate::style;

pub struct Page {
    pub root: gtk4::Box,
    foot: Foot,
    first: gtk4::PasswordEntry,
    again: gtk4::PasswordEntry,
    /// The "?" for a new archive, and for an old one without encryption.
    help: Option<style::Help>,
    help_words: [String; 2],
    help_name: String,
}

pub fn typed(e: &gtk4::PasswordEntry) -> Zeroizing<String> {
    Zeroizing::new(e.text().to_string())
}

impl Page {
    pub fn new(t: &Texts, me: &Weak<SetupUi>) -> Self {
        let head = Head::new(&t.t("pw.title"), &t.t("pw.sub"))
            .before(&gold("alp:pwd", 26, 48))
            .more(&t.t("pw.help"), &t.t("pw.title"));
        let (one, first) = password(&t.t("pw.label"), true);
        let (two, again) = password(&t.t("pw.again"), false);
        let fields = gtk4::Box::builder()
            .spacing(style::px(16))
            .homogeneous(true)
            .margin_top(style::px(18))
            .build();
        for f in [&one, &two] {
            f.set_valign(gtk4::Align::End);
            fields.append(f);
        }
        let long = Tick::new(&t.t("pw.tick.length"));
        let same = Tick::new(&t.t("pw.tick.match"));
        let show = gtk4::CheckButton::with_label(&t.t("pw.show"));
        show.set_hexpand(true);
        show.set_halign(gtk4::Align::End);
        let ticks = gtk4::Box::builder()
            .spacing(style::px(22))
            .margin_top(style::px(14))
            .build();
        ticks.append(&long.root);
        ticks.append(&same.root);
        ticks.append(&show);
        let inside = parts::column(0);
        inside.append(&head.root);
        inside.append(&fields);
        inside.append(&ticks);

        let foot = Foot::new(t, &[]);
        let go = act(me, |u| u.password_typed());
        foot.go.connect_clicked(move |_| go());
        let back = act(me, |u| u.back());
        foot.back.connect_clicked(move |_| back());
        {
            let (a, b) = (first.clone(), again.clone());
            show.connect_toggled(move |c| {
                for e in [&a, &b] {
                    style::show_password(e, c.is_active());
                }
            });
            // Hidden again every time the page opens.
            let c = show.downgrade();
            inside.connect_unmap(move |_| {
                if let Some(c) = c.upgrade() {
                    c.set_active(false);
                }
            });
        }
        {
            let (a, b, go) = (first.clone(), again.clone(), foot.go.clone());
            let (why, wait) = (foot.why.clone(), foot.wait.clone());
            let check = Rc::new(move || {
                let c = password_rules::check(&typed(&a), &typed(&b));
                long.set(c.long_enough);
                same.set(c.both_match);
                go.set_sensitive(c.ok());
                // What was wrong with the last try goes with the next key.
                why.set_label("");
                wait.set_visible(false);
            });
            check();
            for e in [&first, &again] {
                let check = check.clone();
                e.connect_changed(move |_| check());
            }
        }
        {
            let next = again.clone();
            first.connect_activate(move |_| style::focus_next(&next));
            let go = foot.go.clone();
            again.connect_activate(move |_| style::press_main(&go));
        }
        Page {
            root: parts::page_wide(&inside, &foot),
            foot,
            first,
            again,
            help: head.help,
            help_words: ["pw.help", "pw.help.plain"].map(|k| t.t(k)),
            help_name: t.t("pw.title"),
        }
    }

    /// What is typed; `None` while it does not follow the rules.
    pub fn take(&self) -> Option<Zeroizing<String>> {
        let (a, b) = (typed(&self.first), typed(&self.again));
        password_rules::check(&a, &b).ok().then(|| {
            self.clear();
            a
        })
    }

    /// The page opens, with the password typed before; `back`: there is a
    /// question before it (not on a computer that ALP-OS was installed on);
    /// `plain`: an old archive without encryption is restored, which this
    /// password never opens.
    pub fn open(&self, held: Option<&str>, back: bool, plain: bool) {
        if let Some(h) = &self.help {
            h.set(&self.help_words[usize::from(plain)], &self.help_name);
        }
        self.fill(held);
        self.foot.back.set_visible(back);
    }

    fn fill(&self, held: Option<&str>) {
        for e in [&self.first, &self.again] {
            e.set_text(held.unwrap_or_default());
        }
    }

    pub fn clear(&self) {
        self.fill(None);
    }

    pub fn fail(&self, why: &str) {
        self.foot.fail(why);
    }

    pub fn focus(&self) {
        self.first.grab_focus();
    }
}
