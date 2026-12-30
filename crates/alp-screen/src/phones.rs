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
use zeroize::Zeroizing;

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
    pub pair_remote: Rc<RemoteUi>,
    /// Opens the pairing pages (wired in main.rs).
    pub connect_phone: gtk4::Button,
    /// "What a phone needs": says why "Add a phone" waits without an
    /// open archive.
    add: adw::ActionRow,
    last: RefCell<Option<(Phones, Option<String>)>>,
}

/// "Reach my archive away from home" (ADR 0033): the switch, the family's
/// own relay and the status. Nothing changes without the ALP-OS Password.
/// The way in (owner 2026-12-16): switch on > password > the relay address >
/// "Check Relay" (or Enter) > only then the check mark turns it on. An empty
/// or wrong address says "relay address invalid, try again."; five wrong ones
/// switch it back off and the password is asked again.
pub struct RemoteUi {
    ctx: Ctx,
    pub root: adw::PreferencesGroup,
    remote: adw::SwitchRow,
    relay: adw::EntryRow,
    /// The relay entry and its notes: shown only while the switch is on.
    rows: [gtk4::Widget; 2],
    /// "Relay address invalid, try again." and the other lines of the flow.
    msg: style::Note,
    /// "Check Relay" and the check mark that turns remote access on.
    check: gtk4::Button,
    go: gtk4::Button,
    /// Set while the screen itself moves the switch or the text (no request).
    quiet: Cell<bool>,
    /// A listed phone was paired without remote access (an older app):
    /// turning it on says that phone must be removed and paired again.
    repair: Cell<bool>,
    /// The wrong tries and the checked address.
    flow: RefCell<set::RelayFlow>,
    /// The password just given, kept only while the person enters a relay;
    /// wiped when the flow ends.
    pw: RefCell<Option<Zeroizing<String>>>,
    /// Turning it on is in progress: the switch shows on, nothing is saved.
    entering: Cell<bool>,
    /// What alpd says now: on, and the saved relay.
    saved: RefCell<(bool, String)>,
    /// An address is being checked.
    checking: Cell<bool>,
    /// Changes with every edit and every end of the flow: the answer to an
    /// earlier check says nothing about the address there now.
    attempt: Cell<u32>,
    saved_hook: RefCell<Option<Box<dyn Fn()>>>,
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
            Tone::Blue,
        );
        add.set_subtitle(&glib::markup_escape_text(&crate::setup::app_note(
            &ctx.texts,
        )));
        add.add_suffix(&connect_phone);
        let top = adw::PreferencesGroup::new();
        top.add(&add);
        page.add(&top);

        let list = adw::PreferencesGroup::new();
        let empty = crate::icon_row(&ctx.t("dev.none"), "phone-symbolic", Tone::Blue);
        empty.set_subtitle(&ctx.t("dev.none.d"));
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
            pair_remote: RemoteUi::new(ctx, true),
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
        self.connect_phone.set_sensitive(can);
        let t = &self.ctx.texts;
        let sub = if !can {
            crate::setup::text(
                t,
                "set.addphone.noarchive",
                "Set up the disk for your photos first (Settings > Disk). Phones can connect once your archive is open.",
            )
        } else if let Some((key, message)) = alp_screen::model::pairing::wait(w) {
            // The pairing page waits and shows the code by itself.
            t.err(&key, &message)
        } else {
            crate::setup::app_note(t)
        };
        self.add.set_subtitle(&glib::markup_escape_text(&sub));
        let p = Phones::from_state(w);
        let zone = dialogs::zone_of(w);
        let last = self.last.borrow().clone();
        let (all, rows) = match last {
            Some((l, z)) => (
                l == p && z == zone,
                // All that the rows below are made from.
                l.devices == p.devices
                    && l.paired == p.paired
                    && l.remote.is_some() == p.remote.is_some()
                    && z == zone,
            ),
            None => (false, false),
        };
        if rows {
            if !all {
                self.away.update(&p);
                self.pair_remote.update(&p);
                *self.last.borrow_mut() = Some((p, zone));
            }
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
                if d.pair_again.is_some() {
                    Tone::Warn
                } else {
                    Tone::Violet
                },
            );
            // Paired with the app before remote access: pair again for it.
            // Signed in too (one phone, one row, ADR 0033 §17): when it
            // last backed up. Otherwise it still has to sign in.
            // Its certificate ends (or ended): that comes first.
            let sub = if let Some(again) = &d.pair_again {
                t.t(if again == "ended" {
                    "dev.again.ended"
                } else {
                    "dev.again.soon"
                })
            } else if p.remote.is_some() && !d.remote {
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
            style::row_more(&r);
            let serial = d.serial.clone();
            self.disconnect_button(&r, move |c, then| {
                c.post("live/pair/revoke", json!({ "serial": serial }), then)
            });
            self.list.add(&r);
            self.rows.borrow_mut().push(r.upcast());
        }
        self.away.update(&p);
        self.pair_remote.update(&p);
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
    /// `advanced`: inside a closed "Advanced" part (the QR pairing page).
    pub fn new(ctx: &Ctx, advanced: bool) -> Rc<Self> {
        let remote = adw::SwitchRow::builder()
            .title(ctx.t("remote.title"))
            .subtitle(ctx.t("remote.d"))
            .build();
        remote.add_prefix(&style::chip("network-wireless-symbolic", Tone::Violet, 20));
        style::row_more(&remote);
        // No apply button and no tooltip: the tooltip covered the text.
        let relay = adw::EntryRow::builder()
            .title(ctx.t("remote.relay"))
            .build();
        let check = gtk4::Button::builder()
            .label(ctx.t("remote.relay.check"))
            .valign(gtk4::Align::Center)
            .build();
        let go = style::button(
            "object-select-symbolic",
            &ctx.t("remote.relay.go"),
            &["suggested-action"],
        );
        go.set_valign(gtk4::Align::Center);
        go.set_sensitive(false);
        style::name(&go, &ctx.t("remote.relay.go"));
        relay.add_suffix(&check);
        relay.add_suffix(&go);
        let help = style::text(&ctx.t("remote.relay.help"), &["dim-label"], false);
        help.set_margin_start(style::px(12));
        help.set_margin_end(style::px(12));
        help.set_margin_top(style::px(6));
        help.set_margin_bottom(style::px(6));
        let msg = style::Note::new("bad", "");
        let root = adw::PreferencesGroup::new();
        let extra = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        extra.append(&help);
        extra.append(&msg.root);
        if advanced {
            let more = adw::ExpanderRow::builder()
                .title(ctx.t("remote.advanced"))
                .subtitle(ctx.t("remote.advanced.d"))
                .build();
            more.add_row(&remote);
            more.add_row(&relay);
            more.add_row(&extra);
            root.add(&more);
        } else {
            root.add(&remote);
            root.add(&relay);
            root.add(&extra);
        }
        root.set_visible(false);
        relay.set_visible(false);
        extra.set_visible(false);
        let rows = [relay.clone().upcast::<gtk4::Widget>(), extra.upcast()];
        let ui = Rc::new(RemoteUi {
            ctx: ctx.clone(),
            root,
            remote,
            relay,
            rows,
            msg,
            check,
            go,
            quiet: Cell::new(false),
            repair: Cell::new(false),
            flow: RefCell::new(set::RelayFlow::default()),
            pw: RefCell::new(None),
            entering: Cell::new(false),
            checking: Cell::new(false),
            attempt: Cell::new(0),
            saved: RefCell::new((false, String::new())),
            saved_hook: RefCell::default(),
        });
        let me = Rc::downgrade(&ui);
        ui.remote.connect_unmap(move |_| {
            if let Some(me) = me.upgrade() {
                me.left();
            }
        });
        ui.remote.connect_active_notify(glib::clone!(
            #[strong]
            ui,
            move |row| {
                for w in &ui.rows {
                    w.set_visible(row.is_active());
                }
                if ui.quiet.get() {
                    return;
                }
                ui.remote_changed(row.is_active());
            }
        ));
        ui.relay.connect_changed(glib::clone!(
            #[strong]
            ui,
            move |e| {
                if ui.quiet.get() {
                    return;
                }
                ui.attempt.set(ui.attempt.get().wrapping_add(1));
                ui.flow.borrow_mut().edited(&e.text());
                ui.msg.set("");
                ui.sync();
            }
        ));
        // Enter in the relay entry is "Check Relay".
        ui.relay.connect_entry_activated(glib::clone!(
            #[strong]
            ui,
            move |_| ui.check_clicked()
        ));
        ui.check.connect_clicked(glib::clone!(
            #[strong]
            ui,
            move |_| ui.check_clicked()
        ));
        ui.go.connect_clicked(glib::clone!(
            #[strong]
            ui,
            move |_| ui.go_clicked()
        ));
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

    /// Called after alpd saved a change (on, off or another relay).
    pub fn on_saved(&self, f: impl Fn() + 'static) {
        *self.saved_hook.borrow_mut() = Some(Box::new(f));
    }

    fn was_saved(&self) {
        if let Some(f) = self.saved_hook.borrow().as_ref() {
            f();
        }
    }

    /// The check mark is pressable only for the address that passed.
    fn sync(&self) {
        let ok = self.flow.borrow().can_turn_on(&self.relay.text());
        self.go.set_sensitive(ok);
    }

    pub fn update(&self, p: &Phones) {
        let t = &self.ctx;
        self.repair.set(p.paired.iter().any(|d| !d.remote));
        if p.remote.is_none() && self.entering.get() {
            // Not offered any more: a turning on that was begun ends.
            self.left();
        }
        self.quiet.set(true);
        self.root.set_visible(p.remote.is_some());
        if let Some(r) = &p.remote {
            *self.saved.borrow_mut() = (r.on, r.relay.clone());
            if !self.entering.get() {
                self.remote.set_active(r.on);
            }
            let status = match r.status.as_str() {
                "online" => t.fill("remote.status.online", &[("phones", &r.phones.to_string())]),
                s @ ("starting" | "relay_unreachable" | "locked" | "no_relay") => {
                    t.t(&format!("remote.status.{s}"))
                }
                _ => t.t("remote.status.off"),
            };
            self.remote.set_subtitle(&glib::markup_escape_text(&format!(
                "{}\n{status}",
                t.t("remote.d")
            )));
            if !self.relay.has_focus() && !self.entering.get() {
                self.relay.set_text(&r.relay);
            }
        }
        self.quiet.set(false);
        self.sync();
    }

    /// The switch: turning it on lets paired phones in from outside the
    /// home, so it asks for the password first, then for the relay address;
    /// off needs nothing.
    fn remote_changed(self: &Rc<Self>, on: bool) {
        if !on {
            self.end_entry();
            if self.saved.borrow().0 {
                self.post_off();
            }
            return;
        }
        // Not on yet: it turns on after the relay passed "Check Relay".
        self.reset_remote(false);
        let me = self.clone();
        dialogs::ask_password(&self.ctx, &self.remote, self.on_key(), move |pw| {
            me.begin(pw);
        });
    }

    /// The password was right: now the relay address.
    fn begin(&self, pw: Zeroizing<String>) {
        self.attempt.set(self.attempt.get().wrapping_add(1));
        *self.pw.borrow_mut() = Some(pw);
        self.flow.borrow_mut().reset();
        self.entering.set(true);
        self.reset_remote(true);
        self.quiet.set(true);
        self.relay.set_text(&self.saved.borrow().1);
        self.quiet.set(false);
        self.msg.set("");
        self.sync();
        self.relay.grab_focus();
    }

    /// The turn-on flow ends without turning anything on: the password is
    /// forgotten and the entry shows what is saved again.
    fn end_entry(&self) {
        self.attempt.set(self.attempt.get().wrapping_add(1));
        self.pw.borrow_mut().take();
        self.entering.set(false);
        self.flow.borrow_mut().reset();
        self.msg.set("");
        self.quiet.set(true);
        self.relay.set_text(&self.saved.borrow().1);
        self.quiet.set(false);
        self.sync();
    }

    /// The page is not shown any more (another page, or the lock): the typed
    /// password goes, and a turning on that was not finished ends.
    fn left(&self) {
        if self.entering.get() {
            self.end_entry();
            self.reset_remote(self.saved.borrow().0);
        } else if self.pw.borrow_mut().take().is_some() {
            self.flow.borrow_mut().reset();
            self.msg.set("");
            self.sync();
        }
    }

    /// A wrong address: the message, and after five the switch goes back.
    fn strike(&self) {
        // Release the borrow first: end_entry() borrows the flow again.
        let strike = self.flow.borrow_mut().wrong();
        match strike {
            set::Strike::TryAgain => self.msg.say("bad", &self.ctx.t("remote.relay.invalid")),
            set::Strike::SwitchOff => {
                self.end_entry();
                self.reset_remote(self.saved.borrow().0);
                self.msg.say("bad", &self.ctx.t("remote.relay.toomany"));
            }
        }
        self.sync();
    }

    /// "Check Relay" (the button or Enter in the entry).
    fn check_clicked(self: &Rc<Self>) {
        // Enter in the entry comes here too.
        if self.checking.get() {
            return;
        }
        let relay = self.relay.text().trim().to_string();
        if !set::relay_looks_ok(&relay) {
            self.strike();
            return;
        }
        if self.pw.borrow().is_none() {
            // An address changed while it is already on: the password first.
            let me = self.clone();
            dialogs::ask_password(&self.ctx, &self.relay, "confirm.relay", move |pw| {
                *me.pw.borrow_mut() = Some(pw);
                me.run_check(relay.clone());
            });
        } else {
            self.run_check(relay);
        }
    }

    fn run_check(self: &Rc<Self>, relay: String) {
        let pw = self.pw.borrow().as_ref().map(|p| p.to_string());
        let Some(pw) = pw.map(Zeroizing::new) else {
            return;
        };
        self.msg.wait(&self.ctx.t("remote.relay.checking"));
        self.check.set_sensitive(false);
        self.checking.set(true);
        let my = self.attempt.get();
        let me = self.clone();
        let sent = relay.clone();
        self.ctx.post(
            "live/tunnel/check",
            json!({"relay": relay, "password": pw.as_str()}),
            move |r| {
                me.check.set_sensitive(true);
                me.checking.set(false);
                if me.attempt.get() != my {
                    // Another address or another try by now.
                    me.msg.set("");
                    return;
                }
                match r {
                    Ok(_) if me.relay.text().trim() == sent => {
                        me.flow.borrow_mut().passed(&sent);
                        me.msg.say("ok", &me.ctx.t("remote.relay.found"));
                        me.sync();
                    }
                    // The text changed while the home was checking.
                    Ok(_) => me.msg.set(""),
                    Err(e)
                        if matches!(
                            e.key.as_str(),
                            "tunnel.relay" | "tunnel.relay_unreachable"
                        ) =>
                    {
                        me.strike();
                    }
                    Err(e) => {
                        // Anything else (the password, the network): say so,
                        // and ask for the password again next time.
                        me.msg.set("");
                        me.pw.borrow_mut().take();
                        me.ctx.fail(&e);
                    }
                }
            },
        );
    }

    /// The check mark: turn remote access on with the checked relay.
    fn go_clicked(self: &Rc<Self>) {
        let relay = self.relay.text().trim().to_string();
        let pw = self.pw.borrow().as_ref().map(|p| p.to_string());
        let (true, Some(pw)) = (self.flow.borrow().can_turn_on(&relay), pw) else {
            return;
        };
        let pw = Zeroizing::new(pw);
        self.go.set_sensitive(false);
        // Off, or another address, waits for the answer: which of the two
        // came last would be chance.
        self.busy(true);
        let me = self.clone();
        self.ctx.post(
            "live/tunnel",
            json!({"on": true, "relay": relay, "password": pw.as_str()}),
            move |r| {
                me.busy(false);
                match r {
                    Ok(_) => {
                        me.end_entry();
                        me.ctx.note.set("");
                        me.ctx.refresh();
                        me.was_saved();
                    }
                    Err(e) => {
                        me.flow.borrow_mut().reset();
                        me.sync();
                        me.ctx.fail(&e);
                    }
                }
            },
        );
    }

    fn busy(&self, on: bool) {
        self.remote.set_sensitive(!on);
        self.relay.set_sensitive(!on);
        self.check.set_sensitive(!on);
    }

    /// `POST live/tunnel` off; on a refusal the switch goes back on.
    fn post_off(self: &Rc<Self>) {
        let me = self.clone();
        self.ctx
            .post("live/tunnel", json!({"on": false}), move |r| match r {
                Ok(_) => {
                    me.ctx.note.set("");
                    me.ctx.refresh();
                    me.was_saved();
                }
                Err(e) => {
                    me.reset_remote(true);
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
