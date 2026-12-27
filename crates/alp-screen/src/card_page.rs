// SPDX-License-Identifier: AGPL-3.0-or-later
//! The graphics card on the screen (ADR 0060): one note in Home's status
//! window ("A graphics card was found", as the reminders there), and a group in
//! Settings > Advanced (as Drivers, ADR 0042). What they say is decided in
//! [`alp_screen::card_view`]; the install page is the driver warning with
//! the slide. All parts are the demo's.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use alp_screen::card_view::{self, Act, Card, Home};
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};

use super::{ask, ask_button};
use crate::dialogs::{self, Confirm, Ctx, Danger};
use crate::pages::{confirm, power_off, row};
use crate::style::{self, Tone};

/// Where a page of the card came from, and Cancel leads back to.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum From {
    Home,
    Settings,
    /// The smart search block in Settings > Gallery.
    Gallery,
}

fn back(ctx: &Ctx, from: From) {
    match from {
        From::Home => ctx.stack.set_visible_child_name("home"),
        From::Settings => ctx.back_to("advanced"),
        From::Gallery => ctx.back_to("gallery"),
    }
}

/// Sends one of the card's calls; `b` rests until the answer.
pub(crate) fn send(ctx: &Ctx, b: &gtk4::Button, path: &'static str, body: Value) {
    b.set_sensitive(false);
    let (c, b) = (ctx.clone(), b.clone());
    ctx.post(path, body, move |r| {
        b.set_sensitive(true);
        match r {
            Ok(_) => c.refresh(),
            Err(e) => c.fail(&e),
        }
    });
}

/// Password, then the page that says what is downloaded and whose it is,
/// then the slide.
pub(crate) fn install(ctx: &Ctx, b: &gtk4::Button, card: &Card, from: From) {
    let (c, card) = (ctx.clone(), card.clone());
    dialogs::ask_password(ctx, b, "card3.pw", move |pw| {
        let t = |nvidia: &str| {
            if card.driver {
                nvidia.to_string()
            } else {
                format!("{nvidia}.amd")
            }
        };
        let mut keep = vec![c.t("card3.danger.keep")];
        if card.driver {
            keep.push(c.t("card3.danger.dark"));
        }
        let (c1, c2, pw) = (c.clone(), c.clone(), Rc::new(pw));
        dialogs::danger(
            &c,
            Danger {
                step: None,
                title: c.t(&t("card3.danger.title")),
                lead: c.fill(
                    &t("card3.danger.lead"),
                    &[("name", &card.name), ("gb", &card.gb)],
                ),
                lose: vec![],
                keep,
                warn: card.driver.then(|| c.t("card3.danger.licence")),
                confirm: Confirm::Slide(c.t("card3.danger.slide")),
                working: None,
                on_cancel: Rc::new(move || back(&c1, from)),
                on_confirm: Rc::new(move |h| {
                    let c = c2.clone();
                    c2.post(
                        "live/gpu/install",
                        json!({"password": pw.as_str()}),
                        move |r| match r {
                            Ok(_) => {
                                c.refresh();
                                back(&c, from);
                            }
                            Err(e) => h.fail(&e),
                        },
                    );
                }),
                extra: None,
            },
        );
    });
}

pub(crate) fn restart(ctx: &Ctx, b: &gtk4::Button) {
    let c = ctx.clone();
    confirm(
        ctx,
        b,
        &ctx.t("card3.home.restart"),
        &ctx.t("card3.home.restart.d"),
        &ctx.t("card3.restart"),
        move || power_off(&c, true),
    );
}

fn press(icon: &str, words: &str, classes: &[&str]) -> gtk4::Button {
    let b = style::button(icon, words, classes);
    b.set_valign(gtk4::Align::Center);
    b
}

/// The card's note in Home's status window.
pub struct CardNote {
    pub list: gtk4::Box,
    ctx: Ctx,
    shown: RefCell<Option<(Home, Card)>>,
}

impl CardNote {
    pub fn new(ctx: &Ctx) -> Rc<Self> {
        let list = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .visible(false)
            .build();
        list.update_property(&[gtk4::accessible::Property::Label(&ctx.t("card3.title"))]);
        Rc::new(CardNote {
            list,
            ctx: ctx.clone(),
            shown: RefCell::new(None),
        })
    }

    /// `true`: there is something to see.
    ///
    /// `asked`: smart search's own entry asks about a new card (demo 0.45),
    /// so this does not.
    pub fn show(&self, gpu: &Value, asked: bool) -> bool {
        let now = card_view::parse(gpu)
            .and_then(|c| c.home.map(|h| (h, c)))
            .filter(|(h, _)| !(asked && *h == Home::Found));
        let any = now.is_some();
        if *self.shown.borrow() == now {
            return any;
        }
        while let Some(c) = self.list.first_child() {
            self.list.remove(&c);
        }
        self.list.set_visible(any);
        if let Some((home, card)) = &now {
            self.draw(*home, card);
        }
        *self.shown.borrow_mut() = now;
        any
    }

    fn draw(&self, home: Home, card: &Card) {
        let ctx = &self.ctx;
        let title = match home {
            Home::Found if card.driver => "card3.found",
            Home::Found => "card3.found.amd",
            Home::Restart => "card3.home.restart",
            Home::Picture => "card3.home.picture",
            Home::Broken => "card3.home.broken",
        };
        let sub = if home == Home::Found {
            ctx.fill("card3.found.d", &[("name", &card.name)])
        } else {
            ctx.t(&format!("{title}.d"))
        };
        let tone = if matches!(home, Home::Picture | Home::Broken) {
            Tone::Warn
        } else {
            Tone::Blue
        };
        let r = ask(&ctx.t(title), &sub, "dialog-information-symbolic", tone);
        let c = ctx.clone();
        match home {
            Home::Found => {
                let words = if card.driver {
                    "card3.install"
                } else {
                    "card3.setup"
                };
                let b = ask_button(&ctx.t(words), true);
                let card = card.clone();
                b.connect_clicked(move |b| install(&c, b, &card, From::Home));
                r.append(&b);
                let no = ask_button(&ctx.t("card3.notnow"), false);
                let c = ctx.clone();
                no.connect_clicked(move |b| send(&c, b, "live/gpu/not-now", json!({})));
                r.append(&no);
            }
            Home::Restart => {
                let b = ask_button(&ctx.t("card3.restart"), true);
                b.connect_clicked(move |b| restart(&c, b));
                r.append(&b);
            }
            Home::Picture => {
                let b = ask_button(&ctx.t("card3.home.picture.yes"), true);
                b.connect_clicked(move |b| send(&c, b, "live/gpu/picture-ok", json!({})));
                r.append(&b);
            }
            Home::Broken => {
                let b = ask_button(&ctx.t("card3.home.open"), false);
                b.connect_clicked(move |_| back(&c, From::Settings));
                r.append(&b);
            }
        }
        self.list.append(&r);
    }
}

/// Settings > Advanced > Graphics card.
pub struct CardRows {
    pub group: adw::PreferencesGroup,
    ctx: Ctx,
    row: adw::ActionRow,
    buttons: gtk4::Box,
    bar: gtk4::ProgressBar,
    processor: adw::SwitchRow,
    /// The switch is being set by the page, not by a person.
    quiet: Cell<bool>,
    shown: RefCell<Option<Card>>,
}

impl CardRows {
    pub fn new(ctx: &Ctx) -> Rc<Self> {
        let group = adw::PreferencesGroup::builder()
            .title(ctx.t("card3.title"))
            .description(ctx.t("card3.sub"))
            .visible(false)
            .build();
        let r = row("", "", "video-display-symbolic", Tone::Blue);
        let bar = gtk4::ProgressBar::builder()
            .valign(gtk4::Align::Center)
            .width_request(style::px(160))
            .visible(false)
            .build();
        style::name(&bar, &ctx.t("work.graphics_driver"));
        let buttons = gtk4::Box::builder().spacing(style::px(8)).build();
        r.add_suffix(&bar);
        r.add_suffix(&buttons);
        group.add(&r);
        let processor = adw::SwitchRow::builder()
            .title(ctx.t("card3.use"))
            .subtitle(ctx.t("card3.use.d"))
            .use_markup(false)
            .build();
        group.add(&processor);
        let me = Rc::new(CardRows {
            group,
            ctx: ctx.clone(),
            row: r,
            buttons,
            bar,
            processor,
            quiet: Cell::new(false),
            shown: RefCell::new(None),
        });
        let m = Rc::downgrade(&me);
        me.processor.connect_active_notify(move |s| {
            if let Some(m) = m.upgrade()
                && !m.quiet.get()
            {
                m.switched(s.is_active());
            }
        });
        me
    }

    fn set_switch(&self, on: bool) {
        self.quiet.set(true);
        self.processor.set_active(on);
        self.quiet.set(false);
    }

    fn switched(self: &Rc<Self>, on: bool) {
        let me = self.clone();
        // One change at a time; a state read meanwhile leaves it alone.
        self.processor.set_sensitive(false);
        self.ctx
            .post("live/gpu/use", json!({"processor": on}), move |r| {
                me.processor.set_sensitive(true);
                match r {
                    Ok(_) => me.ctx.refresh(),
                    Err(e) => {
                        me.set_switch(!on);
                        me.ctx.fail(&e);
                    }
                }
            });
    }

    pub fn update(self: &Rc<Self>, gpu: &Value) {
        let now = card_view::parse(gpu);
        let Some(card) = &now else {
            self.group.set_visible(false);
            *self.shown.borrow_mut() = None;
            return;
        };
        self.group.set_visible(true);
        self.bar.set_visible(card.bar.is_some());
        self.bar.set_fraction(card.bar.unwrap_or(0.0));
        if card.bar == Some(0.0) {
            self.bar.pulse();
        }
        self.processor.set_visible(card.processor.is_some());
        if self.processor.is_sensitive() {
            self.set_switch(card.processor.unwrap_or(false));
        }
        let same = self.shown.borrow().as_ref() == Some(card);
        if same {
            return;
        }
        self.row.set_title(&card.name);
        let fill: Vec<(&str, &str)> = card.line.1.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let sub = match &card.error {
            Some((k, m)) => self.ctx.texts.err(k, m),
            None => self.ctx.fill(card.line.0, &fill),
        };
        self.row.set_subtitle(&sub);
        let drawn = self
            .shown
            .borrow()
            .as_ref()
            .map(|c| (c.acts.clone(), c.driver));
        if drawn != Some((card.acts.clone(), card.driver)) {
            self.draw_buttons(card);
        }
        *self.shown.borrow_mut() = now;
    }

    fn draw_buttons(self: &Rc<Self>, card: &Card) {
        while let Some(b) = self.buttons.first_child() {
            self.buttons.remove(&b);
        }
        for act in &card.acts {
            let (icon, key, class) = match act {
                Act::Install if card.driver => (
                    "folder-download-symbolic",
                    "card3.install",
                    "suggested-action",
                ),
                Act::Install => (
                    "folder-download-symbolic",
                    "card3.setup",
                    "suggested-action",
                ),
                Act::Restart => (
                    "system-reboot-symbolic",
                    "card3.restart",
                    "suggested-action",
                ),
                Act::Again => ("view-refresh-symbolic", "card3.again", "flat"),
                Act::Remove => ("edit-delete-symbolic", "card3.remove", "flat"),
            };
            let b = press(icon, &self.ctx.t(key), &[class]);
            let (c, act, me) = (self.ctx.clone(), *act, Rc::downgrade(self));
            b.connect_clicked(move |b| match act {
                Act::Install => {
                    // The card as the row shows it now.
                    let card = me.upgrade().and_then(|m| m.shown.borrow().clone());
                    if let Some(card) = card {
                        install(&c, b, &card, From::Settings);
                    }
                }
                Act::Restart => restart(&c, b),
                Act::Again => send(&c, b, "live/gpu/retry", json!({})),
                Act::Remove => {
                    let (c2, b2) = (c.clone(), b.clone());
                    dialogs::ask_password(&c, b, "card3.pw", move |pw| {
                        send(
                            &c2,
                            &b2,
                            "live/gpu/remove",
                            json!({"password": pw.as_str()}),
                        );
                    });
                }
            });
            self.buttons.append(&b);
        }
    }
}
