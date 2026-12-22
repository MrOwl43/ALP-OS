// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Disk (0.2.7): where the archive is kept, how full it is, how
//! healthy the disk is, and "encrypt later" while the archive is not
//! encrypted. Without an archive the row offers "Set up".

use std::cell::RefCell;
use std::rc::Rc;

use alp_screen::model::home::{room_photos, size};
use alp_screen::set::{Account, ArchiveDisk};
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::Value;

use crate::account::AccountUi;
use crate::dialogs::Ctx;
use crate::style::{self, Tone};

pub struct DiskUi {
    ctx: Ctx,
    pub page: adw::PreferencesPage,
    place: adw::ActionRow,
    /// What alpd says is wrong with the archive's disks (not connected,
    /// no room left, ...).
    problem: style::Note,
    /// "Set up" while there is no archive (wired in main.rs).
    pub resume: gtk4::Button,
    /// "Check disk" and "Safely remove" (the Disks page; wired in main.rs).
    pub disks_btn: gtk4::Button,
    bar: gtk4::ProgressBar,
    used: gtk4::Label,
    space_group: adw::PreferencesGroup,
    enc_group: adw::PreferencesGroup,
    /// "Not encrypted" or "Encrypted" beside the disk's name.
    lock: gtk4::Label,
    last: RefCell<Option<(ArchiveDisk, Account)>>,
}

impl DiskUi {
    pub fn new(ctx: &Ctx, account: Rc<AccountUi>) -> Rc<Self> {
        let page = adw::PreferencesPage::new();
        page.set_vexpand(true);

        let place = crate::icon_row(&ctx.t("set.disk"), "drive-harddisk-symbolic", Tone::Ok);
        let resume = style::button("go-next-symbolic", &ctx.t("home.rem.do"), &[]);
        resume.set_valign(gtk4::Align::Center);
        style::name(&resume, &ctx.t("rem.where"));
        place.add_suffix(&resume);
        let lock = gtk4::Label::builder()
            .css_classes(["pill-chip"])
            .valign(gtk4::Align::Center)
            .visible(false)
            .build();
        place.add_suffix(&lock);
        let top = adw::PreferencesGroup::new();
        let problem = style::Note::new("bad", "");
        top.add(&problem.root);
        top.add(&place);
        page.add(&top);

        // The space bar and its words, under the disk's row.
        let bar = gtk4::ProgressBar::new();
        bar.set_accessible_role(gtk4::AccessibleRole::Img);
        let used = style::text("", &["dim-label"], false);
        let col = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(8))
            .margin_top(style::px(4))
            .margin_bottom(style::px(8))
            .margin_start(style::px(4))
            .margin_end(style::px(4))
            .build();
        col.append(&bar);
        col.append(&used);
        let space_group = adw::PreferencesGroup::new();
        space_group.add(&col);
        page.add(&space_group);

        // An open archive cannot be encrypted in place for now (owner,
        // 2026-12-12): an honest line, no button (UX gate 0.2.89 pass 7).
        // A later version copies it to a new encrypted disk.
        let enc_row = crate::icon_row(
            &crate::setup::text(&ctx.texts, "enc.later.title", "Not encrypted"),
            "channel-insecure-symbolic",
            Tone::Grey,
        );
        enc_row.set_subtitle(&crate::setup::text(
            &ctx.texts,
            "enc.later.d",
            "Encrypting an archive that already has photos comes in a later version.",
        ));
        let enc_group = adw::PreferencesGroup::new();
        enc_group.add(&enc_row);
        page.add(&enc_group);
        let _ = &account;

        // The disk's own actions (UX review 0.2.86, P1 daily 3): alpd's
        // `disks/check` and `disks/eject`, on the Disks page.
        let act_row = crate::icon_row(
            &crate::setup::text(&ctx.texts, "disk.actions", "Check disk or safely remove"),
            "drive-removable-media-symbolic",
            Tone::Blue,
        );
        act_row.set_subtitle(&crate::setup::text(
            &ctx.texts,
            "disk.actions.d",
            "Check the disk's health, or make it safe to unplug.",
        ));
        let disks_btn = style::button(
            "go-next-symbolic",
            &crate::setup::text(&ctx.texts, "disk.actions.go", "Open"),
            &[],
        );
        disks_btn.set_valign(gtk4::Align::Center);
        act_row.add_suffix(&disks_btn);
        let act_group = adw::PreferencesGroup::new();
        act_group.add(&act_row);
        page.add(&act_group);

        Rc::new(DiskUi {
            ctx: ctx.clone(),
            page,
            place,
            problem,
            resume,
            disks_btn,
            bar,
            used,
            space_group,
            enc_group,
            lock,
            last: RefCell::new(None),
        })
    }

    pub fn update(&self, w: &Value) {
        let t = &self.ctx;
        // A disk that is not connected or has no room: said in words here too.
        let e = &w["archive"]["error"];
        match (e["key"].as_str(), e["message"].as_str()) {
            (None, None) => self.problem.set(""),
            (key, msg) => self.problem.say(
                "bad",
                &t.texts
                    .err(key.unwrap_or_default(), msg.unwrap_or_default()),
            ),
        }
        let level = match w["archive"]["space"].as_str() {
            Some("full") => "bad",
            Some("low") => "warn",
            _ => "",
        };
        for c in ["warn", "bad"] {
            self.bar.remove_css_class(c);
        }
        if !level.is_empty() {
            self.bar.add_css_class(level);
        }
        let d = ArchiveDisk::from_state(w);
        let a = Account::from_state(w);
        if self.last.borrow().as_ref() == Some(&(d.clone(), a.clone())) {
            return;
        }
        if d.state != "open" {
            self.place.set_title(&t.t("set.disk"));
            self.place.set_subtitle(
                &t.texts
                    .t_or(&format!("about.arch.{}", d.state), "about.arch.none"),
            );
            self.resume.set_visible(d.can_resume());
            self.space_group.set_visible(false);
            self.lock.set_visible(false);
            self.enc_group.set_visible(false);
        } else {
            let place = d.place.clone().unwrap_or_else(|| t.t("set.disk"));
            self.place.set_title(&glib_escape(&place));
            self.place.set_subtitle(&format!(
                "{} · {}",
                t.t("set.disk.home"),
                t.t(&format!("health.{}", d.health))
            ));
            let enc = a.encrypted();
            self.lock.set_label(&t.t(if enc {
                "summary.encrypted"
            } else {
                "summary.open"
            }));
            (if enc { Tone::Blue } else { Tone::Lime }).apply(&self.lock);
            self.lock.set_visible(true);
            self.resume.set_visible(false);
            let pct = d.percent();
            let line = t.fill(
                "set.disk.space",
                &[
                    ("used", &size(d.used())),
                    ("free", &size(d.free)),
                    ("size", &size(d.size)),
                    ("pct", &pct.to_string()),
                ],
            );
            self.bar.set_fraction(f64::from(pct.min(100)) / 100.0);
            self.bar
                .update_property(&[gtk4::accessible::Property::Label(&line)]);
            self.used.set_label(&format!(
                "{line} · {}",
                t.fill("where.room", &[("photos", &room_photos(d.free))])
            ));
            self.space_group.set_visible(true);
            self.enc_group.set_visible(a.can_encrypt_later());
        }
        *self.last.borrow_mut() = Some((d, a));
    }
}

fn glib_escape(s: &str) -> String {
    gtk4::glib::markup_escape_text(s).to_string()
}
