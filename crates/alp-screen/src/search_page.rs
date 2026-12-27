// SPDX-License-Identifier: AGPL-3.0-or-later
//! Smart search on the screen (ADR 0056, ADR 0094, demo 0.45): its block in
//! Settings > Gallery (the switch, how far the scan is, the graphics card,
//! "Details") and its entry in Home's status window.
//!
//! What they say is [`alp_screen::search_view`]. The rows change in place, so
//! an answer every few seconds moves neither the page nor the key focus. The
//! block is hidden where the computer cannot run smart search (rating below
//! 4 or too little memory).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use alp_screen::card_view::{self, Beside, Card, Pick};
use alp_screen::search_view::{self, Bar, Phase, Press, Status, View};
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};

use crate::dialogs::Ctx;
use crate::messages::card_page::{self, From};
use crate::style::{self, Tone};

/// How often the block is read again while it is on screen: while something
/// moves, and else.
const POLL: Duration = Duration::from_secs(5);
const POLL_REST: Duration = Duration::from_secs(15);

/// The screen's clock, for [`search_view::Clock`].
fn clock(secs: i64) -> (Option<String>, String) {
    let Ok(now) = crate::welcome::now() else {
        return (None, String::new());
    };
    let Ok(at) = now.add_seconds(secs as f64) else {
        return (None, String::new());
    };
    let say = |d: &glib::DateTime, f: &str| d.format(f).map(|s| s.to_string()).unwrap_or_default();
    let day = "%Y-%m-%d";
    let other = say(&now, day) != say(&at, day);
    (
        other.then(|| say(&at, "%e %b").trim().to_string()),
        say(&at, "%H:%M"),
    )
}

fn tone_class(t: search_view::Tone) -> &'static str {
    match t {
        search_view::Tone::Plain => "",
        search_view::Tone::Ok => "tone-ok",
        search_view::Tone::Warn => "tone-warn",
        search_view::Tone::Bad => "tone-bad",
    }
}

/// `l` says `s`; nothing happens when it does already.
fn put(l: &gtk4::Label, s: &str) {
    if l.label() != s {
        l.set_label(s);
    }
    l.set_visible(!s.is_empty());
}

fn colour(l: &gtk4::Label, class: &str) {
    for c in ["tone-ok", "tone-warn", "tone-bad"] {
        if c == class {
            l.add_css_class(c);
        } else {
            l.remove_css_class(c);
        }
    }
}

/// The bar, in Settings and on Home.
struct ScanBar(gtk4::ProgressBar);

impl ScanBar {
    fn new(ctx: &Ctx) -> Self {
        let b = gtk4::ProgressBar::builder()
            .css_classes(["scan-bar"])
            .hexpand(true)
            .build();
        style::say(&b, &ctx.t("search4.d.done"));
        ScanBar(b)
    }

    fn show(&self, v: &View) {
        self.0.set_visible(v.count.is_some());
        self.0.set_fraction(search_view::fraction(v.count));
        for (class, on) in [
            ("stands", v.bar == Bar::Stands),
            ("done", v.bar == Bar::Done),
        ] {
            if on {
                self.0.add_css_class(class);
            } else {
                self.0.remove_css_class(class);
            }
        }
    }
}

/// The button that stops or starts the scan.
#[derive(Clone)]
struct ScanButton {
    b: gtk4::Button,
    does: Rc<Cell<Option<Press>>>,
}

impl ScanButton {
    /// `after`: the call was answered.
    fn new(ctx: &Ctx, b: gtk4::Button, after: impl Fn() + 'static) -> Self {
        let does: Rc<Cell<Option<Press>>> = Rc::default();
        let (c, d, after) = (ctx.clone(), does.clone(), Rc::new(after));
        b.connect_clicked(move |b| {
            let Some(p) = d.get() else { return };
            b.set_sensitive(false);
            let (c2, b, after) = (c.clone(), b.clone(), after.clone());
            c.post(p.path(), json!({}), move |r| {
                b.set_sensitive(true);
                match r {
                    Ok(_) => c2.refresh(),
                    Err(e) => c2.fail(&e),
                }
                after();
            });
        });
        ScanButton { b, does }
    }

    fn show(&self, ctx: &Ctx, p: Option<Press>) {
        self.b.set_visible(p.is_some());
        let Some(p) = p else { return };
        if self.does.replace(Some(p)) == Some(p) {
            return;
        }
        self.b.set_label(&ctx.t(p.key()));
        if p.main() {
            self.b.add_css_class("suggested-action");
        } else {
            self.b.remove_css_class("suggested-action");
        }
    }
}

/// The buttons of the graphics card's row.
fn card_buttons(ctx: &Ctx, into: &gtk4::Box, card: &Card, picks: &Beside, from: From) {
    while let Some(c) = into.first_child() {
        into.remove(&c);
    }
    let mut picks = picks.picks.clone();
    if from == From::Home {
        // One below the other: the one to press first.
        picks.reverse();
    }
    for (pick, key, main) in picks {
        let b = if from == From::Home {
            crate::messages::ask_button(&ctx.t(key), main)
        } else {
            let b = gtk4::Button::builder()
                .label(ctx.t(key))
                .valign(gtk4::Align::Center)
                .build();
            if main {
                b.add_css_class("suggested-action");
            }
            b
        };
        let (c, card) = (ctx.clone(), card.clone());
        b.connect_clicked(move |b| match pick {
            Pick::Install => card_page::install(&c, b, &card, from),
            Pick::Processor => {
                card_page::send(&c, b, "live/gpu/use", json!({"processor": true}));
            }
            Pick::Restart => card_page::restart(&c, b),
            Pick::Again => card_page::send(&c, b, "live/gpu/retry", json!({})),
        });
        into.append(&b);
    }
    into.set_visible(into.first_child().is_some());
}

/// A row of the block that is no button itself.
fn plain_row(child: &impl IsA<gtk4::Widget>) -> adw::PreferencesRow {
    adw::PreferencesRow::builder()
        .activatable(false)
        .focusable(false)
        .child(child)
        .visible(false)
        .build()
}

fn line_box() -> gtk4::Box {
    gtk4::Box::builder()
        .spacing(style::px(8))
        .margin_top(style::px(12))
        .margin_bottom(style::px(12))
        .margin_start(style::px(12))
        .margin_end(style::px(12))
        .build()
}

fn column() -> gtk4::Box {
    gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(style::px(6))
        .hexpand(true)
        .valign(gtk4::Align::Center)
        .build()
}

fn words(classes: &[&str]) -> gtk4::Label {
    let l = style::text("", classes, false);
    l.set_max_width_chars(-1);
    l
}

/// The graphics card's row in the block.
struct CardRow {
    row: adw::PreferencesRow,
    title: gtk4::Label,
    sub: gtk4::Label,
    bar: gtk4::ProgressBar,
    buttons: gtk4::Box,
    shown: RefCell<Option<Card>>,
}

impl CardRow {
    fn new(ctx: &Ctx) -> Self {
        let line = line_box();
        line.append(&style::chip("alp:card", Tone::Blue, 20));
        let col = column();
        let title = words(&["row-name"]);
        let bar = gtk4::ProgressBar::builder().visible(false).build();
        style::say(&bar, &ctx.t("work.graphics_driver"));
        let sub = words(&["dim-label", "row-line"]);
        col.append(&title);
        col.append(&bar);
        col.append(&sub);
        line.append(&col);
        let buttons = gtk4::Box::builder()
            .spacing(style::px(8))
            .valign(gtk4::Align::Center)
            .build();
        line.append(&buttons);
        CardRow {
            row: plain_row(&line),
            title,
            sub,
            bar,
            buttons,
            shown: RefCell::new(None),
        }
    }

    fn show(&self, ctx: &Ctx, card: Option<&Card>) {
        self.row.set_visible(card.is_some());
        if self.shown.borrow().as_ref() == card {
            return;
        }
        let old = self.shown.replace(card.cloned());
        let Some(card) = card else { return };
        let b = card.beside();
        put(&self.title, &b.title.text(&ctx.texts));
        let sub = match &card.error {
            Some((k, m)) => ctx.texts.err(k, m),
            None => b.sub.text(&ctx.texts),
        };
        put(&self.sub, &sub);
        self.bar.set_visible(b.bar.is_some());
        self.bar.set_fraction(b.bar.unwrap_or(0.0));
        // Not at every percent: a button would lose the key focus.
        if old.map(|c| c.beside().picks) != Some(b.picks.clone()) {
            card_buttons(ctx, &self.buttons, card, &b, From::Gallery);
        }
    }
}

pub struct SmartSearchRow {
    ctx: Ctx,
    switch: adw::SwitchRow,
    state: adw::PreferencesRow,
    head: gtk4::Label,
    bar: ScanBar,
    /// The count, heavier, and the sentences.
    say: gtk4::Label,
    said: RefCell<String>,
    press: RefCell<Option<ScanButton>>,
    card: CardRow,
    details: adw::ExpanderRow,
    /// The lines of "Details": text key, row, value.
    lines: RefCell<Vec<(&'static str, adw::PreferencesRow, gtk4::Label)>>,
    /// The image has smart search at all (`features`).
    offered: Cell<bool>,
    /// The switch is being set by the page, not by a person.
    quiet: Cell<bool>,
    /// The (?) is added once the model is known.
    helped: Cell<bool>,
    status: RefCell<Option<Status>>,
    gpu: RefCell<Option<Card>>,
    /// Answers that did not come, one after the other.
    silent: Cell<u32>,
    polling: Cell<bool>,
    /// The last question for the status.
    asked: Cell<u32>,
}

impl SmartSearchRow {
    pub fn new(ctx: &Ctx) -> Rc<Self> {
        let switch = adw::SwitchRow::builder()
            .title(ctx.t("search3.switch"))
            .subtitle(ctx.t("search4.sub"))
            .use_markup(false)
            .visible(false)
            .build();
        switch.add_prefix(&style::chip("alp:search", Tone::Blue, 20));
        let line = line_box();
        let col = column();
        let head = words(&["row-name"]);
        let bar = ScanBar::new(ctx);
        let say = words(&["row-line"]);
        col.append(&head);
        col.append(&bar.0);
        col.append(&say);
        line.append(&col);
        let button = gtk4::Button::builder()
            .valign(gtk4::Align::Center)
            .visible(false)
            .build();
        line.append(&button);
        let details = adw::ExpanderRow::builder()
            .title(ctx.t("search4.details"))
            .expanded(true)
            .visible(false)
            .build();
        let me = Rc::new(Self {
            ctx: ctx.clone(),
            switch,
            state: plain_row(&line),
            head,
            bar,
            say,
            said: RefCell::new(String::new()),
            press: RefCell::new(None),
            card: CardRow::new(ctx),
            details,
            lines: RefCell::new(Vec::new()),
            offered: Cell::new(true),
            quiet: Cell::new(false),
            helped: Cell::new(false),
            status: RefCell::new(None),
            gpu: RefCell::new(None),
            silent: Cell::new(0),
            polling: Cell::new(false),
            asked: Cell::new(0),
        });
        let m = Rc::downgrade(&me);
        let press = ScanButton::new(ctx, button, move || {
            if let Some(m) = m.upgrade() {
                m.reload();
            }
        });
        *me.press.borrow_mut() = Some(press);
        // The row's own handlers hold the page, so it lives as long as the
        // row (Settings > Gallery, for the whole session): the caller need
        // not keep it.
        let m = me.clone();
        me.switch.connect_active_notify(move |row| {
            if !m.quiet.get() {
                m.switched(row.is_active());
            }
        });
        let m = me.clone();
        me.switch.connect_map(move |_| m.reload());
        me.reload();
        me
    }

    /// The rows for Settings > Gallery, in their order.
    pub fn add_to(&self, group: &adw::PreferencesGroup) {
        group.add(&self.switch);
        group.add(&self.state);
        group.add(&self.card.row);
        group.add(&self.details);
    }

    /// From alpd's state: whether the image has smart search, and the
    /// graphics card.
    pub fn update(&self, w: &Value) {
        self.offered.set(alp_screen::set::has(w, "smart_search"));
        *self.gpu.borrow_mut() = card_view::parse(&w["gpu"]);
        self.draw();
    }

    /// Reads `ml/status` and draws it.
    pub fn reload(self: &Rc<Self>) {
        let me = self.clone();
        let my = self.asked.get().wrapping_add(1);
        self.asked.set(my);
        self.ctx.run(
            |c| c.get(search_view::STATUS),
            move |r| {
                if me.asked.get() != my {
                    // Asked again since: that answer counts.
                    return;
                }
                match r {
                    Ok(v) => {
                        me.silent.set(0);
                        *me.status.borrow_mut() = Some(search_view::parse(&v));
                    }
                    // One answer may be missing; after that nothing old is
                    // said as if it were now.
                    Err(_) => me.silent.set(me.silent.get() + 1),
                }
                me.draw();
                me.poll();
            },
        );
    }

    fn draw(&self) {
        let status = self.status.borrow().clone();
        let s = status.filter(|s| s.available && self.offered.get());
        self.switch.set_visible(s.is_some());
        let known = s.as_ref().filter(|_| self.silent.get() < 2);
        self.state.set_visible(known.is_some());
        let on = known.is_some_and(|s| s.on);
        self.details.set_visible(on);
        let gpu = self.gpu.borrow();
        self.card.show(&self.ctx, gpu.as_ref().filter(|_| on));
        let Some(s) = s else { return };
        self.quiet.set(true);
        self.switch.set_active(s.on);
        self.quiet.set(false);
        if !self.helped.replace(true) {
            let words = self.ctx.t(search_view::help_key(&s));
            self.switch
                .add_suffix(&style::Help::new(&words, &words).button);
        }
        let t = &self.ctx.texts;
        let v = search_view::view(&s, gpu.as_ref(), &clock);
        put(&self.head, &v.head.text(t));
        colour(&self.head, tone_class(v.tone));
        self.bar.show(&v);
        let count = v
            .count
            .map(|c| format!("*{}*", search_view::count_line(c, true).text(t)));
        let say: Vec<String> = count
            .into_iter()
            .chain(v.say.iter().map(|l| l.text(t)))
            .collect();
        let say = say.join(" ");
        if *self.said.borrow() != say {
            style::set_strong(&self.say, &say);
            *self.said.borrow_mut() = say;
        }
        let b = self.press.borrow().clone();
        if let Some(b) = b {
            b.show(&self.ctx, v.press);
        }
        if s.on {
            self.draw_details(&search_view::details(&s, gpu.as_ref(), &clock));
        }
    }

    fn draw_details(&self, now: &[search_view::Detail]) {
        let same = {
            let l = self.lines.borrow();
            l.len() == now.len() && l.iter().zip(now).all(|(a, b)| a.0 == b.0)
        };
        if !same {
            for (_, row, _) in self.lines.take() {
                self.details.remove(&row);
            }
            let rows = now.iter().map(|(key, ..)| {
                let line = gtk4::Box::builder()
                    .spacing(style::px(20))
                    .margin_top(style::px(8))
                    .margin_bottom(style::px(8))
                    .margin_start(style::px(12))
                    .margin_end(style::px(12))
                    .build();
                let name = words(&["dim-label", "row-line"]);
                name.set_label(&self.ctx.t(key));
                name.set_wrap(false);
                let value = words(&["row-line"]);
                value.set_hexpand(true);
                value.set_xalign(1.0);
                value.set_justify(gtk4::Justification::Right);
                line.append(&name);
                line.append(&value);
                let row = plain_row(&line);
                row.add_css_class("detail-row");
                row.set_visible(true);
                self.details.add_row(&row);
                (*key, row, value)
            });
            *self.lines.borrow_mut() = rows.collect();
        }
        for ((_, _, label), (_, value, warn)) in self.lines.borrow().iter().zip(now) {
            put(label, &value.text(&self.ctx.texts));
            colour(label, if *warn { "tone-warn" } else { "" });
        }
    }

    /// Reads it again in a while, as long as the block is on screen.
    fn poll(self: &Rc<Self>) {
        let moving =
            self.status.borrow().as_ref().is_none_or(|s| {
                matches!(s.phase, Phase::Waiting | Phase::Starting | Phase::Indexing)
            });
        if self.polling.replace(true) {
            return;
        }
        let m = Rc::downgrade(self);
        glib::timeout_add_local_once(if moving { POLL } else { POLL_REST }, move || {
            if let Some(m) = m.upgrade() {
                m.polling.set(false);
                if m.switch.is_mapped() {
                    m.reload();
                }
            }
        });
    }

    fn switched(self: &Rc<Self>, on: bool) {
        let path = if on {
            search_view::ON
        } else {
            search_view::OFF
        };
        self.switch.set_sensitive(false);
        // An answer from before this must not turn the switch back.
        self.asked.set(self.asked.get().wrapping_add(1));
        let me = self.clone();
        self.ctx.post(path, json!({}), move |r| {
            me.switch.set_sensitive(true);
            match r {
                Ok(_) => me.ctx.refresh(),
                Err(e) => me.ctx.fail(&e),
            }
            me.reload();
        });
    }
}

/// Smart search in Home's status window: how far it is, the graphics card's
/// question, and the way to Settings.
pub struct SearchNote {
    pub root: gtk4::Box,
    ctx: Ctx,
    head: gtk4::Label,
    bar: ScanBar,
    count: gtk4::Label,
    ask: gtk4::Label,
    picks: gtk4::Box,
    press: ScanButton,
    open: gtk4::Button,
    done: gtk4::Box,
    done_at: gtk4::Label,
    offer: RefCell<Option<Card>>,
}

impl SearchNote {
    pub fn new(ctx: &Ctx) -> Rc<Self> {
        let column = |gap| {
            gtk4::Box::builder()
                .orientation(gtk4::Orientation::Vertical)
                .spacing(style::px(gap))
                .build()
        };
        let label = |classes: &[&str]| {
            let l = style::text("", classes, false);
            l.set_max_width_chars(14);
            l
        };
        let root = column(8);
        root.set_visible(false);
        let entry = column(4);
        entry.add_css_class("status-search");
        let title = gtk4::Box::builder().spacing(style::px(6)).build();
        title.append(&style::glyph("alp:search", Tone::Blue, 16));
        let name = label(&["status-ask-title"]);
        name.set_label(&ctx.t("search3.switch"));
        title.append(&name);
        let head = label(&[]);
        let bar = ScanBar::new(ctx);
        let count = label(&["status-sub"]);
        let ask = label(&["status-sub"]);
        ask.set_visible(false);
        let picks = column(6);
        picks.set_visible(false);
        let press = ScanButton::new(ctx, crate::messages::ask_button("", false), || {});
        let open = gtk4::Button::builder()
            .css_classes(["flat", "status-link"])
            .halign(gtk4::Align::Start)
            .label(ctx.t("search4.home.settings"))
            .build();
        if let Some(l) = open.child().and_downcast::<gtk4::Label>() {
            l.set_wrap(true);
            l.set_xalign(0.0);
        }
        let c = ctx.clone();
        open.connect_clicked(move |_| c.back_to("gallery"));
        entry.append(&title);
        entry.append(&head);
        entry.append(&bar.0);
        entry.append(&count);
        entry.append(&ask);
        entry.append(&picks);
        entry.append(&press.b);
        entry.append(&open);
        let done = column(2);
        done.add_css_class("status-search");
        let done_name = label(&["status-ask-title"]);
        done_name.set_label(&ctx.t("search4.home.done"));
        let done_at = label(&["status-sub"]);
        done.append(&done_name);
        done.append(&done_at);
        root.append(&entry);
        root.append(&done);
        Rc::new(SearchNote {
            root,
            ctx: ctx.clone(),
            head,
            bar,
            count,
            ask,
            picks,
            press,
            open,
            done,
            done_at,
            offer: RefCell::new(None),
        })
    }

    pub fn show(&self, w: &Value) {
        let now = search_view::home(w).filter(|_| alp_screen::set::has(w, "smart_search"));
        self.root.set_visible(now.is_some());
        let Some((s, card)) = now else { return };
        let t = &self.ctx.texts;
        let v = search_view::view(&s, card.as_ref(), &clock);
        put(&self.head, &v.head.text(t));
        colour(&self.head, tone_class(v.tone));
        self.bar.show(&v);
        let count = v.count.map(|c| search_view::count_line(c, false).text(t));
        put(&self.count, &count.unwrap_or_default());
        // Nothing to press once all is done: Settings has "Scan again now".
        self.press
            .show(&self.ctx, v.press.filter(|p| *p != Press::Again));
        let link = self.ctx.t(if s.on {
            "search4.home.settings"
        } else {
            "search4.home.on"
        });
        if self.open.label().as_deref() != Some(link.as_str()) {
            self.open.set_label(&link);
        }
        self.done.set_visible(v.finished.is_some());
        if let Some(at) = v.finished {
            put(
                &self.done_at,
                &t.fill("search4.home.done.d", &[("time", &at)]),
            );
        }
        let offer = card.filter(|c| s.on && c.offered());
        if *self.offer.borrow() == offer {
            return;
        }
        match &offer {
            Some(c) => {
                let b = c.beside();
                put(&self.ask, &b.title.text(t));
                card_buttons(&self.ctx, &self.picks, c, &b, From::Home);
            }
            None => put(&self.ask, ""),
        }
        self.picks.set_visible(offer.is_some());
        *self.offer.borrow_mut() = offer;
    }
}
