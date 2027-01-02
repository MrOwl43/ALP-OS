// SPDX-License-Identifier: AGPL-3.0-or-later
//! "Find the best option" (demo 0.70): the disks that were found, whether
//! the system on this computer is kept, and what alpd suggests. Its words
//! and steps are [`alp_screen::plan_view::advice`]'s.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use alp_screen::drive_icons::System;
use alp_screen::i18n::Texts;
use alp_screen::model::install::Disk;
use alp_screen::pictures::{Computer, Picture};
use alp_screen::plan_view::advice::{self, Choice, Found, Guide, Step};
use alp_screen::plan_view::desktop_os;
use alp_screen::start::{self, Rating};
use gtk4::prelude::*;
use libadwaita as adw;

use super::PlanUi;
use super::parts::act;
use super::parts::{self, in_words};
use crate::style::motion::{self, On, Stage};
use crate::style::{self, Tone};

/// What a page is drawn from: drawn again only when that changes.
#[derive(PartialEq)]
enum Drawn {
    Look {
        os: Option<&'static str>,
        model: Option<String>,
        found: Vec<Found>,
        rating: Option<Rating>,
    },
    Keep {
        os: &'static str,
        pictures: [Option<Picture>; 2],
    },
    Suggest {
        choices: Vec<Choice>,
        open: usize,
        keep: Option<&'static str>,
    },
    /// The disks could not be read, and why.
    Unread(String),
}

pub struct Page {
    pub root: gtk4::Box,
    on: Cell<bool>,
    guide: RefCell<Guide>,
    drawn: RefCell<Option<((Computer, f64), Drawn)>>,
    bars: gtk4::Box,
    scroll: gtk4::ScrolledWindow,
    body: gtk4::Box,
    left: gtk4::Button,
    right: gtk4::Button,
    close: gtk4::Button,
    /// The two answers about the system that was found.
    answers: RefCell<Vec<gtk4::Button>>,
    /// "Refresh devices" was pressed, and the disks are not read yet.
    asked: Cell<bool>,
    me: Weak<PlanUi>,
}

fn words(s: &str, class: &str) -> gtk4::Label {
    style::text(s, &[class], false)
}

fn marked(markup: &str, class: &str) -> gtk4::Label {
    let l = words("", class);
    l.set_markup(markup);
    l
}

fn row(gap: i32) -> gtk4::Box {
    gtk4::Box::builder().spacing(style::px(gap)).build()
}

fn foot_button() -> gtk4::Button {
    gtk4::Button::builder()
        .css_classes(["flat", "best-btn"])
        .width_request(style::px(114))
        .build()
}

/// The disk inside that holds a system a person uses every day.
fn system_inside(disks: &[Disk]) -> Option<&'static str> {
    let mut inside = disks.iter().filter(|d| d.internal == Some(true));
    inside.find_map(desktop_os)
}

/// The drawing with the logo of its system in its own colour.
fn in_colour(name: &str, size: i32) -> gtk4::Image {
    let i = in_words(name, size);
    i.add_css_class("own-colours");
    i
}

/// This computer with the system's logo on its screen; the tower stands
/// beside the screen of a desktop.
fn computer(os: Option<&str>, tower: bool) -> gtk4::Box {
    let on = motion::computer();
    let icon = os.and_then(System::parse).unwrap_or(System::Other).icon(on);
    let b = row(2);
    b.set_valign(gtk4::Align::Center);
    b.set_halign(gtk4::Align::Center);
    let beside = tower && on == Computer::Desktop;
    b.append(&in_colour(icon, if beside { 80 } else { 84 }));
    if beside {
        let t = in_words("alp:tower", 58);
        t.set_valign(gtk4::Align::End);
        b.append(&t);
    }
    b.set_size_request(style::px(if beside { 142 } else { 96 }), style::px(84));
    b
}

/// A picture beside a heading and its lines.
fn head(picture: &impl IsA<gtk4::Widget>, title: &str, lines: &[&gtk4::Label]) -> gtk4::Box {
    let b = row(20);
    b.append(picture);
    let said = parts::column(4);
    said.set_valign(gtk4::Align::Center);
    said.set_hexpand(true);
    said.append(&words(title, "best-h2"));
    for l in lines {
        l.set_max_width_chars(90);
        said.append(*l);
    }
    b.append(&said);
    b
}

/// The disk of a page that has none to offer.
fn disk_picture() -> gtk4::Box {
    let b = row(0);
    b.set_size_request(style::px(96), style::px(84));
    b.append(&in_words("alp:exthdd", 84));
    b
}

fn found_row(t: &Texts, f: &Found) -> gtk4::Box {
    let b = row(14);
    b.add_css_class("best-row");
    let i = in_words(f.drive.icon(), 20);
    i.set_size_request(style::px(32), style::px(32));
    b.append(&i);
    let said = parts::column(2);
    said.set_hexpand(true);
    said.append(&words(&style::disk_name(&f.name), "best-name"));
    said.append(&words(&f.line, "best-line"));
    b.append(&said);
    let chip = match (f.start, f.system) {
        (true, _) => Some((t.t("disk.map.os"), "os")),
        (_, Some(os)) => {
            if let Some(s) = System::parse(os) {
                b.append(&in_colour(s.icon(motion::computer()), 30));
            }
            Some((os.to_string(), "amber"))
        }
        _ => None,
    };
    if let Some((w, class)) = chip {
        let l = style::text(&w, &["best-chip", class], false);
        l.set_wrap(false);
        l.set_valign(gtk4::Align::Center);
        b.append(&l);
    }
    b
}

fn rating_row(t: &Texts, r: &Rating) -> gtk4::Box {
    let b = row(14);
    b.add_css_class("best-rating");
    let tile = gtk4::Box::builder()
        .css_classes([
            "best-score",
            match r.score {
                0..2 => "low",
                2..5 => "mid",
                _ => "high",
            },
        ])
        .valign(gtk4::Align::Center)
        .build();
    let mark = if r.score == 1 { "1" } else { "\u{2713}" };
    let mark = gtk4::Label::builder().label(mark).hexpand(true).build();
    tile.append(&mark);
    // The mark stands in its middle; the tile keeps its own size.
    tile.set_hexpand(false);
    b.append(&tile);
    let said = parts::column(2);
    let [name, lines @ ..] = advice::rating(t, r);
    said.append(&words(&name, "best-name"));
    for l in lines {
        said.append(&words(&l, "best-line"));
    }
    b.append(&said);
    b
}

/// One answer to "Do you want to keep Windows?".
fn answer(t: &Texts, os: &str, pc: &str, keep: bool, p: Option<&Picture>) -> gtk4::Button {
    let (key, class) = if keep { ("yes", "yes") } else { ("no", "no") };
    let say = |k: &str| {
        let key = format!("plan.best.{key}{k}");
        t.fill(&key, &[("os", os), ("pc", pc)])
    };
    let inside = parts::column(0);
    if let Some(p) = p {
        let stage = Stage::new(On::Card, 0.78);
        stage.root.set_halign(gtk4::Align::Center);
        stage.root.add_css_class("best-moves");
        stage.show(p.clone());
        inside.append(&stage.root);
    }
    let name = style::text(&say(""), &["best-answer"], true);
    name.set_halign(gtk4::Align::Center);
    inside.append(&name);
    inside.append(&words(&say(".if"), "best-if"));
    for k in [".1", ".2"] {
        let l = row(10);
        l.add_css_class("best-point");
        let dot = gtk4::Box::builder()
            .css_classes(["best-dot"])
            .valign(gtk4::Align::Center)
            .build();
        l.append(&dot);
        l.append(&words(&say(k), ""));
        inside.append(&l);
    }
    let b = gtk4::Button::builder()
        .child(&inside)
        .css_classes(["flat", "best-card", class])
        .accessible_role(gtk4::AccessibleRole::Radio)
        .build();
    b.update_property(&[gtk4::accessible::Property::Label(&say(""))]);
    b
}

fn radio(on: bool) -> gtk4::Box {
    gtk4::Box::builder()
        .css_classes(if on {
            vec!["best-radio", "on"]
        } else {
            vec!["best-radio"]
        })
        .valign(gtk4::Align::Center)
        .build()
}

/// The suggestion that is open, with its moving picture.
fn open_card(t: &Texts, c: &Choice, first: bool) -> gtk4::Box {
    let b = row(0);
    b.add_css_class("best-open");
    let stage = Stage::new(On::Card, 1.0);
    stage.root.set_width_request(style::px(360));
    stage.root.set_valign(gtk4::Align::Center);
    stage.root.add_css_class("best-moves");
    stage.show(c.picture.clone());
    b.append(&stage.root);
    let said = parts::column(8);
    said.add_css_class("best-said");
    said.set_hexpand(true);
    if first {
        let chip = style::text(&t.t("plan.recommended"), &["best-chip", "green"], false);
        chip.set_halign(gtk4::Align::Start);
        chip.set_margin_start(style::px(26));
        said.append(&chip);
    }
    let name = row(8);
    name.append(&radio(true));
    name.append(&words(&c.title, "best-title"));
    let help = style::Help::new("", &c.title);
    help.set_markup(&c.why);
    help.button.set_margin_start(style::px(4));
    name.append(&help.button);
    said.append(&name);
    let say = words(&c.say, "best-say");
    say.set_margin_start(style::px(26));
    said.append(&say);
    if c.stays {
        let l = row(8);
        let i = style::glyph("alp:hazardb", Tone::Blue, 18);
        i.add_css_class("in-pine");
        i.set_valign(gtk4::Align::Center);
        l.append(&i);
        l.append(&marked(&t.t("plan.best.stay"), "best-note"));
        said.append(&l);
    }
    if let Some(os) = c.deletes {
        let l = row(8);
        l.add_css_class("best-deletes");
        l.append(&style::glyph("alp:hazard", Tone::Warn, 18));
        l.append(&marked(
            &t.fill("plan.best.deletes", &[("os", os)]),
            "best-note",
        ));
        said.append(&l);
    }
    b.append(&said);
    b
}

/// A suggestion that opens with a press.
fn shut_card(t: &Texts, c: &Choice, first: bool) -> gtk4::Button {
    let said = parts::column(4);
    said.set_hexpand(true);
    let name = row(8);
    name.append(&radio(false));
    name.append(&words(&c.title, "best-title"));
    if first {
        name.append(&style::text(
            &t.t("plan.recommended"),
            &["best-chip", "green"],
            false,
        ));
    }
    said.append(&name);
    let say = words(&c.say, "best-line");
    say.set_margin_start(style::px(26));
    said.append(&say);
    if let Some(os) = c.deletes {
        let chip = style::text(
            &t.fill("plan.will.os", &[("os", os)]),
            &["best-chip", "amber"],
            false,
        );
        chip.set_halign(gtk4::Align::Start);
        chip.set_margin_start(style::px(26));
        chip.set_margin_top(style::px(3));
        said.append(&chip);
    }
    let inside = row(12);
    inside.append(&said);
    let arrow = gtk4::Label::builder()
        .label("\u{25be}")
        .css_classes(["best-arrow"])
        .build();
    inside.append(&arrow);
    let b = gtk4::Button::builder()
        .child(&inside)
        .css_classes(["flat", "best-shut"])
        .build();
    b.update_property(&[
        gtk4::accessible::Property::Label(&c.title),
        gtk4::accessible::Property::Description(&c.say),
    ]);
    b.update_state(&[gtk4::accessible::State::Expanded(Some(false))]);
    b
}

impl Page {
    pub fn new(t: &Texts, me: &Weak<PlanUi>) -> Self {
        let title = words(&t.t("plan.best.title"), "best-head-title");
        title.set_hexpand(true);
        let bars = row(6);
        bars.set_valign(gtk4::Align::Center);
        let close = gtk4::Button::builder()
            .label("\u{d7}")
            .css_classes(["flat", "best-close"])
            .valign(gtk4::Align::Center)
            .build();
        style::name(&close, &t.t("common.close"));
        let top = row(16);
        top.add_css_class("best-head");
        top.append(&title);
        top.append(&bars);
        top.append(&close);

        let body = parts::column(0);
        body.add_css_class("best-body");
        let scroll = style::scroll(&body);
        let (left, right) = (foot_button(), foot_button());
        right.add_css_class("go");
        let space = gtk4::Box::builder().hexpand(true).build();
        let foot = row(0);
        foot.add_css_class("best-foot");
        for w in [
            left.upcast_ref::<gtk4::Widget>(),
            space.upcast_ref(),
            right.upcast_ref(),
        ] {
            foot.append(w);
        }
        let window = parts::column(0);
        window.add_css_class("best-win");
        window.set_overflow(gtk4::Overflow::Hidden);
        window.append(&top);
        window.append(&scroll);
        window.append(&foot);

        // 980 by 640 in the middle of the screen, smaller where it is.
        let clamp = |child: &gtk4::Widget, way: gtk4::Orientation, size: i32| {
            adw::Clamp::builder()
                .orientation(way)
                .unit(adw::LengthUnit::Px)
                .maximum_size(style::px(size))
                .tightening_threshold(style::px(size))
                .child(child)
                .build()
        };
        let tall = clamp(window.upcast_ref(), gtk4::Orientation::Vertical, 640);
        let wide = clamp(tall.upcast_ref(), gtk4::Orientation::Horizontal, 980);
        wide.set_vexpand(true);
        wide.set_margin_top(style::px(12));
        wide.set_margin_bottom(style::px(64));
        let over = gtk4::Overlay::builder()
            .child(&style::foot_bar(
                gtk4::Box::new(gtk4::Orientation::Horizontal, 0).upcast_ref(),
            ))
            .vexpand(true)
            .build();
        over.add_overlay(&wide);
        over.set_measure_overlay(&wide, true);
        let root = parts::column(0);
        root.append(&over);

        let go = act(me, PlanUi::close_assistant);
        close.connect_clicked(move |_| go());
        let go = act(me, |me| me.best.left(me));
        left.connect_clicked(move |_| go());
        let go = act(me, |me| me.best.right(me));
        right.connect_clicked(move |_| go());
        let key = gtk4::EventControllerKey::new();
        let go = act(me, PlanUi::close_assistant);
        key.connect_key_pressed(move |_, k, _, _| {
            if k == gtk4::gdk::Key::Escape {
                go();
                return gtk4::glib::Propagation::Stop;
            }
            gtk4::glib::Propagation::Proceed
        });
        root.add_controller(key);
        Page {
            root,
            on: Cell::default(),
            guide: RefCell::default(),
            drawn: RefCell::default(),
            bars,
            scroll,
            body,
            left,
            right,
            close,
            answers: RefCell::default(),
            asked: Cell::default(),
            me: me.clone(),
        }
    }

    pub fn is_open(&self) -> bool {
        self.on.get()
    }

    /// The disks were read again (`ok`), or could not be.
    pub fn read(&self, t: &Texts, ok: bool) {
        if self.asked.replace(false) && ok {
            crate::refresh::tell(&t.t("plan.best.refreshed"));
        }
    }

    /// Cancel or Back.
    fn left(&self, me: &Rc<PlanUi>) {
        let os = system_inside(me.flow.borrow().disks()).is_some();
        let stays = self.guide.borrow_mut().back(os);
        match stays {
            true => self.show(me),
            false => me.close_assistant(),
        }
    }

    /// Nothing to answer here: the disks are read again.
    fn only_refresh(&self) -> bool {
        match self.drawn.borrow().as_ref() {
            Some((_, Drawn::Suggest { choices, .. })) => choices.is_empty(),
            Some((_, Drawn::Unread(_))) => true,
            _ => false,
        }
    }

    /// Next, "Use this setup" or "Refresh devices".
    fn right(&self, me: &Rc<PlanUi>) {
        let os = system_inside(me.flow.borrow().disks()).is_some();
        if !self.only_refresh() && self.guide.borrow().step(os) != Step::Suggest {
            self.guide.borrow_mut().next(os);
            self.show(me);
            return;
        }
        let plan = self.drawn.borrow().as_ref().and_then(|(_, d)| match d {
            Drawn::Suggest { choices, open, .. } => choices.get(*open).map(|c| c.plan.clone()),
            _ => None,
        });
        match plan {
            Some(p) => {
                self.on.set(false);
                me.change(|f| f.show(p));
            }
            None => me.refresh_devices(),
        }
    }

    pub fn show(&self, me: &PlanUi) {
        let t = &me.texts;
        let on = motion::computer();
        let (now, os) = {
            let f = me.flow.borrow();
            let w = me.state.borrow();
            let guide = self.guide.borrow();
            let os = system_inside(f.disks());
            let keep = guide.keep(os.is_some());
            let picture = |k| advice::keep_picture(t, on, f.disks(), k, os?);
            let unread = me.unread.borrow().clone();
            let now = match (unread, guide.step(os.is_some()), os) {
                (Some(why), ..) => Drawn::Unread(why),
                (_, Step::Keep, Some(os)) => Drawn::Keep {
                    os,
                    pictures: [picture(true), picture(false)],
                },
                (_, Step::Suggest, _) => {
                    let choices = advice::choices(t, on, f.disks(), f.best(), keep);
                    Drawn::Suggest {
                        open: guide.open(&choices),
                        choices,
                        keep: os.filter(|_| keep == Some(true)),
                    }
                }
                _ => Drawn::Look {
                    os,
                    model: start::machine(&w),
                    found: advice::found(t, on, f.disks()),
                    rating: start::rating(&w),
                },
            };
            (now, os)
        };
        let (at, all) = self.guide.borrow().bars(os.is_some());
        parts::clear(&self.bars);
        for n in 0..all {
            let bar = gtk4::Box::builder()
                .css_classes(if n < at {
                    vec!["best-bar", "on"]
                } else {
                    vec!["best-bar"]
                })
                .build();
            self.bars.append(&bar);
        }
        let same = self
            .drawn
            .borrow()
            .as_ref()
            .is_some_and(|d| d.0 == (on, style::scale()) && d.1 == now);
        if !same {
            self.draw(t, &now);
            *self.drawn.borrow_mut() = Some(((on, style::scale()), now));
        }
        self.sync(t, me.looking.get(), os.is_some());
    }

    fn draw(&self, t: &Texts, now: &Drawn) {
        parts::clear(&self.body);
        self.answers.borrow_mut().clear();
        match now {
            Drawn::Look {
                os,
                model,
                found,
                rating,
            } => self.draw_look(t, *os, model.as_deref(), found, rating.as_ref()),
            Drawn::Keep { os, pictures } => self.draw_keep(t, os, pictures),
            Drawn::Suggest {
                choices,
                open,
                keep,
            } => self.draw_suggest(t, choices, *open, *keep),
            Drawn::Unread(why) => self.body.append(&head(&disk_picture(), why, &[])),
        }
        style::scroll_top(self.scroll.upcast_ref());
    }

    fn draw_look(
        &self,
        t: &Texts,
        os: Option<&str>,
        model: Option<&str>,
        found: &[Found],
        rating: Option<&Rating>,
    ) {
        let name = t.t(match motion::computer() {
            Computer::Laptop => "plan.best.device.laptop",
            Computer::Desktop => "plan.best.device.desktop",
        });
        let model = model.map(|m| words(m, "best-model"));
        let check = words(&t.t("plan.best.check"), "best-sub");
        let lines: Vec<&gtk4::Label> = model.iter().chain([&check]).collect();
        self.body.append(&head(&computer(os, true), &name, &lines));

        let say = parts::column(3);
        say.append(&words(&t.t("plan.best.connect"), "best-connect"));
        let again = style::button(
            "alp:refresh",
            &t.t("plan.best.refresh"),
            &["flat", "best-again"],
        );
        let go = act(&self.me, PlanUi::refresh_devices);
        again.connect_clicked(move |_| go());
        let line = row(9);
        let asked = words(&t.t("plan.best.plugged"), "best-model");
        asked.set_wrap(false);
        line.append(&asked);
        line.append(&again);
        say.append(&line);
        let inside = row(14);
        inside.set_halign(gtk4::Align::Center);
        inside.set_hexpand(true);
        inside.append(&in_words("alp:exthddl", 32));
        inside.append(&say);
        let plug = gtk4::Box::builder().css_classes(["best-plug"]).build();
        plug.append(&inside);
        self.body.append(&plug);

        self.body.append(&words(
            &t.t("plan.best.found").to_uppercase(),
            "best-section",
        ));
        let list = parts::column(0);
        list.add_css_class("best-list");
        for f in found {
            list.append(&found_row(t, f));
        }
        self.body.append(&list);
        if let Some(r) = rating {
            self.body.append(&rating_row(t, r));
        }
    }

    fn draw_keep(&self, t: &Texts, os: &str, pictures: &[Option<Picture>; 2]) {
        let pc = t.t(match motion::computer() {
            Computer::Laptop => "pc.laptop",
            Computer::Desktop => "pc.computer",
        });
        let about = words(&t.fill("plan.best.keep.d", &[("pc", &pc)]), "best-sub");
        self.body.append(&head(
            &computer(Some(os), false),
            &t.fill("plan.best.keep", &[("os", os)]),
            &[&about],
        ));
        let two = gtk4::Box::builder()
            .homogeneous(true)
            .spacing(style::px(18))
            .margin_top(style::px(7))
            .build();
        for (keep, p) in [true, false].into_iter().zip(pictures) {
            let b = answer(t, os, &pc, keep, p.as_ref());
            let go = act(&self.me, move |me| {
                me.best.guide.borrow_mut().answer(keep);
                me.best.show(me);
            });
            b.connect_clicked(move |_| go());
            two.append(&b);
            self.answers.borrow_mut().push(b);
        }
        self.body.append(&two);
    }

    fn draw_suggest(&self, t: &Texts, choices: &[Choice], open: usize, keep: Option<&str>) {
        if choices.is_empty() {
            let what = marked(&advice::missing(t, motion::computer(), keep), "best-sub");
            self.body
                .append(&head(&disk_picture(), &t.t("plan.best.none"), &[&what]));
            return;
        }
        let top = row(14);
        top.add_css_class("best-suggest");
        let title = words(&t.t("plan.best.suggest"), "best-h2");
        let hint = words(&t.t("plan.best.suggest.d"), "best-hint");
        for l in [&title, &hint] {
            l.set_valign(gtk4::Align::Baseline);
            top.append(l);
        }
        self.body.append(&top);
        for (i, c) in choices.iter().enumerate() {
            if i == open {
                let card = open_card(t, c, i == 0);
                // The open one pressed again is used.
                let press = gtk4::GestureClick::new();
                let go = act(&self.me, |me| me.best.right(me));
                press.connect_released(move |_, _, _, _| go());
                card.add_controller(press);
                self.body.append(&card);
                continue;
            }
            let card = shut_card(t, c, i == 0);
            let plan = c.plan.clone();
            let go = act(&self.me, move |me| {
                me.best.guide.borrow_mut().pick(&plan);
                me.best.show(me);
            });
            card.connect_clicked(move |_| go());
            self.body.append(&card);
        }
    }

    /// The buttons, and the answer that is chosen.
    fn sync(&self, t: &Texts, looking: bool, os: bool) {
        let guide = self.guide.borrow();
        let step = guide.step(os);
        for (b, keep) in self.answers.borrow().iter().zip([true, false]) {
            let on = guide.keep(os) == Some(keep);
            parts::mark(b, on);
            b.update_state(&[gtk4::accessible::State::Checked(match on {
                true => gtk4::AccessibleTristate::True,
                false => gtk4::AccessibleTristate::False,
            })]);
        }
        self.left.set_label(&t.t(match step {
            Step::Look => "common.cancel",
            _ => "common.back",
        }));
        self.right.set_label(&t.t(match step {
            _ if self.only_refresh() => "plan.best.refresh",
            Step::Suggest => "plan.best.use",
            _ => "plan.best.next",
        }));
        self.right
            .set_sensitive(!looking && (step != Step::Keep || guide.keep(os).is_some()));
    }
}

impl PlanUi {
    pub(super) fn open_assistant(self: &Rc<Self>) {
        *self.best.guide.borrow_mut() = Guide::default();
        self.best.drawn.take();
        self.best.on.set(true);
        self.show();
        self.best.close.grab_focus();
    }

    fn close_assistant(self: &Rc<Self>) {
        self.best.on.set(false);
        self.show();
    }

    fn refresh_devices(self: &Rc<Self>) {
        self.best.guide.borrow_mut().again();
        self.best.asked.set(true);
        self.refresh();
    }
}
