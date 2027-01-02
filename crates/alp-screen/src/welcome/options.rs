// SPDX-License-Identifier: AGPL-3.0-or-later
//! "More options" before the setup (demo 0.70): what this computer is, its
//! network, the look, the time and the text size.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use alp_screen::api::ApiError;
use alp_screen::start::{self, Rating};
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};

use super::phone_net::PhoneNetUi;
use super::{Asks, StartMsg, StartUi, cards, row};
use crate::dialogs::Ctx;
use crate::display::{ScreenRows, appearance};
use crate::plan::parts::{Foot, act, clear, column, page};
use crate::setup::page::Head;
use crate::style::{self, Tone};

pub struct Page {
    pub root: gtk4::Box,
    asks: Rc<Asks>,
    computer: adw::ActionRow,
    rated: gtk4::Box,
    inside: gtk4::Box,
    /// What the details were drawn from.
    drawn: RefCell<Option<(Vec<start::Check>, Option<Rating>)>>,
    small: style::Note,
    net: Network,
    zone: adw::ActionRow,
    list: gtk4::ListBox,
    /// Appearance and the text size (once Settings exist).
    screen: RefCell<Option<Rc<ScreenRows>>>,
    pub foot: Foot,
}

/// The Network row, with the Wi-Fi helper and the phone on a cable.
struct Network {
    row: adw::ActionRow,
    icon: gtk4::Image,
    chip: gtk4::Box,
    helper: gtk4::ListBoxRow,
    install: gtk4::Button,
    plug: gtk4::ListBoxRow,
    phone: Rc<PhoneNetUi>,
    /// The driver, while there is one to install.
    id: RefCell<String>,
    /// The install was asked for; alpd has not answered.
    asked: Cell<bool>,
    refused: RefCell<Option<String>>,
}

/// A small label at the end of a row.
fn chip(words: &str, kind: &str) -> gtk4::Box {
    let b = gtk4::Box::builder()
        .spacing(style::px(6))
        .css_classes(["time-chip", kind])
        .valign(gtk4::Align::Center)
        .build();
    let icon = if kind == "good" {
        "alp:check"
    } else {
        "alp:warn"
    };
    let i = style::glyph(icon, Tone::Blue, 15);
    i.add_css_class("in-words");
    b.append(&i);
    let words = style::text(words, &[], false);
    words.set_wrap(false);
    b.append(&words);
    b
}

/// The same for the computer's rating: a plain tick when it is good enough.
fn rated_chip(words: &str, kind: &str) -> gtk4::Box {
    let b = chip(words, kind);
    if let Some(i) = b.first_child().filter(|_| kind == "good") {
        b.remove(&i);
        b.prepend(&style::icon("object-select-symbolic", 15));
    }
    b
}

fn arrow() -> gtk4::Label {
    gtk4::Label::builder()
        .label("\u{203a}")
        .css_classes(["row-go"])
        .build()
}

/// A row that only holds what belongs to the one over it.
fn under(b: &gtk4::Box, class: &str) -> gtk4::ListBoxRow {
    gtk4::ListBoxRow::builder()
        .child(b)
        .activatable(false)
        .focusable(false)
        .visible(false)
        .css_classes([class])
        .build()
}

impl Network {
    fn new(asks: &Rc<Asks>, me: &Weak<StartUi>) -> Self {
        let t = &asks.texts;
        let icon = style::chip("alp:wifi", Tone::Blue, 20);
        let row = adw::ActionRow::builder()
            .title(t.t("hw.item.network"))
            .activatable(true)
            .build();
        row.add_prefix(&icon);
        let chip = column(0);
        chip.set_valign(gtk4::Align::Center);
        row.add_suffix(&chip);
        row.add_suffix(&arrow());
        let install = gtk4::Button::builder()
            .label(t.t("options.net.helper.go"))
            .css_classes(["suggested-action", "small-pill"])
            .valign(gtk4::Align::Center)
            .build();
        let go = act(me, |me| me.options.install_driver());
        install.connect_clicked(move |_| go());
        let line = gtk4::Box::builder().spacing(style::px(8)).build();
        let why = t.t("options.net.helper.why");
        line.append(&style::Help::new(&why, &t.t("hw.item.network")).button);
        line.append(&install);
        let helper = under(&line, "row-under");
        let words = gtk4::Box::builder()
            .spacing(style::px(7))
            .css_classes(["plug-in"])
            .build();
        let i = style::glyph("alp:cable", Tone::Blue, 16);
        i.add_css_class("in-words");
        words.append(&i);
        let plug = style::text(&t.t("options.net.plug"), &[], false);
        plug.set_wrap(false);
        words.append(&plug);
        words.set_valign(gtk4::Align::Center);
        let phone = style::button("alp:phone", &t.t("phonenet.open"), &["soft", "small-pill"]);
        phone.set_valign(gtk4::Align::Center);
        let go = act(me, |me| me.options.install_driver());
        let window = PhoneNetUi::new(t, go);
        let w = window.clone();
        phone.connect_clicked(move |b| w.show(b));
        let line = gtk4::Box::builder().spacing(style::px(8)).build();
        line.append(&words);
        line.append(&phone);
        Self {
            row,
            icon,
            chip,
            helper,
            install,
            plug: under(&line, "row-bare"),
            phone: window,
            id: RefCell::default(),
            asked: Cell::new(false),
            refused: RefCell::new(None),
        }
    }

    fn draw(&self, t: &alp_screen::i18n::Texts, w: &Value) {
        let refused = self.refused.borrow().clone();
        let now = start::net_line(w, t, refused.as_deref(), self.asked.get());
        style::set_icon(&self.icon, now.icon);
        self.row
            .set_subtitle(&gtk4::glib::markup_escape_text(&now.words));
        clear(&self.chip);
        if let Some((words, ready)) = &now.chip {
            self.chip
                .append(&chip(words, if *ready { "good" } else { "bad" }));
        }
        self.helper.set_visible(now.driver.is_some());
        // One card with the row over it.
        match now.driver.is_some() {
            true => self.row.add_css_class("row-over"),
            false => self.row.remove_css_class("row-over"),
        }
        if let Some((id, can)) = now.driver {
            self.id.replace(id);
            self.install.set_sensitive(can);
        }
        let offline = w["network"]["online"] != true;
        self.plug.set_visible(offline && start::needs_net(w));
    }
}

impl Page {
    pub fn new(asks: &Rc<Asks>, me: &Weak<StartUi>) -> Self {
        let t = &asks.texts;
        let computer = row(&t.t("welcome.computer"), "", "alp:pc");
        computer.set_activatable(true);
        let rated = column(0);
        rated.set_valign(gtk4::Align::Center);
        computer.add_suffix(&rated);
        let down = style::icon("pan-down-symbolic", 16);
        computer.add_suffix(&down);
        let inside = column(6);
        let details = under(&inside, "hw-row");
        {
            let d = details.clone();
            computer.connect_activated(move |r| {
                let open = !d.get_visible();
                d.set_visible(open);
                down.set_icon_name(Some(if open {
                    "pan-up-symbolic"
                } else {
                    "pan-down-symbolic"
                }));
                r.upcast_ref::<gtk4::ListBoxRow>()
                    .update_state(&[gtk4::accessible::State::Expanded(Some(open))]);
            });
        }
        let net = Network::new(asks, me);
        let go = act(me, StartUi::network_from_options);
        net.row.connect_activated(move |_| go());
        let zone = row(&t.t("options.time"), "", "alp:globe");
        zone.set_activatable(true);
        zone.add_suffix(&arrow());
        let go = act(me, StartUi::zone_from_options);
        zone.connect_activated(move |_| go());
        let list = cards(&[
            computer.upcast_ref(),
            details.upcast_ref(),
            net.row.upcast_ref(),
            net.helper.upcast_ref(),
            net.plug.upcast_ref(),
            zone.upcast_ref(),
        ]);
        let small = style::Note::new("bad", "");
        let page_in = column(0);
        page_in.append(&Head::new(&t.t("options.title"), &t.t("options.sub")).root);
        page_in.append(&small.root);
        list.add_css_class("opt-cards");
        list.set_margin_top(style::px(17));
        page_in.append(&list);
        let foot = Foot::new(t, &[]);
        foot.go.set_visible(false);
        let go = act(me, StartUi::leave);
        foot.back.connect_clicked(move |_| go());
        Self {
            root: page(&page_in, &foot, 980, false),
            asks: asks.clone(),
            computer,
            rated,
            inside,
            drawn: RefCell::new(None),
            small,
            net,
            zone,
            list,
            screen: RefCell::new(None),
            foot,
        }
    }

    /// Appearance and the text size, once the settings exist.
    pub fn set_ctx(&self, ctx: &Ctx) {
        if self.screen.borrow().is_some() {
            return;
        }
        let rows = ScreenRows::compact(ctx);
        rows.update(&self.asks.last.borrow());
        let before_zone = self.zone.index();
        self.list
            .insert(&appearance::look_row(ctx, "disp.look"), before_zone);
        self.list.append(&appearance::size_row(ctx, &rows));
        if let Some(col) = self.list.parent().and_downcast::<gtk4::Box>() {
            col.append(&rows.group);
        }
        self.screen.replace(Some(rows));
    }

    /// What is followed while another page shows.
    pub fn follow(&self, w: &Value) {
        self.net.phone.update(w);
        let screen = self.screen.borrow().clone();
        if let Some(s) = screen {
            s.update(w);
        }
    }

    pub fn update(&self, w: &Value) {
        let t = &self.asks.texts;
        let (checks, pending) = start::checks(w);
        let rating = start::rating(w);
        let line = if pending {
            t.t("hw.checking")
        } else {
            start::computer_line(w, t)
        };
        self.computer
            .set_subtitle(&gtk4::glib::markup_escape_text(&line));
        let small = start::too_small(&checks);
        self.small.say(
            "bad",
            &if small {
                format!(
                    "{}. {}",
                    t.t("welcome.toosmall.title"),
                    t.t("welcome.toosmall.sub")
                )
            } else {
                String::new()
            },
        );
        let now = Some((checks, rating));
        if *self.drawn.borrow() != now {
            self.draw_computer(now.as_ref());
            self.drawn.replace(now);
        }
        self.net.draw(t, w);
        self.zone
            .set_subtitle(&gtk4::glib::markup_escape_text(&format!(
                "{} \u{b7} {}",
                super::zone_label(),
                t.t("welcome.language.english")
            )));
    }

    fn draw_computer(&self, now: Option<&(Vec<start::Check>, Option<Rating>)>) {
        let t = &self.asks.texts;
        clear(&self.rated);
        clear(&self.inside);
        let Some((checks, rating)) = now else { return };
        let table = gtk4::Grid::builder()
            .row_spacing(style::px(6))
            .column_spacing(style::px(20))
            .css_classes(["hw-table"])
            .build();
        for (n, c) in checks.iter().enumerate() {
            let name = crate::setup::text(t, &format!("hw.item.{}", c.id), &c.item);
            let wrong = start::wrong(c);
            let mut says = c.value.clone();
            if wrong {
                let advice = crate::setup::text(t, &format!("hw.note.{}", c.id), &c.advice);
                says = [says, advice]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" \u{b7} ");
            }
            table.attach(
                &style::text(&name, &["dim-label"], false),
                0,
                n as i32,
                1,
                1,
            );
            let value = style::text(&says, if wrong { &["warning"] } else { &[] }, false);
            value.set_hexpand(true);
            value.set_halign(gtk4::Align::End);
            table.attach(&value, 1, n as i32, 1, 1);
        }
        self.inside.append(&table);
        if let Some(r) = rating {
            let kind = if r.score > 3 { "good" } else { "bad" };
            self.rated.append(&rated_chip(&t.t(&r.label), kind));
            self.inside.append(&rating_line(t, r, kind));
        }
    }

    fn install_driver(&self) {
        if self.net.asked.replace(true) {
            return;
        }
        self.net.refused.replace(None);
        self.net.install.set_sensitive(false);
        let id = self.net.id.borrow().clone();
        self.asks.post(
            "live/drivers/install",
            json!({ "pci_id": id }),
            StartMsg::Driver,
        );
    }

    pub fn driver(&self, r: Result<Value, ApiError>) {
        self.net.asked.set(false);
        let why = r.err().map(|e| self.asks.texts.err(&e.key, &e.message));
        self.net.refused.replace(why.clone());
        if let Some(why) = why {
            self.net.phone.refused(why);
        }
    }
}

/// "Hardware rating N / 10", a "?", a bar, and what the photo search can do.
fn rating_line(t: &alp_screen::i18n::Texts, r: &Rating, kind: &str) -> gtk4::Box {
    let line = gtk4::Box::builder().spacing(style::px(10)).build();
    let title = t.fill("rating.title", &[("n", &r.score.to_string())]);
    line.append(&style::text(&title, &["row-title"], false));
    line.append(&style::Help::new(&t.t("rating.help"), &t.t("rating.help.title")).button);
    let bar = gtk4::LevelBar::builder()
        .min_value(0.0)
        .max_value(10.0)
        .value(f64::from(r.score))
        .hexpand(true)
        .valign(gtk4::Align::Center)
        .accessible_role(gtk4::AccessibleRole::Presentation)
        .css_classes(["rating"])
        .build();
    line.append(&bar);
    line.append(&rated_chip(&t.t(&r.label), kind));
    let b = column(6);
    b.add_css_class("rated");
    b.append(&line);
    let says = if r.not_recommended {
        t.t("rating.too_old")
    } else {
        t.fill("rating.search.line", &[("level", &t.t(&r.search))])
    };
    let line = style::text("", &["hw-line"], false);
    style::set_strong(&line, &says);
    b.append(&line);
    b
}
