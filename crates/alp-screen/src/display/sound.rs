// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Sound (demo 0.28; ADR 0059): the volume, where the sound
//! plays, a sound to hear it with, and the keyboard's volume keys on every
//! page.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use alp_screen::sound::{self as model, STEP, Sound};
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};

use crate::dialogs::Ctx;
use crate::style::{self, Tone};

pub struct SoundUi {
    ctx: Ctx,
    /// The page's content: `sound_page.add(&sound::ui(ctx).group)`.
    pub group: adw::PreferencesGroup,
    volume: adw::ActionRow,
    scale: gtk4::Scale,
    output: adw::ComboRow,
    test: adw::ActionRow,
    try_it: gtk4::Button,
    none: adw::ActionRow,
    now: RefCell<Sound>,
    /// Drawn once: the first state decides between the rows and "none".
    drawn: Cell<bool>,
    quiet: Cell<bool>,
    moved: Cell<Option<Instant>>,
    send: RefCell<Option<glib::SourceId>>,
    /// The volume before the mute key.
    last: Cell<i32>,
    keys_on: Cell<bool>,
}

thread_local! {
    static UI: RefCell<Option<Rc<SoundUi>>> = const { RefCell::new(None) };
}

/// The one Sound page (made at the first call).
pub fn ui(ctx: &Ctx) -> Rc<SoundUi> {
    let made = UI.with(|u| u.borrow().clone());
    if let Some(u) = made {
        return u;
    }
    let u = SoundUi::new(ctx);
    UI.with(|k| *k.borrow_mut() = Some(u.clone()));
    u
}

impl SoundUi {
    fn new(ctx: &Ctx) -> Rc<Self> {
        let icon = "audio-volume-high-symbolic";
        let volume = crate::pages::row(&ctx.t("sound.volume"), "", icon, Tone::Teal);
        let scale = gtk4::Scale::with_range(gtk4::Orientation::Horizontal, 0.0, 100.0, 5.0);
        scale.set_width_request(style::px(240));
        scale.set_valign(gtk4::Align::Center);
        scale.update_property(&[gtk4::accessible::Property::Label(&ctx.t("sound.volume"))]);
        volume.add_suffix(&scale);

        let output = adw::ComboRow::builder()
            .title(ctx.t("sound.output"))
            .subtitle(ctx.t("sound.output.d"))
            .build();
        crate::style::as_select(&output);
        output.add_prefix(&style::chip(icon, Tone::Teal, 20));

        let test = crate::pages::row(
            &ctx.t("sound.test"),
            &ctx.t("sound.test.d"),
            "media-playback-start-symbolic",
            Tone::Grey,
        );
        let try_it = gtk4::Button::builder()
            .label(ctx.t("sound.test.go"))
            .valign(gtk4::Align::Center)
            .build();
        test.add_suffix(&try_it);

        let none = crate::pages::row(
            &ctx.t("sound.none"),
            &ctx.t("sound.none.d"),
            "audio-volume-muted-symbolic",
            Tone::Grey,
        );
        none.set_subtitle_lines(0);

        let group = adw::PreferencesGroup::new();
        for r in [&volume, output.upcast_ref(), &test, &none] {
            r.set_visible(false);
            group.add(r);
        }
        let u = Rc::new(SoundUi {
            ctx: ctx.clone(),
            group,
            volume,
            scale,
            output,
            test,
            try_it,
            none,
            now: RefCell::new(Sound::default()),
            drawn: Cell::new(false),
            quiet: Cell::new(false),
            moved: Cell::new(None),
            send: RefCell::new(None),
            last: Cell::new(0),
            keys_on: Cell::new(false),
        });
        u.wire();
        u
    }

    fn wire(self: &Rc<Self>) {
        let v = self.clone();
        self.scale.connect_value_changed(move |s| {
            v.volume
                .set_subtitle(&format!("{}%", s.value().round() as i64));
            if !v.quiet.get() {
                v.send_soon();
            }
        });
        let v = self.clone();
        self.output.connect_selected_notify(move |c| {
            if v.quiet.get() {
                return;
            }
            let id = v
                .now
                .borrow()
                .outputs
                .get(c.selected() as usize)
                .map(|o| o.0.clone());
            let Some(id) = id else { return };
            v.post(json!({ "output": id }));
        });
        let v = self.clone();
        self.try_it.connect_clicked(move |b| {
            b.set_sensitive(false);
            let v2 = v.clone();
            v.ctx.post("live/sound/test", json!({}), move |r| {
                v2.try_it.set_sensitive(true);
                if let Err(e) = r {
                    v2.ctx.fail(&e);
                }
            });
        });
    }

    fn post(self: &Rc<Self>, body: Value) {
        self.moved.set(Some(Instant::now()));
        let v = self.clone();
        self.ctx.post("live/sound", body, move |r| {
            if let Err(e) = r {
                v.moved.set(None);
                v.drawn.set(false);
                v.ctx.fail(&e);
            }
            v.ctx.refresh();
        });
    }

    /// Once the slider rests for a moment.
    fn send_soon(self: &Rc<Self>) {
        self.moved.set(Some(Instant::now()));
        let waiting = self.send.borrow_mut().take();
        if let Some(id) = waiting {
            id.remove();
        }
        let v = self.clone();
        let id = glib::timeout_add_local_once(Duration::from_millis(120), move || {
            v.send.borrow_mut().take();
            v.post(json!({ "volume": v.scale.value().round() as i64 }));
        });
        *self.send.borrow_mut() = Some(id);
    }

    /// The volume keys, on the main window, once it exists.
    fn listen(self: &Rc<Self>) {
        if self.keys_on.get() {
            return;
        }
        let Some(win) = gtk4::Window::toplevels()
            .item(0)
            .and_downcast::<gtk4::Window>()
        else {
            return;
        };
        self.keys_on.set(true);
        let key = gtk4::EventControllerKey::new();
        key.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let v = self.clone();
        key.connect_key_pressed(move |_, k, _, _| {
            let step = match k {
                gtk4::gdk::Key::AudioRaiseVolume => Some(STEP),
                gtk4::gdk::Key::AudioLowerVolume => Some(-STEP),
                gtk4::gdk::Key::AudioMute => None,
                _ => return glib::Propagation::Proceed,
            };
            if v.volume.is_visible() {
                let now = v.scale.value().round() as i32;
                let next = model::after_key(now, step, v.last.get());
                if now > 0 {
                    v.last.set(now);
                }
                v.scale.set_value(f64::from(next));
            }
            glib::Propagation::Stop
        });
        win.add_controller(key);
    }

    pub fn update(self: &Rc<Self>, w: &Value) {
        self.listen();
        let s = Sound::from_state(&self.ctx.texts, w);
        let some = model::offered(w) && !s.outputs.is_empty();
        self.volume.set_visible(some);
        self.output.set_visible(some);
        self.test.set_visible(some);
        self.none.set_visible(!some);
        // Changed a moment ago: the state may still hold what was before.
        // What is plugged in is always shown as it is.
        let moved = self
            .moved
            .get()
            .is_some_and(|t| t.elapsed() < Duration::from_secs(3));
        if moved && s.outputs == self.now.borrow().outputs {
            return;
        }
        self.quiet.set(true);
        if s.outputs != self.now.borrow().outputs || !self.drawn.replace(true) {
            let names: Vec<&str> = s.outputs.iter().map(|o| o.1.as_str()).collect();
            self.output.set_model(Some(&gtk4::StringList::new(&names)));
        }
        if let Some(i) = s.now
            && self.output.selected() as usize != i
        {
            self.output.set_selected(i as u32);
        }
        if let Some(v) = s.volume
            && !moved
            && (self.scale.value() - f64::from(v)).abs() >= 1.0
        {
            self.scale.set_value(f64::from(v));
        }
        self.quiet.set(false);
        *self.now.borrow_mut() = s;
    }
}
