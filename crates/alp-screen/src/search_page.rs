// SPDX-License-Identifier: AGPL-3.0-or-later
//! Advanced > Phones and gallery > Smart search (ADR 0056), built from the
//! 0.28 demo's Settings patterns: a switch row with an icon square, a
//! title, one line and the (?) bubble (as "Allow the Immich app").
//!
//! The row draws [`alp_screen::search_view`] over alpd's `ml/status`. It
//! is hidden when the computer cannot run smart search (rating below 4 or
//! too little memory). While smart search starts, waits or looks at the
//! photos, the line is read again every few seconds, only while the row is
//! on screen.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use alp_screen::search_view::{self, Phase, Status};
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::json;

use crate::dialogs::Ctx;
use crate::style::{self, Tone};

/// How often the line is read again while something is moving.
const POLL: Duration = Duration::from_secs(5);

pub struct SmartSearchRow {
    ctx: Ctx,
    row: adw::SwitchRow,
    /// The switch is being set by the page, not by a person.
    quiet: Cell<bool>,
    /// The (?) is added once the model is known.
    helped: Cell<bool>,
    status: RefCell<Option<Status>>,
    polling: Cell<bool>,
}

impl SmartSearchRow {
    pub fn new(ctx: &Ctx) -> Rc<Self> {
        let row = adw::SwitchRow::builder()
            .title(ctx.t("search3.switch"))
            .subtitle(ctx.t("search3.off"))
            .use_markup(false)
            .visible(false)
            .build();
        row.add_prefix(&style::chip("alp:search", Tone::Blue, 20));
        let me = Rc::new(Self {
            ctx: ctx.clone(),
            row,
            quiet: Cell::new(false),
            helped: Cell::new(false),
            status: RefCell::new(None),
            polling: Cell::new(false),
        });
        // The row's own handlers hold the page, so it lives as long as the
        // row (the Advanced page, for the whole session): the caller need
        // not keep it.
        let m = me.clone();
        me.row.connect_active_notify(move |row| {
            if !m.quiet.get() {
                m.switched(row.is_active());
            }
        });
        let m = me.clone();
        me.row.connect_map(move |_| m.reload());
        me.reload();
        me
    }

    /// The row for Advanced > Phones and gallery.
    pub fn row(&self) -> &adw::SwitchRow {
        &self.row
    }

    /// Reads `ml/status` and draws it.
    pub fn reload(self: &Rc<Self>) {
        let me = self.clone();
        self.ctx.run(
            |c| c.get(search_view::STATUS),
            move |r| match r {
                Ok(v) => me.draw(search_view::parse(&v)),
                // No answer: keep what is shown; an unknown state shows
                // no switch at all.
                Err(_) => {
                    if me.status.borrow().is_none() {
                        me.row.set_visible(false);
                    }
                }
            },
        );
    }

    fn draw(self: &Rc<Self>, s: Status) {
        self.row.set_visible(s.available);
        self.quiet.set(true);
        self.row.set_active(s.on);
        self.quiet.set(false);
        let (key, vals) = search_view::line(&s);
        let vals: Vec<(&str, &str)> = vals.iter().map(|(k, v)| (*k, v.as_str())).collect();
        self.row.set_subtitle(&self.ctx.fill(&key, &vals));
        if s.available && !self.helped.get() {
            let words = self.ctx.t(search_view::help_key(&s));
            self.row
                .add_suffix(&style::Help::new(&words, &words).button);
            self.helped.set(true);
        }
        let moving = matches!(s.phase, Phase::Waiting | Phase::Starting | Phase::Indexing);
        *self.status.borrow_mut() = Some(s);
        if moving {
            self.poll();
        }
    }

    /// Reads the line again in a few seconds, while the row is on screen.
    fn poll(self: &Rc<Self>) {
        if self.polling.replace(true) {
            return;
        }
        let m = Rc::downgrade(self);
        glib::timeout_add_local_once(POLL, move || {
            if let Some(m) = m.upgrade() {
                m.polling.set(false);
                if m.row.is_mapped() {
                    m.reload();
                }
            }
        });
    }

    fn switched(self: &Rc<Self>, on: bool) {
        let path = if on {
            search_view::ON
        } else {
            search_view::OFF
        };
        self.row.set_sensitive(false);
        let me = self.clone();
        self.ctx.post(path, json!({}), move |r| {
            me.row.set_sensitive(true);
            if let Err(e) = r {
                me.ctx.fail(&e);
            }
            me.reload();
        });
    }
}
