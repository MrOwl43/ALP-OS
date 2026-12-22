// SPDX-License-Identifier: AGPL-3.0-or-later
//! The small Settings pages: Time and language, Power, and About (version,
//! updates, the computer's parts, credits). Every row says what it does in
//! words from the texts file, and every button shows its result.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use alp_screen::about::{self, UpdateAction};
use alp_screen::set;
use alp_screen::start;
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};

use crate::dialogs::Ctx;
use crate::style::{self, Tone};

/// A settings row with a coloured icon in front. Titles and subtitles are
/// plain text (no markup), whatever they hold.
pub fn row(title: &str, subtitle: &str, icon: &str, tone: Tone) -> adw::ActionRow {
    let r = adw::ActionRow::builder()
        .title(title)
        .use_markup(false)
        .build();
    r.set_subtitle(subtitle);
    r.add_prefix(&style::chip(icon, tone, 20));
    r
}

/// Asks before a step that cannot be taken back; `f` runs after "yes".
pub fn confirm(
    ctx: &Ctx,
    anchor: &impl IsA<gtk4::Widget>,
    title: &str,
    body: &str,
    yes: &str,
    f: impl Fn() + 'static,
) {
    let d = adw::AlertDialog::new(Some(title), Some(body));
    d.add_responses(&[("cancel", &ctx.t("common.cancel")), ("yes", yes)]);
    d.set_response_appearance("yes", adw::ResponseAppearance::Destructive);
    d.set_default_response(Some("cancel"));
    d.set_close_response("cancel");
    d.connect_response(None, move |_, r| {
        if r == "yes" {
            f();
        }
    });
    d.present(Some(anchor));
}

fn page() -> adw::PreferencesPage {
    let p = adw::PreferencesPage::new();
    p.set_vexpand(true);
    p
}

/// Switch off or restart, through alpd.
pub fn power_off(ctx: &Ctx, restart: bool) {
    // The shared progress page sends it and shows every step.
    let _ = ctx.tx.send(crate::Msg::PowerStart(restart));
}

// ---------------------------------------------------------------- Time

pub struct TimeUi {
    ctx: Ctx,
    pub page: adw::PreferencesPage,
    clock: adw::ActionRow,
    sync: gtk4::Button,
    pub zone: adw::ActionRow,
    pub zone_btn: gtk4::Button,
    /// The line under the clock row's title: the time, then what the last
    /// "Sync now" said.
    extra: RefCell<String>,
    syncing: Cell<bool>,
    last: RefCell<Option<Value>>,
}

impl TimeUi {
    pub fn new(ctx: &Ctx) -> Rc<Self> {
        let page = page();
        let g = adw::PreferencesGroup::new();
        let clock = row(
            &ctx.t("set.clock"),
            "",
            "preferences-system-time-symbolic",
            Tone::Teal,
        );
        let sync = style::button("view-refresh-symbolic", &ctx.t("set.sync"), &[]);
        sync.set_valign(gtk4::Align::Center);
        clock.add_suffix(&sync);
        g.add(&clock);
        let zone = row(&ctx.t("set.zone"), "", "mark-location-symbolic", Tone::Teal);
        let zone_btn = style::button("go-next-symbolic", &ctx.t("set.zone.change"), &[]);
        zone_btn.set_valign(gtk4::Align::Center);
        zone.add_suffix(&zone_btn);
        g.add(&zone);
        page.add(&g);

        let lang_group = adw::PreferencesGroup::new();
        let lang = row(
            &ctx.t("set.lang"),
            &ctx.t("set.lang.d"),
            "preferences-desktop-locale-symbolic",
            Tone::Blue,
        );
        let name = gtk4::Label::builder()
            .label(ctx.t("lang.en"))
            .css_classes(["row-sub"])
            .valign(gtk4::Align::Center)
            .build();
        lang.add_suffix(&name);
        lang_group.add(&lang);
        page.add(&lang_group);

        let ui = Rc::new(TimeUi {
            ctx: ctx.clone(),
            page,
            clock,
            sync,
            zone,
            zone_btn,
            extra: RefCell::new(String::new()),
            syncing: Cell::new(false),
            last: RefCell::new(None),
        });
        let u = ui.clone();
        ui.sync.connect_clicked(move |_| u.start_sync());
        ui
    }

    pub fn update(&self, w: &Value) {
        self.sync.set_visible(set::has(w, "clock_sync"));
        self.clock
            .set_visible(set::has(w, "clock") || w["clock"].is_object());
        if let Some(c) = start::clock(w) {
            let key = if c.synced {
                "set.clock.synced"
            } else if c.base.as_deref() == Some("local") {
                "set.clock.byhand"
            } else {
                "set.clock.unsure"
            };
            let mut line = format!(
                "{}. {}",
                crate::welcome::wall(c.now as i64, c.zone.as_deref()),
                self.ctx.t(key)
            );
            let extra = self.extra.borrow();
            if !extra.is_empty() {
                line.push('\n');
                line.push_str(&extra);
            }
            self.clock.set_subtitle(&line);
            self.zone.set_subtitle(&format!(
                "{}. {}",
                start::zone_name(c.zone.as_deref()),
                self.ctx.t("set.zone.d")
            ));
        }
        *self.last.borrow_mut() = Some(w.clone());
    }

    fn say(&self, s: &str) {
        *self.extra.borrow_mut() = s.to_string();
        // Clone first: `update` writes `last`, and an `if let` scrutinee
        // keeps its borrow alive through the block (0.2.87 "Sync now" crash).
        let last = self.last.borrow().clone();
        if let Some(w) = last {
            self.update(&w);
        }
    }

    /// "Sync now": ask alpd, then watch the clock for a while.
    fn start_sync(self: &Rc<Self>) {
        if self.syncing.replace(true) {
            return;
        }
        self.sync.set_sensitive(false);
        self.say(&self.ctx.t("set.sync.wait"));
        let before = self
            .last
            .borrow()
            .as_ref()
            .and_then(|w| w["clock"]["synced_at"].as_u64());
        let u = self.clone();
        self.ctx
            .post("live/clock/sync", json!({}), move |r| match r {
                Err(e) => {
                    u.say("");
                    u.ctx.fail(&e);
                    u.done();
                }
                Ok(_) => u.watch(before, 0),
            });
    }

    fn done(&self) {
        self.syncing.set(false);
        self.sync.set_sensitive(true);
    }

    fn watch(self: &Rc<Self>, before: Option<u64>, tries: u32) {
        let u = self.clone();
        self.ctx.run(
            |c| c.get("live/state"),
            move |r| {
                if let Ok(w) = r {
                    let synced = w["clock"]["synced"].as_bool() == Some(true);
                    let at = w["clock"]["synced_at"].as_u64();
                    if synced && at != before {
                        u.say(&u.ctx.t("set.sync.ok"));
                        u.update(&w);
                        u.done();
                        u.ctx.refresh();
                        return;
                    }
                    if tries >= 9 {
                        let online = w["network"]["online"].as_bool() == Some(true);
                        u.say(&u.ctx.t(if online {
                            "set.sync.fail"
                        } else {
                            "set.sync.offline"
                        }));
                        u.done();
                        return;
                    }
                } else if tries >= 9 {
                    u.say("");
                    u.done();
                    return;
                }
                let u2 = u.clone();
                glib::timeout_add_local_once(Duration::from_secs(2), move || {
                    u2.watch(before, tries + 1)
                });
            },
        );
    }
}

// --------------------------------------------------------------- Power

pub struct PowerUi {
    pub page: adw::PreferencesPage,
    battery: adw::ActionRow,
    ctx: Ctx,
}

impl PowerUi {
    pub fn new(ctx: &Ctx) -> Rc<Self> {
        let page = page();
        let g = adw::PreferencesGroup::new();
        // Titles say what happens, the buttons act; no title repeats its
        // button (UX review 0.2.86, P1 daily 3).
        let restart = row(
            &crate::setup::text(
                &ctx.texts,
                "set.power.restart.title",
                "Start the computer again",
            ),
            &ctx.t("set.power.restart.d"),
            "system-reboot-symbolic",
            Tone::Blue,
        );
        let restart_btn = style::button("system-reboot-symbolic", &ctx.t("power.restart.yes"), &[]);
        restart_btn.set_valign(gtk4::Align::Center);
        restart.add_suffix(&restart_btn);
        let off = row(
            &crate::setup::text(&ctx.texts, "set.power.off.title", "Shut down the computer"),
            &ctx.t("set.off.d"),
            "system-shutdown-symbolic",
            Tone::Warn,
        );
        let off_btn = style::button(
            "system-shutdown-symbolic",
            &ctx.t("power.yes"),
            &["destructive-action"],
        );
        off_btn.set_valign(gtk4::Align::Center);
        off.add_suffix(&off_btn);
        g.add(&restart);
        g.add(&off);
        let battery = row(
            &ctx.t("pc.battery.now"),
            "",
            "battery-good-symbolic",
            Tone::Ok,
        );
        battery.set_visible(false);
        g.add(&battery);
        page.add(&g);
        {
            let c = ctx.clone();
            restart_btn.connect_clicked(move |b| {
                let c2 = c.clone();
                confirm(
                    &c,
                    b,
                    &c.t("power.restart.title"),
                    &c.t("power.restart.sub"),
                    &c.t("power.restart.yes"),
                    move || power_off(&c2, true),
                );
            });
            let c = ctx.clone();
            off_btn.connect_clicked(move |b| {
                let c2 = c.clone();
                confirm(
                    &c,
                    b,
                    &c.t("power.title"),
                    &c.t("power.sub"),
                    &c.t("power.yes"),
                    move || power_off(&c2, false),
                );
            });
        }
        Rc::new(PowerUi {
            page,
            battery,
            ctx: ctx.clone(),
        })
    }

    pub fn update(&self, w: &Value) {
        match about::battery_now(w, &self.ctx.texts) {
            Some(t) => {
                self.battery.set_subtitle(&t);
                self.battery.set_visible(true);
            }
            None => self.battery.set_visible(false),
        }
    }
}

// --------------------------------------------------------------- About

/// What the credits list names (name, licence, text key).
const CREDITS: [(&str, &str, &str); 10] = [
    ("Immich", "AGPL-3.0", "credit.immich"),
    ("Debian", "various", "credit.debian"),
    ("systemd", "LGPL-2.1", "credit.systemd"),
    ("Chromium", "BSD-3-Clause", "credit.chromium"),
    ("cage", "MIT", "credit.cage"),
    ("gocryptfs", "MIT", "credit.gocryptfs"),
    ("cryptsetup", "GPL-2.0", "credit.cryptsetup"),
    ("nginx", "BSD-2-Clause", "credit.nginx"),
    ("PostgreSQL", "PostgreSQL", "credit.postgres"),
    ("Noto Sans", "OFL-1.1", "credit.noto"),
];

pub struct AboutUi {
    ctx: Ctx,
    pub page: adw::PreferencesPage,
    version: adw::ActionRow,
    build: adw::ActionRow,
    /// Security: a padlock that follows the archive's protection.
    security: adw::ActionRow,
    security_icon: gtk4::Image,
    /// The padlock chip at the end of the security row (demo 0.28).
    security_chip: gtk4::Label,
    /// The ALP-Archive card (only once there is an archive).
    archive: adw::PreferencesGroup,
    /// What the family calls it (demo 0.28 "Archive name").
    archive_name: adw::ActionRow,
    /// "ALP-OS Password: Set / Not set".
    password: adw::ActionRow,
    update: adw::ActionRow,
    update_btn: gtk4::Button,
    update_spin: gtk4::Spinner,
    action: Cell<Option<UpdateAction>>,
    specs: adw::PreferencesGroup,
    spec_rows: RefCell<Vec<adw::ActionRow>>,
    last_specs: RefCell<Vec<about::Spec>>,
}

impl AboutUi {
    pub fn new(ctx: &Ctx) -> Rc<Self> {
        let page = page();
        // Demo 0.28 (S15): an ALP-OS card, then an ALP-Archive card.
        let g = adw::PreferencesGroup::new();
        let version = row(&ctx.t("about3.alpos"), "", "computer-symbolic", Tone::Blue);
        let password = row(
            &ctx.t("lock3.password"),
            "",
            "dialog-password-symbolic",
            Tone::Warn,
        );
        let build = row(
            &ctx.t("about.build"),
            "",
            "applications-engineering-symbolic",
            Tone::Grey,
        );
        build.set_visible(false);
        let security = adw::ActionRow::builder()
            .title(ctx.t("about3.sec.title"))
            .build();
        let security_icon = style::chip("dialog-question-symbolic", Tone::Grey, 20);
        security.add_prefix(&security_icon);
        let security_chip = gtk4::Label::builder()
            .css_classes(["pill-chip"])
            .valign(gtk4::Align::Center)
            .build();
        security.add_suffix(&security_chip);
        let archive = adw::PreferencesGroup::builder()
            .title(ctx.t("about3.archive"))
            .visible(false)
            .build();
        let archive_name = row(&ctx.t("name3.label"), "", "alp:person", Tone::Violet);
        archive.add(&archive_name);
        archive.add(&security);
        let update = row(
            &ctx.t("upd.title"),
            "",
            "software-update-available-symbolic",
            Tone::Ok,
        );
        update.set_visible(false);
        let update_btn = style::button("view-refresh-symbolic", &ctx.t("upd.check"), &[]);
        update_btn.set_valign(gtk4::Align::Center);
        let update_spin = gtk4::Spinner::builder()
            .valign(gtk4::Align::Center)
            .visible(false)
            .build();
        update.add_suffix(&update_spin);
        update.add_suffix(&update_btn);
        g.add(&version);
        g.add(&password);
        g.add(&build);
        g.add(&update);
        page.add(&g);
        page.add(&archive);

        let specs = adw::PreferencesGroup::builder()
            .title(ctx.t("about.hw"))
            .build();
        page.add(&specs);

        let credits = adw::PreferencesGroup::builder()
            .title(ctx.t("about.credits"))
            .description(ctx.t("about.credits.d"))
            .build();
        for (name, licence, what) in CREDITS {
            let r = adw::ActionRow::builder()
                .title(name)
                .use_markup(false)
                .build();
            r.set_subtitle(&format!("{licence} · {}", ctx.t(what)));
            credits.add(&r);
        }
        page.add(&credits);

        let ui = Rc::new(AboutUi {
            ctx: ctx.clone(),
            page,
            version,
            build,
            security,
            security_icon,
            security_chip,
            archive,
            archive_name,
            password,
            update,
            update_btn,
            update_spin,
            action: Cell::new(None),
            specs,
            spec_rows: RefCell::new(Vec::new()),
            last_specs: RefCell::new(Vec::new()),
        });
        let u = ui.clone();
        ui.update_btn.connect_clicked(move |b| u.press(b));
        ui
    }

    fn press(self: &Rc<Self>, b: &gtk4::Button) {
        let Some(a) = self.action.get() else { return };
        match a {
            UpdateAction::Restart => {
                let c = self.ctx.clone();
                confirm(
                    &self.ctx,
                    b,
                    &self.ctx.t("power.restart.title"),
                    &self.ctx.t("power.restart.sub"),
                    &self.ctx.t("power.restart.yes"),
                    move || power_off(&c, true),
                );
            }
            UpdateAction::Check | UpdateAction::Install => {
                let path = if a == UpdateAction::Check {
                    "live/update/check"
                } else {
                    "live/update/apply"
                };
                b.set_sensitive(false);
                self.update
                    .set_subtitle(&self.ctx.t(if a == UpdateAction::Check {
                        "upd.checking"
                    } else {
                        "upd.starting"
                    }));
                self.update_spin.set_visible(true);
                self.update_spin.start();
                let u = self.clone();
                self.ctx.post(path, json!({}), move |r| {
                    if let Err(e) = r {
                        u.ctx.fail(&e);
                        u.update_btn.set_sensitive(true);
                        u.update_spin.stop();
                        u.update_spin.set_visible(false);
                    }
                    // The state shows the job's progress and its end.
                    u.ctx.refresh();
                });
            }
        }
    }

    pub fn update(&self, w: &Value) {
        let t = &self.ctx.texts;
        let v = alp_screen::about_view::about_view(w);
        // One product name on screen (UX review P1 daily 6).
        let version = match &v.version {
            Some(ver) => t.fill("about3.version", &[("v", ver)]),
            None => w["system"]["release"]
                .as_str()
                .unwrap_or("ALPArchive")
                .replacen("ALP-OS", "ALPArchive", 1),
        };
        self.version
            .set_subtitle(&gtk4::glib::markup_escape_text(&format!(
                "{version} · {}",
                t.t(v.mode.key())
            )));
        self.password.set_subtitle(&t.t(if v.password_set {
            "about3.pw.set"
        } else {
            "about3.pw.none"
        }));
        self.archive.set_visible(v.security.is_some());
        self.archive_name
            .set_subtitle(&gtk4::glib::markup_escape_text(
                &v.archive_name.unwrap_or_else(|| t.t("about3.name.none")),
            ));
        if let Some(sec) = v.security {
            self.security
                .set_subtitle(&gtk4::glib::markup_escape_text(&t.t(sec.key)));
            self.security_chip.set_label(&t.t(sec.chip.key()));
            self.security_icon.set_icon_name(Some(if sec.closed {
                "channel-secure-symbolic"
            } else {
                "channel-insecure-symbolic"
            }));
            for tc in [Tone::Ok, Tone::Warn, Tone::Bad, Tone::Blue, Tone::Grey] {
                self.security_icon.remove_css_class(tc.class());
                self.security_chip.remove_css_class(tc.class());
            }
            let tone = match sec.chip {
                alp_screen::home_view::Chip::Encrypted => Tone::Blue,
                alp_screen::home_view::Chip::NotEncrypted => Tone::Warn,
                _ => Tone::Grey,
            };
            self.security_icon.add_css_class(tone.class());
            self.security_chip.add_css_class(tone.class());
        }
        match w["system"]["build"].as_str().filter(|b| !b.is_empty()) {
            Some(b) => {
                self.build.set_subtitle(b);
                self.build.set_visible(true);
            }
            None => self.build.set_visible(false),
        }
        match about::update_view(w, t).filter(|_| set::has(w, "update")) {
            Some(v) => {
                self.update.set_visible(true);
                self.update.set_subtitle(&v.text);
                self.action.set(v.action.as_ref().map(|a| a.0));
                match &v.action {
                    Some((_, label)) => {
                        style::set_button_text(&self.update_btn, label);
                        self.update_btn.set_visible(true);
                        self.update_btn.set_sensitive(true);
                    }
                    None => self.update_btn.set_visible(false),
                }
                self.update_spin.set_visible(v.busy);
                if v.busy {
                    self.update_spin.start();
                } else {
                    self.update_spin.stop();
                }
            }
            None => self.update.set_visible(false),
        }
        let specs = about::specs(w, t);
        if *self.last_specs.borrow() != specs {
            for r in self.spec_rows.borrow_mut().drain(..) {
                self.specs.remove(&r);
            }
            let mut rows = Vec::new();
            for s in &specs {
                let r = adw::ActionRow::builder()
                    .title(&s.label)
                    .use_markup(false)
                    .subtitle_selectable(true)
                    .build();
                r.set_subtitle(&s.values.join("\n"));
                self.specs.add(&r);
                rows.push(r);
            }
            *self.spec_rows.borrow_mut() = rows;
            *self.last_specs.borrow_mut() = specs;
        }
    }
}
