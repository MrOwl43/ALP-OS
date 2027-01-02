// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the pages of "Connect your phone" are made of (demo 0.70): which
//! app, the numbered steps, the test of the connection, and the wait for the
//! gallery. What each says is decided in [`alp_screen::model::pairing`].

use std::cell::Cell;
use std::time::Instant;

use alp_screen::i18n::Texts;
use alp_screen::model::pairing::{self, Wait};
use gtk4::prelude::*;
use libadwaita as adw;

use crate::plan::parts::{self, Foot};
use crate::setup::page::Head;
use crate::style::{self, Tone};

/// The pages of the phone are as wide as the setup's widest sheets.
pub const WIDE: i32 = 960;
/// What stands in them is narrower.
const INSIDE: i32 = 760;

/// Immich's mark, as the demo draws it: the app is found in the store by it.
const IMMICH: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><g transform="translate(12 12)"><ellipse rx="3.4" ry="7" cy="-5.2" fill="#fa2921"/><ellipse rx="3.4" ry="7" cy="-5.2" fill="#ed79b5" transform="rotate(72)"/><ellipse rx="3.4" ry="7" cy="-5.2" fill="#ffb400" transform="rotate(144)"/><ellipse rx="3.4" ry="7" cy="-5.2" fill="#1e83f7" transform="rotate(216)"/><ellipse rx="3.4" ry="7" cy="-5.2" fill="#18c249" transform="rotate(288)"/></g></svg>"##;

/// The phone in its square, the page's name, and the one rule they share.
pub fn head(t: &Texts, title: &str) -> Head {
    let hero = style::hero("alp:phone", Tone::Blue);
    hero.add_css_class("plain");
    hero.add_css_class("in-blue");
    Head::new(title, &t.t("pair.wifi")).over(&hero)
}

/// Which app: ours with a code, or Immich by hand.
pub struct Choose {
    pub root: gtk4::Box,
    pub foot: Foot,
    pub own: gtk4::Button,
    pub immich: gtk4::Button,
    immich_line: gtk4::Label,
    /// "Skip for now" in the setup, "Cancel" from Settings.
    pub skip: gtk4::Button,
}

fn tile(icon: gtk4::Image, class: &str, name: &str, line: &gtk4::Label) -> gtk4::Button {
    icon.set_hexpand(true);
    icon.set_halign(gtk4::Align::Center);
    icon.set_valign(gtk4::Align::Center);
    let brand = gtk4::Box::builder()
        .css_classes(["app-brand", class])
        .halign(gtk4::Align::Center)
        .build();
    brand.append(&icon);
    let col = parts::column(9);
    col.append(&brand);
    col.append(&style::text(name, &["app-name"], true));
    col.append(line);
    gtk4::Button::builder()
        .child(&col)
        .hexpand(true)
        .css_classes(["app-tile", "tile-btn"])
        .build()
}

impl Choose {
    pub fn new(t: &Texts) -> Self {
        let line = style::text(&t.t("pair.app.own.d"), &["dim-label"], true);
        let own = tile(
            style::glyph("alp:alp", Tone::Blue, 40),
            "own",
            &t.t("pair.app.own"),
            &line,
        );
        style::name(&own, &format!("{}. {}", t.t("pair.app.own"), line.label()));
        let mark = gtk4::Image::new();
        style::paint_drawing(&mark, IMMICH, 40, "#000000");
        let immich_line = style::text("", &["dim-label"], true);
        let immich = tile(mark, "other", &app_name(t), &immich_line);
        let apps = gtk4::Box::builder()
            .spacing(style::px(18))
            .homogeneous(true)
            .build();
        apps.append(&own);
        apps.append(&immich);
        let apps = parts::middle(&apps, 720);
        apps.set_margin_top(style::px(32));
        let inside = parts::column(0);
        inside.append(&head(t, &t.t("phone.title")).root);
        inside.append(&apps);
        let foot = Foot::new(t, &[]);
        foot.go.set_visible(false);
        let skip = foot.beside("");
        let page = Self {
            root: parts::page(&inside, &foot, WIDE, false),
            foot,
            own,
            immich,
            immich_line,
            skip,
        };
        page.allow_immich(t, true);
        page
    }

    /// Whether Settings lets phones in with the Immich app.
    pub fn allow_immich(&self, t: &Texts, yes: bool) {
        let line = t.t(match yes {
            true => "pair.app.other.d",
            false => "pair.app.other.off",
        });
        if self.immich_line.label() == line {
            return;
        }
        self.immich.set_sensitive(yes);
        self.immich_line.set_label(&line);
        style::name(&self.immich, &format!("{}. {line}", app_name(t)));
    }
}

pub fn app_name(t: &Texts) -> String {
    t.fill("pair.app.other", &[("app", &t.t("phone.app.name"))])
}

/// The white card with the numbered steps.
pub fn steps() -> gtk4::Box {
    let b = parts::column(12);
    b.set_hexpand(true);
    b.add_css_class("pair-steps");
    b
}

/// A numbered step: the number in a circle, then its content.
pub fn step(n: usize, lines: &[&gtk4::Widget]) -> gtk4::Box {
    let row = gtk4::Box::builder().spacing(style::px(10)).build();
    let number = gtk4::Label::builder()
        .label(n.to_string())
        .css_classes(["step-num"])
        .valign(gtk4::Align::Start)
        .build();
    let col = parts::column(2);
    col.set_hexpand(true);
    col.set_margin_top(style::px(3));
    for l in lines {
        col.append(*l);
    }
    row.append(&number);
    row.append(&col);
    row
}

/// How the gallery is, and "Test the connection" with what it found.
pub struct Tester {
    pub root: gtk4::Box,
    pub button: gtk4::Button,
    found: gtk4::Box,
    wait: style::Note,
}

impl Tester {
    pub fn new(t: &Texts) -> Self {
        let state = style::pill("alp:check", &t.t("phone.chip.ready"), Tone::Ok);
        state.root.set_halign(gtk4::Align::Start);
        let button = gtk4::Button::builder()
            .label(t.t("phone.check"))
            .halign(gtk4::Align::Start)
            .css_classes(["small-pill", "soft"])
            .build();
        let wait = style::Note::new("", "");
        let found = parts::column(6);
        found.set_visible(false);
        let root = parts::column(12);
        root.append(&state.root);
        root.append(&button);
        root.append(&wait.root);
        root.append(&found);
        Self {
            root,
            button,
            found,
            wait,
        }
    }

    /// Nothing was tested yet.
    pub fn clear(&self) {
        self.button.set_sensitive(true);
        self.wait.set("");
        self.found.set_visible(false);
        parts::clear(&self.found);
    }

    pub fn busy(&self, t: &Texts) {
        self.clear();
        self.button.set_sensitive(false);
        self.wait.wait(&t.t("conn.checking"));
    }

    pub fn failed(&self, why: &str) {
        self.clear();
        self.wait.say("bad", why);
    }

    /// One line when all is well, else every line that is not.
    pub fn show(&self, t: &Texts, lines: &[pairing::Line]) {
        self.clear();
        self.found.set_visible(true);
        let bad: Vec<&pairing::Line> = lines.iter().filter(|l| !l.ok).collect();
        if bad.is_empty() {
            let ok = style::pill("alp:check", &t.t("conn.works"), Tone::Ok);
            ok.root.set_halign(gtk4::Align::Start);
            self.found.append(&ok.root);
        }
        for l in bad {
            let n = style::Note::new("bad", &t.fill(l.key, &[("a", &l.arg)]));
            self.found.append(&n.root);
        }
    }
}

/// Instead of the code while the gallery starts, or when it does not.
pub struct Waiting {
    pub root: gtk4::Box,
    ring: gtk4::Spinner,
    sign: gtk4::Image,
    title: gtk4::Label,
    line: gtk4::Label,
    bar: gtk4::ProgressBar,
    pub restart: gtk4::Button,
    since: Cell<Option<Instant>>,
}

impl Waiting {
    pub fn new(t: &Texts) -> Self {
        let ring = gtk4::Spinner::builder()
            .halign(gtk4::Align::Center)
            .css_classes(["big-ring"])
            .build();
        let sign = style::glyph("alp:warn", Tone::Warn, 44);
        let title = style::text("", &["wait-title"], true);
        let line = style::text("", &["dim-label"], true);
        let bar = gtk4::ProgressBar::builder()
            .css_classes(["wait-bar"])
            .width_request(style::px(360))
            .halign(gtk4::Align::Center)
            .margin_top(style::px(18))
            .build();
        let restart = gtk4::Button::builder()
            .label(t.t("gallery.restart"))
            .halign(gtk4::Align::Center)
            .margin_top(style::px(8))
            .css_classes(["suggested-action"])
            .build();
        let root = parts::column(6);
        root.set_margin_top(style::px(36));
        root.set_margin_bottom(style::px(34));
        title.set_margin_top(style::px(18));
        for w in [
            ring.upcast_ref::<gtk4::Widget>(),
            sign.upcast_ref(),
            title.upcast_ref(),
            line.upcast_ref(),
            bar.upcast_ref(),
            restart.upcast_ref(),
        ] {
            root.append(w);
        }
        // A ring that nobody sees does not turn.
        let r = ring.downgrade();
        root.connect_map(move |_| {
            if let Some(r) = r.upgrade() {
                r.set_spinning(r.is_visible());
            }
        });
        let r = ring.downgrade();
        root.connect_unmap(move |_| {
            if let Some(r) = r.upgrade() {
                r.set_spinning(false);
            }
        });
        Self {
            root,
            ring,
            sign,
            title,
            line,
            bar,
            restart,
            since: Cell::new(None),
        }
    }

    pub fn clear(&self) {
        self.since.set(None);
    }

    /// "Restart gallery" was answered: it starts from the beginning, or
    /// `why` not.
    pub fn restarted(&self, why: &str) {
        self.restart.set_sensitive(true);
        match why.is_empty() {
            true => self.clear(),
            false => self.line.set_label(why),
        }
    }

    /// `code`: a QR code comes here, otherwise an address.
    pub fn show(&self, t: &Texts, key: &str, words: &str, code: bool) {
        let since = self.since.get().unwrap_or_else(Instant::now);
        self.since.set(Some(since));
        let w = pairing::wait_page(key, since.elapsed().as_secs());
        let starts = !matches!(w, Wait::Stopped);
        self.ring.set_visible(starts);
        self.ring.set_spinning(starts && self.root.is_mapped());
        self.sign.set_visible(!starts);
        self.restart.set_visible(!starts);
        self.restart.set_sensitive(true);
        self.bar.set_visible(matches!(w, Wait::Starting { .. }));
        let (title, line) = match w {
            Wait::Stopped => (t.t("pair.stopped"), t.t("pair.stopped.d")),
            Wait::Words => (t.t("pair.wait.title"), words.to_string()),
            Wait::Starting { slow, part } => {
                self.bar.set_fraction(part);
                let key = match (slow, code) {
                    (false, true) => "pair.wait.soon",
                    (true, true) => "pair.wait.slow",
                    (false, false) => "pair.wait.soon.address",
                    (true, false) => "pair.wait.slow.address",
                };
                (t.t("pair.wait.title"), t.t(key))
            }
        };
        self.title.set_label(&title);
        self.line.set_label(&line);
    }
}

/// A page that shows its steps, or the wait for the gallery in their place.
pub struct Shell {
    pub root: gtk4::Box,
    pub foot: Foot,
    pub skip: gtk4::Button,
    pub wait: Waiting,
    lead: gtk4::Label,
    body: adw::Clamp,
}

impl Shell {
    pub fn new(t: &Texts, title: &str, body: &impl IsA<gtk4::Widget>) -> Self {
        let h = head(t, title);
        let wait = Waiting::new(t);
        wait.root.set_visible(false);
        let body = parts::middle(body, INSIDE);
        body.set_margin_top(style::px(28));
        let inside = parts::column(0);
        inside.append(&h.root);
        inside.append(&body);
        inside.append(&wait.root);
        let foot = Foot::new(t, &[]);
        let skip = foot.beside("");
        Self {
            root: parts::page(&inside, &foot, WIDE, false),
            foot,
            skip,
            wait,
            lead: h.lead,
            body,
        }
    }

    /// The steps, with "Continue".
    pub fn ready(&self, t: &Texts) {
        self.turn(t, false);
        self.wait.clear();
    }

    /// The gallery is not up: the phone can wait.
    pub fn waits(&self, t: &Texts, key: &str, words: &str, code: bool) {
        self.turn(t, true);
        self.wait.show(t, key, words, code);
    }

    fn turn(&self, t: &Texts, waits: bool) {
        self.body.set_visible(!waits);
        self.lead.set_visible(!waits);
        self.skip.set_visible(!waits);
        self.wait.root.set_visible(waits);
        style::set_button_text(
            &self.foot.go,
            &t.t(match waits {
                true => "pair.later",
                false => "common.continue",
            }),
        );
    }
}
