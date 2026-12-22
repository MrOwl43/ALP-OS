// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Backup Disk: what the archive's disks say about themselves
//! (demo 0.28; ADR 0059), one table for each. Read when the page opens and
//! once a minute while it is open.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use alp_screen::diskfacts;
use alp_screen::set::{self, DiskItem};
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

use crate::dialogs::Ctx;
use crate::style::{self, Tone};

pub struct DiskHealth {
    ctx: Ctx,
    pub group: adw::PreferencesGroup,
    tables: gtk4::Box,
    shown: RefCell<Vec<DiskItem>>,
    asked: Cell<bool>,
}

/// "Good", "Showing wear" or "Failing", with its colour.
pub fn chip(ctx: &Ctx, health: Option<&str>) -> Option<gtk4::Label> {
    let (key, tone) = match health? {
        "healthy" => ("health.ok", Tone::Ok),
        "wear" => ("disks.health.wear", Tone::Warn),
        "failing" => ("disks.health.failing", Tone::Bad),
        _ => return None,
    };
    let l = gtk4::Label::builder()
        .label(ctx.t(key))
        .css_classes(["pill-chip"])
        .halign(gtk4::Align::Start)
        .build();
    tone.apply(&l);
    Some(l)
}

impl DiskHealth {
    pub fn new(ctx: &Ctx) -> Rc<Self> {
        let tables = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(12))
            .build();
        let group = adw::PreferencesGroup::builder()
            .title(ctx.t("dh.title"))
            .visible(false)
            .build();
        group.add(&tables);
        let u = Rc::new(DiskHealth {
            ctx: ctx.clone(),
            group,
            tables,
            shown: RefCell::new(Vec::new()),
            asked: Cell::new(false),
        });
        let weak = Rc::downgrade(&u);
        glib::timeout_add_seconds_local(60, move || {
            let Some(u) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if u.group.is_mapped() {
                u.load();
            }
            glib::ControlFlow::Continue
        });
        u
    }

    /// Follows the page: hidden groups are never mapped, so the page says
    /// when it opens.
    pub fn follow(self: &Rc<Self>, page: &adw::PreferencesPage) {
        let u = self.clone();
        page.connect_map(move |_| u.load());
    }

    fn load(self: &Rc<Self>) {
        if self.asked.replace(true) {
            return;
        }
        let u = self.clone();
        self.ctx.run(
            |c| c.get("live/disks"),
            move |r| {
                u.asked.set(false);
                // No answer: the page's other parts say what is wrong.
                if let Ok(v) = r {
                    let mut d = set::disks(&v);
                    d.retain(|d| d.role == "backup");
                    u.show(d);
                }
            },
        );
    }

    fn show(&self, disks: Vec<DiskItem>) {
        if *self.shown.borrow() == disks {
            return;
        }
        self.group.set_visible(!disks.is_empty());
        while let Some(c) = self.tables.first_child() {
            self.tables.remove(&c);
        }
        let named = disks.len() > 1;
        for d in &disks {
            self.tables.append(&self.table(d, named));
        }
        *self.shown.borrow_mut() = disks;
    }

    fn table(&self, d: &DiskItem, named: bool) -> gtk4::Box {
        let ctx = &self.ctx;
        let card = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(8))
            .build();
        // The look of the page's other rows.
        let list = gtk4::ListBox::builder()
            .css_classes(["boxed-list"])
            .selection_mode(gtk4::SelectionMode::None)
            .build();
        card.append(&list);
        let inner = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(8))
            .margin_top(style::px(14))
            .margin_bottom(style::px(14))
            .margin_start(style::px(16))
            .margin_end(style::px(16))
            .build();
        list.append(
            &gtk4::ListBoxRow::builder()
                .child(&inner)
                .activatable(false)
                .focusable(false)
                .build(),
        );
        if named {
            inner.append(&style::text(&d.title(), &["heading"], false));
        }
        let grid = gtk4::Grid::builder()
            .row_spacing(style::px(8))
            .column_spacing(style::px(24))
            .build();
        let mut y = 0;
        let mut put = |name: &str, value: &gtk4::Widget| {
            let n = style::text(name, &["dim-label"], false);
            n.set_valign(gtk4::Align::Start);
            n.set_width_request(style::px(170));
            grid.attach(&n, 0, y, 1, 1);
            value.set_hexpand(true);
            grid.attach(value, 1, y, 1, 1);
            y += 1;
        };
        if let Some(c) = chip(ctx, d.health.as_deref()) {
            put(&ctx.t("disks.health"), c.upcast_ref());
        }
        for (name, value) in diskfacts::table(&ctx.texts, d) {
            put(&name, style::text(&value, &[], false).upcast_ref());
        }
        if y > 0 {
            inner.append(&grid);
        }
        if let Some(n) = diskfacts::note(&ctx.texts, d) {
            inner.append(&style::text(&n, &["dim-label"], false));
        }
        card
    }
}
