// SPDX-License-Identifier: AGPL-3.0-or-later
//! The status window on the left of Home (demo 0.36 `bubbleHtml`, owner
//! approved): half-transparent, the state with its dot ("All good", or what
//! needs a look: Home says it nowhere else, owner 2026-12-24), what is asked
//! of the person (a skipped setup step, an important change), what
//! runs now (ADR 0061), the latest messages, and at the bottom the information items chosen in
//! Settings > Display, whose numbers change in place every second. The −
//! button makes it a small round button, with a green dot when something
//! new arrives. Switched off in Settings, it is not there, but what needs a
//! look still shows the round button. What it shows is [`alp_screen::status_view`].
//!
//! Lines are built again only when what they say changes, so a state
//! answer every few seconds does not move the keyboard focus.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use alp_screen::home_view::HomeView;
use alp_screen::i18n::Texts;
use alp_screen::set::{HOT_ID, Msg};
use alp_screen::status_view::{self, News, Placement};
use gtk4::prelude::*;

use crate::activity::live::{self, What};
use crate::style::{self, Tone};
use crate::work_panel::WorkLines;

/// The window's width (demo: 168 px), and the room Home keeps free for it.
const WIDTH: i32 = 168;
const EDGE: i32 = 8;

type Hook = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

pub struct StatusWin {
    texts: Rc<Texts>,
    win: gtk4::Box,
    pill: gtk4::Button,
    pill_dot: gtk4::Box,
    dot: gtk4::Box,
    title: gtk4::Label,
    /// Why it needs a look, or what "Opening" waits for.
    line: gtk4::Label,
    /// Something needs a look.
    warn: Cell<bool>,
    /// Switched off in Settings, but opened with the round button.
    peek: Cell<bool>,
    work: WorkLines,
    /// What is asked of the person (reminders, important changes).
    asks: gtk4::Box,
    entries: gtk4::Box,
    /// Something is asked.
    asking: Cell<bool>,
    list: gtk4::Box,
    info: gtk4::Box,
    /// One line per item of [`status_view::ITEMS`].
    lines: Vec<(&'static str, gtk4::Grid)>,
    disk_value: gtk4::Label,
    /// The temperature for the CPU line, from the last state.
    temp: Rc<Cell<Option<i64>>>,
    news: RefCell<News>,
    placement: RefCell<Placement>,
    /// The screen's width and the text size it was placed for.
    placed: Cell<(i32, f64)>,
    /// What the message lines say now (built again only on a change).
    /// (id, words, how long ago) of each line.
    drawn: RefCell<Vec<(String, String, String)>>,
    /// The newest line has the green dot.
    drawn_fresh: Cell<bool>,
    /// What scrolls on Home: it keeps the room of the window free.
    pad: gtk4::Widget,
    on_notes: Hook,
}

impl StatusWin {
    /// `over`: Home's overlay; `pad`: what scrolls on Home (not the
    /// scrolling page itself: its bar stays at the edge of the screen).
    pub fn new(texts: &Rc<Texts>, over: &gtk4::Overlay, pad: &impl IsA<gtk4::Widget>) -> Rc<Self> {
        let win = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(4))
            .css_classes(["status-win"])
            .halign(gtk4::Align::Start)
            .valign(gtk4::Align::Fill)
            .width_request(style::px(WIDTH))
            .margin_start(style::px(EDGE))
            .margin_top(style::px(EDGE))
            .margin_bottom(style::px(EDGE))
            .accessible_role(gtk4::AccessibleRole::Status)
            .build();
        style::say(&win, &texts.t("disp.status.window"));
        let head = gtk4::Box::builder()
            .spacing(style::px(8))
            .margin_bottom(style::px(6))
            .build();
        let dot = gtk4::Box::builder()
            .css_classes(["status-dot"])
            .valign(gtk4::Align::Center)
            .build();
        let title = style::text("", &["status-head"], false);
        title.set_hexpand(true);
        title.set_xalign(0.0);
        title.set_max_width_chars(10);
        let min = gtk4::Button::builder()
            .label("–")
            .css_classes(["status-min", "flat"])
            .valign(gtk4::Align::Center)
            .tooltip_text(texts.t("status.min"))
            .build();
        style::name(&min, &texts.t("status.min.name"));
        head.append(&dot);
        head.append(&title);
        head.append(&min);
        win.append(&head);
        let line = style::text("", &["status-why"], false);
        line.set_xalign(0.0);
        line.set_max_width_chars(14);
        line.set_visible(false);
        win.append(&line);
        let list = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(2))
            .build();
        let work = WorkLines::new(texts);
        // Much running and many messages scroll inside the window.
        let news = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(8))
            .build();
        let asks = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(8))
            .visible(false)
            .build();
        let entries = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .build();
        news.append(&asks);
        news.append(&entries);
        news.append(&work.root);
        news.append(&list);
        let scroll = style::scroll(&news);
        // The bar lies over the words: the window is narrow.
        scroll.set_overlay_scrolling(true);
        win.append(&scroll);
        let info = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .css_classes(["status-info"])
            .visible(false)
            .build();
        win.append(&info);

        let temp = Rc::new(Cell::new(None::<i64>));
        let item = |icon: &str, key: &str, value: &gtk4::Label| {
            let g = gtk4::Grid::builder()
                .column_spacing(style::px(6))
                .margin_top(style::px(6))
                .margin_bottom(style::px(2))
                .visible(false)
                .build();
            let i = style::glyph(icon, Tone::Grey, 15);
            g.attach(&i, 0, 0, 1, 1);
            let k = style::text(&texts.t(key), &["status-key"], false);
            k.set_xalign(0.0);
            g.attach(&k, 1, 0, 1, 1);
            value.add_css_class("status-val");
            value.set_xalign(0.0);
            g.attach(value, 1, 1, 1, 1);
            info.append(&g);
            g
        };
        let cpu = {
            let (t, temp) = (texts.clone(), temp.clone());
            live::words(What::Cpu, move |n| match temp.get() {
                Some(c) => t.fill("status.cpu.v", &[("n", n), ("t", &c.to_string())]),
                None => t.fill("status.cpu.n", &[("n", n)]),
            })
        };
        let net = live::words(What::Network, str::to_string);
        let disk_value = style::text("", &[], false);
        let lines = vec![
            ("system", item("alp:chip", "status.cpu", &cpu)),
            ("network", item("alp:wifi", "status.net", &net)),
            ("disks", item("alp:disk", "status.disk", &disk_value)),
        ];

        // Minimised: the round button at the bottom left.
        let pill_dot = gtk4::Box::builder()
            .css_classes(["green-dot"])
            .halign(gtk4::Align::End)
            .valign(gtk4::Align::Start)
            .visible(false)
            .can_target(false)
            .build();
        let bell = style::glyph("alp:bell", Tone::Grey, 20);
        // Its own size, not the button's.
        bell.set_halign(gtk4::Align::Center);
        bell.set_valign(gtk4::Align::Center);
        let pill = gtk4::Button::builder()
            .child(&bell)
            .css_classes(["status-pill", "flat"])
            .halign(gtk4::Align::Start)
            .valign(gtk4::Align::End)
            .margin_start(style::px(EDGE))
            .margin_bottom(style::px(EDGE))
            .tooltip_text(texts.t("status.open"))
            .visible(false)
            .build();
        // The dot stands on the button's shoulder, not on the bell's.
        let holder = gtk4::Overlay::builder()
            .child(&pill)
            .halign(gtk4::Align::Start)
            .valign(gtk4::Align::End)
            .build();
        holder.add_overlay(&pill_dot);
        style::name(&pill, &texts.t("status.open"));
        over.add_overlay(&win);
        over.add_overlay(&holder);

        let me = Rc::new(StatusWin {
            texts: texts.clone(),
            win,
            pill,
            pill_dot,
            dot,
            title,
            line,
            warn: Cell::new(false),
            peek: Cell::new(false),
            work,
            asks,
            entries,
            asking: Cell::new(false),
            list,
            info,
            lines,
            disk_value,
            temp,
            news: RefCell::new(News::default()),
            placement: RefCell::new(Placement {
                on: false,
                window: Vec::new(),
            }),
            placed: Cell::new((style::screen_size().0, style::scale())),
            drawn: RefCell::new(Vec::new()),
            drawn_fresh: Cell::new(false),
            pad: pad.clone().upcast(),
            on_notes: Rc::new(RefCell::new(None)),
        });
        for b in [&min, &me.pill] {
            let w = Rc::downgrade(&me);
            b.connect_clicked(move |_| {
                if let Some(me) = w.upgrade() {
                    me.toggle();
                }
            });
        }
        me.place();
        me.redraw_list(true);
        me
    }

    /// What pressing a message does (Settings > Notifications and logs).
    pub fn set_on_notes(&self, f: impl Fn() + 'static) {
        *self.on_notes.borrow_mut() = Some(Rc::new(f));
    }

    /// Puts `w` with what is asked of the person: Home itself has no place
    /// for a message, it would move the tiles (owner 2026-12-25, ADR 0082).
    pub fn add_ask(&self, w: &impl IsA<gtk4::Widget>) {
        self.asks.append(w);
    }

    /// Puts `w` below that: what the window tells, which asks for nothing
    /// (it does not bring the window back where it is switched off).
    pub fn add_entry(&self, w: &impl IsA<gtk4::Widget>) {
        self.entries.append(w);
    }

    /// Something of [`Self::add_ask`] came or went.
    pub fn sync_asks(&self) {
        let mut any = false;
        let mut c = self.asks.first_child();
        while let Some(w) = c {
            any |= w.get_visible();
            c = w.next_sibling();
        }
        if self.asking.replace(any) != any {
            self.asks.set_visible(any);
            self.place();
        }
    }

    fn top(&self) -> Option<String> {
        self.drawn.borrow().first().map(|d| d.0.clone())
    }

    fn toggle(&self) {
        let (screen, scale) = self.placed.get();
        if !self.placement.borrow().on || status_view::room(screen, scale).tight {
            self.peek.set(!self.peek.get());
            self.place();
            return;
        }
        let top = self.top();
        self.news.borrow_mut().toggle(top.as_deref());
        self.redraw_list(true);
        self.place();
        if self.news.borrow().minimised {
            self.pill.grab_focus();
        }
    }

    /// Shows the window or the round button, and keeps Home's room free.
    fn place(&self) {
        let on = self.placement.borrow().on;
        let min = self.news.borrow().minimised;
        // Switched off, a warning or a question still has its button.
        let (warn, peek) = (self.warn.get(), self.peek.get());
        let needs = warn || self.asking.get();
        let (screen, scale) = self.placed.get();
        let room = status_view::room(screen, scale);
        let win = match (on, room.tight) {
            (true, true) => peek,
            (true, false) => !min,
            (false, _) => needs && peek,
        };
        let pill = (on || needs) && !win;
        self.win.set_visible(win);
        self.pill.set_visible(pill);
        if warn {
            self.pill_dot.add_css_class("warn");
        } else {
            self.pill_dot.remove_css_class("warn");
        }
        let top = self.top();
        let fresh = on && self.news.borrow().fresh(top.as_deref());
        self.pill_dot.set_visible(pill && (needs || fresh));
        let (start, end) = if on { (room.start, room.end) } else { (0, 0) };
        self.pad.set_margin_start(start);
        self.pad.set_margin_end(end);
    }

    /// Another text size or resolution, while it stands there (QA U06).
    fn resize(&self) {
        let now = (style::screen_size().0, style::scale());
        if self.placed.replace(now) == now {
            return;
        }
        self.win.set_width_request(style::px(WIDTH));
        let edge = style::px(EDGE);
        self.win.set_margin_start(edge);
        self.win.set_margin_top(edge);
        self.win.set_margin_bottom(edge);
        self.pill.set_margin_start(edge);
        self.pill.set_margin_bottom(edge);
        self.place();
    }

    /// alpd's state: what Settings chose, how things are (`says`: the words
    /// and, when there is more to say, a line), the running work and the
    /// numbers. `warn`: something needs a look.
    pub fn show_state(&self, w: &serde_json::Value, v: &HomeView, says: (&str, &str), warn: bool) {
        self.resize();
        let p = Placement::from_state(w);
        if *self.placement.borrow() != p {
            for (item, g) in &self.lines {
                g.set_visible(p.window.contains(item));
            }
            self.info.set_visible(!p.window.is_empty());
            *self.placement.borrow_mut() = p;
            self.place();
        }
        for (label, words) in [(&self.title, says.0), (&self.line, says.1)] {
            if label.label() != words {
                label.set_label(words);
            }
        }
        self.say_why();
        if self.warn.replace(warn) != warn {
            if warn {
                self.dot.add_css_class("warn");
            } else {
                self.dot.remove_css_class("warn");
                if !self.asking.get() {
                    self.peek.set(false);
                }
            }
            self.place();
        }
        let mut rows = alp_screen::work_view::rows(w, &self.texts);
        // Smart search has its own entry here.
        if alp_screen::search_view::home(w).is_some() {
            rows.retain(|r| !r.kind.starts_with("smart_search"));
        }
        self.work.show(&rows);
        self.temp.set(v.system.temperature_c);
        let disks = &v.info[2];
        let words = match disks.bar {
            Some(pct) => self
                .texts
                .fill("status.disk.v", &[("pct", &pct.to_string())]),
            None => disks
                .lines
                .first()
                .map(|l| l.text(&self.texts))
                .unwrap_or_default(),
        };
        if self.disk_value.label() != words {
            self.disk_value.set_label(&words);
        }
    }

    /// The message list changed (or a minute passed).
    pub fn show_msgs(&self, list: &[Msg], now: u64) {
        let rows: Vec<(String, String, String)> = status_view::latest(list)
            .into_iter()
            .map(|m| {
                let (key, n) = status_view::ago(now, m.time);
                let ago = self.texts.fill(key, &[("n", &n.to_string())]);
                (m.id.clone(), m.text.clone(), ago)
            })
            .collect();
        let top = rows.first().map(|r| r.0.clone());
        self.news.borrow_mut().update(top.as_deref());
        let changed = *self.drawn.borrow() != rows;
        if changed {
            *self.drawn.borrow_mut() = rows;
        }
        self.redraw_list(changed);
        self.say_why();
    }

    /// The line under the head, unless one of the messages says the same.
    fn say_why(&self) {
        let line = self.line.label();
        let said = self.drawn.borrow().iter().any(|(_, t, _)| *t == line);
        self.line.set_visible(!line.is_empty() && !said);
    }

    fn redraw_list(&self, changed: bool) {
        let top = self.top();
        let fresh = self.news.borrow().fresh(top.as_deref());
        self.place();
        if !changed && self.drawn_fresh.get() == fresh {
            return;
        }
        self.drawn_fresh.set(fresh);
        while let Some(c) = self.list.first_child() {
            self.list.remove(&c);
        }
        let drawn = self.drawn.borrow();
        if drawn.is_empty() {
            let l = style::text(&self.texts.t("status.none"), &["status-sub"], false);
            l.set_xalign(0.0);
            self.list.append(&l);
            return;
        }
        for (i, (id, text, sub)) in drawn.iter().enumerate() {
            let row = gtk4::Box::builder().spacing(style::px(6)).build();
            let mark: gtk4::Widget = if id == HOT_ID {
                let b = style::glyph(alp_screen::model::HEAT_ICON, Tone::Warn, 20);
                b.set_valign(gtk4::Align::Start);
                b.upcast()
            } else if i == 0 && fresh {
                gtk4::Box::builder()
                    .css_classes(["green-dot"])
                    .valign(gtk4::Align::Start)
                    .margin_top(style::px(2))
                    .build()
                    .upcast()
            } else {
                let b = style::glyph("alp:bell", Tone::Warn, 14);
                b.add_css_class("status-bell");
                b.set_valign(gtk4::Align::Start);
                b.upcast()
            };
            row.append(&mark);
            let words = gtk4::Box::builder()
                .orientation(gtk4::Orientation::Vertical)
                .build();
            let t = style::text(text, &["heading"], false);
            t.set_xalign(0.0);
            t.set_max_width_chars(12);
            t.set_lines(3);
            t.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            words.append(&t);
            let s = style::text(sub, &["status-sub"], false);
            s.set_xalign(0.0);
            s.set_max_width_chars(12);
            words.append(&s);
            row.append(&words);
            let b = gtk4::Button::builder()
                .child(&row)
                .css_classes(["status-item", "flat"])
                .build();
            style::say(&b, &format!("{text}, {sub}"));
            let hook = self.on_notes.clone();
            b.connect_clicked(move |_| {
                let f = hook.borrow().clone();
                if let Some(f) = f {
                    f();
                }
            });
            self.list.append(&b);
        }
    }
}
