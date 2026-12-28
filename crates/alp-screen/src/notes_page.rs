// SPDX-License-Identifier: AGPL-3.0-or-later
//! Notifications and logs (plan 0.3 S17, demo 0.28 `notifications25`): a
//! page of its own behind the bell, drawn from [`alp_screen::notes_view`]
//! over the screen's message list. Category buttons with their counts, a
//! search box, Show or Hide history, Clear, and the rows grouped by day.
//! Settings > Notifications and logs leads here and to the log history.
//!
//! The buttons and the search box are made once (typing never loses the
//! keyboard); only the counts and the list are drawn again.

use std::cell::RefCell;
use std::rc::Rc;

use alp_screen::msgkind::{Kind, kind_of};
use alp_screen::notes_view::{Category, Query, category, notes_view};
use alp_screen::set::Msg;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

use crate::dialogs::Ctx;
use crate::style::{self, Tone};
use crate::welcome::at;

pub mod logsave;

/// The page's name in the window's stack.
pub const PAGE: &str = "notes";

pub struct NotesPage {
    ctx: Ctx,
    /// The Settings tab: the way to the page and to the log.
    pub root: gtk4::Box,
    cats: Vec<(Category, gtk4::ToggleButton, gtk4::Label)>,
    history: gtk4::DropDown,
    clear: gtk4::Button,
    heading: gtk4::Label,
    list: gtk4::Box,
    q: RefCell<Query>,
    zone: RefCell<Option<String>>,
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn col(space: i32) -> gtk4::Box {
    gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(style::px(space))
        .build()
}

/// A drawing and words in a small button.
fn small(ctx: &Ctx, icon: &str, key: &str) -> gtk4::Button {
    let b = style::button(icon, &ctx.t(key), &["pill", "small-btn"]);
    b.set_valign(gtk4::Align::Center);
    b
}

/// A row's drawing and colour, as in the demo: what it is about, or how bad
/// it is.
pub fn mark(m: &Msg) -> (&'static str, Tone) {
    match (kind_of(m), category(m)) {
        (Kind::Error, _) => ("alp:warn", Tone::Bad),
        (Kind::Change | Kind::Approve, _) | (_, Category::Alerts) => ("alp:warn", Tone::Warn),
        (_, Category::Network) => ("alp:wifi", Tone::Ok),
        (_, Category::Access) => ("alp:lockC", Tone::Blue),
        _ => ("alp:check", Tone::Ok),
    }
}

/// The drawing on its tile.
pub fn tile(m: &Msg) -> gtk4::Image {
    let (icon, tone) = mark(m);
    let i = style::chip(icon, tone, 20);
    i.add_css_class("in-words");
    i.set_valign(gtk4::Align::Center);
    i
}

impl NotesPage {
    pub fn new(ctx: &Ctx) -> Rc<Self> {
        let go_log = |b: &gtk4::Button| {
            let tx = ctx.tx.clone();
            b.connect_clicked(move |_| {
                let _ = tx.send(crate::Msg::OpenLog);
            });
        };
        // The Settings tab.
        let root = col(10);
        let log = small(ctx, "", "notes3.history.view");
        log.set_halign(gtk4::Align::Center);
        go_log(&log);
        root.append(&log);
        let row = adw::ActionRow::builder()
            .title(ctx.t("notes3.open"))
            .build();
        row.add_prefix(&style::chip("alp:bell", Tone::Blue, 22));
        let open = style::button("", &ctx.t("disk.actions.go"), &[]);
        open.set_valign(gtk4::Align::Center);
        row.add_suffix(&open);
        row.set_activatable_widget(Some(&open));
        root.append(&crate::import_page::boxed(&[row.upcast_ref()]));

        // The page.
        let body = col(12);
        body.add_css_class("notes-page");
        let head = gtk4::Box::builder().spacing(style::px(9)).build();
        let title = style::text(&ctx.t("notes3.title"), &["title-notes"], false);
        title.set_hexpand(true);
        head.append(&title);
        let log = small(ctx, "alp:clock", "notes3.history.view");
        go_log(&log);
        head.append(&log);
        body.append(&head);
        let tools = gtk4::Box::builder().spacing(style::px(9)).build();
        let search = gtk4::SearchEntry::builder()
            .placeholder_text(ctx.t("notes3.search"))
            .hexpand(true)
            .css_classes(["notes-search"])
            .build();
        style::name(&search, &ctx.t("notes3.search"));
        tools.append(&search);
        let history = gtk4::DropDown::from_strings(&[
            &ctx.t("notes3.history.show"),
            &ctx.t("notes3.history.hide"),
        ]);
        history.set_valign(gtk4::Align::Center);
        style::name(&history, &ctx.t("notes3.history.heading"));
        let choice = gtk4::Box::builder().css_classes(["files-tools"]).build();
        choice.append(&history);
        tools.append(&choice);
        body.append(&tools);
        let nav = gtk4::Box::builder().spacing(style::px(9)).build();
        style::wrap(&nav, 9);
        let mut cats = Vec::new();
        let mut first: Option<gtk4::ToggleButton> = None;
        for c in Category::ALL {
            let inside = gtk4::Box::builder().spacing(style::px(5)).build();
            let i = style::glyph(c.icon(), Tone::Warn, 17);
            if c != Category::Alerts {
                i.add_css_class("in-words");
            }
            inside.append(&i);
            inside.append(&gtk4::Label::new(Some(&ctx.t(c.label_key()))));
            let n = gtk4::Label::builder().css_classes(["count"]).build();
            inside.append(&n);
            let b = gtk4::ToggleButton::builder()
                .child(&inside)
                .css_classes(["pill", "small-btn"])
                .build();
            match &first {
                Some(f) => b.set_group(Some(f)),
                None => {
                    b.set_active(true);
                    first = Some(b.clone());
                }
            }
            nav.append(&b);
            cats.push((c, b, n));
        }
        body.append(&nav);
        let (save, saved) = logsave::button(ctx);
        body.append(&saved);
        let heading = style::text(&ctx.t("notes3.history.heading"), &["heading"], false);
        heading.set_visible(false);
        body.append(&heading);
        let list = col(8);
        let events = style::scroll(&list);
        events.set_vexpand(true);
        body.append(&events);
        let clear = style::button("alp:check", &ctx.t("notes3.clear"), &["pill"]);
        let done = style::button(
            "go-next-symbolic",
            &ctx.t("common.done"),
            &["suggested-action", "pill"],
        );
        let foot = gtk4::Box::builder()
            .spacing(style::px(12))
            .halign(gtk4::Align::End)
            .build();
        for b in [&clear, &save, &done] {
            b.set_valign(gtk4::Align::Center);
            foot.append(b);
        }
        let page = col(0);
        style::edge(&body, 1282);
        body.set_margin_top(style::px(16));
        body.set_margin_bottom(style::px(10));
        page.append(&body);
        page.append(&style::foot_bar(foot.upcast_ref()));
        ctx.stack.add_named(&page, Some(PAGE));

        let me = Rc::new(NotesPage {
            ctx: ctx.clone(),
            root,
            cats,
            history,
            clear,
            heading,
            list,
            q: RefCell::new(Query::default()),
            zone: RefCell::new(None),
        });
        let m = me.clone();
        open.connect_clicked(move |_| m.open());
        let stack = ctx.stack.clone();
        done.connect_clicked(move |_| stack.set_visible_child_name("home"));
        for (c, b, _) in &me.cats {
            let (m, c) = (me.clone(), *c);
            b.connect_toggled(move |b| {
                if b.is_active() && m.q.borrow().category != c {
                    m.q.borrow_mut().category = c;
                    m.draw();
                }
            });
        }
        let m = me.clone();
        search.connect_search_changed(move |e| {
            m.q.borrow_mut().search = e.text().to_string();
            m.draw();
            events.vadjustment().set_value(0.0);
        });
        let m = me.clone();
        me.history.connect_selected_notify(move |d| {
            m.q.borrow_mut().history = d.selected() == 0;
            m.draw();
        });
        let m = me.clone();
        me.clear.connect_clicked(move |_| {
            m.q.borrow_mut().cleared_at = Some(now());
            m.draw();
        });
        me.draw();
        me
    }

    /// Shows the page (the bell, and the row in Settings).
    pub fn open(&self) {
        // Read now: the bell's dot goes.
        self.ctx.errs.borrow_mut().mark_seen(now());
        let _ = self.ctx.tx.send(crate::Msg::ErrorsChanged);
        self.ctx.stack.set_visible_child_name(PAGE);
    }

    /// The computer's time zone (the day groups and the times use it).
    pub fn set_zone(self: &Rc<Self>, zone: Option<String>) {
        if *self.zone.borrow() != zone {
            *self.zone.borrow_mut() = zone;
            self.draw();
        }
    }

    /// The message list changed.
    pub fn changed(self: &Rc<Self>) {
        self.draw();
    }

    fn draw(self: &Rc<Self>) {
        let t = now();
        let zone = self.zone.borrow().clone();
        let offset =
            |t: u64| at(t as i64, zone.as_deref()).map_or(0, |d| d.utc_offset().as_seconds());
        let list = self.ctx.errs.borrow().list.clone();
        let q = self.q.borrow().clone();
        let v = notes_view(&list, &q, t, &offset);
        for (c, _, count) in &self.cats {
            let n = v.counts.iter().find(|(x, _)| x == c).map_or(0, |(_, n)| *n);
            count.set_label(&n.to_string());
        }
        self.clear.set_visible(v.can_clear);
        self.heading.set_visible(v.history_heading);
        while let Some(c) = self.list.first_child() {
            self.list.remove(&c);
        }
        if let Some(key) = v.empty_key {
            self.list
                .append(&style::text(&self.ctx.t(key), &["dim-label"], false));
            return;
        }
        for g in &v.groups {
            let title = match g.day.key_or_date() {
                (key, Some(n)) if !key.is_empty() => self.ctx.texts.fill(key, &[("n", n)]),
                (_, Some(date)) => date.to_string(),
                (key, None) => self.ctx.t(key),
            };
            let head = gtk4::Box::builder()
                .spacing(style::px(9))
                .css_classes(["notes-day"])
                .build();
            head.append(&gtk4::Label::new(Some(&title)));
            head.append(
                &gtk4::Label::builder()
                    .label(g.rows.len().to_string())
                    .css_classes(["count"])
                    .build(),
            );
            let lb = gtk4::ListBox::builder()
                .css_classes(["notes-list"])
                .selection_mode(gtk4::SelectionMode::None)
                .build();
            for m in &g.rows {
                let time = at(m.time as i64, zone.as_deref())
                    .and_then(|d| d.format("%H:%M").ok())
                    .unwrap_or_default();
                let words = col(3);
                words.set_hexpand(true);
                words.set_valign(gtk4::Align::Center);
                words.append(&style::text(&m.text, &["row-title"], false));
                if let Some(code) = m.code.as_deref().filter(|c| !c.is_empty()) {
                    words.append(&style::text(code, &["note-small"], false));
                }
                let end = |words: &str, width: i32, right: bool| {
                    gtk4::Label::builder()
                        .label(words)
                        .xalign(if right { 1.0 } else { 0.0 })
                        .width_request(style::px(width))
                        .css_classes(["note-small"])
                        .build()
                };
                let row = gtk4::Box::builder().spacing(style::px(14)).build();
                row.append(&tile(m));
                row.append(&words);
                row.append(&end(&self.ctx.t(category(m).label_key()), 112, false));
                row.append(&end(&time, 128, true));
                lb.append(&row);
            }
            let day = col(0);
            day.append(&head);
            day.append(&lb);
            self.list.append(&day);
        }
    }
}
