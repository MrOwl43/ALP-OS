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

use alp_screen::delete_wizard::{Page, State, Wizard, text};
use alp_screen::i18n::Texts;
use alp_screen::pictures::{Computer, Picture};
use gtk4::prelude::*;

use crate::style::motion::{self, On, Stage};
use crate::style::{self, Tone};

pub struct DeletePage {
    /// The end (confirmed or cancelled) was reported.
    ended: std::cell::Cell<bool>,
    pub root: gtk4::Box,
    wizard: RefCell<Wizard>,
    texts: Rc<Texts>,
    on_end: Box<dyn Fn(bool)>,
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
    b.set_size_request(style::px(160), -1);
    b
}

fn line(s: &str, classes: &[&str]) -> gtk4::Label {
    style::text(s, classes, true)
}

/// Files that fly from the disk into the bin (demo 0.28).
fn scene(disk: &str) -> gtk4::Box {
    // Smaller with large text on a small screen: the buttons come first.
    let s = Stage::new(On::Frame, if style::roomy() { 0.9 } else { 0.6 });
    s.show(Picture::Bin { disk: disk.into() });
    s.root
        .set_accessible_role(gtk4::AccessibleRole::Presentation);
    s.root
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
    if behind == On::Panel {
        s.root.add_css_class("dark");
    }
    s.root.set_halign(gtk4::Align::Center);
    s.root
}

impl DeletePage {
    pub fn new(wizard: Wizard, texts: Rc<Texts>, on_end: impl Fn(bool) + 'static) -> Rc<Self> {
        let root = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .css_classes(["hazard-frame"])
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::Center)
            .build();
        let p = Rc::new(DeletePage {
            root,
            wizard: RefCell::new(wizard),
            ended: std::cell::Cell::new(false),
            texts,
            on_end: Box::new(on_end),
        });
        p.render();
        p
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
        // Report the end once: a Cancel pressed after the slide (the page
        // may stay while the caller waits for alpd) changes nothing and
        // must not report the confirm again.
        if !matches!(state, State::Showing(_)) && self.ended.replace(true) {
            return;
        }
        match state {
            State::Confirmed => (self.on_end)(true),
            State::Cancelled => (self.on_end)(false),
            State::Showing(_) => self.render(),
        }
    }

    fn render(self: &Rc<Self>) {
        while let Some(c) = self.root.first_child() {
            self.root.remove(&c);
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
            .set_css_classes(&[if striped { "hazard-frame" } else { "wiz-popup" }]);
        self.root
            .set_width_request(style::px(if striped { 900 } else { 620 }));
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
                inner.append(&style::hero("user-trash-symbolic", Tone::Warn));
                inner.append(&line(&title, &["title-1"]));
                inner.append(&line(&body, &["lead"]));
                row.append(&cancel);
                row.append(&forward(&self.texts.t("delete.button")));
                inner.append(&row);
            }
            Page::Stop => {
                let hand = if style::roomy() { 150 } else { 84 };
                inner.append(&style::glyph("alp:stophand", Tone::Bad, hand));
                inner.append(&scene(w.icon));
                inner.append(&line(
                    &format!("You are about to DELETE {}.", w.what()),
                    &["title-3"],
                ));
                inner.append(&line(text::STOP_UNSURE, &["wiz-unsure"]));
                inner.append(&line(text::STOP_BACKUP, &["wiz-backup"]));
                row.append(&cancel);
                row.append(&forward(&self.texts.t("common.continue")));
                inner.append(&row);
            }
            Page::LastChance => {
                inner.append(&scene(w.icon));
                inner.append(&line(text::LAST_TITLE, &["title-1"]));
                let why = gtk4::Box::builder()
                    .spacing(style::px(6))
                    .halign(gtk4::Align::Center)
                    .build();
                why.append(&line(text::LAST_WHY, &["wiz-why"]));
                why.append(&style::Help::new(text::LAST_WHY_HELP, text::LAST_WHY).button);
                inner.append(&why);
                inner.append(&line(
                    &format!(
                        "You are about to delete {}. (This cannot be undone.)",
                        w.what()
                    ),
                    &[],
                ));
                let t1 = gtk4::CheckButton::with_label(text::TICK_UNDERSTAND);
                let t2 = gtk4::CheckButton::with_label(text::TICK_NOT_BACKUP);
                let ticks = gtk4::Box::builder()
                    .orientation(gtk4::Orientation::Vertical)
                    .halign(gtk4::Align::Center)
                    .build();
                ticks.append(&t1);
                ticks.append(&t2);
                inner.append(&ticks);
                // The slide (or Enter held for two seconds) reaches the
                // end: the last confirmation. Locked until both ticks; the
                // wizard itself refuses without them too.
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
                inner.append(&cancel);
                first = t1.upcast();
            }
        }
        self.root.append(&inner);
        // Once the page is on the screen: before that nothing takes the
        // keyboard, and it stayed on the page behind. Cancel first, so
        // Enter never deletes by itself.
        gtk4::glib::idle_add_local_once(move || {
            first.grab_focus();
        });
    }
}

/// A sample wizard (Windows on the computer's own disk) for the preview
/// page.
pub fn preview_wizard() -> Wizard {
    let a = serde_json::json!({
        "do": "delete",
        "loss": "windows",
        "confirm": ["popup", "stop", "last_chance"],
    });
    Wizard::from_offer(&a, "Internal disk (512 GB)").unwrap_or_else(|| unreachable!())
}
