// SPDX-License-Identifier: AGPL-3.0-or-later
//! "Log history" (demo 0.28 `history24`): every message of this screen,
//! newest first, on a page of its own, with Save log to USB.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use alp_screen::msgkind::{FILTERS, Filter, log_rows};
use alp_screen::notes_view::category;
use alp_screen::set::Msg;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

use crate::dialogs::Ctx;
use crate::notes_page::{logsave, tile};
use crate::style;
use crate::welcome::at;

/// The page's name in the window's stack.
const PAGE: &str = "log";

pub struct MsgLogUi {
    ctx: Ctx,
    list: gtk4::Box,
    filter: Cell<Filter>,
    zone: RefCell<Option<String>>,
    /// Where Back leads.
    from: RefCell<String>,
}

impl MsgLogUi {
    pub fn new(ctx: &Ctx) -> Rc<Self> {
        let col = |space: i32| {
            gtk4::Box::builder()
                .orientation(gtk4::Orientation::Vertical)
                .spacing(style::px(space))
                .build()
        };
        let body = col(12);
        body.append(&style::text(&ctx.t("msg.log.title"), &["title-set"], false));
        let line = gtk4::Box::builder().spacing(style::px(8)).build();
        style::wrap(&line, 8);
        let (save, saved) = logsave::button(ctx);
        save.add_css_class("small-btn");
        let mut toggles = Vec::new();
        for f in FILTERS {
            let b = gtk4::ToggleButton::builder()
                .label(ctx.t(f.text_key()))
                .css_classes(["pill", "small-btn"])
                .build();
            if let Some((_, first)) = toggles.first() {
                b.set_group(Some(first));
            } else {
                b.set_active(true);
            }
            line.append(&b);
            toggles.push((f, b));
        }
        line.append(&save);
        body.append(&line);
        body.append(&saved);
        let list = col(8);
        let sc = style::scroll(&list);
        sc.set_vexpand(true);
        body.append(&sc);
        let back = gtk4::Button::builder()
            .label(ctx.t("common.back"))
            .css_classes(["pill", "way-back"])
            .halign(gtk4::Align::End)
            .build();
        let page = col(0);
        style::edge(&body, 960);
        body.set_margin_top(style::px(18));
        body.set_margin_bottom(style::px(10));
        page.append(&body);
        page.append(&style::foot_bar(back.upcast_ref()));
        ctx.stack.add_named(&page, Some(PAGE));
        let me = Rc::new(Self {
            ctx: ctx.clone(),
            list,
            filter: Cell::new(Filter::All),
            zone: RefCell::new(None),
            from: RefCell::new("home".into()),
        });
        for (f, b) in toggles {
            let me = me.clone();
            b.connect_toggled(move |b| {
                if b.is_active() && me.filter.replace(f) != f {
                    me.draw();
                }
            });
        }
        let m = me.clone();
        back.connect_clicked(move |_| {
            let from = m.from.borrow().clone();
            m.ctx.stack.set_visible_child_name(&from);
        });
        me
    }

    /// The time zone of the dates and times.
    pub fn set_zone(&self, zone: Option<String>) {
        if *self.zone.borrow() != zone {
            *self.zone.borrow_mut() = zone;
            self.changed();
        }
    }

    /// Shows the page; Back leads to the page that was open.
    pub fn open(&self, stack: &gtk4::Stack) {
        let now = stack.visible_child_name().unwrap_or_default();
        if now != PAGE {
            *self.from.borrow_mut() = now.to_string();
        }
        self.draw();
        stack.set_visible_child_name(PAGE);
    }

    /// The message list changed.
    pub fn changed(&self) {
        if self.ctx.stack.visible_child_name().as_deref() == Some(PAGE) {
            self.draw();
        }
    }

    fn draw(&self) {
        while let Some(c) = self.list.first_child() {
            self.list.remove(&c);
        }
        let list: Vec<Msg> = self.ctx.errs.borrow().list.clone();
        let rows = log_rows(&list, self.filter.get());
        if rows.is_empty() {
            self.list.append(&style::text(
                &self.ctx.t("errs.none"),
                &["dim-label"],
                false,
            ));
            return;
        }
        let zone = self.zone.borrow().clone();
        let lb = gtk4::ListBox::builder()
            .css_classes(["boxed-list"])
            .selection_mode(gtk4::SelectionMode::None)
            .build();
        for m in rows {
            let time = at(m.time as i64, zone.as_deref())
                .and_then(|dt| dt.format("%Y-%m-%d · %H:%M").ok())
                .unwrap_or_default();
            let sub = match m.code.as_deref().filter(|c| !c.is_empty()) {
                Some(code) => format!("{time} · {code}"),
                None => time.to_string(),
            };
            let row = adw::ActionRow::builder()
                .use_markup(false)
                .title(&m.text)
                .title_lines(4)
                .subtitle(sub)
                .build();
            row.add_prefix(&tile(m));
            let words = self.ctx.t(category(m).label_key());
            row.add_suffix(&style::pill("", &words, style::Tone::Blue).root);
            lb.append(&row);
        }
        self.list.append(&lb);
    }
}
