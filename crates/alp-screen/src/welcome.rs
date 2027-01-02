// SPDX-License-Identifier: AGPL-3.0-or-later
//! The pages beside the setup (demo 0.70): "More options", the network, and
//! the language and the time. Each goes back to where it was opened from.
//! And the time as every page shows it.

mod clock;
mod network;
mod options;
mod phone_net;
mod zone;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::sync::{Arc, mpsc};

use alp_screen::api::{ApiError, Client};
use alp_screen::i18n::Texts;
use alp_screen::start;
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::Value;

use crate::Msg;
use crate::plan::parts::{Foot, clear};
use crate::style::{self, Tone};

pub const OPTIONS: &str = "start-options";
pub const NETWORK: &str = "start-network";
pub const ZONE: &str = "start-zone";
const ZONE_TAB: &str = "/usr/share/zoneinfo/zone1970.tab";
const COUNTRIES: &str = "/usr/share/zoneinfo/iso3166.tab";

pub enum StartMsg {
    Networks(Result<Value, ApiError>),
    Joined(Result<Value, ApiError>),
    Clock(clock::Ask, Result<Value, ApiError>),
    /// The answer to "Install Wi-Fi helper" (ADR 0042).
    Driver(Result<Value, ApiError>),
}

/// The time in `zone` (UTC when none or unknown) at `secs`.
#[allow(deprecated)] // TimeZone::new: the build machines' GLib is older than 2.68.
fn tz(zone: Option<&str>) -> glib::TimeZone {
    zone.map_or_else(glib::TimeZone::utc, |z| glib::TimeZone::new(Some(z)))
}

thread_local! {
    /// The time zone the owner chose (from the state), for every clock and
    /// date the screen shows. The computer's own zone is usually UTC.
    static CHOSEN_ZONE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

pub(crate) fn set_zone(z: Option<&str>) {
    CHOSEN_ZONE.with(|c| *c.borrow_mut() = z.map(str::to_string));
}

/// "Japan, Tokyo" by zone. The tables are part of the image: read once.
fn places() -> &'static HashMap<String, String> {
    static PLACES: std::sync::OnceLock<HashMap<String, String>> = std::sync::OnceLock::new();
    PLACES.get_or_init(|| {
        start::places(
            &std::fs::read_to_string(ZONE_TAB).unwrap_or_default(),
            &std::fs::read_to_string(COUNTRIES).unwrap_or_default(),
        )
    })
}

/// The chosen zone in words: "Japan, Tokyo".
pub(crate) fn zone_label() -> String {
    let z = CHOSEN_ZONE.with(|c| c.borrow().clone());
    z.as_ref()
        .and_then(|z| places().get(z).cloned())
        .unwrap_or_else(|| start::zone_city(z.as_deref()))
}

/// `d` in the chosen zone.
pub(crate) fn in_zone(d: &glib::DateTime) -> Result<glib::DateTime, glib::BoolError> {
    let z = CHOSEN_ZONE.with(|c| c.borrow().clone());
    d.to_timezone(&tz(z.as_deref()))
}

/// Now, in the chosen zone.
pub(crate) fn now() -> Result<glib::DateTime, glib::BoolError> {
    in_zone(&glib::DateTime::now_utc()?)
}

pub(crate) fn at(secs: i64, zone: Option<&str>) -> Option<glib::DateTime> {
    glib::DateTime::from_unix_utc(secs)
        .ok()?
        .to_timezone(&tz(zone))
        .ok()
}

pub fn wall(secs: i64, zone: Option<&str>) -> String {
    at(secs, zone)
        .and_then(|d| d.format("%a %e %b, %H:%M").ok())
        .map(|s| s.replace("  ", " "))
        .unwrap_or_default()
}

/// Minutes east of UTC of `zone` at `secs`.
fn offset_min(zone: Option<&str>, secs: i64) -> i64 {
    at(secs, zone).map_or(0, |d| d.utc_offset().as_minutes())
}

/// "UTC+2", "UTC-3:30", "UTC+0".
fn offset_text(min: i64) -> String {
    let sign = if min < 0 { '-' } else { '+' };
    let (h, m) = (min.abs() / 60, min.abs() % 60);
    if m == 0 {
        format!("UTC{sign}{h}")
    } else {
        format!("UTC{sign}{h}:{m:02}")
    }
}

/// What every one of these pages asks with.
pub struct Asks {
    texts: Rc<Texts>,
    client: Arc<Client>,
    tx: mpsc::Sender<Msg>,
    last: RefCell<Value>,
}

impl Asks {
    fn send(&self, f: impl FnOnce(&Client) -> StartMsg + Send + 'static) {
        let (c, tx) = (self.client.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Start(f(&c)));
        });
    }

    fn get(&self, path: &'static str, m: fn(Result<Value, ApiError>) -> StartMsg) {
        self.send(move |c| m(c.get(path)));
    }

    fn post(
        &self,
        path: &'static str,
        body: Value,
        m: impl FnOnce(Result<Value, ApiError>) -> StartMsg + Send + 'static,
    ) {
        self.send(move |c| m(c.post(path, &body)));
    }
}

fn row(title: &str, sub: &str, icon: &str) -> adw::ActionRow {
    let r = adw::ActionRow::builder().title(title).subtitle(sub).build();
    r.add_prefix(&style::chip(icon, Tone::Blue, 20));
    r
}

/// Rows, each on a card of its own.
fn cards(rows: &[&gtk4::Widget]) -> gtk4::ListBox {
    let l = gtk4::ListBox::builder()
        .selection_mode(gtk4::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    for r in rows {
        l.append(*r);
    }
    l
}

/// Where a page goes back to.
pub type Back = Rc<dyn Fn()>;

pub struct StartUi {
    me: Weak<Self>,
    asks: Rc<Asks>,
    stack: gtk4::Stack,
    options: options::Page,
    network: network::Page,
    zone: zone::Page,
    /// "Time", on the one of the two pages that shows.
    clock: Rc<clock::Clock>,
    /// Where the pages opened one from another go back to, the last one last.
    back: RefCell<Vec<Back>>,
}

impl StartUi {
    pub fn new(
        texts: Rc<Texts>,
        client: Arc<Client>,
        tx: mpsc::Sender<Msg>,
        stack: &gtk4::Stack,
    ) -> Rc<Self> {
        let asks = Rc::new(Asks {
            texts,
            client,
            tx,
            last: RefCell::new(Value::Null),
        });
        Rc::new_cyclic(|me| {
            let ui = Self {
                me: me.clone(),
                options: options::Page::new(&asks, me),
                network: network::Page::new(&asks, me),
                zone: zone::Page::new(&asks, me),
                clock: clock::Clock::new(asks.clone()),
                stack: stack.clone(),
                back: RefCell::default(),
                asks,
            };
            stack.add_named(&ui.options.root, Some(OPTIONS));
            stack.add_named(&ui.network.root, Some(NETWORK));
            stack.add_named(&ui.zone.root, Some(ZONE));
            ui
        })
    }

    /// Appearance and the text size (once Settings exist).
    pub fn set_ctx(&self, ctx: &crate::dialogs::Ctx) {
        self.options.set_ctx(ctx);
    }

    /// VM tests only (main.rs `setup_press`): Continue or Back on one of
    /// these pages, only when a person could press it. False otherwise.
    pub fn test_press(&self, page: &str, next: bool) -> bool {
        let b = match (page, next) {
            (OPTIONS, false) => &self.options.foot.back,
            (NETWORK, true) => self.network.forward(),
            (NETWORK, false) => &self.network.foot.back,
            (ZONE, true) => &self.zone.foot.go,
            (ZONE, false) => &self.zone.foot.back,
            _ => return false,
        };
        if !b.is_sensitive() || !b.is_visible() {
            return false;
        }
        b.emit_clicked();
        true
    }

    /// "More options", from the first page.
    pub fn open_options(&self, back: Back) {
        self.back.replace(vec![back]);
        self.show_options();
    }

    fn show_options(&self) {
        let w = self.asks.last.borrow().clone();
        self.options.update(&w);
        self.stack.set_visible_child_name(OPTIONS);
        self.options.foot.back.grab_focus();
    }

    /// The network, from the setup or from Settings.
    pub fn open_network(&self, back: Back, settings: bool) {
        self.back.replace(vec![back]);
        self.show_network(settings);
    }

    fn show_network(&self, settings: bool) {
        self.open_time(&self.network.time, &self.network.foot, settings);
        let w = self.asks.last.borrow().clone();
        self.network.open(&w, settings);
        self.stack.set_visible_child_name(NETWORK);
        self.network.foot.back.grab_focus();
    }

    /// The language and the time, from the setup or from Settings.
    pub fn open_zone(&self, back: Back, settings: bool) {
        self.back.replace(vec![back]);
        self.show_zone(settings);
    }

    fn show_zone(&self, settings: bool) {
        self.open_time(&self.zone.time, &self.zone.foot, settings);
        self.stack.set_visible_child_name(ZONE);
        self.zone.foot.back.grab_focus();
    }

    fn open_time(&self, place: &gtk4::Box, foot: &Foot, settings: bool) {
        if let Some(b) = self.clock.root.parent().and_downcast::<gtk4::Box>() {
            clear(&b);
        }
        place.append(&self.clock.root);
        let w = self.asks.last.borrow().clone();
        self.clock.open(&w);
        let key = if settings {
            "common.done"
        } else {
            "common.continue"
        };
        style::set_button_text(&foot.go, &self.asks.texts.t(key));
    }

    fn network_from_options(self: &Rc<Self>) {
        self.back_to_options();
        self.show_network(false);
    }

    fn zone_from_options(self: &Rc<Self>) {
        self.back_to_options();
        self.show_zone(false);
    }

    fn back_to_options(&self) {
        let me = self.me.clone();
        self.back.borrow_mut().push(Rc::new(move || {
            if let Some(me) = me.upgrade() {
                me.show_options();
            }
        }));
    }

    /// Back, and Continue: both lead to where the page was opened from.
    fn leave(self: &Rc<Self>) {
        let back = self.back.borrow_mut().pop();
        if let Some(back) = back {
            back();
        }
        let _ = self.asks.tx.send(Msg::Refresh);
    }

    /// Every state: redraw what is showing.
    pub fn update(&self, w: &Value) {
        *self.asks.last.borrow_mut() = w.clone();
        self.options.follow(w);
        match self.stack.visible_child_name().as_deref() {
            Some(OPTIONS) => self.options.update(w),
            Some(NETWORK) => {
                self.network.update(w);
                self.clock.update(w);
            }
            Some(ZONE) => self.clock.update(w),
            _ => {}
        }
    }

    pub fn handle(&self, m: StartMsg) {
        match m {
            StartMsg::Networks(r) => return self.network.found(r),
            StartMsg::Joined(r) => self.network.joined(r),
            StartMsg::Clock(what, r) => self.clock.answered(what, r),
            StartMsg::Driver(r) => self.options.driver(r),
        }
        let _ = self.asks.tx.send(Msg::Refresh);
    }
}

/// Keyboard test (keywalk.rs) of what these pages do with the keys.
#[cfg(test)]
pub(crate) fn test_keys(ui: &StartUi) {
    clock::test_by_keyboard(&ui.clock);
    network::test_saved_network(&ui.network);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_offset_is_written_as_people_know_it() {
        for (min, want) in [
            (0, "UTC+0"),
            (120, "UTC+2"),
            (-210, "UTC-3:30"),
            (345, "UTC+5:45"),
        ] {
            assert_eq!(offset_text(min), want);
        }
    }
}
