// SPDX-License-Identifier: AGPL-3.0-or-later
//! The delete wizard's screens (0.3, clickable demo 0.27 pages "hslide"
//! and "hslide2"): each page inside a red-and-white striped frame. The
//! logic is [`alp_screen::delete_wizard`]; this file only draws its pages
//! and reports the end: `on_end(true)` once LAST CHANCE! is slid (or Enter
//! held), `on_end(false)` on any Cancel. Nothing is deleted here: the
//! caller sends the confirmed choice to alpd (`install/plan` with
//! `delete_os`, then the summary page's start).

use std::cell::RefCell;
use std::rc::Rc;

use alp_screen::delete_wizard::{Choice, Page, State, Way, Wizard, text};
use alp_screen::i18n::Texts;
use alp_screen::pictures::{Computer, Picture};
use gtk4::prelude::*;

use crate::style::motion::{self, On, Stage};
use crate::style::{self, Tone};

type OnEnd = Box<dyn Fn(&Wizard)>;

pub struct DeletePage {
    /// The whole screen under the top bar: the page itself with Back in its
    /// bar, or a shade over the page behind while it is only a dialog.
    pub root: gtk4::Box,
    frame: gtk4::Box,
    foot: gtk4::Box,
    wizard: RefCell<Wizard>,
    texts: Rc<Texts>,
    /// Gone once the end was reported, or the page was taken off the screen
    /// (the lock): it can hold a password, and the page's own buttons keep
    /// the page.
    on_end: RefCell<Option<OnEnd>>,
}

fn big(label: &str, classes: &[&str]) -> gtk4::Button {
    let b = gtk4::Button::builder()
        .label(label)
        .css_classes(
            classes
                .iter()
                .copied()
                .chain(["pill", "wiz-btn"])
                .collect::<Vec<_>>(),
        )
        .build();
    b.set_size_request(style::px(150), -1);
    b
}

fn line(s: &str, classes: &[&str]) -> gtk4::Label {
    style::text(s, classes, true)
}

/// A centred line with the words between two `*` heavier.
fn strong(s: &str, classes: &[&str]) -> gtk4::Label {
    let l = line("", classes);
    style::set_strong(&l, s);
    l
}

/// Files that fly from the disk into the bin (demo 0.28).
fn scene(disk: &str) -> gtk4::Box {
    // Smaller with large text on a small screen: the buttons come first.
    let s = Stage::new(On::Frame, if style::roomy() { 1.0 } else { 0.6 });
    s.show(Picture::Bin { disk: disk.into() });
    s.root
        .set_accessible_role(gtk4::AccessibleRole::Presentation);
    s.root
}

/// The disk's files into the bin; for the recycle bin, the bin alone
/// (demo 0.31).
fn picture_of(w: &Wizard) -> gtk4::Widget {
    if w.is_trash() {
        let g = style::glyph("alp:trash", Tone::Bad, 64);
        g.set_halign(gtk4::Align::Center);
        return g.upcast();
    }
    scene(w.icon).upcast()
}

/// The computer that starts from the stick (demo 0.28 `usbStart`).
pub fn start_picture(t: &Texts, behind: On) -> gtk4::Box {
    let s = Stage::new(behind, 1.2);
    let on = motion::computer();
    let name = match on {
        Computer::Laptop => "scene.laptop",
        Computer::Desktop => "scene.desktop",
    };
    s.show(Picture::Start {
        on,
        words: ["scene.stick", name, "scene.ready"].map(|k| t.t(k)),
    });
    s.root.add_css_class("boot-stage");
    if behind == On::Panel && style::dark() {
        s.root.add_css_class("dark");
    }
    s.root.set_halign(gtk4::Align::Center);
    s.root
}

impl DeletePage {
    /// `on_end(true)`: every page was confirmed.
    pub fn new(wizard: Wizard, texts: Rc<Texts>, on_end: impl Fn(bool) + 'static) -> Rc<Self> {
        Self::with_end(wizard, texts, move |w| {
            on_end(*w.state() == State::Confirmed)
        })
    }

    /// [`DeletePage::new`] with the wizard as it ended, for its
    /// [`Wizard::way`].
    pub fn with_end(
        wizard: Wizard,
        texts: Rc<Texts>,
        on_end: impl Fn(&Wizard) + 'static,
    ) -> Rc<Self> {
        let frame = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .css_classes(["hazard-frame"])
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::Center)
            .vexpand(true)
            .build();
        let back = style::button(
            "go-previous-symbolic",
            &texts.t("common.back"),
            &["pill", "start"],
        );
        let foot_line = gtk4::Box::builder().build();
        foot_line.append(&back);
        let foot = style::foot_bar(foot_line.upcast_ref());
        let root = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .hexpand(true)
            .vexpand(true)
            .build();
        root.append(&frame);
        root.append(&foot);
        let p = Rc::new(DeletePage {
            root,
            frame,
            foot,
            wizard: RefCell::new(wizard),
            texts,
            on_end: RefCell::new(Some(Box::new(on_end))),
        });
        {
            // Back leaves without deleting, like Cancel.
            let me = Rc::downgrade(&p);
            back.connect_clicked(move |_| {
                if let Some(me) = me.upgrade() {
                    me.step(false);
                }
            });
        }
        let gone = Rc::downgrade(&p);
        p.root.connect_unrealize(move |_| {
            let Some(p) = gone.upgrade() else { return };
            drop(p.on_end.take());
            // Its buttons keep the page: gone from the screen, they go too.
            gtk4::glib::idle_add_local_once(move || {
                while let Some(c) = p.frame.first_child() {
                    p.frame.remove(&c);
                }
            });
        });
        p.render();
        p
    }

    /// The two ways as cards side by side, none chosen; `chosen` runs after
    /// each choice. The first card too, for the keyboard.
    fn ways(
        self: &Rc<Self>,
        c: &Choice,
        chosen: Rc<dyn Fn()>,
    ) -> (gtk4::Box, Option<gtk4::CheckButton>) {
        let row = gtk4::Box::builder()
            .spacing(style::px(14))
            .homogeneous(true)
            .halign(gtk4::Align::Center)
            .build();
        row.set_size_request(style::px(if style::roomy() { 940 } else { 840 }), -1);
        row.set_accessible_role(gtk4::AccessibleRole::RadioGroup);
        style::say(&row, text::HOW);
        let mut group: Option<gtk4::CheckButton> = None;
        for way in [Way::Safe, Way::Quick] {
            let (title, time, words) = c.words(way);
            let lines = gtk4::Box::builder()
                .orientation(gtk4::Orientation::Vertical)
                .spacing(style::px(4))
                .hexpand(true)
                .build();
            for (s, class) in [
                (title, "wiz-way"),
                (&time, "wiz-time"),
                (words, "wiz-words"),
            ] {
                let l = style::text(s, &[class], false);
                l.set_xalign(0.0);
                l.set_max_width_chars(39);
                lines.append(&l);
            }
            let card = gtk4::CheckButton::builder()
                .child(&lines)
                .css_classes(["wiz-card"])
                .build();
            card.set_group(group.as_ref());
            style::name(&card, &format!("{title}. {time} {words}"));
            let (me, chosen) = (self.clone(), chosen.clone());
            card.connect_toggled(move |b| {
                if b.is_active() {
                    me.wizard.borrow_mut().way = Some(way);
                    chosen();
                }
            });
            row.append(&card);
            group.get_or_insert(card);
        }
        (row, group)
    }

    fn step(self: &Rc<Self>, forward: bool) {
        {
            let mut w = self.wizard.borrow_mut();
            if forward {
                w.next();
            } else {
                w.cancel();
            }
        }
        // Read the state with the borrow released before calling out.
        let state = self.wizard.borrow().state().clone();
        if let State::Showing(_) = state {
            return self.render();
        }
        // Report the end once: a Cancel pressed after the slide (the page
        // may stay while the caller waits for alpd) changes nothing and
        // must not report the confirm again.
        let end = self.on_end.take();
        if let Some(end) = end {
            let w = self.wizard.borrow().clone();
            end(&w);
        }
    }

    fn render(self: &Rc<Self>) {
        while let Some(c) = self.frame.first_child() {
            self.frame.remove(&c);
        }
        let state = self.wizard.borrow().state().clone();
        let page = match state {
            State::Showing(p) => p,
            _ => return,
        };
        // STOP and LAST CHANCE in the striped frame; the first popup and the
        // Live notice as a dialog with a yellow edge (demo 0.27).
        let striped = matches!(page, Page::Stop | Page::LastChance);
        self.root
            .set_css_classes(&[if striped { "wiz-page" } else { "wiz-shade" }]);
        // With large text the frame needs the room; Cancel does the same.
        self.foot.set_visible(striped && style::roomy());
        self.frame
            .set_css_classes(&[if striped { "hazard-frame" } else { "wiz-popup" }]);
        // The demo's size where it fits: large text on a small screen takes
        // the height it needs.
        let (wide, high) = match (striped, style::roomy()) {
            (true, true) => (1060, 578),
            (true, false) => (900, -1),
            _ if page == Page::Popup => (520, -1),
            _ => (620, -1),
        };
        self.frame
            .set_size_request(style::px(wide), style::px(high));
        let inner = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(10))
            .vexpand(true)
            .css_classes([if striped {
                "hazard-inner"
            } else {
                "wiz-popup-inner"
            }])
            .build();
        // In the middle of its frame.
        let space = |inner: &gtk4::Box| {
            if striped {
                inner.append(&gtk4::Box::builder().vexpand(true).build());
            }
        };
        space(&inner);
        let w = self.wizard.borrow().clone();
        let cancel = {
            let me = self.clone();
            let b = big(
                &self.texts.t("common.cancel"),
                &["cancel-big", "wiz-cancel"],
            );
            b.connect_clicked(move |_| me.step(false));
            b
        };
        let mut first: gtk4::Widget = cancel.clone().upcast();
        let forward = |label: &str| {
            let me = self.clone();
            let b = big(label, &["destructive-action"]);
            b.connect_clicked(move |_| me.step(true));
            b
        };
        let row = gtk4::Box::builder()
            .spacing(style::px(18))
            .halign(gtk4::Align::Center)
            .build();
        match page {
            Page::LiveStickOnly => {
                if style::roomy() {
                    inner.append(&style::hero("dialog-warning-symbolic", Tone::Warn));
                }
                inner.append(&line(text::LIVE_TITLE, &["title-1"]));
                inner.append(&line(text::LIVE_ADVICE, &["lead"]));
                inner.append(&start_picture(&self.texts, On::Panel));
                inner.append(&line(text::LIVE_TEXT, &[]));
                inner.append(&line(text::LIVE_HELP, &["dim-label"]));
                row.append(&cancel);
                row.append(&forward(text::LIVE_OK));
                inner.append(&row);
            }
            Page::Popup => {
                let (title, body) = w.popup();
                // The disk's files fall into the bin, small and yellow.
                if w.is_trash() {
                    inner.append(&picture_of(&w));
                } else {
                    let s = Stage::new(On::Alert, if style::roomy() { 0.74 } else { 0.6 });
                    s.show(Picture::Bin {
                        disk: w.icon.into(),
                    });
                    s.root
                        .set_accessible_role(gtk4::AccessibleRole::Presentation);
                    inner.append(&s.root);
                }
                inner.append(&line(&title, &["wiz-title"]));
                let body = strong(&body, &["lead"]);
                body.set_max_width_chars(46);
                inner.append(&body);
                if let Some(said) = &w.archive {
                    let l = line(said, &["wiz-unsure"]);
                    l.set_max_width_chars(46);
                    l.set_halign(gtk4::Align::Center);
                    inner.append(&l);
                }
                row.set_spacing(style::px(12));
                row.set_margin_top(style::px(8));
                row.append(&cancel);
                let delete = style::button(
                    "alp:trash",
                    &self.texts.t("delete.button"),
                    &["destructive-action", "pill", "wiz-btn"],
                );
                let me = self.clone();
                delete.connect_clicked(move |_| me.step(true));
                row.append(&delete);
                inner.append(&row);
            }
            Page::Stop => {
                let sign = if style::roomy() { 176 } else { 84 };
                inner.append(&style::glyph("alp:stop", Tone::Bad, sign));
                inner.append(&picture_of(&w));
                inner.append(&strong(
                    &format!("You are about to DELETE {}.", w.what_marked()),
                    &["wiz-what"],
                ));
                for (words, class) in [
                    (text::STOP_UNSURE, "wiz-unsure"),
                    (w.stop_backup(), "wiz-backup"),
                ] {
                    let l = line(words, &[class]);
                    l.set_halign(gtk4::Align::Center);
                    inner.append(&l);
                }
                row.append(&cancel);
                row.append(&forward(&self.texts.t("common.continue")));
                inner.append(&row);
            }
            Page::LastChance => {
                // The two ways need the picture's room.
                if w.choice.is_none() {
                    inner.append(&picture_of(&w));
                }
                inner.append(&line(text::LAST_TITLE, &["title-1"]));
                inner.set_spacing(style::px(match (style::roomy(), &w.choice) {
                    (true, None) => 16,
                    (true, Some(_)) => 9,
                    (false, _) => 7,
                }));
                let why = gtk4::Box::builder()
                    .spacing(style::px(6))
                    .halign(gtk4::Align::Center)
                    .build();
                why.append(&line(text::LAST_WHY, &["wiz-why"]));
                why.append(&style::Help::new(text::LAST_WHY_HELP, text::LAST_WHY).button);
                inner.append(&why);
                // The two ways leave less room on a small screen.
                let small = w.choice.is_some() && !style::roomy();
                let last: &[&str] = if small {
                    &["wiz-last", "small"]
                } else {
                    &["wiz-last"]
                };
                inner.append(&strong(&w.last_words(), last));
                if let Some(note) = w.quick_note() {
                    inner.append(&line(note, &["wiz-why"]));
                }
                let t1 = gtk4::CheckButton::with_label(text::TICK_UNDERSTAND);
                let t2 = gtk4::CheckButton::with_label(w.tick_two());
                let ticks = gtk4::Box::builder()
                    .orientation(gtk4::Orientation::Vertical)
                    .halign(gtk4::Align::Center)
                    .spacing(style::px(6))
                    .build();
                ticks.append(&t1);
                ticks.append(&t2);
                inner.append(&ticks);
                // The slide (or Enter held for two seconds) reaches the
                // end: the last confirmation. Locked until both ticks; the
                // wizard itself refuses without them too.
                let mut first_way = None;
                let slide = {
                    let me = self.clone();
                    crate::dialogs::Slide::with_texts(&self.texts, text::SLIDE, move || {
                        // After this change is done (the page is replaced
                        // or closed by the step).
                        let me = me.clone();
                        gtk4::glib::idle_add_local_once(move || me.step(true));
                    })
                };
                slide.root.set_width_request(style::px(440));
                slide.root.set_halign(gtk4::Align::Center);
                slide.set_open(false);
                if let Some(c) = &w.choice {
                    let add = |x: &gtk4::Widget| {
                        inner.insert_child_after(x, ticks.prev_sibling().as_ref());
                    };
                    if !c.missing.is_empty() {
                        let s = format!("{} {}", text::NOT_CONNECTED, c.missing);
                        add(line(&s, last).upcast_ref());
                    }
                    add(line(text::HOW, last).upcast_ref());
                    let (me, s) = (self.clone(), slide.clone());
                    let (ways, card) = self.ways(
                        c,
                        Rc::new(move || s.set_open(me.wizard.borrow().can_slide())),
                    );
                    add(ways.upcast_ref());
                    first_way = card;
                }
                for (t, first) in [(&t1, true), (&t2, false)] {
                    let me = self.clone();
                    let s = slide.clone();
                    t.connect_toggled(move |b| {
                        {
                            let mut w = me.wizard.borrow_mut();
                            if first {
                                w.understood = b.is_active();
                            } else {
                                w.not_my_backup = b.is_active();
                            }
                        }
                        let open = me.wizard.borrow().can_slide();
                        s.set_open(open);
                    });
                }
                inner.append(&slide.root);
                cancel.set_halign(gtk4::Align::Center);
                cancel.set_size_request(style::px(112), -1);
                inner.append(&cancel);
                first = first_way.unwrap_or(t1).upcast();
            }
        }
        space(&inner);
        if page == Page::LastChance {
            // The longest of these pages: where it does not fit, it scrolls
            // and Cancel is never cut off.
            let scroll = gtk4::ScrolledWindow::builder()
                .hscrollbar_policy(gtk4::PolicyType::Never)
                .propagate_natural_height(true)
                .propagate_natural_width(true)
                .vexpand(true)
                .child(&inner)
                .build();
            self.frame.append(&scroll);
        } else {
            self.frame.append(&inner);
        }
        // Once the page is on the screen: before that nothing takes the
        // keyboard, and it stayed on the page behind. Cancel first, so
        // Enter never deletes by itself.
        gtk4::glib::idle_add_local_once(move || {
            first.grab_focus();
        });
    }
}

/// A sample wizard (Windows on the computer's own disk) for the tests.
#[cfg(test)]
pub fn preview_wizard() -> Wizard {
    let a = serde_json::json!({
        "do": "delete",
        "loss": "windows",
        "confirm": ["popup", "stop", "last_chance"],
    });
    Wizard::from_offer(&a, "Internal disk (512 GB)").unwrap_or_else(|| unreachable!())
}
