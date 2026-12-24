// SPDX-License-Identifier: AGPL-3.0-or-later
//! The top bar on every page, as in demo 0.28 (`render()`, owner-approved):
//! power on the left; on setup pages the setup's progress in the middle and
//! only the battery and the light/dark switch on the right; on app pages
//! the logo and name on the left, the clock in the middle, and the
//! light/dark switch, notifications, network, battery and Settings on the
//! right. Which items show is [`alp_screen::topbar_layout`]. The keyboard
//! layout button shows only with more than one layout (ADR 0059).

use std::cell::Cell;

use alp_screen::i18n::Texts;
use alp_screen::model::bar::{Bar, Net};
use alp_screen::topbar_layout::{ACT_KEYS, Item, layout};
use gtk4::prelude::*;

use crate::style::{self, Tone};

/// A demo icon in the bar, drawn again in the text colour when the
/// light/dark switch changes.
struct Glyph {
    img: gtk4::Image,
    id: Cell<&'static str>,
    size: i32,
    /// Its colour, when it is not the bar's text colour (Power).
    own: Option<fn() -> &'static str>,
}

impl Glyph {
    fn new(id: &'static str, size: i32) -> Self {
        Self::coloured(id, size, None)
    }

    fn coloured(id: &'static str, size: i32, own: Option<fn() -> &'static str>) -> Self {
        let img = style::demo_icon(id, size, own.map_or_else(ink, |f| f()));
        // Its own size, not the button's height.
        img.set_halign(gtk4::Align::Center);
        img.set_valign(gtk4::Align::Center);
        Glyph {
            img,
            id: Cell::new(id),
            size,
            own,
        }
    }

    fn paint(&self) {
        let ink = self.own.map_or_else(ink, |f| f());
        style::paint_demo_icon(&self.img, self.id.get(), self.size, ink);
    }

    fn set(&self, id: &'static str) {
        if self.id.get() != id {
            self.id.set(id);
            self.paint();
        }
    }
}

/// The mark of a battery that charges.
const BOLT: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><path d="M13 2 4 14h6l-1 8 9-12h-6z"/></svg>"##;

/// The bar's text colour (`.topbar` in style.rs).
fn ink() -> &'static str {
    if style::dark() { "#ffffff" } else { "#1d1d1f" }
}

/// Power stands out from the other buttons (demo: `.pwr`).
fn coral() -> &'static str {
    if style::dark() { "#ff7b63" } else { "#c4351c" }
}

pub struct TopBar {
    pub root: gtk4::CenterBox,
    /// Goes home (wired in main.rs); only on Settings and the gallery.
    pub home: gtk4::Button,
    pub settings: gtk4::Button,
    pub power: gtk4::Button,
    /// The light/dark switch (wired in main.rs).
    pub theme: gtk4::Button,
    /// The bell: notifications and logs (wired in main.rs). A dot when
    /// something is unread.
    pub errors: gtk4::Button,
    /// The keyboard layout in use; a click is the next one. Also on the
    /// lock screen.
    keyboard: gtk4::Button,
    /// Network and battery open their settings (owner, 2026-12-01: what
    /// looks clickable must work), only while signed in after setup.
    pub net_btn: gtk4::Button,
    pub battery_btn: gtk4::Button,
    /// The clock: opens Settings > Date and time (owner, 2026-12-07).
    pub clock_btn: gtk4::Button,
    logo: gtk4::Box,
    title: gtk4::Label,
    tag: gtk4::Label,
    acts: gtk4::Box,
    act_bars: Vec<gtk4::Box>,
    act_name: gtk4::Label,
    clock: gtk4::Label,
    ip: gtk4::Label,
    battery_text: gtk4::Label,
    bolt: gtk4::Image,
    right: gtk4::Box,
    dot: gtk4::Box,
    power_g: Glyph,
    logo_g: Glyph,
    theme_g: Glyph,
    bell_g: Glyph,
    kb_g: Glyph,
    net_g: Glyph,
    bat_g: Glyph,
    gear_g: Glyph,
    painted_dark: Cell<bool>,
    /// The page's own button ([`Self::add_end`]), kept first.
    extra: std::cell::RefCell<Option<gtk4::Widget>>,
}

fn flat(child: &impl IsA<gtk4::Widget>) -> gtk4::Button {
    gtk4::Button::builder()
        .css_classes(["flat", "stat-btn"])
        .child(child)
        .valign(gtk4::Align::Center)
        .build()
}

impl TopBar {
    pub fn new(texts: &Texts) -> Self {
        let power_g = Glyph::coloured("power", 22, Some(coral));
        let power = flat(&power_g.img);
        style::name(&power, &texts.t("tray.power"));
        power.set_visible(false);

        let logo_g = Glyph::new("alp", 34);
        let title = gtk4::Label::builder()
            .label(texts.t("bar.name"))
            .css_classes(["brand"])
            .build();
        let tag = gtk4::Label::builder()
            .css_classes(["tag"])
            .valign(gtk4::Align::Center)
            .visible(false)
            .build();
        let logo = gtk4::Box::builder().spacing(style::px(8)).build();
        // Its place is 26 wide, as in the demo.
        logo_g.img.add_css_class("bar-logo");
        logo.append(&logo_g.img);
        logo.append(&title);
        logo.append(&tag);
        let home = style::button(
            "go-home-symbolic",
            &texts.t("tray.home"),
            &["home-btn", "flat"],
        );
        home.set_visible(false);
        let start = gtk4::Box::builder().spacing(style::px(14)).build();
        start.append(&power);
        start.append(&logo);
        start.append(&home);

        // Middle: the setup's act, or the clock.
        let acts = gtk4::Box::builder()
            .spacing(style::px(10))
            .valign(gtk4::Align::Center)
            .visible(false)
            .build();
        let bars_box = gtk4::Box::builder()
            .spacing(style::px(6))
            .valign(gtk4::Align::Center)
            .build();
        bars_box.set_accessible_role(gtk4::AccessibleRole::Presentation);
        let act_bars: Vec<gtk4::Box> = (0..ACT_KEYS.len())
            .map(|_| {
                let b = gtk4::Box::builder()
                    .css_classes(["act-bar"])
                    .valign(gtk4::Align::Center)
                    .build();
                bars_box.append(&b);
                b
            })
            .collect();
        let act_name = gtk4::Label::builder().css_classes(["act-name"]).build();
        acts.append(&bars_box);
        acts.append(&act_name);
        let clock = gtk4::Label::builder().css_classes(["stat"]).build();
        let clock_btn = flat(&clock);
        style::name(&clock_btn, &texts.t("topbar.clock"));
        let middle = gtk4::Box::builder().build();
        middle.append(&acts);
        middle.append(&clock_btn);

        // Right.
        let theme_g = Glyph::new("sun", 22);
        let theme = flat(&theme_g.img);
        let bell_g = Glyph::new("bell", 22);
        let dot = gtk4::Box::builder()
            .css_classes(["errdot"])
            .halign(gtk4::Align::End)
            .valign(gtk4::Align::Start)
            .visible(false)
            .can_target(false)
            .build();
        // As big as the bell, so the dot stands on its shoulder.
        let overlay = gtk4::Overlay::builder()
            .child(&bell_g.img)
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::Center)
            .build();
        overlay.add_overlay(&dot);
        let errors = flat(&overlay);
        style::name(&errors, &texts.t("topbar.bell"));
        let kb_g = Glyph::new("globe", 20);
        let kb_name = gtk4::Label::builder().css_classes(["bat-text"]).build();
        let kb = gtk4::Box::builder().spacing(style::px(4)).build();
        kb.append(&kb_g.img);
        kb.append(&kb_name);
        let keyboard = flat(&kb);
        keyboard.set_visible(false);
        crate::display::keyboard::wire_top(&keyboard, &kb_name, texts);
        let net_g = Glyph::new("wifi", 22);
        let ip = gtk4::Label::builder().css_classes(["ip"]).build();
        let net = gtk4::Box::builder().spacing(style::px(6)).build();
        net.append(&net_g.img);
        net.append(&ip);
        let net_btn = flat(&net);
        let bat_g = Glyph::new("bat", 22);
        let battery_text = gtk4::Label::builder().css_classes(["bat-text"]).build();
        let bolt = gtk4::Image::new();
        style::paint_drawing(&bolt, BOLT, 14, ink());
        bolt.set_visible(false);
        let bat = gtk4::Box::builder().spacing(style::px(4)).build();
        bat.append(&bat_g.img);
        bat.append(&battery_text);
        bat.append(&bolt);
        let battery_btn = flat(&bat);
        battery_btn.set_visible(false);
        let gear_g = Glyph::new("settings", 22);
        let settings = flat(&gear_g.img);
        style::name(&settings, &texts.t("home.settings"));
        settings.set_visible(false);
        let end = gtk4::Box::builder().spacing(style::px(4)).build();
        for w in [
            theme.upcast_ref::<gtk4::Widget>(),
            errors.upcast_ref(),
            keyboard.upcast_ref(),
            net_btn.upcast_ref(),
            battery_btn.upcast_ref(),
            settings.upcast_ref(),
        ] {
            end.append(w);
        }
        let right = end.clone();
        let root = gtk4::CenterBox::builder()
            .css_classes(["topbar"])
            .start_widget(&start)
            .center_widget(&middle)
            .end_widget(&end)
            .build();
        let bar = TopBar {
            root,
            home,
            settings,
            power,
            theme,
            errors,
            keyboard,
            net_btn,
            battery_btn,
            clock_btn,
            logo,
            title,
            tag,
            acts,
            act_bars,
            act_name,
            clock,
            ip,
            battery_text,
            bolt,
            right,
            dot,
            power_g,
            logo_g,
            theme_g,
            bell_g,
            kb_g,
            net_g,
            bat_g,
            gear_g,
            painted_dark: Cell::new(style::dark()),
            extra: std::cell::RefCell::new(None),
        };
        bar.show_theme(texts);
        bar
    }

    /// A button of the page's own at the right end of the bar, before the
    /// status buttons (the gallery's Secret folder).
    pub fn add_end(&self, w: &impl IsA<gtk4::Widget>) {
        self.right.prepend(w);
        self.extra.replace(Some(w.clone().upcast()));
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

    /// The switch shows what it turns on (demo: a moon in light, a sun in
    /// dark), and every icon takes the bar's text colour again.
    pub fn show_theme(&self, t: &Texts) {
        let dark = style::dark();
        self.theme_g.set(if dark { "sun" } else { "idle" });
        style::name(
            &self.theme,
            &t.t(if dark {
                "topbar.theme.light"
            } else {
                "topbar.theme.dark"
            }),
        );
        if self.painted_dark.replace(dark) != dark {
            style::paint_drawing(&self.bolt, BOLT, 14, ink());
            for g in [
                &self.power_g,
                &self.logo_g,
                &self.theme_g,
                &self.bell_g,
                &self.kb_g,
                &self.net_g,
                &self.bat_g,
                &self.gear_g,
            ] {
                g.paint();
            }
        }
    }

    /// Shows the state. `open`: the console is signed in; `setup`: the
    /// first-start pages are on; `page`: the stack's page.
    pub fn show(&self, t: &Texts, b: &Bar, page: &str, open: bool, setup: bool) {
        self.show_theme(t);
        let signed_in = open && !setup;
        let layouts = crate::display::keyboard::count();
        let l = layout(page, setup, layouts, b.battery.is_some());
        let has = |i: Item| l.right.contains(&i);

        // Left: logo and name on app pages; the way home from the pages
        // that have no Back of their own.
        // The version tag stays on every page, setup and lock included
        // (owner, 2026-12-24: which build is this, from its first screen?);
        // only the logo and the name follow the layout.
        self.logo.set_visible(l.logo || b.version.is_some());
        self.logo_g.img.set_visible(l.logo);
        self.title.set_visible(l.logo);
        let everyday = signed_in && matches!(page, "settings" | "gallery");
        // Settings leads home with its own Done.
        self.home
            .set_visible(everyday && !(page == "settings" && crate::pages::shell::has_done()));
        let name = match page {
            "settings" if !crate::pages::shell::has_done() => t.t("bar.settings"),
            "gallery" => t.t("bar.gallery"),
            _ => t.t("bar.name"),
        };
        self.title.set_label(&name);
        self.tag.set_label(b.version.as_deref().unwrap_or_default());
        self.tag.set_visible(b.version.is_some());
        // Not while disks are being written (install, archive being made).
        self.power
            .set_visible(open && !matches!(page, "install-progress" | "setup-pool"));

        // Middle: the act, or the clock.
        match l.act {
            Some(n) => {
                let n = usize::from(n);
                for (i, bar) in self.act_bars.iter().enumerate() {
                    bar.set_css_classes(&["act-bar"]);
                    if i + 1 < n {
                        bar.add_css_class("done");
                    } else if i + 1 == n {
                        bar.add_css_class("now");
                    }
                }
                let words = t
                    .t("act.line")
                    .replace("{n}", &n.to_string())
                    .replace("{name}", &t.t(ACT_KEYS[n - 1]));
                self.act_name.set_label(&words);
                self.acts.set_visible(true);
                self.clock_btn.set_visible(false);
            }
            None => {
                self.acts.set_visible(false);
                self.clock_btn.set_visible(!setup);
                if let Ok(now) = crate::welcome::now()
                    && let Ok(s) = now.format("%H:%M")
                {
                    self.clock.set_label(&s);
                }
            }
        }

        // The status buttons open their settings only when Settings can be
        // opened (signed in, setup finished); else they only show.
        for btn in [&self.net_btn, &self.battery_btn, &self.clock_btn] {
            btn.set_can_target(signed_in);
            btn.set_focusable(signed_in);
        }

        // Network and the address phones use.
        self.net_btn.set_visible(has(Item::Network));
        let label = match &b.net {
            Net::Off => t.t("tray.net.off"),
            Net::Waiting => t.t("tray.net.waiting"),
            Net::Cable => t.t("tray.net.cable"),
            Net::Wifi(name, _) => t.fill("tray.net.wifi", &[("name", name)]),
        };
        self.net_g.set(if matches!(b.net, Net::Cable) {
            "cable"
        } else {
            "wifi"
        });
        let online = !matches!(b.net, Net::Off | Net::Waiting);
        (if online { Tone::Ok } else { Tone::Warn }).apply(&self.net_btn);
        let spoken = match &b.ip {
            // The address itself is on Home and in Settings (demo: the bar
            // shows the icon only); here it is spoken and in the tip.
            Some(ip) if online => {
                self.ip.set_visible(false);
                format!("{label} · {}", t.fill("tray.ip", &[("ip", ip)]))
            }
            _ => {
                self.ip.set_label(&t.t("tray.net.none"));
                self.ip.set_visible(!online);
                label
            }
        };
        style::name(&self.net_btn, &spoken);

        // Battery: percent, and a bolt while charging.
        match b.battery {
            Some((p, charging)) if has(Item::Battery) => {
                for x in Tone::ALL {
                    self.battery_btn.remove_css_class(x.class());
                }
                match (charging, p) {
                    (false, 0..=10) => self.battery_btn.add_css_class(Tone::Bad.class()),
                    (false, 11..=20) => self.battery_btn.add_css_class(Tone::Warn.class()),
                    _ => {}
                }
                self.battery_text.set_label(&format!("{p}%"));
                self.bolt.set_visible(charging);
                let key = if charging {
                    "tray.battery.charging"
                } else {
                    "tray.battery"
                };
                style::name(&self.battery_btn, &t.fill(key, &[("n", &p.to_string())]));
                self.battery_btn.set_visible(true);
            }
            _ => self.battery_btn.set_visible(false),
        }

        // The setup shows the battery before the light/dark switch, the app
        // pages after it (demo).
        let after = setup.then(|| self.battery_btn.upcast_ref::<gtk4::Widget>());
        self.right.reorder_child_after(&self.theme, after);
        let extra = self.extra.borrow().clone();
        if let Some(w) = extra {
            self.right.reorder_child_after(&w, None::<&gtk4::Widget>);
        }

        // Notifications: only on app pages; they lead into Settings, so
        // only when signed in.
        // While the status window is on, its messages stand on Home and the
        // bar has no bell (demo 0.36).
        self.errors.set_visible(has(Item::Bell) && !b.status_window);
        self.errors.set_sensitive(open);
        self.keyboard.set_visible(has(Item::Keyboard));
        self.theme.set_visible(has(Item::Theme));
        self.settings.set_visible(signed_in && has(Item::Settings));
    }
}
