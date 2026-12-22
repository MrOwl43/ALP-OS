// SPDX-License-Identifier: AGPL-3.0-or-later
//! The top bar on every page, as in the 0.2.7 console (T18, T57): on the
//! left the way home and the name with the test-version tag; on the right
//! the network with the address phones use, the backup disk, the battery,
//! the clock, the overall status, settings and power.

use std::cell::Cell;

use alp_screen::i18n::Texts;
use alp_screen::model::Level;
use alp_screen::model::bar::{Bar, Net};
use gtk4::prelude::*;

use crate::style::{self, Tone};

pub struct TopBar {
    pub root: gtk4::CenterBox,
    /// Goes home (wired in main.rs); hidden on home and when locked.
    pub home: gtk4::Button,
    pub settings: gtk4::Button,
    pub power: gtk4::Button,
    /// Locks the screen (UX review proposal 2: a small icon here instead of
    /// the biggest button on Home). Hidden until [`Self::on_lock`] wires it.
    lock: gtk4::Button,
    lock_wired: Cell<bool>,
    title: gtk4::Label,
    tag: gtk4::Label,
    net_icon: gtk4::Image,
    ip: gtk4::Label,
    net: gtk4::Box,
    disk: gtk4::Image,
    battery: gtk4::Box,
    battery_icon: gtk4::Image,
    battery_text: gtk4::Label,
    clock: gtk4::Label,
    status: gtk4::Image,
    /// The (i) button: opens the messages (wired in main.rs).
    pub errors: gtk4::Button,
    /// The network, backup disk and battery icons as buttons (owner,
    /// 2026-12-01: what looks clickable must work): Settings > Network,
    /// Backup Disk, Power (wired in main.rs). Only while signed in and
    /// not in the first setup; else they are plain pictures.
    pub net_btn: gtk4::Button,
    pub disk_btn: gtk4::Button,
    pub battery_btn: gtk4::Button,
    /// The clock: opens Settings > Date and time (owner, 2026-12-07).
    pub clock_btn: gtk4::Button,
    dot: gtk4::Box,
}

fn stat() -> gtk4::Box {
    gtk4::Box::builder()
        .spacing(style::px(6))
        .valign(gtk4::Align::Center)
        .css_classes(["stat"])
        .focusable(false)
        .build()
}

impl TopBar {
    pub fn new(texts: &Texts) -> Self {
        let home = style::button(
            "go-home-symbolic",
            &texts.t("tray.home"),
            &["home-btn", "flat"],
        );
        home.set_visible(false);
        let title = gtk4::Label::builder()
            .label(texts.t("app.name"))
            .css_classes(["brand"])
            .build();
        let tag = gtk4::Label::builder()
            .css_classes(["tag"])
            .valign(gtk4::Align::Center)
            .visible(false)
            .build();
        let start = gtk4::Box::builder().spacing(style::px(12)).build();
        start.append(&title);
        start.append(&tag);

        let net = stat();
        let net_icon = style::icon("network-wired-symbolic", 18);
        let ip = gtk4::Label::builder().css_classes(["ip"]).build();
        net.append(&net_icon);
        net.append(&ip);
        let disk = style::icon("drive-harddisk-symbolic", 18);
        disk.add_css_class("stat");
        disk.set_accessible_role(gtk4::AccessibleRole::Img);
        let battery = stat();
        let battery_icon = style::icon("battery-full-symbolic", 18);
        let battery_text = gtk4::Label::new(None);
        battery.append(&battery_icon);
        battery.append(&battery_text);
        battery.set_visible(false);
        let clock = gtk4::Label::builder().css_classes(["stat"]).build();
        // (i): the overall status; pressing it opens the messages. A small
        // dot says something new happened (orange: needs you, red: broken).
        let status = style::icon("object-select-symbolic", 20);
        status.add_css_class("stat");
        let dot = gtk4::Box::builder()
            .css_classes(["errdot"])
            .halign(gtk4::Align::End)
            .valign(gtk4::Align::Start)
            .visible(false)
            .can_target(false)
            .build();
        let overlay = gtk4::Overlay::builder().child(&status).build();
        overlay.add_overlay(&dot);
        let errors = gtk4::Button::builder()
            .css_classes(["flat"])
            .child(&overlay)
            .build();
        let settings = gtk4::Button::from_icon_name("alp-settings-symbolic");
        settings.add_css_class("flat");
        style::name(&settings, &texts.t("home.settings"));
        settings.set_visible(false);
        let power = gtk4::Button::from_icon_name("system-shutdown-symbolic");
        power.add_css_class("flat");
        style::name(&power, &texts.t("tray.power"));
        power.set_visible(false);
        let lock = gtk4::Button::from_icon_name("system-lock-screen-symbolic");
        lock.add_css_class("flat");
        style::name(&lock, &texts.t("home.lock"));
        lock.set_visible(false);
        let stat_btn = |child: &gtk4::Widget| {
            gtk4::Button::builder()
                .css_classes(["flat", "stat-btn"])
                .child(child)
                .build()
        };
        let net_btn = stat_btn(net.upcast_ref());
        let disk_btn = stat_btn(disk.upcast_ref());
        let battery_btn = stat_btn(battery.upcast_ref());
        let clock_btn = stat_btn(clock.upcast_ref());
        // Review A4: every icon-only button has an accessible name. The
        // network and disk tooltips are live text, so only the label is set.
        net_btn.update_property(&[gtk4::accessible::Property::Label(
            &texts.t("topbar.network"),
        )]);
        disk_btn.update_property(&[gtk4::accessible::Property::Label(&texts.t("topbar.disks"))]);
        style::name(&battery_btn, &texts.t("topbar.battery"));
        style::name(&clock_btn, &texts.t("topbar.clock"));
        style::name(&errors, &texts.t("topbar.status"));
        let end = gtk4::Box::builder().spacing(style::px(4)).build();
        for w in [
            net_btn.upcast_ref::<gtk4::Widget>(),
            disk_btn.upcast_ref(),
            battery_btn.upcast_ref(),
            clock_btn.upcast_ref(),
            errors.upcast_ref(),
            settings.upcast_ref(),
            // Home sits left of the power button (spec R21).
            home.upcast_ref(),
            lock.upcast_ref(),
            power.upcast_ref(),
        ] {
            end.append(w);
        }
        let root = gtk4::CenterBox::builder()
            .css_classes(["topbar"])
            .start_widget(&start)
            .end_widget(&end)
            .build();
        TopBar {
            root,
            home,
            settings,
            power,
            lock,
            lock_wired: Cell::new(false),
            title,
            tag,
            net_icon,
            ip,
            net,
            disk,
            battery,
            battery_icon,
            battery_text,
            clock,
            status,
            errors,
            net_btn,
            clock_btn,
            disk_btn,
            battery_btn,
            dot,
        }
    }

    /// What the lock icon does; from then on it shows while signed in.
    #[expect(dead_code, reason = "main.rs wires it: docs/plans/0.3-ux-review.md")]
    pub fn on_lock(&self, f: impl Fn() + 'static) {
        self.lock_wired.set(true);
        self.lock.connect_clicked(move |_| f());
    }

    /// The dot by message kind (0.2.88 messages): the most serious unread
    /// kind's colour, hidden when there is none.
    pub fn set_kind_dot(&self, kind: Option<alp_screen::msgkind::Kind>) {
        self.dot.remove_css_class("warn");
        self.dot.remove_css_class("bad");
        for k in alp_screen::msgkind::ALL {
            self.dot.remove_css_class(k.css_class());
        }
        if let Some(k) = kind {
            self.dot.add_css_class(k.css_class());
        }
        self.dot.set_visible(kind.is_some());
    }

    /// Shows the state. `open`: the console is signed in; `setup`: the
    /// first-start pages are on; `page`: the stack's page.
    pub fn show(&self, t: &Texts, b: &Bar, page: &str, open: bool, setup: bool) {
        // Left: the way home from the pages that have no Back of their own;
        // the page's name.
        let signed_in = open && !setup;
        let everyday = signed_in && matches!(page, "settings" | "gallery");
        self.home.set_visible(everyday);
        self.lock.set_visible(signed_in && self.lock_wired.get());
        let name = match page {
            "settings" => t.t("bar.settings"),
            "gallery" => t.t("bar.gallery"),
            _ => t.t("app.name"),
        };
        self.title.set_label(&name);
        self.tag.set_label(b.version.as_deref().unwrap_or_default());
        self.tag.set_visible(b.version.is_some() && !everyday);
        // The status icons open their settings only when Settings can be
        // opened (signed in, setup finished); else they only show.
        for btn in [
            &self.net_btn,
            &self.disk_btn,
            &self.battery_btn,
            &self.clock_btn,
        ] {
            btn.set_can_target(signed_in);
            btn.set_focusable(signed_in);
        }

        // Network and the address phones use.
        let (icon, label) = match &b.net {
            Net::Off => ("network-offline-symbolic", t.t("tray.net.off")),
            Net::Waiting => ("network-wired-acquiring-symbolic", t.t("tray.net.waiting")),
            Net::Cable => ("network-wired-symbolic", t.t("tray.net.cable")),
            Net::Wifi(name, signal) => (
                match signal {
                    Some(0) => "network-wireless-signal-none-symbolic",
                    Some(1) => "network-wireless-signal-weak-symbolic",
                    Some(2) => "network-wireless-signal-ok-symbolic",
                    Some(3) => "network-wireless-signal-good-symbolic",
                    _ => "network-wireless-signal-excellent-symbolic",
                },
                t.fill("tray.net.wifi", &[("name", name)]),
            ),
        };
        self.net_icon.set_icon_name(Some(icon));
        let online = !matches!(b.net, Net::Off | Net::Waiting);
        (if online { Tone::Ok } else { Tone::Warn }).apply(&self.net_icon);
        match &b.ip {
            Some(ip) if online => {
                self.ip.set_label(ip);
                style::name(
                    &self.net,
                    &format!("{label} · {}", t.fill("tray.ip", &[("ip", ip)])),
                );
            }
            _ => {
                self.ip.set_label(&if online {
                    String::new()
                } else {
                    t.t("tray.net.none")
                });
                style::name(&self.net, &label);
            }
        }
        self.net_btn
            .set_tooltip_text(self.net.tooltip_text().as_deref());

        // Backup disk.
        match b.disk {
            Some((key, tone)) => {
                let free = alp_screen::model::home::size(b.free_bytes);
                style::name(&self.disk, &t.fill(key, &[("free", &free)]));
                Tone::from(tone).apply(&self.disk);
                self.disk.set_visible(true);
            }
            None => self.disk.set_visible(false),
        }
        self.disk_btn.set_visible(self.disk.is_visible());

        // Battery.
        match b.battery {
            Some((p, charging)) => {
                let level = match p {
                    0..=10 => "empty",
                    11..=35 => "low",
                    36..=75 => "good",
                    _ => "full",
                };
                let name = if charging {
                    format!("battery-{level}-charging-symbolic")
                } else {
                    format!("battery-{level}-symbolic")
                };
                self.battery_icon.set_icon_name(Some(&name));
                let tone = match (charging, p) {
                    (false, 0..=10) => Some(Tone::Bad),
                    (false, 11..=20) => Some(Tone::Warn),
                    _ => None,
                };
                for x in Tone::ALL {
                    self.battery.remove_css_class(x.class());
                }
                if let Some(x) = tone {
                    self.battery.add_css_class(x.class());
                }
                self.battery_text.set_label(&format!("{p}%"));
                let key = if charging {
                    "tray.battery.charging"
                } else {
                    "tray.battery"
                };
                style::name(&self.battery, &t.fill(key, &[("n", &p.to_string())]));
                self.battery.set_visible(true);
            }
            None => self.battery.set_visible(false),
        }
        self.battery_btn.set_visible(self.battery.is_visible());

        // Clock (the computer's local time).
        if let Ok(now) = crate::welcome::now()
            && let Ok(s) = now.format("%H:%M")
        {
            self.clock.set_label(&s);
        }

        // Overall status: icon, colour and words together.
        let (icon, tone) = match b.level {
            Level::Ok | Level::Note => ("object-select-symbolic", Tone::Ok),
            Level::Action => ("dialog-warning-symbolic", Tone::Warn),
            Level::Now | Level::Critical => ("dialog-error-symbolic", Tone::Bad),
        };
        self.status.set_icon_name(Some(icon));
        tone.apply(&self.status);
        let level = match b.level {
            Level::Ok => "ok",
            Level::Note => "note",
            Level::Action => "action",
            Level::Now => "now",
            Level::Critical => "critical",
        };
        style::name(
            &self.errors,
            &format!("{}: {}", t.t("tray.errors"), t.t(&format!("lv.{level}"))),
        );
        self.errors
            .set_tooltip_text(Some(&t.t(&format!("lv.{level}"))));

        // The messages lead into Settings: only when signed in.
        self.errors.set_sensitive(open);
        self.settings
            .set_visible(signed_in && matches!(page, "home" | "gallery"));
        // Not while disks are being written (install, archive being made).
        self.power
            .set_visible(open && !matches!(page, "install-progress" | "setup-pool"));
    }
}
