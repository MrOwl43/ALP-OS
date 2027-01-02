// SPDX-License-Identifier: AGPL-3.0-or-later
//! The pages that open an old archive (ADR 0041, demo 0.70 `existing`,
//! `rpw`, `restoring`, `restored`, `restorefail`). What they say and when
//! is [`alp_screen::restore_view`]; what follows a press is in `restore.rs`.
//! No password or word is kept here: the fields are emptied once sent.

use std::rc::Weak;

use alp_screen::i18n::Texts;
use alp_screen::restore_view::{MILESTONES, Tab};
use gtk4::prelude::*;
use zeroize::Zeroizing;

use super::SetupUi;
use super::making::Steps;
use super::page::{Fact, Head, band, password};
use super::password::typed;
use super::words::word_sheet;
use crate::plan::parts::{self, Foot, act};
use crate::style::art::{Art, art};
use crate::style::{self, Tone};

fn recov() -> gtk4::Image {
    let i = style::hero("alp:recov", Tone::Warn);
    i.add_css_class("gold");
    i
}

/// "Open without that disk", only while a disk of the archive is missing.
fn without(t: &Texts, foot: &Foot, me: &Weak<SetupUi>) -> gtk4::Button {
    let b = foot.beside(&t.t("restore.without"));
    b.set_visible(false);
    let go = act(me, |u| u.open_without());
    b.connect_clicked(move |_| go());
    b
}

/// "Restore your ALP-Archive": the password, or the recovery words.
pub struct Form {
    pub root: gtk4::Box,
    pub foot: Foot,
    pub without: gtk4::Button,
    pub note: style::Note,
    tabs: [gtk4::Button; 2],
    by_password: gtk4::Box,
    password: gtk4::PasswordEntry,
    by_words: gtk4::Box,
    words: Vec<gtk4::Entry>,
    /// An archive made with the older strong protection has one more.
    extra: gtk4::CheckButton,
    passphrase: gtk4::PasswordEntry,
}

fn tab(icon: &str, words: &str) -> gtk4::Button {
    let b = gtk4::Box::builder().spacing(style::px(6)).build();
    b.append(&parts::in_words(icon, 16));
    b.append(&style::text(words, &[], false));
    gtk4::Button::builder()
        .child(&b)
        .css_classes(["flat", "set-tab"])
        .accessible_role(gtk4::AccessibleRole::Tab)
        .build()
}

impl Form {
    pub fn new(t: &Texts, me: &Weak<SetupUi>) -> Self {
        let head = Head::new(&t.t("restore.title"), &t.t("restore.sub")).over(&recov());
        let tabs = [
            tab("alp:pwd", &t.t("restore.tab.pw")),
            tab("alp:rcode", &t.t("restore.tab.words")),
        ];
        let row = gtk4::Box::builder()
            .spacing(style::px(8))
            .halign(gtk4::Align::Center)
            .margin_top(style::px(14))
            .margin_bottom(style::px(10))
            .accessible_role(gtk4::AccessibleRole::TabList)
            .build();
        for (b, tab) in tabs.iter().zip([Tab::Password, Tab::Words]) {
            row.append(b);
            let pick = act(me, move |u| u.restore_tab(tab));
            b.connect_clicked(move |_| pick());
        }

        let by_password = parts::column(14);
        let (field, entry) = password(&t.t("restore.pw.label"), true);
        entry.set_placeholder_text(Some(&t.t("restore.pw.holder")));
        by_password.append(&field);
        let still = style::text(&t.t("restore.pw.still"), &["set-hint"], true);
        still.set_margin_top(style::px(6));
        by_password.append(&still);

        let by_words = parts::column(12);
        let intro = gtk4::Box::builder()
            .spacing(style::px(7))
            .css_classes(["set-band", "slim", "blue"])
            .build();
        intro.append(&parts::in_words("alp:rcode", 14));
        let words = style::text(&t.t("restore.words.intro"), &[], false);
        words.set_hexpand(true);
        words.set_max_width_chars(100);
        intro.append(&words);
        by_words.append(&intro);
        let (sheet, words) = word_sheet(t);
        by_words.append(&sheet);
        let extra = gtk4::CheckButton::with_label(&t.t("reopen.pp.on"));
        extra.set_halign(gtk4::Align::Center);
        by_words.append(&extra);
        let (pp_field, passphrase) = password(&t.t("reopen.pp"), false);
        pp_field.set_visible(false);
        by_words.append(&pp_field);
        extra.connect_toggled(move |c| pp_field.set_visible(c.is_active()));

        let note = style::Note::new("", "");
        note.root.set_margin_top(style::px(12));
        let inside = parts::column(0);
        inside.append(&head.root);
        inside.append(&row);
        inside.append(&by_password);
        inside.append(&by_words);
        inside.append(&note.root);

        let foot = Foot::new(t, &[]);
        style::set_button_text(&foot.go, &t.t("restore.go"));
        let without = without(t, &foot, me);
        let go = act(me, |u| u.restore_go());
        foot.go.connect_clicked(move |_| go());
        let back = act(me, |u| u.back());
        foot.back.connect_clicked(move |_| back());
        for e in std::iter::once(entry.upcast_ref::<gtk4::Editable>())
            .chain(words.iter().map(|e| e.upcast_ref()))
        {
            let sync = act(me, |u| u.restore_ui.form.sync(u.restoring.tab.get()));
            e.connect_changed(move |_| sync());
        }
        let go = foot.go.clone();
        entry.connect_activate(move |_| style::press_main(&go));
        Form {
            root: parts::page(&inside, &foot, style::SETUP_W, false),
            foot,
            without,
            note,
            tabs,
            by_password,
            password: entry,
            by_words,
            words,
            extra,
            passphrase,
        }
    }

    fn shown_words(&self) -> impl Iterator<Item = &gtk4::Entry> {
        self.words.iter().filter(|e| WidgetExt::get_visible(*e))
    }

    /// The fields of `tab`; Restore only once they are filled.
    pub fn sync(&self, tab: Tab) {
        for (b, on) in self
            .tabs
            .iter()
            .zip([tab == Tab::Password, tab == Tab::Words])
        {
            parts::mark(b, on);
            // White on the pine of the one chosen.
            if let Some(i) = b.child().and_then(|c| c.first_child()) {
                match on {
                    true => i.add_css_class("on-colour"),
                    false => i.remove_css_class("on-colour"),
                }
            }
            b.update_state(&[gtk4::accessible::State::Selected(Some(on))]);
        }
        self.by_password.set_visible(tab == Tab::Password);
        self.by_words.set_visible(tab == Tab::Words);
        self.foot.go.set_sensitive(match tab {
            Tab::Password => !self.password.text().is_empty(),
            Tab::Words => self.shown_words().all(|e| !e.text().trim().is_empty()),
        });
    }

    pub fn take_password(&self) -> Zeroizing<String> {
        let p = typed(&self.password);
        self.password.set_text("");
        p
    }

    /// The words in small letters with one space between, and the extra
    /// passphrase. They stay on the page until the archive is open, so that
    /// one wrong word is not all of them again.
    pub fn read_words(&self) -> (Zeroizing<String>, Zeroizing<String>) {
        let words: Vec<Zeroizing<String>> = self
            .shown_words()
            .map(|e| {
                e.remove_css_class("error");
                Zeroizing::new(e.text().trim().to_lowercase())
            })
            .collect();
        let words: Vec<&str> = words.iter().map(|w| w.as_str()).collect();
        let pp = match self.extra.is_active() {
            true => typed(&self.passphrase),
            false => Zeroizing::default(),
        };
        (Zeroizing::new(words.join(" ")), pp)
    }

    /// Word `n` (from 1) is not one of the words there are.
    pub fn mark_word(&self, n: usize) {
        if let Some(w) = self.words.get(n.wrapping_sub(1)) {
            w.add_css_class("error");
            w.grab_focus();
        }
    }

    pub fn wipe(&self) {
        for e in &self.words {
            e.set_text("");
            e.remove_css_class("error");
        }
        for e in [&self.password, &self.passphrase] {
            e.set_text("");
        }
    }

    pub fn focus(&self, tab: Tab) {
        match tab {
            Tab::Password => self.password.grab_focus(),
            Tab::Words => self.words[0].grab_focus(),
        };
    }
}

/// "Do you remember your ALP-OS Password?", after the recovery words.
pub struct Remember {
    pub root: gtk4::Box,
    pub note: style::Note,
    foot: Foot,
    cards: [gtk4::Button; 2],
    old_box: gtk4::Box,
    old: gtk4::PasswordEntry,
    new_box: gtk4::Box,
    new: [gtk4::PasswordEntry; 2],
}

impl Remember {
    pub fn new(t: &Texts, me: &Weak<SetupUi>) -> Self {
        let head =
            Head::new(&t.t("rpw.title"), &t.t("rpw.sub")).over(&style::hero("alp:pwd", Tone::Teal));
        let cards = [("rpw.yes", true), ("rpw.no", false)].map(|(key, yes)| {
            let b = gtk4::Button::builder()
                .label(t.t(key))
                .css_classes(["flat", "yes-no"])
                .accessible_role(gtk4::AccessibleRole::Radio)
                .build();
            let pick = act(me, move |u| u.remembers(yes));
            b.connect_clicked(move |_| pick());
            b
        });
        let two = gtk4::Box::builder()
            .spacing(style::px(14))
            .homogeneous(true)
            .margin_top(style::px(14))
            .margin_bottom(style::px(10))
            .build();
        for c in &cards {
            two.append(c);
        }
        let (old_box, old) = password(&t.t("rpw.old.label"), true);
        let (one, first) = password(&t.t("rpw.new1"), true);
        let (two_, again) = password(&t.t("rpw.new2"), false);
        let new_box = parts::column(12);
        new_box.append(&one);
        new_box.append(&two_);
        new_box.append(&style::text(&t.t("rpw.new.hint"), &["dim-label"], true));
        let note = style::Note::new("", "");
        note.root.set_margin_top(style::px(12));
        let inside = parts::column(0);
        inside.append(&head.root);
        inside.append(&two);
        inside.append(&old_box);
        inside.append(&new_box);
        inside.append(&note.root);
        let foot = Foot::new(t, &[]);
        let go = act(me, |u| u.remember_go());
        foot.go.connect_clicked(move |_| go());
        let back = act(me, |u| u.back());
        foot.back.connect_clicked(move |_| back());
        let new = [first, again];
        {
            let next = new[1].clone();
            new[0].connect_activate(move |_| style::focus_next(&next));
            for e in [&old, &new[1]] {
                let go = foot.go.clone();
                e.connect_activate(move |_| style::press_main(&go));
            }
        }
        for e in [&old, &new[0], &new[1]] {
            let sync = act(me, |u| {
                u.restore_ui.remember.typed(u.restoring.remembers.get())
            });
            e.connect_changed(move |_| sync());
        }
        Remember {
            root: parts::page(&inside, &foot, style::SETUP_W, false),
            note,
            foot,
            cards,
            old_box,
            old,
            new_box,
            new,
        }
    }

    fn typed(&self, yes: bool) {
        self.foot.go.set_sensitive(match yes {
            true => !self.old.text().is_empty(),
            false => {
                alp_screen::password_rules::check(&typed(&self.new[0]), &typed(&self.new[1])).ok()
            }
        });
    }

    /// The fields of the answer, empty.
    pub fn show(&self, yes: bool) {
        for (c, on) in self.cards.iter().zip([yes, !yes]) {
            parts::mark(c, on);
            c.update_state(&[gtk4::accessible::State::Checked(if on {
                gtk4::AccessibleTristate::True
            } else {
                gtk4::AccessibleTristate::False
            })]);
        }
        self.old_box.set_visible(yes);
        self.new_box.set_visible(!yes);
        self.note.set("");
        self.wipe();
        self.typed(yes);
    }

    pub fn take(&self, yes: bool) -> Zeroizing<String> {
        let p = typed(match yes {
            true => &self.old,
            false => &self.new[0],
        });
        self.wipe();
        p
    }

    pub fn wait(&self, words: &str) {
        self.foot.go.set_sensitive(false);
        self.note.wait(words);
    }

    pub fn wipe(&self) {
        for e in [&self.old, &self.new[0], &self.new[1]] {
            e.set_text("");
        }
    }

    pub fn focus(&self, yes: bool) {
        match yes {
            true => self.old.grab_focus(),
            false => self.new[0].grab_focus(),
        };
    }
}

/// "Your ALP-Archive is restored".
pub struct Restored {
    pub root: gtk4::Box,
    head: Head,
    foot: Foot,
    install: gtk4::Button,
    password: Fact,
    phones: Fact,
    runs: Fact,
}

impl Restored {
    pub fn new(t: &Texts, me: &Weak<SetupUi>) -> Self {
        let head =
            Head::new(&t.t("restored.title"), &t.t("restored.sub")).over(&art(Art::House, 94));
        let password = Fact::new("alp:pwd", &t.t("pw.label"), "");
        let phones = Fact::new(
            "alp:phone",
            &t.t("restored.phones.head"),
            &t.t("restored.phones"),
        );
        let runs = Fact::new(
            "alp:usb",
            &t.t("restored.where.head"),
            &t.t("restored.where"),
        );
        let facts = parts::column(8);
        for f in [&password, &phones, &runs] {
            facts.append(&f.root);
        }
        let facts = parts::middle(&facts, 640);
        facts.set_margin_top(style::px(16));
        let inside = parts::column(0);
        inside.append(&head.root);
        inside.append(&facts);
        let foot = Foot::ahead(t, &t.t("restored.keep"));
        let go = act(me, |u| u.restored_go());
        foot.go.connect_clicked(move |_| go());
        let install = foot.beside(&t.t("restored.install"));
        let go = act(me, |u| u.restored_install());
        install.connect_clicked(move |_| go());
        Restored {
            root: parts::page(&inside, &foot, style::SETUP_W, false),
            head,
            foot,
            install,
            password,
            phones,
            runs,
        }
    }

    /// `pw`: which password opens it now (none: there is nothing to say
    /// about it); `stick`: ALP-OS runs from the USB stick; `without`: a disk
    /// of it is lost, so it is only there to look at.
    pub fn show(&self, t: &Texts, pw: Option<&str>, stick: bool, without: bool) {
        self.head.say_lead(&t.t(match without {
            true => "restored.without",
            false => "restored.sub",
        }));
        self.password.root.set_visible(pw.is_some());
        self.password.line.set_label(pw.unwrap_or_default());
        self.phones.root.set_visible(!without);
        self.runs.root.set_visible(stick);
        self.install.set_visible(stick && !without);
        self.waits(false);
        style::set_button_text(
            &self.foot.go,
            &t.t(match stick {
                true => "restored.keep",
                false => "common.continue",
            }),
        );
    }

    /// The setup is being ended.
    pub fn waits(&self, on: bool) {
        for b in [&self.install, &self.foot.go] {
            b.set_sensitive(!on);
        }
        self.foot.say("", on);
    }

    pub fn fail(&self, why: &str) {
        self.waits(false);
        self.foot.fail(why);
    }

    pub fn focus(&self) {
        self.foot.go.grab_focus();
    }
}

/// "We couldn't restore your ALP-Archive".
pub struct Failed {
    pub root: gtk4::Box,
    pub foot: Foot,
    pub without: gtk4::Button,
    head: Head,
    /// What to look at first.
    check: gtk4::Box,
}

impl Failed {
    pub fn new(t: &Texts, me: &Weak<SetupUi>) -> Self {
        let head = Head::new(&t.t("restorefail.title"), &t.t("restorefail.sub"))
            .over(&style::hero("alp:warn", Tone::Bad));
        let check = band(None, &t.t("restorefail.check"), "bad");
        check.add_css_class("small");
        check.set_margin_top(style::px(16));
        let inside = parts::column(0);
        inside.append(&head.root);
        inside.append(&check);
        let foot = Foot::new(t, &[]);
        style::set_button_text(&foot.go, &t.t("common.tryagain"));
        let back = act(me, |u| u.back());
        foot.back.connect_clicked(move |_| back());
        let without = without(t, &foot, me);
        let go = act(me, |u| u.restore_again());
        foot.go.connect_clicked(move |_| go());
        Failed {
            root: parts::page(&inside, &foot, style::SETUP_W, false),
            foot,
            without,
            head,
            check,
        }
    }

    /// `one`: a disk of the archive is not connected.
    /// `deleted`: what was until then, as a sentence.
    pub fn show(&self, t: &Texts, why: &str, one: bool, deleted: &str) {
        self.head.say_lead(&match one {
            true => t.t("restore.missing.one"),
            false => format!("{why} {deleted}"),
        });
        self.check.set_visible(!one);
        self.foot.say("", false);
    }
}

pub struct Pages {
    pub form: Form,
    pub remember: Remember,
    pub restoring: gtk4::Box,
    working: Head,
    steps: Steps,
    names: Vec<String>,
    pub restored: Restored,
    pub failed: Failed,
}

impl Pages {
    pub fn new(t: &Texts, me: &Weak<SetupUi>) -> Self {
        let working = Head::new(&t.t("restoring.title"), "").over(&recov());
        let steps = Steps::new();
        let inside = parts::column(0);
        inside.append(&working.root);
        inside.append(&steps.root);
        let foot = Foot::ahead(t, "");
        foot.go.set_visible(false);
        Pages {
            form: Form::new(t, me),
            remember: Remember::new(t, me),
            restoring: parts::page(&inside, &foot, style::SETUP_W, false),
            working,
            steps,
            names: MILESTONES.iter().map(|k| t.t(k)).collect(),
            restored: Restored::new(t, me),
            failed: Failed::new(t, me),
        }
    }

    /// The bars of the pages with a way back to the list of archives.
    pub fn feet(&self) -> [&Foot; 2] {
        [&self.form.foot, &self.failed.foot]
    }

    /// The three steps: those before `at` ticked, `at` working.
    pub fn work(&self, t: &Texts, at: usize, stick: bool) {
        self.working.say_lead(&t.t(match stick {
            true => "restoring.stick",
            false => "restoring.sub",
        }));
        self.steps.at(&self.names, Some(at));
    }
}
