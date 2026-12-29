// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Disk (0.2.7): where the archive is kept, how full it is, how
//! healthy the disk is, and "encrypt later" while the archive is not
//! encrypted. Without an archive the row offers "Set up".

use std::cell::RefCell;
use std::rc::Rc;

use alp_screen::model::home::size;
use alp_screen::set::{Account, ArchiveDisk};
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};

use crate::account::AccountUi;
use crate::dialogs::Ctx;
use crate::style::{self, Tone};

#[path = "add_disk.rs"]
pub mod add_disk;
mod files_check;
mod health;
use files_check::FilesCheck;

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
    space_box: gtk4::Box,
    /// One disk or two, and what happens when one breaks.
    safety: adw::ActionRow,
    safety_group: adw::PreferencesGroup,
    /// "Add a hard disk", and how far copying to it is.
    second: Rc<add_disk::AddDisk>,
    /// "Rename archive" (demo 0.28); only while it is open.
    rename: gtk4::Button,
    /// The name shown, for the rename window.
    name: RefCell<Option<String>>,
    enc_group: adw::PreferencesGroup,
    /// "Not encrypted" or "Encrypted" beside the disk's name.
    locks: style::LockPill,
    last: RefCell<Option<(ArchiveDisk, Account)>>,
    /// "Check all files for damage", and the disks' speed.
    check: Rc<FilesCheck>,
}

impl DiskUi {
    pub fn new(ctx: &Ctx, account: Rc<AccountUi>) -> Rc<Self> {
        let page = adw::PreferencesPage::new();
        page.set_vexpand(true);

        // One card for the whole disk, as in demo 0.28: what it is, how full,
        // what it does now, what it says about itself, and its buttons.
        let place = crate::icon_row(&ctx.t("set.disk"), "drive-harddisk-symbolic", Tone::Blue);
        let resume = style::button("go-next-symbolic", &ctx.t("home.rem.do"), &[]);
        resume.set_valign(gtk4::Align::Center);
        style::name(&resume, &ctx.t("rem.where"));
        place.add_suffix(&resume);
        let locks = style::LockPill::new(&ctx.texts);
        place.add_suffix(&locks.root);
        let head = gtk4::ListBox::builder()
            .css_classes(["boxed-list"])
            .selection_mode(gtk4::SelectionMode::None)
            .build();
        head.append(&place);
        let card = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(8))
            .css_classes(["one-card"])
            .build();
        card.append(&head);

        // The space: its words, then the bar.
        let bar = gtk4::ProgressBar::new();
        bar.set_accessible_role(gtk4::AccessibleRole::Img);
        let used = style::text("", &["dim-label"], false);
        used.set_max_width_chars(-1);
        let words = gtk4::Box::builder().spacing(style::px(12)).build();
        let space_word = style::text(&ctx.t("disk3.space"), &["heading"], false);
        space_word.set_hexpand(true);
        words.append(&space_word);
        words.append(&used);
        let space_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(8))
            .build();
        space_box.append(&words);
        space_box.append(&bar);
        let check = FilesCheck::new(ctx);
        space_box.append(&check.speeds);
        card.append(&space_box);

        let health = health::DiskHealth::new(ctx);
        health.follow(&page);
        card.append(&health.root);

        // "Check disk now" opens the Disks page on it (alpd's
        // `disks/check` and `disks/eject`; behind the password).
        let disks_btn = style::button("alp:check", &ctx.t("disk3.check"), &["pill"]);
        let rename = style::button("alp:person", &ctx.t("name3.rename"), &["pill"]);
        rename.set_visible(false);
        let acts = gtk4::Box::builder().build();
        style::wrap(&acts, 6);
        for b in [&disks_btn, &rename] {
            acts.append(b);
        }
        card.append(&acts);

        let top = adw::PreferencesGroup::new();
        let problem = style::Note::new("bad", "");
        problem.root.set_margin_bottom(style::px(8));
        top.add(&problem.root);
        top.add(&card);
        page.add(&top);
        page.add(&check.root);
        // A second hard disk: how far copying to it is, or the way to add it.
        let second = add_disk::AddDisk::new(ctx);
        page.add(&second.joining);
        page.add(&second.offer);
        page.add(&second.refused);

        // One disk or two, and what a broken one would cost (ours: the demo
        // has no word about it).
        let safety = crate::icon_row("", "alp:hdd", Tone::Grey);
        safety.set_subtitle_lines(0);
        style::row_more(&safety);
        let safety_group = adw::PreferencesGroup::builder().visible(false).build();
        safety_group.add(&safety);
        page.add(&safety_group);

        // An open archive cannot be encrypted in place for now (owner,
        // 2026-12-12): an honest line, no button (UX gate 0.2.89 pass 7).
        // A later version copies it to a new encrypted disk.
        let enc_row = crate::icon_row(&ctx.t("enc.later.title"), "alp:lockO", Tone::Lime);
        enc_row.set_subtitle(&ctx.t("enc.later.d"));
        let enc_group = adw::PreferencesGroup::new();
        enc_group.add(&enc_row);
        page.add(&enc_group);
        let _ = &account;

        let ui = Rc::new(DiskUi {
            ctx: ctx.clone(),
            page,
            place,
            problem,
            resume,
            disks_btn,
            bar,
            used,
            space_box,
            safety,
            safety_group,
            rename: rename.clone(),
            second,
            name: RefCell::new(None),
            enc_group,
            locks,
            last: RefCell::new(None),
            check,
        });
        let u = ui.clone();
        rename.connect_clicked(move |b| u.rename(b));
        ui
    }

    /// "Rename archive": the new name, then the ALP-OS Password.
    fn rename(&self, from: &gtk4::Button) {
        let ctx = &self.ctx;
        let entry = gtk4::Entry::builder()
            .max_length(crate::setup::NAME_MAX)
            .hexpand(true)
            .text(self.name.borrow().clone().unwrap_or_default())
            .placeholder_text(ctx.t("name3.hint"))
            .build();
        let go = style::button(
            "go-next-symbolic",
            &ctx.t("common.continue"),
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
        col.append(&style::text(&ctx.t("name3.rename"), &["title-3"], false));
        col.append(&style::text(&ctx.t("name3.sub"), &[], false));
        col.append(&style::field(&ctx.t("name3.label"), &entry));
        col.append(&buttons);
        let dialog = adw::Dialog::builder()
            .title(ctx.t("name3.rename"))
            .content_width(style::px(460))
            .child(&col)
            .build();
        // Something else than now, and not empty.
        let now = self.name.borrow().clone();
        let new = move |e: &gtk4::Entry| {
            let n = e.text().trim().to_string();
            (!n.is_empty() && now.as_deref() != Some(n.as_str())).then_some(n)
        };
        go.set_sensitive(false);
        {
            let (go, new) = (go.clone(), new.clone());
            entry.connect_changed(move |e| go.set_sensitive(new(e).is_some()));
        }
        {
            // Weak: a dialog's own buttons must not keep it.
            let go = go.downgrade();
            entry.connect_activate(move |_| {
                if let Some(go) = go.upgrade() {
                    style::press_main(&go);
                }
            });
            let d = dialog.downgrade();
            cancel.connect_clicked(move |_| {
                if let Some(d) = d.upgrade() {
                    d.close();
                }
            });
        }
        {
            let (ctx, d, e, from) = (
                ctx.clone(),
                dialog.downgrade(),
                entry.downgrade(),
                from.clone(),
            );
            go.connect_clicked(move |_| {
                let (Some(d), Some(e)) = (d.upgrade(), e.upgrade()) else {
                    return;
                };
                let Some(name) = new(&e) else { return };
                d.close();
                let c = ctx.clone();
                crate::dialogs::ask_password(&ctx, &from, "name3.pw", move |pw| {
                    let c2 = c.clone();
                    c.post(
                        "live/archive/name",
                        json!({"name": name, "password": pw.as_str()}),
                        move |r| {
                            if let Err(e) = r {
                                c2.fail(&e);
                            }
                            c2.refresh();
                        },
                    );
                });
            });
        }
        dialog.present(Some(from));
        entry.grab_focus();
    }

    pub fn update(&self, w: &Value) {
        let t = &self.ctx;
        self.second.update(w);
        self.check.update(w);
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
        let name = alp_screen::about_view::archive_name(w);
        self.rename
            .set_visible(d_open(w) && alp_screen::set::has(w, "archive_name"));
        self.disks_btn.set_visible(d_open(w));
        let renamed = *self.name.borrow() != name;
        *self.name.borrow_mut() = name;
        let d = ArchiveDisk::from_state(w);
        let a = Account::from_state(w);
        if !renamed && self.last.borrow().as_ref() == Some(&(d.clone(), a.clone())) {
            return;
        }
        let safe = d.safety_keys().filter(|_| d.state == "open");
        self.safety_group.set_visible(safe.is_some());
        if let Some((title, line)) = safe {
            self.safety.set_title(&t.t(title));
            self.safety.set_subtitle(&t.t(line));
        }
        if d.state != "open" {
            self.place.set_title(&t.t("set.disk"));
            self.place.set_subtitle(
                &t.texts
                    .t_or(&format!("about.arch.{}", d.state), "about.arch.none"),
            );
            self.resume.set_visible(d.can_resume());
            self.space_box.set_visible(false);
            self.locks.show(None);
            self.enc_group.set_visible(false);
        } else {
            let place = d.place.clone().unwrap_or_else(|| t.t("set.disk"));
            self.place
                .set_title(&glib_escape(&format!("{place} · {}", size(d.size))));
            // The health has its own line on the card; a worse one is said
            // here too, where nobody can miss it.
            let name = self.name.borrow().clone();
            let mut line = match name.as_deref() {
                Some(n) => t.fill("disk3.home", &[("name", n)]),
                None => t.t("set.disk.home"),
            };
            if d.health != "ok" {
                line = format!("{line} · {}", t.t(&format!("health.{}", d.health)));
            }
            self.place.set_subtitle(&glib_escape(&line));
            self.locks.show(Some(a.encrypted()));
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
            self.used.set_label(&line);
            self.space_box.set_visible(true);
            self.enc_group.set_visible(a.can_encrypt_later());
        }
        *self.last.borrow_mut() = Some((d, a));
    }
}

fn d_open(w: &Value) -> bool {
    w["archive"]["state"].as_str() == Some("open")
}

fn glib_escape(s: &str) -> String {
    gtk4::glib::markup_escape_text(s).to_string()
}
