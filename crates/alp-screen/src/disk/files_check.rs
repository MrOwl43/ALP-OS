// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Backup Disk: the card "File integrity", and what the archive's
//! disks read and write now.
//!
//! The check runs only when the person starts it here (ADR 0082). On a large
//! archive it takes hours, so the card says how far it is, it can be stopped,
//! and the page can be left.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use libadwaita as adw;
use serde_json::{Value, json};

use crate::activity::live::{self, What};
use crate::dialogs::{self, Ctx};
use crate::style::{self, Tone};
use crate::welcome::at;

pub struct FilesCheck {
    ctx: Ctx,
    /// The card.
    pub root: adw::PreferencesGroup,
    /// Starts it or goes on with it, and "Stop" while it runs.
    go: gtk4::Button,
    stop: gtk4::Button,
    /// When it last ran and what it found, or how far it is.
    line: gtk4::Label,
    bar: gtk4::ProgressBar,
    /// "Reading now" and "Writing now".
    pub speeds: gtk4::Box,
    disks: RefCell<Option<Vec<String>>>,
}

/// The line of the card, and its colour.
fn words(ctx: &Ctx, c: &Value, zone: Option<&str>) -> (String, Tone) {
    let pct = c["percent"].as_u64().unwrap_or(0).to_string();
    let far = [("pct", pct.as_str())];
    match (c["state"].as_str(), c["asked"] == true) {
        (Some("running"), _) => return (ctx.fill("check3.running", &far), Tone::Blue),
        (Some("paused"), true) => return (ctx.fill("check3.waits", &far), Tone::Blue),
        (Some("none"), true) => return (ctx.t("check3.begins"), Tone::Blue),
        (Some("paused"), false) => return (ctx.fill("check3.paused", &far), Tone::Blue),
        _ => {}
    }
    let Some(last) = c["last"].as_u64() else {
        return (ctx.t("check3.never"), Tone::Blue);
    };
    let day = at(last as i64, zone)
        .and_then(|d| d.format("%-d %B %Y").ok())
        .map(|d| d.to_string())
        .unwrap_or_default();
    let n = |k: &str| c[k].as_u64().unwrap_or(0);
    let (key, tone) = match (n("lost"), n("repaired")) {
        (0, 0) => ("check3.good", Tone::Ok),
        (0, _) => ("check3.repaired", Tone::Ok),
        _ => ("check3.lost", Tone::Bad),
    };
    (ctx.fill(key, &[("day", &day)]), tone)
}

impl FilesCheck {
    pub fn new(ctx: &Ctx) -> Rc<Self> {
        let go = style::button("alp:search", &ctx.t("check3.go"), &["pill"]);
        let stop = style::button("", &ctx.t("check3.stop"), &["pill"]);
        let line = style::text("", &["dim-label"], false);
        let bar = gtk4::ProgressBar::new();
        let row = crate::icon_row(&ctx.t("check3.title"), "alp:check", Tone::Ok);
        for b in [&go, &stop] {
            b.set_valign(gtk4::Align::Center);
            row.add_suffix(b);
        }
        let head = gtk4::ListBox::builder()
            .css_classes(["boxed-list"])
            .selection_mode(gtk4::SelectionMode::None)
            .build();
        head.append(&row);
        let card = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(8))
            .css_classes(["one-card"])
            .build();
        card.append(&head);
        card.append(&bar);
        card.append(&style::with_more(&line));
        let root = adw::PreferencesGroup::new();
        root.add(&card);
        root.set_visible(false);
        let speeds = gtk4::Box::builder()
            .spacing(style::px(12))
            .homogeneous(true)
            .build();
        let me = Rc::new(FilesCheck {
            ctx: ctx.clone(),
            root,
            go,
            stop,
            line,
            bar,
            speeds,
            disks: RefCell::new(None),
        });
        for (b, path) in [
            (&me.go, "live/archive/check"),
            (&me.stop, "live/archive/check/stop"),
        ] {
            let w = Rc::downgrade(&me);
            b.connect_clicked(move |b| {
                let Some(me) = w.upgrade() else { return };
                b.set_sensitive(false);
                let (c, b) = (me.ctx.clone(), b.clone());
                me.ctx.post(path, json!({}), move |r| {
                    b.set_sensitive(true);
                    if let Err(e) = r {
                        c.fail(&e);
                    }
                    c.refresh();
                });
            });
        }
        me
    }

    pub fn update(&self, w: &Value) {
        let a = &w["archive"];
        let open = a["state"] == "open";
        let c = &a["check"];
        let shown = open && c.is_object() && alp_screen::set::has(w, "archive_check");
        let at_work = c["state"] == "running" || c["asked"] == true || c["goes_on"] == true;
        self.go.set_visible(shown && !at_work);
        self.stop.set_visible(shown && at_work);
        self.root.set_visible(shown);
        if shown {
            let (line, tone) = words(&self.ctx, c, dialogs::zone_of(w).as_deref());
            let half = c["state"] == "running" || c["state"] == "paused";
            self.bar.set_visible(half || at_work);
            let pct = c["percent"].as_u64().unwrap_or(0) as f64;
            self.bar.set_fraction((pct / 100.0).clamp(0.0, 1.0));
            let go = if half { "check3.on" } else { "check3.go" };
            style::set_button_text(&self.go, &self.ctx.t(go));
            self.line.set_label(&line);
            for t in Tone::ALL {
                self.line.remove_css_class(t.class());
            }
            if tone == Tone::Bad {
                self.line.add_css_class(tone.class());
            }
        }
        // New graphs only for other disks: the line goes on.
        let disks: Vec<String> = a["devices"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|d| d.as_str().map(str::to_string))
            .collect();
        self.speeds.set_visible(open && !disks.is_empty());
        if open && self.disks.borrow().as_ref() != Some(&disks) {
            while let Some(c) = self.speeds.first_child() {
                self.speeds.remove(&c);
            }
            for (what, key) in [
                (What::Reading(disks.clone()), "disk3.reading"),
                (What::Writing(disks.clone()), "disk3.writing"),
            ] {
                let t = self.ctx.texts.clone();
                let (graph, line) = live::graph(what, 40, move |n| t.fill(key, &[("speed", n)]));
                line.remove_css_class("dim-label");
                let card = gtk4::Box::builder()
                    .orientation(gtk4::Orientation::Vertical)
                    .spacing(style::px(6))
                    .css_classes(["spark-card"])
                    .build();
                card.append(&line);
                card.append(&graph);
                self.speeds.append(&card);
            }
            *self.disks.borrow_mut() = Some(disks);
        }
    }
}
