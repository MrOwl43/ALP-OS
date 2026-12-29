// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Network > Internet speed (demo 0.28; ADR 0059). alpd measures
//! only when the button is pressed; the row says before that what it
//! downloads and from where.

use std::cell::Cell;
use std::rc::Rc;

use alp_screen::set;
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};

use crate::dialogs::Ctx;
use crate::style::Tone;

pub struct Speed {
    ctx: Ctx,
    pub group: adw::PreferencesGroup,
    row: adw::ActionRow,
    go: gtk4::Button,
    running: Cell<bool>,
    /// The start was asked for; alpd has not answered.
    asked: Cell<bool>,
    /// The clock that asks for the result goes.
    watched: Cell<bool>,
}

/// The line under "Internet speed".
fn line(ctx: &Ctx, w: &Value) -> String {
    let t = &w["speed_test"];
    if t["running"] == true {
        return ctx.t("net.speed.running");
    }
    if let Some(key) = t["error"]["key"].as_str() {
        return ctx
            .texts
            .err(key, t["error"]["message"].as_str().unwrap_or_default());
    }
    let Some(n) = t["mbps"].as_u64() else {
        return ctx.t("net.speed.d");
    };
    let n = n.to_string();
    match t["at"].as_i64() {
        Some(at) => ctx.fill(
            "net.speed.when",
            &[
                ("n", &n),
                (
                    "when",
                    &crate::welcome::wall(at, w["prefs"]["time_zone"].as_str()),
                ),
            ],
        ),
        None => ctx.fill("net.speed.mbps", &[("n", &n)]),
    }
}

impl Speed {
    pub fn new(ctx: &Ctx) -> Rc<Self> {
        let row = crate::pages::row(
            &ctx.t("net.speed"),
            &ctx.t("net.speed.d"),
            "network-transmit-receive-symbolic",
            Tone::Teal,
        );
        row.set_subtitle_lines(0);
        crate::style::row_more(&row);
        let go = gtk4::Button::builder()
            .label(ctx.t("net.speed.go"))
            .valign(gtk4::Align::Center)
            .build();
        row.add_suffix(&go);
        let group = adw::PreferencesGroup::builder().visible(false).build();
        group.add(&row);
        let u = Rc::new(Speed {
            ctx: ctx.clone(),
            group,
            row,
            go,
            running: Cell::new(false),
            asked: Cell::new(false),
            watched: Cell::new(false),
        });
        let v = u.clone();
        u.go.connect_clicked(move |_| v.start());
        u
    }

    fn start(self: &Rc<Self>) {
        if self.running.get() || self.asked.replace(true) {
            return;
        }
        self.set_running(true);
        let before = self.row.subtitle();
        self.row.set_subtitle(&self.ctx.t("net.speed.running"));
        let u = self.clone();
        self.ctx.post("live/network/speed", json!({}), move |r| {
            u.asked.set(false);
            if let Err(e) = r {
                u.set_running(false);
                u.row.set_subtitle(&before.unwrap_or_default());
                u.ctx.fail(&e);
                return;
            }
            if u.watched.replace(true) {
                return;
            }
            // Asked each second while it runs, so the result shows at once.
            glib::timeout_add_seconds_local(1, move || {
                // Not behind the lock page: `running` stays as it was there
                // until the next sign-in, and the state would be asked for
                // each second all night.
                if u.running.get() && u.ctx.open.get() {
                    u.ctx.refresh();
                    glib::ControlFlow::Continue
                } else {
                    u.watched.set(false);
                    glib::ControlFlow::Break
                }
            });
        });
    }

    fn set_running(&self, on: bool) {
        self.running.set(on);
        self.go.set_sensitive(!on);
    }

    pub fn update(&self, w: &Value) {
        self.group.set_visible(set::has(w, "speed_test"));
        if self.asked.get() {
            // From before the start.
            return;
        }
        self.set_running(w["speed_test"]["running"] == true);
        self.row.set_subtitle(&line(&self.ctx, w));
    }
}
