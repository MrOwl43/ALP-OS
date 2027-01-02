// SPDX-License-Identifier: AGPL-3.0-or-later
//! "Setting up ALP-OS." (demo 0.70) and the list of steps on it, which the
//! restore and the installer in Settings use too: a ring turns on the step
//! at work, done steps are ticked, the ones to come are quiet. And the page
//! that comes in its place when it stopped.

use std::cell::{Cell, RefCell};
use std::rc::Weak;

use alp_screen::i18n::Texts;
use alp_screen::making_view::{Row, State};
use alp_screen::stopped_view::{Stop, Way};
use gtk4::prelude::*;

use super::SetupUi;
use super::page::Head;
use crate::plan::parts::{self, Foot, act};
use crate::style::art::{Art, art};
use crate::style::{self, Tone};

/// The steps of a long job.
pub struct Steps {
    pub root: gtk4::Box,
    list: gtk4::Box,
    rows: RefCell<Vec<(Row, Drawn)>>,
}

struct Drawn {
    root: gtk4::Box,
    dot: gtk4::Stack,
    spin: gtk4::Spinner,
}

impl Drawn {
    fn new(r: &Row) -> Self {
        let root = gtk4::Box::builder().spacing(style::px(12)).build();
        let dot = gtk4::Stack::builder()
            .css_classes(["ms-dot"])
            .valign(gtk4::Align::Center)
            .build();
        dot.add_named(&gtk4::Box::builder().build(), Some("wait"));
        let spin = gtk4::Spinner::new();
        dot.add_named(&spin, Some("now"));
        dot.add_named(&style::icon("object-select-symbolic", 16), Some("done"));
        root.append(&dot);
        let words = style::text(&r.words, &["ms-words"], false);
        root.append(&words);
        if let Some(n) = &r.note {
            root.append(&style::text(n, &["ms-note"], false));
        }
        if r.delete {
            root.add_css_class("del");
        }
        let d = Drawn { root, dot, spin };
        d.show(r);
        d
    }

    fn show(&self, r: &Row) {
        let (name, class) = match r.state {
            State::Done => ("done", "done"),
            State::Now => ("now", "cur"),
            State::Wait => ("wait", "wait"),
        };
        for c in ["done", "cur", "wait"] {
            self.root.remove_css_class(c);
        }
        self.root.add_css_class(class);
        self.dot.set_visible_child_name(name);
        self.spin.set_spinning(r.state == State::Now);
        self.root
            .update_state(&[gtk4::accessible::State::Busy(r.state == State::Now)]);
    }
}

impl Steps {
    pub fn new() -> Self {
        let list = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(10))
            .css_classes(["milestones"])
            .build();
        let root = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .halign(gtk4::Align::Center)
            .width_request(style::px(460))
            .margin_top(style::px(14))
            .build();
        root.append(&list);
        Self {
            root,
            list,
            rows: RefCell::default(),
        }
    }

    /// The same steps are changed in place, so that a ring goes on turning.
    pub fn show(&self, rows: &[Row]) {
        let same =
            |a: &Row, b: &Row| a.words == b.words && a.note == b.note && a.delete == b.delete;
        let mut old = self.rows.borrow_mut();
        let all = old.len() == rows.len() && old.iter().zip(rows).all(|((a, _), b)| same(a, b));
        if !all {
            parts::clear(&self.list);
            old.clear();
            for r in rows {
                let d = Drawn::new(r);
                self.list.append(&d.root);
                old.push((r.clone(), d));
            }
            return;
        }
        for ((was, d), r) in old.iter_mut().zip(rows) {
            if was != r {
                d.show(r);
                *was = r.clone();
            }
        }
    }

    /// The steps with these words: those before `now` done, `now` at work
    /// (`None`: stopped, no ring turns).
    pub fn at(&self, words: &[String], now: Option<usize>) {
        let rows: Vec<Row> = words
            .iter()
            .enumerate()
            .map(|(i, w)| Row {
                words: w.clone(),
                state: match now {
                    Some(n) if i < n => State::Done,
                    Some(n) if i == n => State::Now,
                    _ => State::Wait,
                },
                delete: false,
                note: None,
            })
            .collect();
        self.show(&rows);
    }
}

/// "We couldn't set up ALP-OS": why, and what was deleted until then.
pub struct Stopped {
    pub root: gtk4::Box,
    head: Head,
    why: style::Note,
}

impl Stopped {
    pub fn new(t: &Texts) -> Self {
        let head = Head::new(&t.t("stopped.title"), "").over(&style::hero("alp:warn", Tone::Bad));
        let why = style::Note::new("bad", "");
        why.root.set_margin_top(style::px(14));
        let root = parts::column(0);
        root.append(&head.root);
        root.append(&why.root);
        Self { root, head, why }
    }

    pub fn show(&self, why: &str, changed: &str) {
        self.head.say_lead(changed);
        self.why.say("bad", why);
    }
}

pub struct Page {
    pub root: gtk4::Box,
    pub steps: Steps,
    work: gtk4::Box,
    failed: Stopped,
    stop: Cell<Option<Stop>>,
    foot: Foot,
    /// A disk of the old archive is lost: opened without it.
    without: gtk4::Button,
}

impl Page {
    pub fn new(t: &Texts, me: &Weak<SetupUi>) -> Self {
        let head = Head::new(&t.t("build.title"), &t.t("build.sub")).over(&art(Art::House, 94));
        let steps = Steps::new();
        let work = parts::column(0);
        work.append(&head.root);
        work.append(&steps.root);
        let failed = Stopped::new(t);
        let inside = parts::column(0);
        inside.append(&work);
        inside.append(&failed.root);
        let foot = Foot::ahead(t, "");
        let without = foot.beside(&t.t("restore.without"));
        let go = act(me, |u| u.making_button(false));
        foot.go.connect_clicked(move |_| go());
        let go = act(me, |u| u.making_button(true));
        without.connect_clicked(move |_| go());
        let p = Page {
            root: parts::page(&inside, &foot, style::SETUP_W, false),
            steps,
            work,
            failed,
            stop: Cell::default(),
            foot,
            without,
        };
        p.at_work();
        p
    }

    /// Nothing to press while it works.
    pub fn at_work(&self) {
        self.stop.set(None);
        self.work.set_visible(true);
        self.failed.root.set_visible(false);
        self.foot.go.set_visible(false);
        self.without.set_visible(false);
    }

    /// It stopped at `stop`: `why`, what was `changed`, and the one way on.
    pub fn stopped(&self, t: &Texts, stop: Stop, why: &str, changed: &str) {
        self.stop.set(Some(stop));
        let way = stop.way();
        self.work.set_visible(false);
        self.failed.root.set_visible(true);
        self.failed.show(why, changed);
        style::set_button_text(&self.foot.go, &t.t(way.key()));
        self.foot.go.set_visible(true);
        self.without.set_visible(way == Way::Without);
        self.foot.go.grab_focus();
    }

    /// Where it stopped, while the person has not gone on.
    pub fn stop(&self) -> Option<Stop> {
        self.stop.get()
    }
}
