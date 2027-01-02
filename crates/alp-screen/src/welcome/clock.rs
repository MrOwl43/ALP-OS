// SPDX-License-Identifier: AGPL-3.0-or-later
//! "Time", the same part on the network page and on the language page (demo
//! 0.70): the time here, where that is, and who set it.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use adw::prelude::*;
use alp_screen::api::ApiError;
use alp_screen::start::{self, TimeFrom};
use gtk4::glib;
use libadwaita as adw;
use serde_json::{Value, json};

use super::{Asks, StartMsg, ZONE_TAB, at, offset_min, offset_text, places, tz};
use crate::plan::parts::{act, clear, column};
use crate::style::{self, Tone};

/// What was asked of alpd.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    Zone,
    /// A time typed by the person.
    Hand,
    /// The internet's time again.
    Internet,
}

struct ZoneRow {
    zone: String,
    row: gtk4::ListBoxRow,
    offset: gtk4::Label,
    time: gtk4::Label,
    tick: gtk4::Image,
}

pub struct Clock {
    me: Weak<Self>,
    pub root: gtk4::Box,
    asks: Rc<Asks>,
    /// What was last drawn.
    last: RefCell<Value>,
    rows: RefCell<Vec<ZoneRow>>,
    time: gtk4::Label,
    place: gtk4::Label,
    offset: gtk4::Label,
    card: gtk4::ToggleButton,
    search: gtk4::SearchEntry,
    list: gtk4::ListBox,
    /// Who set the time, and the ways to change that.
    from: gtk4::Box,
    shown: Cell<Option<TimeFrom>>,
    hand: Hand,
    note: style::Note,
    waits: Cell<bool>,
}

/// The time typed by hand.
struct Hand {
    root: gtk4::Box,
    day: gtk4::MenuButton,
    calendar: gtk4::Calendar,
    time: gtk4::Entry,
    set: gtk4::Button,
    cancel: gtk4::Button,
}

impl Hand {
    fn new(asks: &Asks) -> Self {
        let t = &asks.texts;
        let calendar = gtk4::Calendar::new();
        let pop = gtk4::Popover::builder().child(&calendar).build();
        let day = gtk4::MenuButton::builder().popover(&pop).build();
        calendar.connect_day_selected(move |_| pop.popdown());
        let time = gtk4::Entry::builder()
            .max_length(5)
            .width_chars(6)
            .max_width_chars(6)
            .input_purpose(gtk4::InputPurpose::Digits)
            .build();
        let button = |key: &str, class: &str| {
            gtk4::Button::builder()
                .label(t.t(key))
                .css_classes(["pill", class])
                .valign(gtk4::Align::End)
                .build()
        };
        let set = button("time.set", "suggested-action");
        let cancel = button("common.cancel", "soft");
        let root = gtk4::Box::builder()
            .spacing(style::px(12))
            .css_classes(["time-hand"])
            .visible(false)
            .build();
        root.append(&style::field(&t.t("time.date"), &day));
        root.append(&style::field(&t.t("time.time"), &time));
        root.append(&set);
        root.append(&cancel);
        Self {
            root,
            day,
            calendar,
            time,
            set,
            cancel,
        }
    }

    fn say_day(&self) {
        let d = self.calendar.date();
        let words = d.format("%-d %B %Y").map(String::from);
        self.day.set_label(&words.unwrap_or_default());
    }

    /// Opens with the time as it is.
    fn open(&self, now: &glib::DateTime) {
        // The first of a month exists in every month that is passed by.
        self.calendar.set_day(1);
        self.calendar.set_year(now.year());
        self.calendar.set_month(now.month() - 1);
        self.calendar.set_day(now.day_of_month());
        self.say_day();
        let time = now.format("%H:%M").map(String::from).unwrap_or_default();
        self.time.set_text(&time);
        self.root.set_visible(true);
        self.time.grab_focus();
    }

    /// The seconds since 1970 of what is typed, in `zone`.
    fn typed(&self, zone: Option<&str>) -> Option<i64> {
        let (h, m) = start::typed_time(&self.time.text())?;
        let d = self.calendar.date();
        glib::DateTime::new(&tz(zone), d.year(), d.month(), d.day_of_month(), h, m, 0.0)
            .ok()
            .map(|d| d.to_unix())
    }
}

/// The card with the time and the place, and the labels that change on it.
fn card(asks: &Asks) -> (gtk4::ToggleButton, [gtk4::Label; 3]) {
    let t = &asks.texts;
    let time = style::text("", &["zone-time"], false);
    time.set_wrap(false);
    let place = style::text("", &["row-title"], false);
    let offset = style::text("", &["zone-off"], false);
    offset.set_wrap(false);
    offset.set_valign(gtk4::Align::Center);
    let words = column(3);
    words.set_hexpand(true);
    words.set_valign(gtk4::Align::Center);
    words.append(&style::text(&t.t("set.zone"), &["row-sub"], false));
    words.append(&place);
    let inside = gtk4::Box::builder().spacing(style::px(18)).build();
    inside.append(&time);
    inside.append(&gtk4::Separator::new(gtk4::Orientation::Vertical));
    inside.append(&words);
    inside.append(&offset);
    let arrow = style::icon("go-down-symbolic", 18);
    inside.append(&arrow);
    let card = gtk4::ToggleButton::builder()
        .child(&inside)
        .css_classes(["zone-card"])
        .build();
    style::name(&card, &t.t("set.zone"));
    card.connect_toggled(move |c| {
        arrow.set_icon_name(Some(if c.is_active() {
            "go-up-symbolic"
        } else {
            "go-down-symbolic"
        }));
    });
    (card, [time, place, offset])
}

impl Clock {
    pub fn new(asks: Rc<Asks>) -> Rc<Self> {
        let t = &asks.texts;
        let head = gtk4::Box::builder()
            .spacing(style::px(8))
            .margin_bottom(style::px(6))
            .build();
        head.append(&style::text(&t.t("time.title"), &["part-title"], false));
        head.append(&style::Help::new(&t.t("time.why"), &t.t("time.title")).button);
        let (card, [time, place, offset]) = card(&asks);
        let search = gtk4::SearchEntry::builder()
            .placeholder_text(t.t("zone.search"))
            .build();
        style::name(&search, &t.t("zone.search"));
        let list = gtk4::ListBox::builder()
            .selection_mode(gtk4::SelectionMode::None)
            .css_classes(["zone-list"])
            .build();
        style::name(&list, &t.t("set.zone"));
        list.set_placeholder(Some(&style::text(&t.t("zone.none"), &["dim-label"], false)));
        let scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .min_content_height(style::px(200))
            .max_content_height(style::px(200))
            .child(&list)
            .build();
        let menu = column(0);
        menu.add_css_class("zone-menu");
        menu.set_visible(false);
        menu.append(&search);
        menu.append(&scroll);
        let from = gtk4::Box::builder()
            .spacing(style::px(12))
            .margin_top(style::px(12))
            .build();
        let hand = Hand::new(&asks);
        let note = style::Note::new("bad", "");
        let root = column(0);
        root.add_css_class("time-part");
        for w in [
            head.upcast_ref::<gtk4::Widget>(),
            card.upcast_ref(),
            menu.upcast_ref(),
            from.upcast_ref(),
            hand.root.upcast_ref(),
            note.root.upcast_ref(),
        ] {
            root.append(w);
        }
        let me = Rc::new_cyclic(|me: &Weak<Self>| {
            let go = act(me, Self::set_by_hand);
            hand.set.connect_clicked(move |_| go());
            let go = act(me, Self::set_by_hand);
            hand.time.connect_activate(move |_| go());
            let go = act(me, |me| me.show_hand(false));
            hand.cancel.connect_clicked(move |_| go());
            let go = act(me, |me| me.hand.say_day());
            hand.calendar.connect_day_selected(move |_| go());
            Self {
                me: me.clone(),
                root,
                asks,
                last: RefCell::new(Value::Null),
                rows: RefCell::default(),
                time,
                place,
                offset,
                card,
                search,
                list,
                from,
                shown: Cell::new(None),
                hand,
                note,
                waits: Cell::new(false),
            }
        });
        me.fill();
        me.connect(&menu);
        me
    }

    fn connect(self: &Rc<Self>, menu: &gtk4::Box) {
        let (me, menu) = (Rc::downgrade(self), menu.clone());
        self.card.connect_toggled(move |c| {
            let Some(me) = me.upgrade() else { return };
            menu.set_visible(c.is_active());
            if c.is_active() {
                me.search.set_text("");
                me.filter();
                me.search.grab_focus();
            }
        });
        let go = act(&Rc::downgrade(self), |me| me.filter());
        self.search.connect_search_changed(move |_| go());
        // Enter takes the first place found, Down goes into the list.
        let me = Rc::downgrade(self);
        self.search.connect_activate(move |e| {
            let Some(me) = me.upgrade().filter(|_| !e.text().is_empty()) else {
                return;
            };
            if let Some(r) = me.found() {
                me.pick(&r.widget_name());
            }
        });
        let down = gtk4::EventControllerKey::new();
        down.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let me = Rc::downgrade(self);
        down.connect_key_pressed(move |_, key, _, _| {
            let found = me
                .upgrade()
                .filter(|_| key == gtk4::gdk::Key::Down)
                .and_then(|me| me.found());
            match found {
                Some(r) => {
                    r.grab_focus();
                    glib::Propagation::Stop
                }
                None => glib::Propagation::Proceed,
            }
        });
        self.search.add_controller(down);
        let me = Rc::downgrade(self);
        self.list.connect_row_activated(move |_, r| {
            if let Some(me) = me.upgrade() {
                me.pick(&r.widget_name());
            }
        });
    }

    /// One row for each place, by its name.
    fn fill(&self) {
        let tab = std::fs::read_to_string(ZONE_TAB).unwrap_or_default();
        let mut zones: Vec<(String, String)> = start::zones(&tab)
            .into_iter()
            .map(|z| (place_of(Some(&z)), z))
            .collect();
        zones.sort();
        zones.insert(0, ("UTC".into(), "UTC".into()));
        for (place, zone) in zones {
            let line = gtk4::Box::builder().spacing(style::px(8)).build();
            let words = |s: &str, class: &str, wide: i32| {
                gtk4::Label::builder()
                    .label(s)
                    .xalign(0.0)
                    .css_classes([class])
                    .width_request(style::px(wide))
                    .build()
            };
            let name = words(&place, "zone-name", 0);
            name.set_hexpand(true);
            let (offset, time) = (words("", "dim-label", 104), words("", "strong", 60));
            let tick = style::glyph("alp:done", Tone::Blue, 18);
            tick.add_css_class("in-pine");
            for w in [
                name.upcast_ref::<gtk4::Widget>(),
                offset.upcast_ref(),
                time.upcast_ref(),
                tick.upcast_ref(),
            ] {
                line.append(w);
            }
            let row = gtk4::ListBoxRow::builder().child(&line).name(&zone).build();
            self.list.append(&row);
            self.rows.borrow_mut().push(ZoneRow {
                zone,
                row,
                offset,
                time,
                tick,
            });
        }
    }

    fn filter(&self) {
        let q = self.search.text();
        for r in self.rows.borrow().iter() {
            let name = format!("{} {}", r.zone, place_of(Some(&r.zone)));
            r.row
                .set_visible(start::zone_matches(&name, &r.offset.label(), &q));
        }
    }

    /// The first place the search leaves. The list is filtered now: the
    /// entry says "changed" a moment after the last key.
    fn found(&self) -> Option<gtk4::ListBoxRow> {
        self.filter();
        let rows = self.rows.borrow();
        let row = rows.iter().find(|r| r.row.get_visible());
        row.map(|r| r.row.clone())
    }

    /// The page with this part opens.
    pub fn open(&self, w: &Value) {
        self.card.set_active(false);
        self.show_hand(false);
        self.note.set("");
        self.update(w);
    }

    pub fn update(&self, w: &Value) {
        *self.last.borrow_mut() = w.clone();
        let Some(c) = start::clock(w) else { return };
        let (now, zone) = (c.now as i64, c.zone);
        let time = |zone: Option<&str>| {
            at(now, zone)
                .and_then(|d| d.format("%H:%M").ok())
                .map(String::from)
                .unwrap_or_default()
        };
        self.time.set_label(&time(zone.as_deref()));
        self.place.set_label(&place_of(zone.as_deref()));
        self.offset
            .set_label(&offset_text(offset_min(zone.as_deref(), now)));
        if self.card.is_active() || self.rows.borrow().iter().any(|r| r.time.label().is_empty()) {
            let chosen = zone.as_deref().unwrap_or("UTC");
            for r in self.rows.borrow().iter() {
                let z = (r.zone != "UTC").then_some(r.zone.as_str());
                r.offset.set_label(&offset_text(offset_min(z, now)));
                r.time.set_label(&time(z));
                self.mark(r, chosen);
            }
        }
        self.draw_from(start::time_from(w));
    }

    fn mark(&self, r: &ZoneRow, chosen: &str) {
        let on = r.zone == chosen;
        r.tick.set_opacity(if on { 1.0 } else { 0.0 });
        crate::plan::parts::mark(&r.row, on);
    }

    /// "Set by the internet" and "Change the time".
    fn draw_from(&self, from: TimeFrom) {
        if self.shown.replace(Some(from)) == Some(from) {
            return;
        }
        clear(&self.from);
        let t = &self.asks.texts;
        let (icon, key, class) = match from {
            TimeFrom::Internet => (Some("alp:check"), "time.internet", "good"),
            TimeFrom::Hand { .. } => (None, "time.hand", "plain"),
            TimeFrom::Unsure => (Some("alp:warn"), "time.check", "look"),
        };
        let chip = gtk4::Box::builder()
            .spacing(style::px(7))
            .css_classes(["time-chip", class])
            .valign(gtk4::Align::Center)
            .build();
        if let Some(name) = icon {
            let i = style::glyph(name, Tone::Blue, 15);
            i.add_css_class("in-words");
            chip.append(&i);
        }
        chip.append(&style::text(&t.t(key), &[], false));
        self.from.append(&chip);
        let link = |key: &str, go: fn(&Rc<Self>)| {
            let b = gtk4::Button::builder()
                .label(t.t(key))
                .css_classes(["flat", "word-link"])
                .build();
            let go = act(&self.me, go);
            b.connect_clicked(move |_| go());
            b
        };
        if from == (TimeFrom::Hand { online: true }) {
            self.from
                .append(&link("time.auto", |me| me.ask(Ask::Internet, None, false)));
        }
        let change = link("time.change", |me| me.show_hand(true));
        change.set_hexpand(true);
        change.set_halign(gtk4::Align::End);
        self.from.append(&change);
    }

    fn show_hand(&self, on: bool) {
        let now = super::now().ok().filter(|_| on);
        match now {
            Some(now) => self.hand.open(&now),
            None => self.hand.root.set_visible(false),
        }
        self.from.set_visible(!self.hand.root.get_visible());
        self.note.set("");
    }

    fn zone(&self) -> Option<String> {
        start::clock(&self.last.borrow()).and_then(|c| c.zone)
    }

    fn set_by_hand(self: &Rc<Self>) {
        match self.hand.typed(self.zone().as_deref()) {
            Some(at) => self.ask(Ask::Hand, Some(at), false),
            None => {
                crate::refresh::tell(&self.asks.texts.t("time.type"));
                self.hand.time.grab_focus();
            }
        }
    }

    /// A place of the list: kept at once.
    fn pick(&self, zone: &str) {
        self.card.set_active(false);
        self.card.grab_focus();
        let zone = (zone != "UTC").then(|| zone.to_string());
        if zone != self.zone() {
            self.send(Ask::Zone, "live/prefs", json!({ "time_zone": zone }));
        }
    }

    /// `at`: the time now; none: the internet's. `sure`: the person was
    /// asked about a date that is far from the one known.
    fn ask(&self, what: Ask, at: Option<i64>, sure: bool) {
        let body = match sure {
            true => json!({ "at": at, "sure": true }),
            false => json!({ "at": at }),
        };
        self.send(what, "live/clock/hand", body);
    }

    /// A wrong year is one key away, and much goes by the date.
    fn ask_sure(&self) {
        let zone = self.zone();
        let Some(at) = self.hand.typed(zone.as_deref()) else {
            return;
        };
        let t = &self.asks.texts;
        let day = self.hand.day.label().unwrap_or_default();
        let d = adw::AlertDialog::new(
            Some(&t.t("time.far")),
            Some(&t.fill("time.far.text", &[("date", &day)])),
        );
        d.add_responses(&[("no", &t.t("time.far.no")), ("yes", &t.t("time.far.yes"))]);
        d.set_response_appearance("yes", adw::ResponseAppearance::Suggested);
        d.set_default_response(Some("no"));
        d.set_close_response("no");
        let me = self.me.clone();
        d.connect_response(None, move |_, r| {
            let Some(me) = me.upgrade() else { return };
            match r {
                "yes" => me.ask(Ask::Hand, Some(at), true),
                _ => drop(me.hand.time.grab_focus()),
            }
        });
        d.present(Some(&self.root));
    }

    fn send(&self, what: Ask, path: &'static str, body: Value) {
        if self.waits.replace(true) {
            return;
        }
        self.root.set_sensitive(false);
        self.note.set("");
        self.asks
            .post(path, body, move |r| StartMsg::Clock(what, r));
    }

    pub fn answered(&self, what: Ask, r: Result<Value, ApiError>) {
        self.waits.set(false);
        self.root.set_sensitive(true);
        match r {
            Ok(_) if what == Ask::Hand => {
                self.show_hand(false);
                crate::refresh::tell(&self.asks.texts.t("time.done"));
            }
            Ok(_) => {}
            Err(e) if what == Ask::Hand && e.key == "clock.far" => self.ask_sure(),
            Err(e) => self
                .note
                .say("bad", &self.asks.texts.err(&e.key, &e.message)),
        }
    }
}

fn place_of(zone: Option<&str>) -> String {
    zone.and_then(|z| places().get(z).cloned())
        .unwrap_or_else(|| start::zone_name(zone))
}

/// Keyboard test (keywalk.rs): Enter takes the first place the search finds,
/// Down goes into the list. The part is on the screen.
#[cfg(test)]
pub fn test_by_keyboard(c: &Clock) {
    c.card.set_active(true);
    c.search.set_text("tokyo");
    c.search.emit_by_name::<()>("activate", &[]);
    assert!(c.waits.replace(false), "Enter asked for nothing");
    c.root.set_sensitive(true);
    assert!(!c.card.is_active(), "the list stayed open");
    c.card.set_active(true);
    c.search.set_text("paris");
    let all = c.search.observe_controllers();
    let down = (0..all.n_items())
        .filter_map(|i| all.item(i).and_downcast::<gtk4::EventControllerKey>())
        .any(|c| {
            let none = gtk4::gdk::ModifierType::empty();
            c.emit_by_name::<bool>("key-pressed", &[&gtk4::gdk::Key::Down, &116u32, &none])
        });
    assert!(down, "Down did not leave the search");
    let at = c.list.focus_child();
    assert_eq!(at.map(|r| r.widget_name()).as_deref(), Some("Europe/Paris"));
    c.card.set_active(false);
}
