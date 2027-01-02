// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Display > Screen brightness (demo 0.28; ADR 0059): a slider
//! for a built-in screen, and the laptop's own brightness keys. A monitor on
//! a cable has its own buttons: then the row says so and has no slider.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use alp_screen::set;
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};

use crate::dialogs::Ctx;
use crate::style::{self, Tone};

/// The lowest value alpd takes.
const LOWEST: f64 = 10.0;
/// One press of a brightness key.
const STEP: i32 = 10;

pub struct Brightness {
    ctx: Ctx,
    pub row: adw::ActionRow,
    scale: gtk4::Scale,
    quiet: Cell<bool>,
    /// When the person last moved it: the state read meanwhile is older.
    moved: Cell<Option<Instant>>,
    /// Counts the moves: an older answer decides nothing.
    latest: Cell<u32>,
    send: RefCell<Option<glib::SourceId>>,
    keys_on: Cell<bool>,
    here: Cell<bool>,
}

impl Brightness {
    pub fn new(ctx: &Ctx) -> Rc<Self> {
        let row = crate::pages::row(
            &ctx.t("disp.bright"),
            &ctx.t("disp.bright.own"),
            "alp:sun",
            Tone::Warn,
        );
        let scale = gtk4::Scale::with_range(gtk4::Orientation::Horizontal, LOWEST, 100.0, 5.0);
        scale.set_width_request(style::px(220));
        scale.set_valign(gtk4::Align::Center);
        scale.set_visible(false);
        scale.update_property(&[gtk4::accessible::Property::Label(&ctx.t("disp.bright"))]);
        row.add_suffix(&scale);
        let u = Rc::new(Brightness {
            ctx: ctx.clone(),
            row,
            scale,
            quiet: Cell::new(false),
            moved: Cell::new(None),
            latest: Cell::new(0),
            send: RefCell::new(None),
            keys_on: Cell::new(false),
            here: Cell::new(false),
        });
        let v = u.clone();
        u.scale.connect_value_changed(move |s| {
            v.say(s.value());
            if !v.quiet.get() {
                v.send_soon();
            }
        });
        u
    }

    fn say(&self, percent: f64) {
        self.row
            .set_subtitle(&format!("{}%", percent.round() as i64));
    }

    /// Sends the value once the slider rests for a moment, so dragging it
    /// does not write the setting many times a second.
    fn send_soon(self: &Rc<Self>) {
        self.moved.set(Some(Instant::now()));
        self.latest.set(self.latest.get().wrapping_add(1));
        let (this, percent) = (self.latest.get(), self.scale.value().round() as i64);
        let waiting = self.send.borrow_mut().take();
        if let Some(id) = waiting {
            id.remove();
        }
        let v = self.clone();
        let id = glib::timeout_add_local_once(Duration::from_millis(120), move || {
            v.send.borrow_mut().take();
            let v2 = v.clone();
            v.ctx.post(
                "live/display/brightness",
                json!({ "percent": percent }),
                move |r| {
                    // Moved again since: that one decides.
                    let last = v2.latest.get() == this;
                    match r {
                        // The state may hold the value before for a moment.
                        Ok(_) if last => v2.moved.set(Some(Instant::now())),
                        Ok(_) => {}
                        Err(e) => {
                            if last {
                                v2.moved.set(None);
                            }
                            v2.ctx.fail(&e);
                        }
                    }
                },
            );
        });
        *self.send.borrow_mut() = Some(id);
    }

    /// The brightness keys, on the main window, once it exists.
    fn listen(self: &Rc<Self>) {
        if self.keys_on.get() {
            return;
        }
        let list = gtk4::Window::toplevels();
        let Some(win) = list.item(0).and_downcast::<gtk4::Window>() else {
            return;
        };
        self.keys_on.set(true);
        let key = gtk4::EventControllerKey::new();
        key.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let v = self.clone();
        key.connect_key_pressed(move |_, k, _, _| {
            let step = match k {
                gtk4::gdk::Key::MonBrightnessUp => STEP,
                gtk4::gdk::Key::MonBrightnessDown => -STEP,
                _ => return glib::Propagation::Proceed,
            };
            if !v.here.get() {
                return glib::Propagation::Proceed;
            }
            v.scale.set_value(v.scale.value() + f64::from(step));
            glib::Propagation::Stop
        });
        win.add_controller(key);
    }

    pub fn update(self: &Rc<Self>, w: &Value) {
        self.listen();
        let now = w["display"]["brightness"].as_f64();
        self.row.set_visible(set::has(w, "screen_brightness"));
        self.here
            .set(now.is_some() && set::has(w, "screen_brightness"));
        self.scale.set_visible(now.is_some());
        let Some(p) = now else {
            self.row.set_subtitle(&self.ctx.t("disp.bright.own"));
            return;
        };
        // Moved a moment ago: the state may still hold the value before.
        if self
            .moved
            .get()
            .is_some_and(|t| t.elapsed() < Duration::from_secs(4))
        {
            return;
        }
        if (self.scale.value() - p).abs() >= 1.0 {
            self.quiet.set(true);
            self.scale.set_value(p);
            self.quiet.set(false);
        }
        self.say(p);
    }
}
