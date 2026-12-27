// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Network, address settings (ADR 0045): automatic (from the
//! router) or a fixed address, and the DNS servers. A change asks for the
//! ALP-OS Password, takes effect at once and goes back by itself unless
//! "Keep" is pressed here in time (alpd's timer; the countdown here follows
//! `state.network.settings_pending`). The form logic is in
//! `alp_screen::netset`; alpd checks every value.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use alp_screen::netset::{self, Form};
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::dialogs::{self, Ctx};
use crate::style::{self, Tone};

mod speed;

pub struct NetworkUi {
    ctx: Ctx,
    /// "Address settings": the kept mode and Change.
    pub group: adw::PreferencesGroup,
    mode_row: adw::ActionRow,
    /// "Keep the new network setting?" while a change waits.
    pub wait_group: adw::PreferencesGroup,
    /// "Internet speed".
    pub speed_group: adw::PreferencesGroup,
    speed: Rc<speed::Speed>,
    wait_row: adw::ActionRow,
    left: Cell<u64>,
    /// The change the row asks about: Keep and Undo name it.
    change: Cell<Option<u64>>,
    address: RefCell<String>,
    needs_pw: Cell<bool>,
}

impl NetworkUi {
    pub fn new(ctx: &Ctx) -> Rc<Self> {
        let group = adw::PreferencesGroup::builder()
            .title(ctx.t("net.ip.title"))
            .visible(false)
            .build();
        let mode_row = crate::pages::row(
            &ctx.t("net.ip.row"),
            "",
            "network-wired-symbolic",
            Tone::Blue,
        );
        let change = style::button("go-next-symbolic", &ctx.t("set.change"), &[]);
        change.set_valign(gtk4::Align::Center);
        mode_row.add_suffix(&change);
        group.add(&mode_row);

        let wait_group = adw::PreferencesGroup::builder()
            .title(ctx.t("net.ip.wait.title"))
            .visible(false)
            .build();
        let wait_row = crate::pages::row("", "", "dialog-warning-symbolic", Tone::Warn);
        wait_row.set_title_lines(0);
        let undo = gtk4::Button::builder()
            .label(ctx.t("net.ip.undo"))
            .valign(gtk4::Align::Center)
            .build();
        let keep = style::button(
            "object-select-symbolic",
            &ctx.t("net.ip.keep"),
            &["suggested-action"],
        );
        keep.set_valign(gtk4::Align::Center);
        wait_row.add_suffix(&undo);
        wait_row.add_suffix(&keep);
        wait_group.add(&wait_row);

        let speed = speed::Speed::new(ctx);
        let ui = Rc::new(NetworkUi {
            ctx: ctx.clone(),
            group,
            mode_row,
            wait_group,
            speed_group: speed.group.clone(),
            speed,
            wait_row,
            left: Cell::new(0),
            change: Cell::new(None),
            address: RefCell::new(String::new()),
            needs_pw: Cell::new(true),
        });
        {
            let u = ui.clone();
            change.connect_clicked(move |b| u.open_editor(b));
            let u = ui.clone();
            keep.connect_clicked(move |_| u.answer("live/network/settings/keep", "net.ip.kept"));
            let u = ui.clone();
            undo.connect_clicked(move |_| u.answer("live/network/settings/revert", "net.ip.back"));
        }
        // The countdown between two state reads.
        let weak = Rc::downgrade(&ui);
        glib::timeout_add_seconds_local(1, move || {
            let Some(u) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if u.wait_group.is_visible() && u.left.get() > 0 {
                u.left.set(u.left.get() - 1);
                u.show_wait();
            }
            glib::ControlFlow::Continue
        });
        ui
    }

    /// Reads the state.
    pub fn update(&self, w: &Value) {
        self.speed.update(w);
        self.group.set_visible(netset::offered(w));
        self.mode_row
            .set_subtitle(&self.ctx.t(if netset::manual(w) {
                "net.ip.manual"
            } else {
                "net.ip.auto"
            }));
        self.needs_pw.set(netset::needs_password(w));
        let pending = netset::pending(w);
        self.wait_group.set_visible(pending.is_some());
        if let Some(n) = pending {
            self.left.set(n);
            self.change.set(netset::pending_change(w));
            *self.address.borrow_mut() = w["network"]["address"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            self.show_wait();
        }
    }

    fn show_wait(&self) {
        let addr = self.address.borrow().clone();
        let now = if addr.is_empty() {
            self.ctx.t("net.ip.wait.noaddr")
        } else {
            self.ctx.fill("net.ip.wait.addr", &[("address", &addr)])
        };
        self.wait_row.set_title(
            &self
                .ctx
                .fill("net.ip.wait.d", &[("n", &self.left.get().to_string())]),
        );
        self.wait_row.set_subtitle(&now);
    }

    /// Keep or Undo.
    fn answer(self: &Rc<Self>, path: &'static str, done_key: &'static str) {
        let u = self.clone();
        // One answer: a second one would be told that nothing waits.
        self.wait_group.set_sensitive(false);
        let about = self
            .change
            .get()
            .map_or_else(|| json!({}), |c| json!({"change": c}));
        self.ctx.post(path, about, move |r| {
            u.wait_group.set_sensitive(true);
            match r {
                Ok(_) => u.ctx.note.say("ok", &u.ctx.t(done_key)),
                // network.no_pending: alpd already went back.
                Err(e) if e.key == "network.no_pending" => {
                    u.ctx.note.say("", &u.ctx.t("net.ip.back"));
                }
                Err(e) => u.ctx.fail(&e),
            }
            u.ctx.refresh();
        });
    }

    fn open_editor(self: &Rc<Self>, from: &gtk4::Button) {
        let (u, from) = (self.clone(), from.clone());
        // One window for one press, however slow the answer is.
        from.set_sensitive(false);
        self.ctx.run(
            |c| c.get("live/network/settings"),
            move |r| {
                from.set_sensitive(true);
                match r {
                    Ok(v) => u.editor(&from, &v),
                    Err(e) => u.ctx.fail(&e),
                }
            },
        );
    }

    /// The form, in a dialog.
    fn editor(self: &Rc<Self>, from: &gtk4::Button, v: &Value) {
        let ctx = &self.ctx;
        let f = netset::form(v);
        let modes = adw::PreferencesGroup::new();
        let auto = gtk4::CheckButton::new();
        let manual = gtk4::CheckButton::new();
        manual.set_group(Some(&auto));
        for (check, title, sub) in [
            (&auto, "net.ip.auto", "net.ip.auto.d"),
            (&manual, "net.ip.manual", "net.ip.manual.d"),
        ] {
            let row = adw::ActionRow::builder()
                .title(ctx.t(title))
                .subtitle(ctx.t(sub))
                .activatable_widget(check)
                .build();
            row.add_prefix(check);
            modes.add(&row);
        }
        auto.set_active(!f.manual);
        manual.set_active(f.manual);

        let entry = |key: &str, text: &str| {
            let e = adw::EntryRow::builder()
                .title(ctx.t(key))
                .text(text)
                .build();
            e.set_input_purpose(gtk4::InputPurpose::FreeForm);
            e
        };
        let fixed = adw::PreferencesGroup::builder()
            .description(match v["port"]["name"].as_str() {
                Some(name) if v["port"]["kind"] == "wifi" => format!(
                    "{} {}",
                    ctx.fill("net.ip.port", &[("port", name)]),
                    ctx.t("net.ip.port.wifi")
                ),
                Some(name) => ctx.fill("net.ip.port", &[("port", name)]),
                None => String::new(),
            })
            .build();
        let address = entry("net.ip.address", &f.address);
        let prefix = entry("net.ip.prefix", &f.prefix);
        let gateway = entry("net.ip.gateway", &f.gateway);
        fixed.add(&address);
        fixed.add(&prefix);
        fixed.add(&gateway);
        fixed.set_visible(f.manual);
        let dns_group = adw::PreferencesGroup::builder()
            .description(ctx.t("net.ip.dns.d"))
            .build();
        let dns = entry("net.ip.dns", &f.dns);
        dns_group.add(&dns);
        {
            let fixed = fixed.clone();
            // A fixed address needs a DNS server; the router is the usual one.
            let (dns, gateway) = (dns.clone(), gateway.clone());
            let ours = RefCell::new(None::<String>);
            manual.connect_toggled(move |m| {
                fixed.set_visible(m.is_active());
                if m.is_active() && dns.text().trim().is_empty() {
                    let router = gateway.text().trim().to_string();
                    dns.set_text(&router);
                    *ours.borrow_mut() = Some(router);
                } else if !m.is_active()
                    && ours.borrow_mut().take().is_some_and(|o| dns.text() == o)
                {
                    // Automatic again, and nobody typed it: automatic too.
                    dns.set_text("");
                }
            });
        }

        let note = Rc::new(style::Note::new("bad", ""));
        let go = style::button(
            "object-select-symbolic",
            &ctx.t("net.ip.save"),
            &["suggested-action"],
        );
        let cancel = gtk4::Button::builder()
            .label(ctx.t("common.cancel"))
            .css_classes(["flat"])
            .build();
        let buttons = gtk4::Box::builder()
            .spacing(style::px(8))
            .halign(gtk4::Align::End)
            .build();
        buttons.append(&cancel);
        buttons.append(&go);
        let col = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(12))
            .margin_top(style::px(20))
            .margin_bottom(style::px(20))
            .margin_start(style::px(24))
            .margin_end(style::px(24))
            .build();
        col.append(&style::text(&ctx.t("net.ip.sub"), &[], false));
        col.append(&modes);
        col.append(&fixed);
        col.append(&dns_group);
        col.append(&note.root);
        col.append(&buttons);
        let scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .propagate_natural_height(true)
            .child(&col)
            .build();
        let dialog = adw::Dialog::builder()
            .title(ctx.t("net.ip.title"))
            .content_width(style::px(520))
            .child(&scroll)
            .default_widget(&go)
            .build();
        {
            let d = dialog.downgrade();
            cancel.connect_clicked(move |_| {
                if let Some(d) = d.upgrade() {
                    d.close();
                }
            });
        }
        let u = self.clone();
        let d = dialog.downgrade();
        go.connect_clicked(move |go| {
            let Some(d) = d.upgrade() else { return };
            let go = go.clone();
            let form = Form {
                manual: manual.is_active(),
                address: address.text().to_string(),
                prefix: prefix.text().to_string(),
                gateway: gateway.text().to_string(),
                dns: dns.text().to_string(),
            };
            let body = netset::request(&form);
            let fields = [
                ("address", address.clone()),
                ("prefix", prefix.clone()),
                ("gateway", gateway.clone()),
                ("dns", dns.clone()),
            ];
            let send = {
                let (u, d, note) = (u.clone(), d.clone(), note.clone());
                move |pw: Option<Zeroizing<String>>| {
                    // One request at a time (a second click would only
                    // meet "another setting is waiting").
                    go.set_sensitive(false);
                    let mut body = body.clone();
                    if let Some(pw) = pw {
                        body["password"] = json!(pw.as_str());
                    }
                    note.wait(&u.ctx.t("net.ip.working"));
                    let (u2, d, note, fields, go) = (
                        u.clone(),
                        d.clone(),
                        note.clone(),
                        fields.clone(),
                        go.clone(),
                    );
                    u.ctx.post("live/network/settings", body, move |r| match r {
                        Ok(v) if v["unchanged"] == true => {
                            go.set_sensitive(true);
                            note.say("", &u2.ctx.t("net.ip.unchanged"));
                        }
                        Ok(_) => {
                            d.close();
                            u2.ctx.note.set("");
                            u2.ctx.refresh();
                        }
                        Err(e) => {
                            go.set_sensitive(true);
                            note.say("bad", &u2.ctx.err_text(&e));
                            let at = netset::field_of(&e.key);
                            if let Some((_, w)) = fields.iter().find(|(k, _)| Some(*k) == at) {
                                w.grab_focus();
                            }
                        }
                    });
                }
            };
            if u.needs_pw.get() {
                dialogs::ask_password(&u.ctx, &d, "net.ip.pw", move |pw| send(Some(pw)));
            } else {
                send(None);
            }
        });
        dialog.present(Some(from));
    }
}
