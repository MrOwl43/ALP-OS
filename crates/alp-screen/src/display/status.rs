// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Display (demo 0.36 `INFOSET`): "If the screen freezes" with
//! Refresh the screen (Ctrl+Alt+R, [`crate::refresh`]), and "Status window
//! and information windows": the status window's switch and, for each
//! information item, Home screen or Status window. Both are alpd prefs
//! (`status_window`, `info_window`), like `ui_dark`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use alp_screen::status_view::Placement;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};

use crate::dialogs::Ctx;
use crate::style::{self, Tone};

pub struct StatusRows {
    ctx: Ctx,
    pub freeze: adw::PreferencesGroup,
    pub group: adw::PreferencesGroup,
    switch: adw::SwitchRow,
    /// Per item: (Home screen, Status window).
    places: Vec<(&'static str, gtk4::ToggleButton, gtk4::ToggleButton)>,
    last: RefCell<Option<Placement>>,
    /// A control is being set from the state, not by the person.
    quiet: Cell<bool>,
}

impl StatusRows {
    pub fn new(ctx: &Ctx) -> Rc<Self> {
        let freeze = adw::PreferencesGroup::builder()
            .title(ctx.t("disp.freeze"))
            .build();
        let refresh = crate::icon_row(&ctx.t("disp.refresh"), "alp:restart", Tone::Warn);
        refresh.set_subtitle(&ctx.t("disp.refresh.d"));
        style::row_more(&refresh);
        let now = gtk4::Button::builder()
            .label(ctx.t("disp.refresh.go"))
            .valign(gtk4::Align::Center)
            .css_classes(["flat", "plain-txt"])
            .build();
        now.connect_clicked(|_| crate::refresh::press());
        refresh.add_suffix(&now);
        freeze.add(&refresh);

        let group = adw::PreferencesGroup::builder()
            .title(ctx.t("disp.status"))
            .build();
        let switch = adw::SwitchRow::builder()
            .title(ctx.t("disp.status.window"))
            .subtitle(ctx.t("disp.status.window.d"))
            .active(true)
            .build();
        switch.add_prefix(&style::chip("alp:bell", Tone::Blue, 20));
        style::row_more(&switch);
        group.add(&switch);
        let mut places = Vec::new();
        for (item, icon, tone) in [
            ("system", "alp:chip", Tone::Ok),
            ("network", "alp:wifi", Tone::Ok),
            ("disks", "alp:disk", Tone::Blue),
        ] {
            let row = crate::icon_row(&ctx.t(&format!("disp.info.{item}")), icon, tone);
            row.set_subtitle(&ctx.t(&format!("disp.info.{item}.d")));
            let pick = |key: &str| {
                gtk4::ToggleButton::builder()
                    .label(ctx.t(key))
                    .css_classes(["flat", "place-btn"])
                    .valign(gtk4::Align::Center)
                    .build()
            };
            let home = pick("disp.info.home");
            let window = pick("disp.info.window");
            window.set_group(Some(&home));
            home.set_active(true);
            let both = gtk4::Box::builder().spacing(style::px(4)).build();
            both.append(&home);
            both.append(&window);
            row.add_suffix(&both);
            group.add(&row);
            places.push((item, home, window));
        }
        let me = Rc::new(StatusRows {
            ctx: ctx.clone(),
            freeze,
            group,
            switch,
            places,
            last: RefCell::new(None),
            quiet: Cell::new(false),
        });
        me.connect();
        me
    }

    fn connect(self: &Rc<Self>) {
        let u = self.clone();
        self.switch.connect_active_notify(move |r| {
            if u.quiet.get() {
                return;
            }
            let on = r.is_active();
            u.save(json!({ "status_window": on }), {
                let r = r.clone();
                move |me: &StatusRows| me.set_quiet(|| r.set_active(!on))
            });
        });
        for (item, _, window) in &self.places {
            let (u, item) = (self.clone(), *item);
            window.connect_toggled(move |b| {
                if u.quiet.get() {
                    return;
                }
                let to_window = b.is_active();
                let p = u.last.borrow().clone().unwrap_or(Placement {
                    on: true,
                    window: Vec::new(),
                });
                u.save(json!({ "info_window": p.moved(item, to_window) }), |me| {
                    // Back as alpd keeps it.
                    let p = me.last.borrow().clone();
                    if let Some(p) = p {
                        me.show(&p);
                    }
                });
            });
        }
    }

    /// Asks alpd to keep `body`; `undo` when it cannot.
    fn save(self: &Rc<Self>, body: Value, undo: impl Fn(&StatusRows) + 'static) {
        let u = self.clone();
        self.ctx.post("live/prefs", body, move |res| match res {
            Ok(_) => {
                u.ctx.note.set("");
                u.ctx.refresh();
            }
            Err(e) => {
                undo(&u);
                u.ctx.fail(&e);
            }
        });
    }

    fn set_quiet(&self, f: impl FnOnce()) {
        self.quiet.set(true);
        f();
        self.quiet.set(false);
    }

    fn show(&self, p: &Placement) {
        self.set_quiet(|| {
            self.switch.set_active(p.on);
            for (item, home, window) in &self.places {
                let w = p.window.contains(item);
                window.set_active(w);
                home.set_active(!w);
            }
        });
    }

    /// Reads the state.
    pub fn update(&self, w: &Value) {
        let p = Placement::from_state(w);
        if self.last.borrow().as_ref() == Some(&p) {
            return;
        }
        self.show(&p);
        *self.last.borrow_mut() = Some(p);
    }
}
