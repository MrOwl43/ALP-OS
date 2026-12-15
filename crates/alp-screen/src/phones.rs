// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Phones (0.2.7): the phones paired with the app, one row each
//! with its photo-service sign-in (ADR 0033 §17), then sign-ins without a
//! paired phone, each with Disconnect
//! (asks for the password) and Add phone. The phone connection switch
//! ("Allow the Immich app") is in Settings > Advanced. With the feature
//! `tunnel`: "Reach my archive away from home" (asks for the password to
//! turn on) and the family's own relay (ADR 0033).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use alp_screen::set::{self, Phones};
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};

use crate::dialogs::{self, Ctx};
use crate::style::{self, Tone};

pub struct PhonesUi {
    ctx: Ctx,
    pub page: adw::PreferencesPage,
    list: adw::PreferencesGroup,
    rows: RefCell<Vec<gtk4::Widget>>,
    empty: adw::ActionRow,
    away: Rc<RemoteUi>,
    /// The same switch under "Advanced" on the setup phone step (placed by
    /// main.rs), so phones paired during setup can already use it.
    pub setup_remote: Rc<RemoteUi>,
    /// Opens the pairing pages (wired in main.rs).
    pub connect_phone: gtk4::Button,
    /// "What a phone needs": says why "Add a phone" waits without an
    /// open archive.
    add: adw::ActionRow,
    last: RefCell<Option<(Phones, Option<String>)>>,
}

/// "Reach my archive away from home" (ADR 0033): the switch, the family's
/// own relay and the status. Nothing changes without the ALP-OS Password:
/// turning it on and every relay change ask for it (alpd checks it).
pub struct RemoteUi {
    ctx: Ctx,
    pub root: adw::PreferencesGroup,
    remote: adw::SwitchRow,
    relay: adw::EntryRow,
    /// Set while the screen itself moves the switch (no request then).
    quiet: Cell<bool>,
    /// A listed phone was paired without remote access (an older app):
    /// turning it on says that phone must be removed and paired again.
    repair: Cell<bool>,
}

fn device_icon(kind: &str) -> &'static str {
    match kind {
        "laptop" => "computer-symbolic",
        _ => "phone-symbolic",
    }
}

impl PhonesUi {
    pub fn new(ctx: &Ctx) -> Rc<Self> {
        let page = adw::PreferencesPage::new();
        page.set_vexpand(true);
        // On top: "Add a phone" as the main blue button, with what the
        // phone needs (the free photo app, the same home network; UX
        // review 0.2.86, P1 setup 10 and daily 4).
        let connect_phone = style::button(
            "list-add-symbolic",
            &crate::setup::text(&ctx.texts, "set.addphone.go", "Add a phone"),
            &["suggested-action", "row-main"],
        );
        connect_phone.set_valign(gtk4::Align::Center);
        let add = crate::icon_row(
            &crate::setup::text(&ctx.texts, "set.addphone.title", "What a phone needs"),
            "phone-symbolic",
            Tone::Violet,
        );
        add.set_subtitle(&glib::markup_escape_text(&crate::setup::app_note(
            &ctx.texts,
        )));
        add.add_suffix(&connect_phone);
        let top = adw::PreferencesGroup::new();
        top.add(&add);
        page.add(&top);

        let list = adw::PreferencesGroup::new();
        let empty = crate::icon_row(&ctx.t("dev.none"), "phone-symbolic", Tone::Violet);
        list.add(&empty);
        page.add(&list);

        // The phone connection switch is in Settings > Advanced ("Allow the
        // Immich app", owner 2026-12-12).

        // Remote access (ADR 0033): shown only when the image has it.
        let away = RemoteUi::new(ctx, false);
        page.add(&away.root);

        Rc::new(PhonesUi {
            ctx: ctx.clone(),
            page,
            list,
            rows: RefCell::new(Vec::new()),
            empty,
            away,
            setup_remote: RemoteUi::new(ctx, true),
            connect_phone,
            add: add.clone(),
            last: RefCell::new(None),
        })
    }

    /// Reads the state (rebuilds the list only when it changed).
    pub fn update(self: &Rc<Self>, w: &Value) {
        // No pairing code before the archive is open: nothing would
        // answer the phone (laptop report 0.2.88; alpd refuses too).
        let can = alp_screen::model::setup::phones_can_connect(w);
        if self.connect_phone.is_sensitive() != can {
            self.connect_phone.set_sensitive(can);
            let sub = if can {
                crate::setup::app_note(&self.ctx.texts)
            } else {
                crate::setup::text(
                    &self.ctx.texts,
                    "set.addphone.noarchive",
                    "Set up the disk for your photos first (Settings > Disk). Phones can connect once your archive is open.",
                )
            };
            self.add.set_subtitle(&glib::markup_escape_text(&sub));
        }
        let p = Phones::from_state(w);
        let zone = dialogs::zone_of(w);
        if self.last.borrow().as_ref() == Some(&(p.clone(), zone.clone())) {
            return;
        }
        for r in self.rows.borrow_mut().drain(..) {
            self.list.remove(&r);
        }
        self.empty
            .set_visible(p.devices.is_empty() && p.paired.is_empty());
        let t = &self.ctx;
        let unknown = t.t("dev.unknown");
        for d in &p.devices {
            let when = d
                .last_seen
                .as_deref()
                .and_then(|s| dialogs::when(s, zone.as_deref()))
                .unwrap_or_else(|| t.t("dev.never"));
            let r = crate::icon_row(
                &glib::markup_escape_text(&set::device_line(&d.name, &d.os, &unknown)),
                device_icon(&d.kind),
                Tone::Violet,
            );
            // A sign-in without a paired phone (ADR 0033 §17): said so.
            r.set_subtitle(&glib::markup_escape_text(
                &t.fill("set.dev.unpaired", &[("when", &when)]),
            ));
            let id = d.id.clone();
            self.disconnect_button(&r, move |c, then| {
                c.post("live/phone/devices/remove", json!({ "id": id }), then)
            });
            self.list.add(&r);
            self.rows.borrow_mut().push(r.upcast());
        }
        for d in &p.paired {
            let line = if d.model.is_empty() {
                d.name.clone()
            } else {
                format!("{} · {}", d.name, d.model)
            };
            let r = crate::icon_row(
                &glib::markup_escape_text(&set::device_line(&line, "", &unknown)),
                "phone-symbolic",
                Tone::Violet,
            );
            // Paired with the app before remote access: pair again for it.
            // Signed in too (one phone, one row, ADR 0033 §17): when it
            // last backed up. Otherwise it still has to sign in.
            let sub = if p.remote.is_some() && !d.remote {
                t.t("remote.repair")
            } else if d.connected {
                let when = d
                    .last_seen
                    .as_deref()
                    .and_then(|s| dialogs::when(s, zone.as_deref()))
                    .unwrap_or_else(|| t.t("dev.never"));
                t.fill("set.dev.row", &[("when", &when)])
            } else {
                t.t("pair.dev.signin")
            };
            r.set_subtitle(&glib::markup_escape_text(&sub));
            let serial = d.serial.clone();
            self.disconnect_button(&r, move |c, then| {
                c.post("live/pair/revoke", json!({ "serial": serial }), then)
            });
            self.list.add(&r);
            self.rows.borrow_mut().push(r.upcast());
        }
        self.away.update(&p);
        self.setup_remote.update(&p);
        *self.last.borrow_mut() = Some((p, zone));
    }

    /// A Disconnect button on `row`: password first, then the call.
    fn disconnect_button(
        &self,
        row: &adw::ActionRow,
        call: impl Fn(&Ctx, Box<dyn FnOnce(Result<Value, alp_screen::api::ApiError>)>) + 'static,
    ) {
        // Quiet: plain text, red on hover; the password dialog asks
        // before anything is removed (UX review 0.2.86, P1 daily 4).
        let b = gtk4::Button::builder()
            .label(self.ctx.t("set.dev.disconnect"))
            .css_classes(["flat", "quiet-remove"])
            .build();
        b.set_valign(gtk4::Align::Center);
        style::name(
            &b,
            &format!("{}: {}", self.ctx.t("set.dev.disconnect"), row.title()),
        );
        let ctx = self.ctx.clone();
        let call = Rc::new(call);
        b.connect_clicked(move |b| {
            let (ctx2, call) = (ctx.clone(), call.clone());
            dialogs::ask_password(&ctx, b, "confirm.devremove", move |_pw| {
                let c = ctx2.clone();
                call(
                    &ctx2,
                    Box::new(move |r| match r {
                        Ok(_) => {
                            c.note.set("");
                            c.refresh();
                        }
                        Err(e) => c.fail(&e),
                    }),
                );
            });
        });
        row.add_suffix(&b);
    }
}

impl RemoteUi {
    /// `advanced`: inside a closed "Advanced" part (the setup phone step).
    pub fn new(ctx: &Ctx, advanced: bool) -> Rc<Self> {
        let remote = adw::SwitchRow::builder()
            .title(ctx.t("remote.title"))
            .subtitle(ctx.t("remote.d"))
            .build();
        remote.add_prefix(&style::chip("network-wireless-symbolic", Tone::Violet, 20));
        let relay = adw::EntryRow::builder()
            .title(ctx.t("remote.relay"))
            .show_apply_button(true)
            .build();
        relay.set_tooltip_text(Some(&ctx.t("remote.relay.d")));
        let root = adw::PreferencesGroup::new();
        if advanced {
            let more = adw::ExpanderRow::builder()
                .title(ctx.t("remote.advanced"))
                .subtitle(ctx.t("remote.advanced.d"))
                .build();
            more.add_row(&remote);
            more.add_row(&relay);
            root.add(&more);
        } else {
            root.add(&remote);
            root.add(&relay);
        }
        root.set_visible(false);
        let ui = Rc::new(RemoteUi {
            ctx: ctx.clone(),
            root,
            remote,
            relay,
            quiet: Cell::new(false),
            repair: Cell::new(false),
        });
        let u = ui.clone();
        ui.remote.connect_active_notify(move |row| {
            if u.quiet.get() {
                return;
            }
            u.remote_changed(row.is_active());
        });
        let u = ui.clone();
        ui.relay.connect_apply(move |e| {
            let on = u.remote.is_active();
            let relay = e.text().trim().to_string();
            // A new relay is signed into what phones trust: password first,
            // also while off; while on it restarts remote access.
            let me = u.clone();
            let key = if on { u.on_key() } else { "confirm.relay" };
            dialogs::ask_password(&u.ctx, e, key, move |pw| {
                me.post_tunnel(
                    json!({"on": on, "relay": relay.clone(), "password": pw.as_str()}),
                    on,
                );
            });
        });
        ui
    }

    /// The question before turning it on: with the warning when a listed
    /// phone has to be paired again (owner 2026-12-14: only when true).
    fn on_key(&self) -> &'static str {
        if self.repair.get() {
            "confirm.remoteon.repair"
        } else {
            "confirm.remoteon"
        }
    }

    pub fn update(&self, p: &Phones) {
        let t = &self.ctx;
        self.repair.set(p.paired.iter().any(|d| !d.remote));
        self.quiet.set(true);
        self.root.set_visible(p.remote.is_some());
        if let Some(r) = &p.remote {
            self.remote.set_active(r.on);
            let status = match r.status.as_str() {
                "online" => t.fill("remote.status.online", &[("phones", &r.phones.to_string())]),
                s @ ("starting" | "relay_unreachable") => t.t(&format!("remote.status.{s}")),
                _ => t.t("remote.status.off"),
            };
            self.remote.set_subtitle(&glib::markup_escape_text(&format!(
                "{}\n{status}",
                t.t("remote.d")
            )));
            if !self.relay.has_focus() {
                self.relay.set_text(&r.relay);
            }
        }
        self.quiet.set(false);
    }

    /// The switch: turning it on lets paired phones in from outside the
    /// home, so it asks for the password first; off needs nothing.
    fn remote_changed(self: &Rc<Self>, on: bool) {
        if !on {
            self.post_tunnel(json!({"on": false}), true);
            return;
        }
        self.reset_remote(false);
        let me = self.clone();
        dialogs::ask_password(&self.ctx, &self.remote, self.on_key(), move |pw| {
            me.post_tunnel(json!({"on": true, "password": pw.as_str()}), false);
        });
    }

    /// `POST live/tunnel`; on a refusal the switch goes back to `undo`.
    fn post_tunnel(self: &Rc<Self>, body: Value, undo: bool) {
        let me = self.clone();
        self.ctx.post("live/tunnel", body, move |r| match r {
            Ok(_) => {
                me.ctx.note.set("");
                me.ctx.refresh();
            }
            Err(e) => {
                me.reset_remote(undo);
                me.ctx.fail(&e);
            }
        });
    }

    fn reset_remote(&self, on: bool) {
        self.quiet.set(true);
        self.remote.set_active(on);
        self.quiet.set(false);
    }
}
