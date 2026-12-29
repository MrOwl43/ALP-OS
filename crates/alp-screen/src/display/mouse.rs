// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > System > Mouse and touchpad (demo 0.36): "Reverse scroll
//! direction", which is alpd's `natural_scrolling` (it was "Natural
//! scrolling" on Display; for the whole screen, ADR 0074), and a box to try
//! it in.

use std::cell::Cell;
use std::rc::Rc;

use alp_screen::set::DisplayPrefs;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};

use crate::dialogs::Ctx;
use crate::style::{self, Tone};

/// Lines in the "Try it" box (demo: 14).
const LINES: u32 = 14;

pub struct MouseUi {
    ctx: Ctx,
    pub page: adw::PreferencesPage,
    reverse: adw::SwitchRow,
    quiet: Cell<bool>,
}

impl MouseUi {
    pub fn new(ctx: &Ctx) -> Rc<Self> {
        let page = adw::PreferencesPage::new();
        page.set_vexpand(true);
        let g = adw::PreferencesGroup::new();
        let reverse = adw::SwitchRow::builder()
            .title(ctx.t("mouse.reverse"))
            .subtitle(ctx.t("mouse.reverse.d"))
            .active(true)
            .build();
        reverse.add_prefix(&style::chip("alp:pc", Tone::Teal, 20));
        style::row_more(&reverse);
        g.add(&reverse);
        page.add(&g);

        let try_it = adw::PreferencesGroup::builder()
            .title(ctx.t("mouse.try"))
            .build();
        let lines = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .margin_top(style::px(6))
            .margin_bottom(style::px(6))
            .build();
        for n in 1..=LINES {
            let key = match n {
                1 => "mouse.top",
                LINES => "mouse.bottom",
                _ => "mouse.line",
            };
            let l = style::text(&ctx.fill(key, &[("n", &n.to_string())]), &[], false);
            l.set_xalign(0.0);
            lines.append(&l);
        }
        let scroll = gtk4::ScrolledWindow::builder()
            .child(&lines)
            .height_request(style::px(130))
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .css_classes(["scroll-try"])
            .focusable(true)
            .build();
        style::say(&scroll, &ctx.t("mouse.area"));
        try_it.add(&scroll);
        let hint = style::text(&ctx.t("mouse.hint"), &["dim-label"], false);
        hint.set_xalign(0.0);
        hint.set_margin_top(style::px(8));
        try_it.add(&hint);
        page.add(&try_it);

        let me = Rc::new(MouseUi {
            ctx: ctx.clone(),
            page,
            reverse,
            quiet: Cell::new(false),
        });
        let u = me.clone();
        me.reverse.connect_active_notify(move |r| {
            if u.quiet.get() {
                return;
            }
            let (u2, r2) = (u.clone(), r.clone());
            u.ctx.post(
                "live/prefs",
                json!({"natural_scrolling": r.is_active()}),
                move |res| match res {
                    Ok(_) => {
                        u2.ctx.note.set("");
                        u2.ctx.refresh();
                    }
                    Err(e) => {
                        u2.quiet.set(true);
                        r2.set_active(!r2.is_active());
                        u2.quiet.set(false);
                        u2.ctx.fail(&e);
                    }
                },
            );
        });
        me
    }

    /// Reads the state: the switch only when alpd keeps the choice.
    pub fn update(&self, w: &Value) {
        let p = DisplayPrefs::from_state(w);
        let on = p.natural_scrolling != Some(false);
        self.reverse.set_sensitive(p.natural_pref);
        if self.reverse.is_active() != on {
            self.quiet.set(true);
            self.reverse.set_active(on);
            self.quiet.set(false);
        }
    }
}
