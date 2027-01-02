// SPDX-License-Identifier: AGPL-3.0-or-later
//! "Connect to your home network" (demo 0.70): the cable, or the Wi-Fi
//! networks with the password under the chosen one.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Instant;

use alp_screen::api::ApiError;
use alp_screen::start::{self, Net, WifiNet};
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};
use zeroize::Zeroizing;

use super::{Asks, StartMsg, StartUi, cards, row};
use crate::plan::parts::{Foot, act, column, mark, page};
use crate::setup::page::Head;
use crate::style::{self, Tone};

/// A join alpd says nothing about is given up after so long.
const JOIN_UNKNOWN_SECS: u64 = 30;
/// The list is read again after so long, while no network is chosen.
const LOOK_AGAIN_SECS: u64 = 20;

pub struct Page {
    pub root: gtk4::Box,
    pub time: gtk4::Box,
    asks: Rc<Asks>,
    head: Head,
    /// The cable, or why there is no list.
    line: adw::ActionRow,
    line_icon: gtk4::Image,
    online: style::Pill,
    line_list: gtk4::ListBox,
    wifi: gtk4::Box,
    list: gtk4::ListBox,
    rows: RefCell<Vec<adw::ActionRow>>,
    nets: RefCell<Vec<WifiNet>>,
    looking: Cell<bool>,
    /// When the list was last asked for.
    looked: Cell<Option<Instant>>,
    /// "Refresh Wi-Fi", while the list is empty.
    again: gtk4::Button,
    chosen: RefCell<Option<WifiNet>>,
    /// The password of the chosen network.
    form: gtk4::Box,
    password: gtk4::PasswordEntry,
    field: gtk4::Box,
    connect: gtk4::Button,
    open_net: style::Note,
    note: style::Note,
    /// The connect this screen asked for, and when. Only the job started by
    /// it may move the page (UX 0.2.87: an old job repeated old errors at
    /// every state read).
    attempt: RefCell<Option<(String, Instant)>>,
    /// A cable is in: "Use Wi-Fi instead" opens the list (UX P1-5).
    instead: gtk4::Button,
    want_wifi: Cell<bool>,
    pub foot: Foot,
    skip: gtk4::Button,
    skip_why: gtk4::Button,
    /// Opened from Settings: nothing is skipped there.
    settings: Cell<bool>,
}

impl Page {
    pub fn new(asks: &Rc<Asks>, me: &Weak<StartUi>) -> Self {
        let t = &asks.texts;
        let head = Head::new(&t.t("net.title"), &t.t("net.sub"));
        let line_icon = style::chip("alp:cable", Tone::Blue, 20);
        let line = adw::ActionRow::new();
        line.add_prefix(&line_icon);
        let online = style::pill("alp:check", &t.t("net.online"), Tone::Ok);
        line.add_suffix(&online.root);
        let line_list = cards(&[line.upcast_ref()]);
        let instead = word_link(&t.t("net.wifi.instead"));
        let list = cards(&[]);
        let password = gtk4::PasswordEntry::builder()
            .show_peek_icon(true)
            .hexpand(true)
            .build();
        password.set_placeholder_text(Some(&t.t("net.wifi.password.label")));
        let field = style::field(&t.t("net.wifi.password.label"), &password);
        field.set_hexpand(true);
        let connect = gtk4::Button::builder()
            .label(t.t("net.wifi.connect"))
            .css_classes(["suggested-action", "small-pill"])
            .valign(gtk4::Align::End)
            .margin_bottom(style::px(3))
            .build();
        let form = gtk4::Box::builder()
            .spacing(style::px(10))
            .margin_top(style::px(12))
            .visible(false)
            .build();
        form.append(&field);
        form.append(&connect);
        let open_net = style::Note::new("warn", "");
        let note = style::Note::new("", "");
        note.root.set_margin_top(style::px(10));
        let look = word_link(&t.t("net.wifi.look"));
        let wifi = column(0);
        for w in [
            list.upcast_ref::<gtk4::Widget>(),
            open_net.root.upcast_ref(),
            form.upcast_ref(),
            note.root.upcast_ref(),
            look.upcast_ref(),
        ] {
            wifi.append(w);
        }
        let time = column(0);
        let inside = column(0);
        for w in [
            head.root.upcast_ref::<gtk4::Widget>(),
            line_list.upcast_ref(),
            instead.upcast_ref(),
            wifi.upcast_ref(),
            time.upcast_ref(),
        ] {
            inside.append(w);
        }
        let foot = Foot::new(t, &[]);
        let skip = foot.beside(&t.t("net.skip"));
        let skip_why = style::Help::new(&t.t("net.skip.d"), &t.t("net.skip")).button;
        foot.bar
            .insert_child_after(&skip_why, skip.prev_sibling().as_ref());
        for b in [&foot.back, &foot.go, &skip] {
            let go = act(me, |me| me.leave());
            b.connect_clicked(move |_| go());
        }
        let root = page(&inside, &foot, style::SETUP_W, false);
        root.add_css_class("pg-network");
        let net = |f: fn(&Self)| act(me, move |me| f(&me.network));
        let go = net(Self::look);
        look.connect_clicked(move |_| go());
        let go = net(|n| {
            n.want_wifi.set(true);
            n.draw(None);
        });
        instead.connect_clicked(move |_| go());
        let go = net(Self::join);
        connect.connect_clicked(move |_| go());
        let go = net(Self::join);
        password.connect_activate(move |_| go());
        let me = me.clone();
        list.connect_row_activated(move |_, r| {
            if let Some(me) = me.upgrade() {
                me.network.choose(r.index());
            }
        });
        Self {
            root,
            time,
            asks: asks.clone(),
            head,
            line,
            line_icon,
            online,
            line_list,
            wifi,
            list,
            rows: RefCell::default(),
            nets: RefCell::default(),
            looking: Cell::new(false),
            looked: Cell::new(None),
            again: look,
            chosen: RefCell::new(None),
            form,
            password,
            field,
            connect,
            open_net,
            note,
            attempt: RefCell::new(None),
            instead,
            want_wifi: Cell::new(false),
            foot,
            skip,
            skip_why,
            settings: Cell::new(false),
        }
    }

    pub fn open(&self, w: &Value, settings: bool) {
        self.settings.set(settings);
        self.want_wifi.set(false);
        self.put_away();
        self.note.set("");
        self.draw(Some(w));
        if self.wifi.get_visible() {
            self.look();
        }
    }

    /// The button that leads on, where a person could press it.
    pub fn forward(&self) -> &gtk4::Button {
        if self.skip.get_visible() {
            &self.skip
        } else {
            &self.foot.go
        }
    }

    /// Without a state of its own: the last one.
    fn draw(&self, w: Option<&Value>) {
        if let Some(w) = w {
            *self.asks.last.borrow_mut() = w.clone();
        }
        let w = self.asks.last.borrow().clone();
        let t = &self.asks.texts;
        let net = start::net(&w);
        let present = w["network"]["wifi_present"] == true;
        let cable = net == Net::Cable;
        let list = present && (!cable || self.want_wifi.get());
        self.head
            .say_lead(&if cable { String::new() } else { t.t("net.sub") });
        let (icon, title, sub) = match &net {
            Net::Cable => ("alp:cable", "net.cable", "net.sub"),
            Net::Waiting => ("alp:cable", "net.cable", "net.waiting_address"),
            _ if start::driver_missing(&w) => ("alp:info", "net.none", "net.none.helper"),
            _ => ("alp:info", "net.none", "net.none.d"),
        };
        style::set_icon(&self.line_icon, icon);
        self.line.set_title(&t.t(title));
        self.line.set_subtitle(&t.t(sub));
        self.online.root.set_visible(cable);
        self.line_list
            .set_visible(cable || net == Net::Waiting || !present);
        self.instead.set_visible(present && cable && !list);
        let was = self.wifi.get_visible();
        self.wifi.set_visible(list);
        if list && !was {
            self.look();
        }
        let on = cable || matches!(net, Net::Wifi(_));
        let skip = !on && !self.settings.get();
        self.skip.set_visible(skip);
        self.skip_why.set_visible(skip);
        self.foot.go.set_visible(!skip);
        self.follow(&w);
    }

    pub fn update(&self, w: &Value) {
        self.draw(Some(w));
        // A network that came or went shows without a press.
        let old = self
            .looked
            .get()
            .is_some_and(|at| at.elapsed().as_secs() >= LOOK_AGAIN_SECS);
        if old && self.wifi.is_mapped() && self.chosen.borrow().is_none() {
            self.read();
        }
    }

    /// The join this page asked for, as alpd tells it.
    fn follow(&self, w: &Value) {
        let sent = self.attempt.borrow().as_ref().map(|(_, at)| *at);
        let Some(secs) = sent.map(|at| at.elapsed().as_secs()) else {
            return;
        };
        let t = &self.asks.texts;
        let Some((state, said)) = start::our_wifi_job(w, secs, t) else {
            // alpd started anew, and the end of it was never seen.
            if secs > JOIN_UNKNOWN_SECS {
                self.failed(&t.t("err.wifi.failed"));
            }
            return;
        };
        match state.as_str() {
            "running" | "cancelling" => self.note.wait(&said),
            "failed" => self.failed(&said),
            _ => {
                self.attempt.replace(None);
                self.put_away();
                self.note.set("");
                if w["network"]["wpa3_off"] == true {
                    self.note.say("", &t.t("net.wifi.wpa2"));
                }
                // The joined network shows its "Connected".
                self.read();
            }
        }
    }

    /// The password is still there to correct.
    fn failed(&self, why: &str) {
        self.attempt.replace(None);
        self.form.set_sensitive(true);
        self.note.say("bad", why);
        // The stored password did not work: ask for it.
        let open = self.chosen.borrow_mut().as_mut().map(|n| {
            n.known = false;
            n.security == "open"
        });
        if let Some(open) = open {
            self.field.set_visible(!open);
            self.form.set_visible(true);
        }
        if self.field.get_visible() {
            self.password.grab_focus();
        }
    }

    /// No network is chosen any more.
    fn put_away(&self) {
        self.chosen.replace(None);
        self.password.set_text("");
        self.form.set_sensitive(true);
        self.form.set_visible(false);
        self.open_net.set("");
        for r in self.rows.borrow().iter() {
            mark(r, false);
        }
    }

    fn look(&self) {
        if !self.looking.get() {
            self.note.wait(&self.asks.texts.t("net.wifi.looking"));
            self.read();
        }
    }

    fn read(&self) {
        if !self.looking.replace(true) {
            self.looked.set(Some(Instant::now()));
            self.asks.get("live/wifi/networks", StartMsg::Networks);
        }
    }

    pub fn found(&self, r: Result<Value, ApiError>) {
        self.looking.set(false);
        let t = &self.asks.texts;
        let joining = self.attempt.borrow().is_some();
        match r {
            Ok(v) => {
                let nets = start::networks(&v);
                if !joining {
                    self.note.set("");
                    if nets.is_empty() {
                        self.note.say("", &t.t("net.wifi.none"));
                    }
                }
                self.show(nets);
            }
            Err(e) => {
                self.show(Vec::new());
                self.note.say("bad", &t.err(&e.key, &e.message));
            }
        }
    }

    fn show(&self, nets: Vec<WifiNet>) {
        let t = &self.asks.texts;
        for r in self.rows.borrow_mut().drain(..) {
            self.list.remove(&r);
        }
        let chosen = self.chosen.borrow().as_ref().map(|n| n.ssid.clone());
        for n in &nets {
            let r = row(&gtk4::glib::markup_escape_text(&n.ssid), "", "alp:wifi");
            r.set_activatable(true);
            let signal = t.fill("net.wifi.signal", &[("n", &n.signal.to_string())]);
            r.upcast_ref::<gtk4::ListBoxRow>()
                .update_property(&[gtk4::accessible::Property::Description(&signal)]);
            if n.security == "open" {
                r.set_subtitle(&t.t("net.wifi.open"));
            }
            if n.connected {
                let on = style::text(&t.t("net.wifi.chip"), &["net-on"], false);
                on.set_valign(gtk4::Align::Center);
                r.add_suffix(&on);
            }
            mark(&r, n.connected || chosen.as_ref() == Some(&n.ssid));
            self.list.append(&r);
            self.rows.borrow_mut().push(r);
        }
        self.list.set_visible(!nets.is_empty());
        self.again.set_visible(nets.is_empty());
        self.nets.replace(nets);
    }

    fn choose(&self, i: i32) {
        let Some(n) = self.nets.borrow().get(i as usize).cloned() else {
            return;
        };
        // One join at a time (alpd says the same).
        if self.attempt.borrow().is_some() || n.connected {
            return;
        }
        let t = &self.asks.texts;
        self.put_away();
        self.note.set("");
        match n.security.as_str() {
            "psk" | "open" => {}
            "8021x" => return self.note.say("bad", &t.t("net.wifi.enterprise")),
            _ => return self.note.say("bad", &t.t("net.wifi.wep")),
        }
        for (at, r) in self.rows.borrow().iter().enumerate() {
            mark(r, at == i as usize);
        }
        let open = n.security == "open";
        if open {
            self.open_net.say("warn", &t.t("net.wifi.open.note"));
        }
        let saved = !open && n.known;
        self.field.set_visible(!open);
        self.form.set_visible(!saved);
        self.chosen.replace(Some(n));
        if saved {
            self.join();
        } else if open {
            self.connect.grab_focus();
        } else {
            self.password.grab_focus();
        }
    }

    /// The typed password stays in its field until the network is joined.
    fn join(&self) {
        let Some(n) = self.chosen.borrow().clone() else {
            return;
        };
        if self.attempt.borrow().is_some() {
            return;
        }
        let saved = n.security != "open" && n.known;
        let pw = Zeroizing::new(self.password.text().to_string());
        if n.security != "open" && pw.is_empty() && !saved {
            self.password.grab_focus();
            return;
        }
        let t = &self.asks.texts;
        self.form.set_sensitive(false);
        self.note
            .wait(&t.fill("net.wifi.connecting", &[("name", &n.ssid)]));
        self.attempt.replace(Some((n.ssid.clone(), Instant::now())));
        self.asks.send(move |c| {
            let body = json!({"ssid": n.ssid, "password": pw.as_str(), "saved": saved});
            StartMsg::Joined(c.post("live/wifi/connect", &body))
        });
    }

    /// Accepted: the state's job tells the rest ([`Page::follow`]).
    pub fn joined(&self, r: Result<Value, ApiError>) {
        if let Err(e) = r {
            self.failed(&self.asks.texts.err(&e.key, &e.message));
        }
    }
}

fn word_link(words: &str) -> gtk4::Button {
    gtk4::Button::builder()
        .label(words)
        .css_classes(["flat", "word-link"])
        .halign(gtk4::Align::Start)
        .build()
}

/// A stored password is tried without asking; when it fails, the field comes.
#[cfg(test)]
pub(crate) fn test_saved_network(p: &Page) {
    let net = |known: bool| json!({"networks": [{"ssid": "Home", "security": "psk", "signal": 4, "known": known}]});
    p.put_away();
    p.found(Ok(net(true)));
    p.choose(0);
    assert!(p.attempt.borrow().is_some() && !p.form.get_visible());
    p.failed("no");
    assert!(p.form.get_visible() && p.field.get_visible() && p.form.is_sensitive());
    p.found(Ok(net(false)));
    p.choose(0);
    assert!(p.attempt.borrow().is_none() && p.form.get_visible());
}
