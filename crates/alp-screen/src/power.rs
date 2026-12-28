// SPDX-License-Identifier: AGPL-3.0-or-later
//! Restart and Switch off (owner, 0.2.87: Restart looked like it did
//! nothing): one full-screen page with alpd's progress, used by every place
//! that asks for it (top bar, Settings > Power, the end of an install, the
//! setup). alpd's `POST power/off` answers 202 with a job (`power.restart` /
//! `power.off`); the state's `power.job` then moves through its steps. A
//! refusal (an encryption or an update still running, not signed in) is
//! said in plain words with Try again and Back.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, mpsc};

use alp_screen::api::{ApiError, Client};
use alp_screen::i18n::Texts;
use alp_screen::model;
use gtk4::prelude::*;
use serde_json::{Value, json};

use crate::Msg;
use crate::setup::text;
use crate::style::{self, Tone};

pub const PAGE: &str = "power";

/// The state's power job: (percent, message).
pub fn job(w: &Value) -> Option<(u8, String)> {
    let j = &w["power"]["job"];
    j["id"].as_str()?;
    Some((
        j["percent"].as_u64().unwrap_or(0).min(100) as u8,
        j["message"].as_str().unwrap_or_default().to_string(),
    ))
}

pub struct PowerUi {
    texts: Rc<Texts>,
    client: Arc<Client>,
    tx: mpsc::Sender<Msg>,
    stack: gtk4::Stack,
    title: gtk4::Label,
    bar: gtk4::ProgressBar,
    line: gtk4::Label,
    note: style::Note,
    buttons: gtk4::Box,
    restart: Cell<bool>,
    /// The page shows (asked here, or a job seen in the state).
    active: Cell<bool>,
    /// alpd refused: the page waits for Try again or Back.
    refused: Cell<bool>,
    /// The request is on its way (a state read meanwhile has no job yet).
    asking: Cell<bool>,
    /// The screen was not locked at the last state.
    open: Cell<bool>,
    /// Where Back goes.
    before: RefCell<Option<String>>,
}

impl PowerUi {
    pub fn new(
        texts: Rc<Texts>,
        client: Arc<Client>,
        tx: mpsc::Sender<Msg>,
        stack: &gtk4::Stack,
    ) -> Rc<Self> {
        let t = &texts;
        let title = style::text("", &["title-1"], true);
        let bar = gtk4::ProgressBar::builder().show_text(true).build();
        let line = style::text("", &["lead"], true);
        let keep = style::text(
            &text(
                t,
                "power.wait",
                "Please wait, and keep the computer plugged in.",
            ),
            &["dim-label"],
            true,
        );
        let note = style::Note::new("bad", "");
        let back = style::button("go-previous-symbolic", &t.t("common.back"), &["pill"]);
        let again = style::button(
            "view-refresh-symbolic",
            &text(t, "common.retry", "Try again"),
            &["suggested-action", "pill"],
        );
        let buttons = gtk4::Box::builder()
            .spacing(style::px(12))
            .halign(gtk4::Align::Center)
            .visible(false)
            .build();
        buttons.append(&back);
        buttons.append(&again);
        let page = style::scroll(&style::panel(
            &[
                style::hero("system-shutdown-symbolic", Tone::Blue).upcast_ref(),
                title.upcast_ref(),
                bar.upcast_ref(),
                line.upcast_ref(),
                keep.upcast_ref(),
                note.root.upcast_ref(),
                buttons.upcast_ref(),
            ],
            crate::style::SETUP_W,
        ));
        stack.add_named(&page, Some(PAGE));
        let ui = Rc::new(PowerUi {
            texts,
            client,
            tx,
            stack: stack.clone(),
            title,
            bar,
            line,
            note,
            buttons,
            restart: Cell::new(true),
            active: Cell::new(false),
            refused: Cell::new(false),
            asking: Cell::new(false),
            open: Cell::new(false),
            before: RefCell::new(None),
        });
        {
            let u = ui.clone();
            back.connect_clicked(move |_| u.leave());
            let u = ui.clone();
            again.connect_clicked(move |_| u.start(u.restart.get()));
        }
        ui
    }

    pub fn active(&self) -> bool {
        self.active.get()
    }

    /// Asks alpd to restart (`true`) or switch off, and shows the page.
    pub fn start(&self, restart: bool) {
        self.restart.set(restart);
        if !self.active.replace(true) {
            *self.before.borrow_mut() = self
                .stack
                .visible_child_name()
                .map(|s| s.to_string())
                .filter(|s| s != PAGE);
        }
        self.refused.set(false);
        self.asking.set(true);
        self.show(0, "");
        let (c, tx) = (self.client.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let r = c.post("live/power/off", &json!({ "restart": restart }));
            let _ = tx.send(Msg::Power(r));
        });
    }

    fn show(&self, percent: u8, message: &str) {
        let t = &self.texts;
        self.title.set_label(&if self.restart.get() {
            text(t, "power.restarting", "Restarting…")
        } else {
            text(t, "power.stopping", "Shutting down…")
        });
        self.bar.set_fraction(f64::from(percent) / 100.0);
        self.line.set_label(message);
        if !self.refused.get() {
            self.note.set("");
            self.buttons.set_visible(false);
        }
        self.stack.set_visible_child_name(PAGE);
    }

    /// alpd's answer to `power/off`.
    pub fn answer(&self, r: Result<Value, ApiError>) {
        self.asking.set(false);
        match r {
            Ok(v) => {
                if let Some((p, m)) = job(&json!({"power": {"job": v["job"]}})) {
                    self.show(p, &m);
                }
            }
            Err(e) => {
                self.refused.set(true);
                self.note.say("bad", &self.texts.err(&e.key, &e.message));
                self.buttons.set_visible(true);
                self.stack.set_visible_child_name(PAGE);
            }
        }
    }

    /// Every state: true while this page owns the screen.
    pub fn update(&self, w: &Value) -> bool {
        let open = model::Screen::from_state(w).open;
        if self.open.replace(open) && !open && self.refused.replace(false) {
            // Locked while "it did not work" stood here: the lock page comes
            // now, not after somebody presses Back.
            self.active.set(false);
            *self.before.borrow_mut() = None;
        }
        match job(w) {
            Some((p, m)) => {
                if !self.active.replace(true) {
                    // Started elsewhere (the web page, or a screen restart).
                    self.restart
                        .set(w["power"]["job"]["id"].as_str() == Some("power.restart"));
                    *self.before.borrow_mut() = None;
                }
                self.refused.set(false);
                self.show(p, &m);
                true
            }
            None if self.refused.get() || self.asking.get() => true,
            // Asked, but alpd has no job: it said no (handled in `answer`)
            // or it started again; the normal pages take over.
            None => {
                self.active.set(false);
                false
            }
        }
    }

    /// alpd stopped answering: the last step is under way.
    pub fn gone(&self) {
        // Not answered yet: whether it goes down is not known.
        if self.refused.get() || self.asking.get() {
            return;
        }
        self.bar.set_fraction(1.0);
        self.line.set_label(&if self.restart.get() {
            text(&self.texts, "power.gone.restart", "Restarting now…")
        } else {
            text(&self.texts, "power.gone.off", "Shutting down now…")
        });
    }

    fn leave(&self) {
        self.active.set(false);
        self.refused.set(false);
        let to = self.before.borrow_mut().take();
        self.stack
            .set_visible_child_name(to.as_deref().unwrap_or("home"));
        let _ = self.tx.send(Msg::Refresh);
    }
}

/// Called by the one test with a display (`lockdown`).
#[cfg(test)]
pub(crate) fn a_refusal_makes_room_for_the_lock(ctx: &crate::dialogs::Ctx) {
    let ui = PowerUi::new(
        ctx.texts.clone(),
        ctx.client.clone(),
        ctx.tx.clone(),
        &ctx.stack,
    );
    let open = json!({"console": {"state": "open"}});
    ui.update(&open);
    ui.active.set(true);
    ui.answer(Err(ApiError::unreachable()));
    assert!(ui.update(&open), "the words stay while signed in");
    assert!(
        !ui.update(&json!({"console": {"state": "locked"}})),
        "the lock page has to wait"
    );
    assert!(!ui.active());
}

#[cfg(test)]
mod tests {
    use super::job;
    use serde_json::json;

    #[test]
    fn the_power_job_gives_its_step() {
        let w = json!({"power": {"state": "stopping", "job": {"id": "power.restart",
            "percent": 40, "message": "Closing the archive safely…"}}});
        assert_eq!(job(&w), Some((40, "Closing the archive safely…".into())));
        assert_eq!(job(&json!({"power": {"state": "on", "job": null}})), None);
        assert_eq!(job(&json!({})), None);
    }
}
