// SPDX-License-Identifier: AGPL-3.0-or-later
//! The lines of running work in the status window of Home, drawn from
//! [`alp_screen::work_view`], and their switch in Settings > Display
//! (ADR 0061).
//!
//! Lines change in place; they are built again only when other work is on
//! the list, so an answer every two seconds does not make them jump.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use alp_screen::i18n::Texts;
use alp_screen::work_view::{self, Look, Row};
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};

use crate::dialogs::Ctx;
use crate::style::{self, Tone};

struct Line {
    kind: String,
    look: Cell<Look>,
    root: gtk4::Box,
    mark: gtk4::CenterBox,
    text: gtk4::Label,
    note: gtk4::Label,
    progress: gtk4::Box,
    bar: gtk4::LevelBar,
    percent: gtk4::Label,
}

/// "Running now" with a line for each work; hidden when nothing runs.
pub struct WorkLines {
    pub root: gtk4::Box,
    list: gtk4::Box,
    /// The screen's text size the lines were built for.
    scale: Cell<f64>,
    lines: RefCell<Vec<Line>>,
}

/// "Show what is running" for Settings > Display.
pub struct Switch {
    pub row: adw::SwitchRow,
    /// The row is being set from the state, not by the person.
    quiet: Cell<bool>,
    /// The last press, and how many are not answered.
    asked: Cell<u32>,
    waits: Cell<u32>,
}

impl Switch {
    pub fn new(ctx: &Ctx) -> Rc<Self> {
        let row = adw::SwitchRow::builder()
            .title(ctx.t("work.set"))
            .subtitle(ctx.t("work.set.d"))
            .build();
        row.add_prefix(&style::chip("alp:list", Tone::Blue, 20));
        let me = Rc::new(Switch {
            row,
            quiet: Cell::new(false),
            asked: Cell::new(0),
            waits: Cell::new(0),
        });
        let (s, ctx) = (Rc::downgrade(&me), ctx.clone());
        me.row.connect_active_notify(move |r| {
            let Some(s) = s.upgrade().filter(|s| !s.quiet.get()) else {
                return;
            };
            let (on, c) = (r.is_active(), ctx.clone());
            let my = s.asked.get() + 1;
            s.asked.set(my);
            s.waits.set(s.waits.get() + 1);
            ctx.post("live/prefs", json!({ "work_panel": on }), move |res| {
                s.waits.set(s.waits.get() - 1);
                match res {
                    Ok(_) => c.note.set(""),
                    Err(e) => {
                        // Pressed again since: that press counts.
                        if s.asked.get() == my {
                            s.set(!on);
                        }
                        c.fail(&e);
                    }
                }
                c.refresh();
            });
        });
        me
    }

    fn set(&self, on: bool) {
        self.quiet.set(true);
        self.row.set_active(on);
        self.quiet.set(false);
    }

    /// As alpd keeps it.
    pub fn show(&self, w: &Value) {
        let on = work_view::on(w);
        if self.waits.get() == 0 && self.row.is_active() != on {
            self.set(on);
        }
    }
}

fn mark(look: Look) -> gtk4::Widget {
    let (icon, tone) = match look {
        Look::Working => {
            let s = gtk4::Spinner::builder().spinning(true).build();
            s.set_size_request(style::px(14), style::px(14));
            // The words beside it say it.
            s.set_accessible_role(gtk4::AccessibleRole::Presentation);
            return s.upcast();
        }
        Look::Waiting => ("alp:clock", Tone::Blue),
        Look::Done => ("alp:check", Tone::Ok),
        Look::Stopped => ("alp:info", Tone::Blue),
        Look::Failed => ("alp:warn", Tone::Warn),
    };
    style::glyph(icon, tone, 14).upcast()
}

impl Line {
    fn new(r: &Row) -> Self {
        let root = gtk4::Box::builder()
            .spacing(style::px(6))
            .css_classes(["status-work"])
            .accessible_role(gtk4::AccessibleRole::Group)
            .build();
        let mark = gtk4::CenterBox::builder()
            .valign(gtk4::Align::Start)
            .width_request(style::px(16))
            .build();
        let words = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(2))
            .hexpand(true)
            .build();
        // As wide as the messages under them.
        let text = style::text("", &["heading"], false);
        text.set_max_width_chars(12);
        let note = style::text("", &["status-sub"], false);
        note.set_max_width_chars(12);
        let bar = gtk4::LevelBar::builder()
            .min_value(0.0)
            .max_value(100.0)
            .valign(gtk4::Align::Center)
            .hexpand(true)
            .build();
        let percent = gtk4::Label::builder()
            .css_classes(["status-sub", "numeric"])
            .width_chars(4)
            .xalign(1.0)
            .build();
        let progress = gtk4::Box::builder().spacing(style::px(4)).build();
        progress.append(&bar);
        progress.append(&percent);
        words.append(&text);
        words.append(&progress);
        words.append(&note);
        root.append(&mark);
        root.append(&words);
        let l = Line {
            kind: r.kind.clone(),
            look: Cell::new(r.look),
            root,
            mark,
            text,
            note,
            progress,
            bar,
            percent,
        };
        l.mark.set_center_widget(Some(&self::mark(r.look)));
        l.set(r);
        l
    }

    fn set(&self, r: &Row) {
        if self.look.replace(r.look) != r.look {
            self.mark.set_center_widget(Some(&mark(r.look)));
        }
        self.text.set_label(&r.text);
        self.note.set_label(r.note.as_deref().unwrap_or_default());
        self.note.set_visible(r.note.is_some());
        self.progress.set_visible(r.percent.is_some());
        if let Some(p) = r.percent {
            self.bar.set_value(f64::from(p));
            self.percent.set_label(&format!("{p}%"));
        }
        self.root
            .update_property(&[gtk4::accessible::Property::Label(&r.spoken())]);
    }
}

impl WorkLines {
    pub fn new(texts: &Texts) -> Self {
        let column = |gap: i32| {
            gtk4::Box::builder()
                .orientation(gtk4::Orientation::Vertical)
                .spacing(style::px(gap))
                .build()
        };
        let root = column(4);
        root.set_css_classes(&["status-running"]);
        root.set_visible(false);
        let title = style::text(&texts.t("work.title"), &["status-key"], false);
        let list = column(8);
        root.append(&title);
        root.append(&list);
        WorkLines {
            root,
            list,
            scale: Cell::new(style::scale()),
            lines: RefCell::new(Vec::new()),
        }
    }

    pub fn show(&self, rows: &[Row]) {
        self.root.set_visible(!rows.is_empty());
        let mut lines = self.lines.borrow_mut();
        let scale = style::scale();
        let same = self.scale.replace(scale) == scale
            && lines.len() == rows.len()
            && lines.iter().zip(rows).all(|(l, r)| l.kind == r.kind);
        if same {
            for (l, r) in lines.iter().zip(rows) {
                l.set(r);
            }
            return;
        }
        while let Some(c) = self.list.first_child() {
            self.list.remove(&c);
        }
        *lines = rows.iter().map(Line::new).collect();
        for l in lines.iter() {
            self.list.append(&l.root);
        }
    }
}
