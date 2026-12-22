// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Notifications and logs (plan 0.3 S17, demo 0.28
//! `notifications25`): the page drawn from [`alp_screen::notes_view`] over
//! the screen's message list. Category buttons with their counts, a search
//! box, Show or Hide history, Clear, and the rows grouped by day. The
//! activity log window stays one click away ("View log history").
//!
//! The buttons and the search box are made once (typing never loses the
//! keyboard); only the counts and the list are drawn again.

use std::cell::RefCell;
use std::rc::Rc;

use alp_screen::msgkind::kind_of;
use alp_screen::notes_view::{Category, Query, notes_view};
use gtk4::prelude::*;

use crate::Msg;
use crate::dialogs::Ctx;
use crate::style;
use crate::welcome::at;

pub mod logsave;

pub struct NotesPage {
    ctx: Ctx,
    pub root: gtk4::Box,
    cats: Vec<(Category, gtk4::ToggleButton)>,
    history: gtk4::Button,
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

impl NotesPage {
    pub fn new(ctx: &Ctx) -> Rc<Self> {
        let root = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(12))
            .build();
        let bar = gtk4::FlowBox::builder()
            .selection_mode(gtk4::SelectionMode::None)
            .column_spacing(style::px(6) as u32)
            .row_spacing(style::px(6) as u32)
            .max_children_per_line(5)
            .build();
        let mut cats = Vec::new();
        let mut first: Option<gtk4::ToggleButton> = None;
        for c in Category::ALL {
            let b = gtk4::ToggleButton::builder()
                .label(ctx.t(c.label_key()))
                .css_classes(["pill"])
                .build();
            match &first {
                Some(f) => b.set_group(Some(f)),
                None => {
                    b.set_active(true);
                    first = Some(b.clone());
                }
            }
            bar.insert(&b, -1);
            cats.push((c, b));
        }
        root.append(&bar);
        let search = gtk4::SearchEntry::builder()
            .placeholder_text(ctx.t("notes3.search"))
            .hexpand(true)
            .build();
        root.append(&search);
        let acts = gtk4::Box::builder().build();
        style::wrap(&acts, 8);
        let history = gtk4::Button::builder()
            .label(ctx.t("notes3.history.hide"))
            .css_classes(["pill"])
            .build();
        let clear = gtk4::Button::builder()
            .label(ctx.t("notes3.clear"))
            .css_classes(["pill"])
            .build();
        let log = gtk4::Button::builder()
            .label(ctx.t("notes3.history.view"))
            .css_classes(["pill", "flat"])
            .build();
        let (save, saved) = logsave::button(ctx);
        acts.append(&history);
        acts.append(&clear);
        acts.append(&save);
        acts.append(&gtk4::Box::builder().hexpand(true).build());
        acts.append(&log);
        root.append(&acts);
        root.append(&saved);
        let heading = style::text(&ctx.t("notes3.history.heading"), &["heading"], false);
        heading.set_visible(false);
        root.append(&heading);
        let list = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(12))
            .build();
        root.append(&list);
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
        for (c, b) in &me.cats {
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
        });
        let m = me.clone();
        me.history.connect_clicked(move |_| {
            let on = !m.q.borrow().history;
            m.q.borrow_mut().history = on;
            m.draw();
        });
        let m = me.clone();
        me.clear.connect_clicked(move |_| {
            m.q.borrow_mut().cleared_at = Some(now());
            m.draw();
        });
        let tx = ctx.tx.clone();
        log.connect_clicked(move |_| {
            let _ = tx.send(Msg::OpenLog);
        });
        me.draw();
        me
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
        let offset = at(t as i64, zone.as_deref()).map_or(0, |d| d.utc_offset().as_seconds());
        let list = self.ctx.errs.borrow().list.clone();
        let q = self.q.borrow().clone();
        let v = notes_view(&list, &q, t, offset);
        for (c, b) in &self.cats {
            let n = v.counts.iter().find(|(x, _)| x == c).map_or(0, |(_, n)| *n);
            b.set_label(&format!("{} ({n})", self.ctx.t(c.label_key())));
        }
        self.history.set_label(&self.ctx.t(if q.history {
            "notes3.history.hide"
        } else {
            "notes3.history.show"
        }));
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
            let (key, date) = g.day.key_or_date();
            let title = date.map_or_else(|| self.ctx.t(key), str::to_string);
            self.list.append(&style::text(&title, &["heading"], false));
            let lb = gtk4::ListBox::builder()
                .css_classes(["boxed-list"])
                .selection_mode(gtk4::SelectionMode::None)
                .build();
            for m in &g.rows {
                let kind = kind_of(m);
                let img = gtk4::Image::from_icon_name(kind.icon_name());
                img.add_css_class(kind.css_class());
                let time = at(m.time as i64, zone.as_deref())
                    .and_then(|d| d.format("%H:%M").ok())
                    .unwrap_or_default();
                let tl = gtk4::Label::new(Some(&time));
                tl.add_css_class("dim-label");
                let text = gtk4::Label::builder()
                    .label(&m.text)
                    .wrap(true)
                    .xalign(0.0)
                    .hexpand(true)
                    .build();
                let row = gtk4::Box::builder()
                    .spacing(style::px(10))
                    .margin_top(style::px(8))
                    .margin_bottom(style::px(8))
                    .margin_start(style::px(10))
                    .margin_end(style::px(10))
                    .build();
                row.append(&img);
                row.append(&tl);
                row.append(&text);
                lb.append(&row);
            }
            self.list.append(&lb);
        }
    }
}
