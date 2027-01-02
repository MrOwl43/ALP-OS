// SPDX-License-Identifier: AGPL-3.0-or-later
//! The last pages of the setup (demo 0.70): ALL SET UP, WELCOME HOME!, and,
//! after an installation from the stick, "remove the stick and restart".

use std::rc::Weak;

use alp_screen::i18n::Texts;
use alp_screen::model::pairing;
use alp_screen::model::setup;
use gtk4::prelude::*;
use serde_json::Value;

use super::SetupUi;
use super::page::{Head, band};
use crate::plan::parts::{self, Foot, act};
use crate::style::art::{Art, art};
use crate::style::{self, Tone};

/// Once a phone is connected: its name, then how many photos are kept (or
/// the reminder to turn on backup in the app).
fn phone_line(t: &Texts, name: &str, photos: u64) -> String {
    let first = if name.is_empty() {
        t.t("phone.connected")
    } else {
        t.fill("phone.connected.dev", &[("name", name)])
    };
    let then = if photos > 0 {
        let n = alp_screen::model::home::number(photos);
        t.fill("phone.step.kept", &[("done", &n)])
    } else {
        t.t("phone.autobackup")
    };
    format!("{first} {then}")
}

fn large(title: &str, lead: &str) -> Head {
    let h = Head::new(title, lead).over(&art(Art::House, 94));
    h.title.add_css_class("welcome-big");
    h
}

/// "ALL SET UP": the phone, or later.
pub struct Phone {
    pub root: gtk4::Box,
    /// Opens the pairing pages (wired in main.rs).
    pub connect: gtk4::Button,
    later: gtk4::Button,
    done: gtk4::Button,
    /// Why no phone can be paired yet, or which one is connected.
    note: style::Note,
}

impl Phone {
    pub fn new(t: &Texts, me: &Weak<SetupUi>) -> Self {
        let head = large(&t.t("phone.step.title"), &t.t("phone.step.sub"));
        let note = style::Note::new("", "");
        note.root.set_margin_top(style::px(16));
        let inside = parts::column(0);
        inside.append(&head.root);
        inside.append(&note.root);
        let foot = Foot::ahead(t, &t.t("phone.step.go"));
        let later = foot.beside(&t.t("phone.step.later"));
        let done = style::button(
            "go-next-symbolic",
            &t.t("common.continue"),
            &["suggested-action", "pill"],
        );
        done.set_visible(false);
        foot.bar.append(&done);
        for b in [&later, &done] {
            let go = act(me, |u| u.welcome_home());
            b.connect_clicked(move |_| go());
        }
        Phone {
            root: parts::page(&inside, &foot, style::SETUP_W, false),
            connect: foot.go.clone(),
            later,
            done,
            note,
        }
    }

    /// A phone paired on the pairing pages and signed in to the photos (ADR
    /// 0033 §17) ends this step.
    pub fn state(&self, t: &Texts, w: &Value) {
        let phone = setup::connected_phone(w);
        let on = phone.is_some();
        match (phone, pairing::wait(w)) {
            (Some(name), _) => {
                let photos = w["phone"]["photos"].as_u64().unwrap_or(0);
                self.note.say("ok", &phone_line(t, &name, photos));
            }
            (None, Some((key, message))) => {
                let why = format!("{} {}", t.err(&key, &message), t.t("phone.step.wait"));
                self.note.say("warn", &why);
            }
            (None, None) => self.note.set(""),
        }
        if self.done.get_visible() != on {
            self.done.set_visible(on);
            self.connect.set_visible(!on);
            self.later.set_visible(!on);
            self.focus();
        }
    }

    pub fn focus(&self) {
        if self.root.is_mapped() {
            match self.done.get_visible() {
                true => self.done.grab_focus(),
                false => self.connect.grab_focus(),
            };
        }
    }
}

/// "WELCOME HOME!": "Open Home" ends the setup.
pub struct Home {
    pub root: gtk4::Box,
    head: Head,
    foot: Foot,
    more: gtk4::Label,
    lock: style::LockPill,
    gallery: gtk4::Box,
}

impl Home {
    pub fn new(t: &Texts, me: &Weak<SetupUi>) -> Self {
        let head = large(&t.t("welcomehome.title"), &t.t("welcomehome.sub"));
        let more = style::text(&t.t("welcomehome.more"), &["set-more"], true);
        let lock = style::LockPill::new(t);
        lock.root.set_halign(gtk4::Align::Center);
        lock.root.set_margin_top(style::px(18));
        let gallery = band(None, &t.t("welcomehome.gallery"), "warn");
        gallery.add_css_class("small");
        gallery.set_margin_top(style::px(12));
        let inside = parts::column(0);
        inside.append(&head.root);
        inside.append(&more);
        inside.append(&lock.root);
        inside.append(&gallery);
        let foot = Foot::ahead(t, &t.t("home.open"));
        let go = act(me, |u| u.finish());
        foot.go.connect_clicked(move |_| go());
        Home {
            root: parts::page(&inside, &foot, style::SETUP_W, false),
            head,
            foot,
            more,
            lock,
            gallery,
        }
    }

    pub fn state(&self, w: &Value) {
        self.lock
            .show(Some(w["archive"]["encrypted"].as_bool() == Some(true)));
        self.gallery
            .set_visible(w["immich"]["state"].as_str() == Some("starting"));
    }

    /// `without`: the archive is opened without its lost disk, only to look.
    pub fn show(&self, t: &Texts, without: bool) {
        self.head.say_lead(&t.t(match without {
            true => "restored.without",
            false => "welcomehome.sub",
        }));
        self.more.set_visible(!without);
        self.foot.say("", false);
        self.foot.go.set_sensitive(true);
    }

    pub fn busy(&self) {
        self.foot.go.set_sensitive(false);
        self.foot.say("", true);
    }

    pub fn fail(&self, why: &str) {
        self.foot.go.set_sensitive(true);
        self.foot.fail(why);
    }

    pub fn focus(&self) {
        self.foot.go.grab_focus();
    }
}

/// Installed from this stick: remove it, then restart.
pub fn installed(t: &Texts, restart: impl Fn() + 'static) -> gtk4::Box {
    let head = Head::new(&t.t("setup.installed.title"), &t.t("setup.installed.sub"))
        .more(
            &format!(
                "{} {}",
                t.t("setup.noback.installed"),
                t.t("setup.noback.installed.more")
            ),
            &t.t("setup.installed.title"),
        )
        .over(&style::hero("alp:check", Tone::Ok));
    let foot = Foot::ahead(t, &t.t("power.restart.yes"));
    foot.go.connect_clicked(move |_| restart());
    parts::page(&head.root, &foot, style::SETUP_W, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_connected_phone_is_named_with_its_photos() {
        let t = Texts::from_json(include_str!("../../../../ui/live/i18n/en.json")).unwrap();
        let s = phone_line(&t, "SM-S911N", 1234);
        assert!(s.starts_with("Connected: SM-S911N."), "{s}");
        assert!(s.contains("1,234"), "{s}");
        let s = phone_line(&t, "", 0);
        assert!(s.starts_with(&t.t("phone.connected")), "{s}");
        assert!(s.ends_with(&t.t("phone.autobackup")), "{s}");
    }
}
