// SPDX-License-Identifier: AGPL-3.0-or-later
//! The Health page, opened from the Home tile (owner, 0.2.87): how the
//! system is now (state, temperature, disk health, room left, running
//! time), live network and disk speeds, and the recent events.
//!
//! Everything comes from what the screen already has: alpd's state
//! (`status`, `system.temperature_c`, the archive), the kernel's own
//! counters on this computer (`/proc/net/dev`, `/proc/diskstats`,
//! `/proc/uptime`; the same reader as the live activity panel), and the
//! messages list behind the (i) (alpd's `events` and failed actions).

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use alp_screen::meter::{self, Sample};
use alp_screen::model::{self, home};
use alp_screen::set::Lv;
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::Value;

use crate::dialogs::Ctx;
use crate::setup::text;
use crate::style::{self, Tone};

pub const PAGE: &str = "health";
/// Events shown, newest first.
const EVENTS: usize = 12;

/// "3 days", "5 hours", "12 minutes" (whole units, the largest that fits;
/// never "1 minutes": under two minutes it says "Just started").
pub fn running_for(secs: u64) -> (u64, &'static str) {
    match secs {
        s if s >= 2 * 86_400 => (s / 86_400, "health.up.days"),
        s if s >= 2 * 3600 => (s / 3600, "health.up.hours"),
        s if s >= 120 => (s / 60, "health.up.minutes"),
        s => (s / 60, "health.up.just"),
    }
}

fn uptime() -> Option<u64> {
    let s = std::fs::read_to_string("/proc/uptime").ok()?;
    s.split_whitespace()
        .next()?
        .parse::<f64>()
        .ok()
        .map(|f| f as u64)
}

fn row_chip(title: &str, icon: &str, tone: Tone) -> (adw::ActionRow, gtk4::Image) {
    let r = adw::ActionRow::builder().title(title).build();
    let chip = style::chip(icon, tone, 20);
    r.add_prefix(&chip);
    (r, chip)
}

fn row(title: &str, icon: &str, tone: Tone) -> adw::ActionRow {
    row_chip(title, icon, tone).0
}

pub struct HealthUi {
    ctx: Ctx,
    state: adw::ActionRow,
    state_chip: gtk4::Image,
    /// The page's own icon follows the system state too.
    head_chip: gtk4::Image,
    temp: adw::ActionRow,
    disk: adw::ActionRow,
    disk_chip: gtk4::Image,
    room: adw::ActionRow,
    up: adw::ActionRow,
    net: adw::ActionRow,
    speed_group: adw::PreferencesGroup,
    disks: RefCell<Vec<(String, adw::ActionRow)>>,
    events: adw::PreferencesGroup,
    event_rows: RefCell<Vec<adw::ActionRow>>,
    events_drawn: RefCell<Vec<(u64, bool, String)>>,
    none: adw::ActionRow,
    last: RefCell<Option<(Instant, Sample)>>,
    /// alpd's last state (the page opens with it).
    seen: RefCell<Value>,
}

impl HealthUi {
    pub fn new(ctx: &Ctx) -> Rc<Self> {
        let t = &ctx.texts;
        let page = adw::PreferencesPage::new();
        page.set_vexpand(true);
        let now = adw::PreferencesGroup::builder()
            .title(text(t, "health.now", "Now"))
            .build();
        let (state, state_chip) = row_chip(
            &text(t, "health.state", "System"),
            "object-select-symbolic",
            Tone::Ok,
        );
        let temp = row(&t.t("lock.temp"), "computer-symbolic", Tone::Teal);
        let (disk, disk_chip) = row_chip(&t.t("lock.health"), "drive-harddisk-symbolic", Tone::Ok);
        let room = row(&t.t("status.room"), "drive-harddisk-symbolic", Tone::Ok);
        let up = row(
            &text(t, "health.up", "Running for"),
            "preferences-system-time-symbolic",
            Tone::Blue,
        );
        for r in [&state, &temp, &disk, &room, &up] {
            now.add(r);
        }
        page.add(&now);
        let speed_group = adw::PreferencesGroup::builder()
            .title(text(t, "health.speed", "Speed right now"))
            .build();
        let net = row(
            &t.t("act.net"),
            "network-transmit-receive-symbolic",
            Tone::Blue,
        );
        speed_group.add(&net);
        let events = adw::PreferencesGroup::builder()
            .title(text(t, "health.events", "Recent events"))
            .build();
        let none = row(
            &text(t, "health.events.none", "Nothing to report."),
            "object-select-symbolic",
            Tone::Ok,
        );
        events.add(&none);
        page.add(&events);
        // The speeds last: one row per disk can make a long list.
        page.add(&speed_group);

        let back = style::button("go-previous-symbolic", &t.t("common.back"), &["pill"]);
        let top = gtk4::Box::builder()
            .spacing(style::px(14))
            .css_classes(["window-title"])
            .build();
        let head_chip = style::chip("object-select-symbolic", Tone::Ok, 24);
        top.append(&head_chip);
        top.append(&style::text(
            &text(t, "health.title", "Health"),
            &["title-2"],
            false,
        ));
        top.append(&gtk4::Box::builder().hexpand(true).build());
        top.append(&back);
        let b = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .build();
        b.append(&top);
        b.append(&page);
        style::widen(&page, 820);
        style::edge(&b, 820);
        b.set_margin_top(style::px(20));
        b.set_margin_bottom(style::px(20));
        ctx.stack.add_named(&b, Some(PAGE));
        let st = ctx.stack.clone();
        back.connect_clicked(move |_| st.set_visible_child_name("home"));

        let ui = Rc::new(HealthUi {
            ctx: ctx.clone(),
            state,
            state_chip,
            head_chip,
            temp,
            disk,
            disk_chip,
            room,
            up,
            net,
            speed_group,
            disks: RefCell::new(Vec::new()),
            events,
            event_rows: RefCell::new(Vec::new()),
            events_drawn: RefCell::default(),
            none,
            last: RefCell::new(None),
            seen: RefCell::new(Value::Null),
        });
        // The speeds move once a second while the page shows.
        let weak = Rc::downgrade(&ui);
        glib::timeout_add_seconds_local(1, move || {
            let Some(u) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if u.ctx.stack.visible_child_name().as_deref() == Some(PAGE) {
                u.tick();
            } else {
                u.last.replace(None);
            }
            glib::ControlFlow::Continue
        });
        ui
    }

    // 0.3 Home (demo 0.28) has no Health tile; kept for the Settings
    // page that takes it over.
    #[allow(dead_code)]
    pub fn open(&self) {
        self.update(&self.seen.borrow());
        self.tick();
        self.ctx.stack.set_visible_child_name(PAGE);
    }

    /// Every state read while signed in: kept for `open`, shown at once
    /// while the page is up.
    pub fn note_state(&self, w: &Value) {
        self.seen.replace(w.clone());
        if self.ctx.stack.visible_child_name().as_deref() == Some(PAGE) {
            self.update(w);
        }
    }

    /// The state's facts and the events.
    fn update(&self, w: &Value) {
        let t = &self.ctx.texts;
        let s = model::Screen::from_state(w);
        let tiles = home::Tiles::from_state(w);
        let (title, line) = s.home_keys();
        let words = match (&s.message, line) {
            (Some(m), _) if s.level.needs_user() => m.clone(),
            (_, Some(k)) => t.t(k),
            _ => String::new(),
        };
        self.state.set_subtitle(&glib::markup_escape_text(&format!(
            "{}{}{}",
            t.t(title),
            if words.is_empty() { "" } else { " · " },
            words
        )));
        let bad = s.level.needs_user();
        for chip in [&self.state_chip, &self.head_chip] {
            chip.set_icon_name(Some(if bad {
                "dialog-warning-symbolic"
            } else {
                "object-select-symbolic"
            }));
            if bad { Tone::Warn } else { Tone::Ok }.apply(chip);
        }
        if tiles.health == "ok" {
            Tone::Ok
        } else {
            Tone::Warn
        }
        .apply(&self.disk_chip);
        self.temp.set_subtitle(&match tiles.temperature_c {
            Some(c) => format!("{c} °C"),
            None => t.t("lock.temp.none"),
        });
        self.disk
            .set_subtitle(&t.t(&format!("health.{}", tiles.health)));
        self.room.set_subtitle(&glib::markup_escape_text(&format!(
            "{} · {}",
            home::size(tiles.free_bytes),
            t.fill(
                "where.room",
                &[("photos", &home::room_photos(tiles.free_bytes))]
            )
        )));
        self.room.set_visible(tiles.show);
        match uptime() {
            Some(secs) => {
                let (n, key) = running_for(secs);
                self.up.set_subtitle(&t.fill(key, &[("n", &n.to_string())]));
                self.up.set_visible(true);
            }
            None => self.up.set_visible(false),
        }
        self.show_events();
    }

    fn show_events(&self) {
        let t = &self.ctx.texts;
        let log = self.ctx.errs.borrow();
        let mut list: Vec<_> = log.list.iter().collect();
        list.sort_by_key(|m| std::cmp::Reverse(m.time));
        list.truncate(EVENTS);
        // The same ones: the rows stay.
        let now: Vec<_> = list
            .iter()
            .map(|m| (m.time, m.resolved, m.text.clone()))
            .collect();
        if *self.events_drawn.borrow() == now && !now.is_empty() {
            return;
        }
        *self.events_drawn.borrow_mut() = now;
        for r in self.event_rows.borrow_mut().drain(..) {
            self.events.remove(&r);
        }
        let mut rows = self.event_rows.borrow_mut();
        for m in list {
            let (icon, tone) = match (m.resolved, m.level) {
                (true, _) => ("object-select-symbolic", Tone::Grey),
                (_, Lv::Bad) => ("dialog-error-symbolic", Tone::Bad),
                (_, Lv::Warn) => ("dialog-warning-symbolic", Tone::Warn),
                _ => ("dialog-information-symbolic", Tone::Blue),
            };
            let r = row(&glib::markup_escape_text(&m.text), icon, tone);
            let when = glib::DateTime::from_unix_utc(m.time as i64)
                .ok()
                .and_then(|d| crate::welcome::in_zone(&d).ok())
                .and_then(|d| d.format("%e %b, %H:%M").ok())
                .map(|s| s.trim().to_string())
                .unwrap_or_default();
            let sub = if m.resolved {
                format!("{when} · {}", text(t, "health.events.fixed", "Solved"))
            } else {
                when
            };
            r.set_subtitle(&glib::markup_escape_text(&sub));
            self.events.add(&r);
            rows.push(r);
        }
        self.none.set_visible(rows.is_empty());
    }

    /// Network and disk speeds since the last second.
    fn tick(&self) {
        let t = &self.ctx.texts;
        let Some(sample) = crate::activity::read() else {
            return;
        };
        let now = (Instant::now(), sample);
        let prev = self.last.replace(Some(now.clone()));
        let Some((t0, s0)) = prev else {
            self.net
                .set_subtitle(&text(t, "health.measuring", "Measuring…"));
            // What stood here is from before the page was left.
            for (_, row) in self.disks.borrow_mut().drain(..) {
                self.speed_group.remove(&row);
            }
            return;
        };
        let r = meter::rate(&s0, &now.1, now.0.duration_since(t0).as_secs_f64());
        self.net.set_subtitle(&t.fill(
            "act.net.line",
            &[
                ("down", &meter::speed(r.rx_bps)),
                ("up", &meter::speed(r.tx_bps)),
            ],
        ));
        let mut rows = self.disks.borrow_mut();
        if rows
            .iter()
            .map(|(n, _)| n.as_str())
            .ne(r.disks.iter().map(|d| d.name.as_str()))
        {
            for (_, row) in rows.drain(..) {
                self.speed_group.remove(&row);
            }
            for d in &r.disks {
                let row = row(
                    &glib::markup_escape_text(&crate::activity::disk_label(t, &d.name)),
                    "drive-harddisk-symbolic",
                    Tone::Ok,
                );
                self.speed_group.add(&row);
                rows.push((d.name.clone(), row));
            }
        }
        for (d, (_, row)) in r.disks.iter().zip(rows.iter()) {
            row.set_subtitle(&t.fill(
                "act.disk",
                &[
                    ("write", &meter::speed(d.write_bps)),
                    ("read", &meter::speed(d.read_bps)),
                    ("busy", &d.busy.to_string()),
                ],
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::running_for;

    #[test]
    fn running_time_in_whole_units() {
        assert_eq!(running_for(30), (0, "health.up.just"));
        assert_eq!(running_for(150), (2, "health.up.minutes"));
        assert_eq!(running_for(3 * 3600 + 5), (3, "health.up.hours"));
        assert_eq!(running_for(90 * 60), (90, "health.up.minutes"));
        assert_eq!(running_for(5 * 86_400), (5, "health.up.days"));
    }
}
