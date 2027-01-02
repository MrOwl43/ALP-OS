// SPDX-License-Identifier: AGPL-3.0-or-later
//! "Setting up ALP-OS." (demo 0.70) and the list of steps on it, which the
//! restore and the installer in Settings use too: a ring turns on the step
//! at work, done steps are ticked, the ones to come are quiet.

use std::cell::RefCell;
use std::rc::Weak;

use alp_screen::i18n::Texts;
use alp_screen::making_view::{Row, State};
use gtk4::prelude::*;

use super::SetupUi;
use super::page::Head;
use crate::plan::parts::{self, Foot, act};
use crate::style;
use crate::style::art::{Art, art};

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
    percent: gtk4::Label,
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
        let percent = gtk4::Label::builder()
            .css_classes(["ms-percent"])
            .hexpand(true)
            .halign(gtk4::Align::End)
            .visible(r.percent.is_some())
            .build();
        root.append(&percent);
        if r.percent.is_some() {
            root.add_css_class("del");
            words.set_hexpand(true);
        }
        let d = Drawn {
            root,
            dot,
            spin,
            percent,
        };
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
        if let Some(p) = r.percent {
            self.percent.set_label(&format!("{p}%"));
        }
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
        let same = |a: &Row, b: &Row| {
            a.words == b.words && a.note == b.note && a.percent.is_some() == b.percent.is_some()
        };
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
                percent: None,
                note: None,
            })
            .collect();
        self.show(&rows);
    }
}

pub struct Page {
    pub root: gtk4::Box,
    pub steps: Steps,
    /// Why it stopped.
    why: style::Note,
    foot: Foot,
    /// A disk of the old archive is lost: opened without it.
    without: gtk4::Button,
}

impl Page {
    pub fn new(t: &Texts, me: &Weak<SetupUi>) -> Self {
        let head = Head::new(&t.t("build.title"), &t.t("build.sub")).over(&art(Art::House, 94));
        let steps = Steps::new();
        let why = style::Note::new("bad", "");
        why.root.set_margin_top(style::px(14));
        let inside = parts::column(0);
        inside.append(&head.root);
        inside.append(&steps.root);
        inside.append(&why.root);
        let foot = Foot::ahead(t, &t.t("common.tryagain"));
        let without = foot.beside(&t.t("restore.without"));
        without.set_visible(false);
        let go = act(me, |u| u.making_button(false));
        foot.go.connect_clicked(move |_| go());
        let go = act(me, |u| u.making_button(true));
        without.connect_clicked(move |_| go());
        let back = act(me, |u| u.stopped_back());
        foot.back.connect_clicked(move |_| back());
        let p = Page {
            root: parts::page(&inside, &foot, style::SETUP_W, false),
            steps,
            why,
            foot,
            without,
        };
        p.at_work();
        p
    }

    /// Nothing to press while it works.
    pub fn at_work(&self) {
        self.stopped("", None);
        self.foot.back.set_visible(false);
    }

    /// It stopped: `why`, with "Try again", or Back.
    pub fn stopped(&self, why: &str, way: Option<Way>) {
        self.why.say("bad", why);
        self.foot.back.set_visible(way == Some(Way::Back));
        self.foot
            .go
            .set_visible(matches!(way, Some(Way::Again | Way::Without)));
        self.without.set_visible(way == Some(Way::Without));
    }
}

/// What the person can do after it stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    Back,
    Again,
    /// Again, or without the disk that is lost.
    Without,
}
