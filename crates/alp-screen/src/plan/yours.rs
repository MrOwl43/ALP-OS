// SPDX-License-Identifier: AGPL-3.0-or-later
//! "Your setup": where ALP-OS and the archive go, and what is deleted for
//! it. The red button asks for every disk before anything goes on.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use alp_screen::drive_icons::System;
use alp_screen::i18n::Texts;
use alp_screen::plan_view::flow::At;
use alp_screen::plan_view::{self, Yours};
use gtk4::prelude::*;

use super::PlanUi;
use super::manual::{chip, ticked};
use super::parts::act;
use super::parts::{self, Foot};
use crate::style;

pub struct Page {
    pub root: gtk4::Box,
    pub foot: Foot,
    /// Something is deleted that was not agreed to yet.
    red: gtk4::Button,
    keep: gtk4::Label,
    rows: gtk4::Box,
    under: gtk4::Box,
    /// What the lines show, and the text size they were drawn for.
    drawn: RefCell<Option<(f64, Yours)>>,
    me: Weak<PlanUi>,
}

/// One line: its number, what goes where, the disk, and "Change".
struct Line<'a> {
    no: &'a str,
    word: String,
    from: gtk4::Image,
    to: gtk4::Image,
    name: &'a str,
    system: Option<System>,
    about: &'a str,
    loss: Option<String>,
    help: Option<style::Help>,
    change: Option<gtk4::Button>,
}

fn line(l: Line) -> gtk4::Box {
    let room = f64::from(style::screen_size().0) / style::scale();
    let tight = room < 800.0;
    // The gap, and the widths of the way and of the words beside it.
    let (gap, way, column) = match () {
        () if tight => (12, 240, 160),
        () if style::narrow() => (22, 240, 250),
        () => (22, 400, 276),
    };
    let b = gtk4::Box::builder()
        .spacing(style::px(gap))
        .css_classes(["plan-row"])
        .build();
    let path = gtk4::Box::builder()
        .spacing(style::px(8))
        .valign(gtk4::Align::Center)
        .build();
    path.set_width_request(style::px(way));
    path.append(&parts::number(l.no));
    for i in [&l.from, &l.to] {
        i.set_width_request(style::px(58));
        i.set_valign(gtk4::Align::Center);
    }
    path.append(&l.from);
    path.append(&parts::track(&l.word, true));
    path.append(&l.to);
    b.append(&path);
    let words = parts::column(3);
    if tight {
        // The names share the room that is left; the pictures stand in line.
        path.set_hexpand(false);
        words.set_hexpand(true);
    }
    words.set_width_request(style::px(column));
    words.set_valign(gtk4::Align::Center);
    let name = gtk4::Box::builder().spacing(style::px(6)).build();
    if let Some(s) = l.system {
        name.append(&parts::in_words(s.icon(style::motion::computer()), 24));
    }
    let called = style::text(l.name, &["plan-disk"], false);
    called.set_max_width_chars(if style::narrow() { 20 } else { 30 });
    name.append(&called);
    if let Some(h) = &l.help {
        name.append(&h.button);
    }
    words.append(&name);
    if !l.about.is_empty() {
        words.append(&style::text(l.about, &["plan-line"], false));
    }
    if let Some(loss) = &l.loss {
        b.add_css_class("del");
        let c = chip(loss, "bad");
        c.set_halign(gtk4::Align::Start);
        words.append(&c);
    }
    b.append(&words);
    if let Some(c) = &l.change {
        c.set_valign(gtk4::Align::Center);
        b.append(c);
    }
    b
}

impl Page {
    pub fn new(t: &Texts, me: &Weak<PlanUi>) -> Self {
        let title = style::text(&t.t("plan.yours"), &["title-1"], true);
        let keep = style::text(&t.t("plan.yours.keep"), &["dim-label"], true);
        let rows = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .margin_top(style::px(16))
            .overflow(gtk4::Overflow::Hidden)
            .css_classes(["plan-rows"])
            .build();
        let under = gtk4::Box::builder()
            .spacing(style::px(16))
            .halign(gtk4::Align::Center)
            .margin_top(style::px(16))
            .height_request(style::px(32))
            .build();
        let page = parts::column(0);
        page.append(&title);
        page.append(&keep);
        page.append(&rows);
        page.append(&under);
        let foot = Foot::new(t, &[]);
        let go = act(me, PlanUi::back);
        foot.back.connect_clicked(move |_| go());
        let go = act(me, PlanUi::go);
        let red = gtk4::Button::builder()
            .label("")
            .css_classes(["destructive-action", "pill"])
            .valign(gtk4::Align::Center)
            .build();
        foot.bar.append(&red);
        let go = Rc::new(go);
        let on_red = go.clone();
        foot.go.connect_clicked(move |_| go());
        red.connect_clicked(move |_| on_red());
        Page {
            root: parts::page(&page, &foot, 920, false),
            foot,
            red,
            keep,
            rows,
            under,
            drawn: RefCell::default(),
            me: me.clone(),
        }
    }

    fn change(&self, t: &Texts, of: &str, go: impl Fn(&Rc<PlanUi>) + 'static) -> gtk4::Button {
        let b = gtk4::Button::builder()
            .label(t.t("plan.change"))
            .css_classes(["flat", "plan-soft"])
            .build();
        let said = format!("{}: {of}", t.t("plan.change"));
        b.update_property(&[gtk4::accessible::Property::Label(&said)]);
        let go = act(&self.me, go);
        b.connect_clicked(move |_| go());
        b
    }

    pub fn show(&self, me: &Rc<PlanUi>) {
        let t = &me.texts;
        let now = {
            let f = me.flow.borrow();
            let Some(y) = f
                .plan()
                .and_then(|p| plan_view::yours(t, f.disks(), p, f.agreed()))
            else {
                return;
            };
            (style::scale(), y)
        };
        let why = now.1.why.clone();
        if self.drawn.borrow().as_ref() != Some(&now) {
            self.draw(t, &now.1);
            *self.drawn.borrow_mut() = Some(now);
        }
        let busy = me.busy() || me.looking.get();
        self.foot.go.set_sensitive(!busy);
        self.red.set_sensitive(!busy);
        match &me.failed() {
            Some(why) => self.foot.fail(why),
            None if me.looking.get() => self.foot.say(&t.t("plan.looking"), true),
            None if busy => self.foot.say(&t.t("plan.checking"), true),
            None => self.foot.say(&why, false),
        }
    }

    fn draw(&self, t: &Texts, y: &Yours) {
        parts::clear(&self.rows);
        parts::clear(&self.under);
        self.keep.set_visible(y.system.is_none());
        let os = t.t(if y.system.is_some() {
            "disk.map.os"
        } else {
            "disk.map.live"
        });
        let change = self.change(t, &os, |me| me.change(|f| f.change_system()));
        let stick = t.t("plan.stick");
        let first = match &y.system {
            Some(r) => Line {
                no: "1",
                word: os,
                from: parts::in_words(r.card.drive.icon(), 50),
                to: parts::in_words(parts::computer_top(), 56),
                name: &r.name,
                system: r.system,
                about: &r.line,
                loss: r.loss.map(|l| l.chip(t)),
                help: None,
                change: Some(change),
            },
            None => Line {
                no: "1",
                word: os,
                from: parts::in_words("alp:usbr", 50),
                to: parts::in_words(parts::computer_top(), 56),
                name: &stick,
                system: None,
                about: "",
                loss: None,
                help: Some(style::Help::new(&t.t("plan.stick.help"), &stick)),
                change: Some(change),
            },
        };
        self.rows.append(&line(first));
        let archive = t.t("disk.map.archive");
        let r = &y.archive;
        self.rows.append(&line(Line {
            no: "2",
            from: parts::media(54),
            to: parts::in_words(r.card.drive.icon(), 50),
            name: &r.name,
            system: r.system,
            about: &r.line,
            loss: r.loss.map(|l| l.chip(t)),
            help: None,
            change: Some(self.change(t, &archive, |me| me.change(|f| f.change_archive()))),
            word: archive,
        }));
        if let Some(words) = &y.second {
            let b = gtk4::Button::builder()
                .label(words)
                .css_classes(["flat", "plan-link"])
                .build();
            let go = act(&self.me, |me| me.change(|f| f.open(At::Second)));
            b.connect_clicked(move |_| go());
            self.under.append(&b);
        }
        if let Some((good, words)) = &y.note {
            self.under.append(&match good {
                true => ticked(words),
                false => chip(words, "plain"),
            });
        }
        let asks = y.ask.is_some();
        self.foot.go.set_visible(!asks);
        self.red.set_visible(asks);
        if asks {
            self.red.set_label(&y.go);
        }
    }
}
