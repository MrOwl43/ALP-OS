// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Password (0.2.7): change the ALP password (when alpd offers
//! it), the recovery code (check, replace, make one) and the protection
//! line with "encrypt later". Every dangerous step asks for the password
//! first, then shows a warning and a slide.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use alp_screen::api::ApiError;
use alp_screen::set::{self, Account};
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::dialogs::{self, Confirm, Ctx, Danger};
use crate::setup::SetupUi;
use crate::style::{self, Tone};

/// The Password category.
pub struct AccountUi {
    ctx: Ctx,
    setup: Rc<SetupUi>,
    pub page: adw::PreferencesPage,
    pw_row: adw::ActionRow,
    rec_row: adw::ActionRow,
    earlier_row: adw::ActionRow,
    rec_check: gtk4::Button,
    rec_replace: gtk4::Button,
    rec_make: gtk4::Button,
    enc_row: adw::ActionRow,
    enc_chip: gtk4::Label,
    last: RefCell<Option<(Account, bool, bool, String)>>,
    /// The state's newest account facts, for the flows.
    now: RefCell<Account>,
    /// Progress page of "encrypt later" is on.
    watching: Cell<bool>,
    run_bar: gtk4::ProgressBar,
    run_line: style::Note,
    run_done: gtk4::Button,
    disk: RefCell<set::ArchiveDisk>,
}

pub(crate) fn local_error(key: &str) -> ApiError {
    ApiError {
        key: key.to_string(),
        message: String::new(),
        status: 0,
        retry_after: 0,
        index: None,
    }
}

fn pw_entry(ctx: &Ctx, label: &str) -> gtk4::PasswordEntry {
    let e = gtk4::PasswordEntry::builder()
        .show_peek_icon(true)
        .hexpand(true)
        .build();
    style::name(&e, label);
    let _ = ctx;
    e
}

/// Wipe every text in a JSON value (words and passwords of a request)
/// before it is dropped.
fn wipe_json(v: &mut Value) {
    match v {
        Value::String(s) => zeroize::Zeroize::zeroize(s),
        Value::Array(a) => a.iter_mut().for_each(wipe_json),
        Value::Object(o) => o.values_mut().for_each(wipe_json),
        _ => {}
    }
}

/// What was wrong with the last try goes once the person types again (walk
/// of 0.2.94: "too short" stayed under a password long enough).
fn clear_on_typing(note: &Rc<style::Note>, fields: &[&gtk4::PasswordEntry]) {
    for f in fields {
        let n = note.clone();
        // Not when the page empties the fields itself.
        f.connect_changed(move |f| {
            if !f.text().is_empty() {
                n.set("");
            }
        });
    }
}

/// A page with a big icon, a title, a line and the given content.
fn form_page(
    ctx: &Ctx,
    name: &str,
    icon: &str,
    tone: Tone,
    title: &str,
    sub: &str,
    rest: &[&gtk4::Widget],
) {
    let hero = style::hero(icon, tone);
    let t = style::text(title, &["title-1"], true);
    let s = style::explained(sub, &["lead"], true);
    let mut all: Vec<&gtk4::Widget> = vec![hero.upcast_ref(), t.upcast_ref()];
    if !sub.is_empty() {
        all.push(s.upcast_ref());
    }
    all.extend_from_slice(rest);
    let page = style::scroll(&style::panel(&all, 560));
    ctx.show_page(name, &page);
}

fn day(iso: &str) -> String {
    glib::DateTime::from_iso8601(iso, None)
        .ok()
        .and_then(|d| crate::welcome::in_zone(&d).ok())
        .and_then(|d| d.format("%e %B %Y").ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

impl AccountUi {
    pub fn new(ctx: &Ctx, setup: Rc<SetupUi>) -> Rc<Self> {
        let page = adw::PreferencesPage::new();
        page.set_vexpand(true);
        let group = adw::PreferencesGroup::new();
        let suffix = |text: &str, icon: &str| {
            let b = style::button(icon, text, &[]);
            b.set_valign(gtk4::Align::Center);
            b
        };

        let pw_row = crate::icon_row(&ctx.t("set.pw"), "dialog-password-symbolic", Tone::Warn);
        pw_row.set_subtitle(&ctx.t("set.pw.d"));
        let pw_btn = suffix(&ctx.t("set.pw.change"), "go-next-symbolic");
        pw_row.add_suffix(&pw_btn);
        group.add(&pw_row);

        // Only while an earlier system's settings wait (ADR 0041).
        let earlier_row = crate::icon_row(
            &ctx.t("set.earlier"),
            "document-revert-symbolic",
            Tone::Teal,
        );
        earlier_row.set_subtitle(&ctx.t("set.earlier.d"));
        style::row_more(&earlier_row);
        let earlier_go = suffix(&ctx.t("set.earlier.go"), "go-next-symbolic");
        let earlier_leave = suffix(&ctx.t("set.earlier.skip"), "window-close-symbolic");
        earlier_row.add_suffix(&earlier_go);
        earlier_row.add_suffix(&earlier_leave);
        earlier_row.set_visible(false);
        group.add(&earlier_row);

        let rec_row = crate::icon_row(
            &ctx.t("set.recovery"),
            "channel-secure-symbolic",
            Tone::Warn,
        );
        let rec_check = suffix(&ctx.t("set.recovery.check"), "object-select-symbolic");
        let rec_replace = suffix(&ctx.t("set.recovery.replace"), "view-refresh-symbolic");
        let rec_make = suffix(&ctx.t("set.recovery.make"), "list-add-symbolic");
        rec_row.add_suffix(&rec_check);
        rec_row.add_suffix(&rec_replace);
        rec_row.add_suffix(&rec_make);
        group.add(&rec_row);

        let enc_row = crate::icon_row(&ctx.t("set.enc"), "alp:lockO", Tone::Lime);
        let enc_chip = gtk4::Label::builder()
            .css_classes(["pill-chip"])
            .valign(gtk4::Align::Center)
            .build();
        style::row_more(&enc_row);
        enc_row.add_suffix(&enc_chip);
        group.add(&enc_row);
        // Offered here and on the Files page, never in setup (ADR 0037).
        let secret_row = crate::icon_row(&ctx.t("secret.title"), "alp:lockC", Tone::Violet);
        secret_row.set_subtitle(&ctx.t("secret.settings.sub"));
        let secret_btn = suffix(&ctx.t("secret.open"), "go-next-symbolic");
        secret_row.add_suffix(&secret_btn);
        group.add(&secret_row);
        page.add(&group);

        let run_bar = gtk4::ProgressBar::builder().show_text(true).build();
        let run_line = style::Note::new("", "");
        let run_done = style::button(
            "object-select-symbolic",
            &ctx.t("common.done"),
            &["suggested-action", "pill"],
        );
        run_done.set_halign(gtk4::Align::Center);
        run_done.set_visible(false);
        {
            let hero = style::hero("system-lock-screen-symbolic", Tone::Teal);
            let t = style::text(&ctx.t("enc.run.title"), &["title-1"], true);
            let s = style::text(&ctx.t("enc.run.sub"), &["lead"], true);
            let all: Vec<&gtk4::Widget> = vec![
                hero.upcast_ref(),
                t.upcast_ref(),
                s.upcast_ref(),
                run_bar.upcast_ref(),
                run_line.root.upcast_ref(),
                run_done.upcast_ref(),
            ];
            ctx.stack.add_named(
                &style::scroll(&style::panel(&all, 560)),
                Some("encrypt-run"),
            );
        }
        let ui = Rc::new(AccountUi {
            ctx: ctx.clone(),
            setup,
            page,
            pw_row,
            rec_row,
            earlier_row,
            rec_check: rec_check.clone(),
            rec_replace: rec_replace.clone(),
            rec_make: rec_make.clone(),
            enc_row,
            enc_chip,
            last: RefCell::new(None),
            now: RefCell::new(Account::default()),
            watching: Cell::new(false),
            run_bar,
            run_line,
            run_done: run_done.clone(),
            disk: RefCell::new(set::ArchiveDisk::default()),
        });
        {
            let u = ui.clone();
            pw_btn.connect_clicked(move |b| u.change_password(b));
            let u = ui.clone();
            earlier_go.connect_clicked(move |b| u.earlier_settings(b));
            let u = ui.clone();
            earlier_leave.connect_clicked(move |b| u.leave_earlier(b));
            let u = ui.clone();
            rec_check.connect_clicked(move |b| u.check_recovery(b));
            let u = ui.clone();
            rec_replace.connect_clicked(move |b| u.replace_recovery(b));
            let u = ui.clone();
            rec_make.connect_clicked(move |_| u.setup.open_recovery(None));
            let c = ctx.clone();
            secret_btn.connect_clicked(move |_| {
                c.stack.set_visible_child_name(crate::secret_page::PAGE);
            });
            let c = ctx.clone();
            run_done.connect_clicked(move |_| c.back_to("password"));
        }
        let c = ctx.clone();
        *ui.setup.on_standalone_done.borrow_mut() = Some(Box::new(move || {
            c.refresh();
            c.back_to("password");
        }));
        ui
    }

    /// Reads the state: which rows show, and what they say.
    pub fn update(&self, w: &Value) {
        let a = Account::from_state(w);
        let change = set::has(w, "password_change");
        let commit = set::has(w, "recovery_commit");
        *self.now.borrow_mut() = a.clone();
        *self.disk.borrow_mut() = set::ArchiveDisk::from_state(w);
        self.watch_job(w);
        let key = (a.clone(), change, commit, self.ctx.t("set.pw"));
        if self.last.borrow().as_ref() == Some(&key) {
            return;
        }
        let t = &self.ctx;
        let plain = a.protection.as_deref().is_none_or(|p| p == "none");
        self.pw_row.set_visible(change && !plain);
        self.earlier_row.set_visible(a.earlier);
        self.rec_row.set_visible(a.encrypted());
        self.rec_check.set_visible(a.recovery_set);
        self.rec_replace.set_visible(a.recovery_set && commit);
        self.rec_make.set_visible(!a.recovery_set);
        self.rec_row.set_subtitle(&if a.recovery_set {
            match a
                .recovery_made
                .as_deref()
                .map(day)
                .filter(|d| !d.is_empty())
            {
                Some(d) => t.fill("set.recovery.d", &[("date", &d)]),
                None => t.t("set.recovery.d0"),
            }
        } else {
            t.t("set.recovery.none")
        });
        // Demo 0.28: what it means, with the state on a chip.
        let locked = a.encrypted();
        self.enc_row.set_subtitle(&if locked {
            t.t(&a.protection_key())
        } else {
            t.t("set.enc.open")
        });
        self.enc_chip.set_label(&t.t(if locked {
            "summary.encrypted"
        } else {
            "summary.open"
        }));
        (if locked { Tone::Blue } else { Tone::Lime }).apply(&self.enc_chip);
        *self.last.borrow_mut() = Some(key);
    }

    // ------------------------------------------------ earlier settings

    /// The settings of the system that used this archive before come back
    /// with its ALP-OS Password.
    fn earlier_settings(self: &Rc<Self>, from: &gtk4::Button) {
        let ctx = self.ctx.clone();
        let ask = dialogs::AskPassword {
            title: "set.earlier.ask",
            sub: "set.earlier.ask.d",
            label: "set.earlier.label",
            path: "live/settings/earlier",
        };
        ask.show(&self.ctx, from, move |_| {
            ctx.note.say("ok", &ctx.t("set.earlier.done"));
            ctx.refresh();
        });
    }

    fn leave_earlier(self: &Rc<Self>, from: &gtk4::Button) {
        let (t, ctx) = (&self.ctx, self.ctx.clone());
        crate::pages::confirm(
            t,
            from,
            &t.t("set.earlier.leave.title"),
            &t.t("set.earlier.leave.d"),
            &t.t("set.earlier.leave"),
            move || {
                let c = ctx.clone();
                ctx.post(
                    "live/settings/earlier",
                    json!({"leave": true}),
                    move |r| match r {
                        Ok(_) => c.refresh(),
                        Err(e) => c.fail(&e),
                    },
                );
            },
        );
    }

    // ------------------------------------------------ change password

    fn change_password(self: &Rc<Self>, from: &gtk4::Button) {
        // alpd says what the change asks for (ADR 0054): three words, all
        // the words, or the current password.
        let me = self.clone();
        let from = from.clone();
        from.set_sensitive(false);
        self.ctx.run(
            |c| c.get("live/password/change"),
            move |r| {
                from.set_sensitive(true);
                // The person went on to another page meanwhile.
                if !from.is_mapped() {
                    return;
                }
                match r {
                    Ok(v) => match v["mode"].as_str() {
                        Some("words") => {
                            let pos: Vec<usize> = v["positions"]
                                .as_array()
                                .map(|a| {
                                    a.iter()
                                        .filter_map(Value::as_u64)
                                        .filter_map(|p| usize::try_from(p).ok())
                                        .collect()
                                })
                                .unwrap_or_default();
                            if pos.len() == 3 {
                                me.words_page(&pos);
                            } else {
                                me.ctx.fail(&local_error("password.change_again"));
                            }
                        }
                        Some("words_all") => {
                            me.all_words_page(&from, v["passphrase"].as_bool().unwrap_or(false))
                        }
                        _ => me.password_proof(&from),
                    },
                    Err(e) => me.ctx.fail(&e),
                }
            },
        );
    }

    /// The current password proves the change (not encrypted, or no words).
    fn password_proof(self: &Rc<Self>, from: &gtk4::Button) {
        let me = self.clone();
        dialogs::ask_password(&self.ctx, from, "confirm.pwchange", move |cur| {
            let cur = Rc::new(cur);
            let sub = me.ctx.t("pwc.sub");
            me.new_password_page(
                &sub,
                Vec::new(),
                Rc::new(move || Ok(json!({"password": cur.as_str()}))),
                Rc::new(|| {}),
            );
        });
    }

    /// Three words at the places alpd chose.
    fn words_page(self: &Rc<Self>, pos: &[usize]) {
        let ctx = &self.ctx;
        let mut widgets: Vec<gtk4::Widget> = Vec::new();
        let mut entries: Vec<(usize, gtk4::Entry)> = Vec::new();
        for &p in pos {
            let label = ctx.fill("pwc.word.n", &[("n", &p.to_string())]);
            let e = gtk4::Entry::builder()
                .hexpand(true)
                .css_classes(["word-entry"])
                .input_hints(gtk4::InputHints::NO_SPELLCHECK | gtk4::InputHints::LOWERCASE)
                .build();
            style::name(&e, &label);
            widgets.push(style::field(&label, &e).upcast());
            entries.push((p, e));
        }
        let entries = Rc::new(entries);
        let (e1, e2) = (entries.clone(), entries.clone());
        self.new_password_page(
            &ctx.t("pwc.words.sub"),
            widgets,
            Rc::new(move || {
                let mut m = serde_json::Map::new();
                for (p, e) in e1.iter() {
                    let w = Zeroizing::new(e.text().trim().to_lowercase());
                    if w.is_empty() {
                        return Err("pwc.words.missing");
                    }
                    m.insert(p.to_string(), Value::from(w.as_str()));
                }
                Ok(json!({ "words": m }))
            }),
            Rc::new(move || {
                for (_, e) in e2.iter() {
                    e.set_text("");
                }
            }),
        );
    }

    /// An archive made before the words' check: all the words (and the
    /// extra passphrase with serious encryption), or the current password.
    fn all_words_page(self: &Rc<Self>, from: &gtk4::Button, passphrase: bool) {
        let ctx = &self.ctx;
        let (sheet, words) = crate::setup::word_sheet(&ctx.texts);
        let pp = pw_entry(ctx, &ctx.t("where.reopen.pp"));
        let use_pw = gtk4::Button::builder()
            .label(ctx.t("pwc.all.use_password"))
            .css_classes(["flat"])
            .halign(gtk4::Align::Center)
            .build();
        let mut widgets: Vec<gtk4::Widget> = vec![sheet.upcast()];
        if passphrase {
            widgets.push(style::field(&ctx.t("where.reopen.pp"), &pp).upcast());
        }
        widgets.push(use_pw.clone().upcast());
        {
            let (me, from) = (self.clone(), from.clone());
            use_pw.connect_clicked(move |_| me.password_proof(&from));
        }
        let words = Rc::new(words);
        let (w1, w2, pp1, pp2) = (words.clone(), words, pp.clone(), pp);
        self.new_password_page(
            &ctx.t("pwc.all.sub"),
            widgets,
            Rc::new(move || {
                // Only the shown entries (12, or 15 on an older paper).
                let typed: Vec<Zeroizing<String>> = w1
                    .iter()
                    .filter(|e| gtk4::prelude::WidgetExt::is_visible(*e))
                    .map(|e| Zeroizing::new(e.text().trim().to_lowercase()))
                    .collect();
                if typed.iter().any(|w| w.is_empty()) {
                    return Err("pwc.words.missing");
                }
                let m: serde_json::Map<String, Value> = typed
                    .iter()
                    .enumerate()
                    .map(|(i, w)| ((i + 1).to_string(), Value::from(w.as_str())))
                    .collect();
                let pass = Zeroizing::new(pp1.text().to_string());
                Ok(if passphrase && !pass.is_empty() {
                    json!({"words": m, "passphrase": pass.as_str()})
                } else {
                    json!({ "words": m })
                })
            }),
            Rc::new(move || {
                for e in w2.iter() {
                    e.set_text("");
                }
                pp2.set_text("");
            }),
        );
    }

    /// The proof (`proof`: the request's proof part, or the key of what is
    /// missing), the new password twice, then the warning and the slide.
    /// `forget` empties the proof's fields.
    fn new_password_page(
        self: &Rc<Self>,
        sub: &str,
        proof_widgets: Vec<gtk4::Widget>,
        proof: Rc<dyn Fn() -> Result<Value, &'static str>>,
        forget: Rc<dyn Fn()>,
    ) {
        let ctx = &self.ctx;
        let (p1, p2) = (
            pw_entry(ctx, &ctx.t("pwc.new")),
            pw_entry(ctx, &ctx.t("pw.again")),
        );
        let note = Rc::new(style::Note::new("warn", ""));
        let go = style::button(
            "go-next-symbolic",
            &ctx.t("common.continue"),
            &["suggested-action", "pill"],
        );
        go.set_halign(gtk4::Align::Center);
        let cancel = gtk4::Button::builder()
            .label(ctx.t("common.cancel"))
            .css_classes(["flat", "pill"])
            .halign(gtk4::Align::Center)
            .build();
        let (f1, f2) = (
            style::field(&ctx.t("pwc.new"), &p1),
            style::field(&ctx.t("pw.again"), &p2),
        );
        let mut rest: Vec<&gtk4::Widget> = proof_widgets.iter().collect();
        let tail: [&gtk4::Widget; 5] = [
            f1.upcast_ref(),
            f2.upcast_ref(),
            note.root.upcast_ref(),
            go.upcast_ref(),
            cancel.upcast_ref(),
        ];
        rest.extend(tail);
        form_page(
            ctx,
            "pwchange",
            "dialog-password-symbolic",
            Tone::Bad,
            &ctx.t("pwc.title"),
            sub,
            &rest,
        );
        if proof_widgets.is_empty() {
            p1.grab_focus();
        } else {
            style::focus_next(&proof_widgets[0]);
        }
        let (p1b, p2b) = (p1.clone(), p2.clone());
        let c = ctx.clone();
        let f = forget.clone();
        let (e1, e2) = (p1.downgrade(), p2.downgrade());
        cancel.connect_clicked(move |_| {
            f();
            for e in [&e1, &e2] {
                if let Some(e) = e.upgrade() {
                    e.set_text("");
                }
            }
            c.back_to("password");
        });
        clear_on_typing(&note, &[&p1, &p2]);
        let submit = {
            let (me, p1, p2, note) = (self.clone(), p1.clone(), p2.clone(), note);
            move || {
                let a = Zeroizing::new(p1.text().to_string());
                let b = Zeroizing::new(p2.text().to_string());
                let body = match proof() {
                    Ok(v) => v,
                    Err(k) => {
                        note.say("warn", &me.ctx.t(k));
                        return;
                    }
                };
                if a.chars().count() < 8 {
                    note.say("warn", &me.ctx.err_text(&local_error("password.too_short")));
                    return;
                }
                if *a != *b {
                    note.say("warn", &me.ctx.t("pw.mismatch"));
                    return;
                }
                p1.set_text("");
                p2.set_text("");
                forget();
                // Kept as wiped text until it is sent, not as a long-lived
                // JSON value.
                let mut body = body;
                body["new_password"] = Value::from(a.as_str());
                body["confirm"] = Value::from(a.as_str());
                let text = Zeroizing::new(body.to_string());
                wipe_json(&mut body);
                me.change_danger(text);
            }
        };
        go.connect_clicked(move |_| submit());
        // Weak: `submit` holds the entries, and one that held them back would
        // keep them, and what was typed, for ever.
        let press = go.downgrade();
        p2.connect_activate(move |_| {
            if let Some(b) = press.upgrade() {
                b.emit_clicked();
            }
        });
        let p2b = p2b.downgrade();
        p1b.connect_activate(move |_| {
            if let Some(p) = p2b.upgrade() {
                style::focus_next(&p);
            }
        });
    }

    /// The warning and the slide; then alpd changes the password everywhere
    /// in one step (ADR 0054). `proof`: the words or the current password.
    fn change_danger(self: &Rc<Self>, body: Zeroizing<String>) {
        let ctx = &self.ctx;
        let (c1, c2) = (ctx.clone(), ctx.clone());
        let body = Rc::new(body);
        dialogs::danger(
            ctx,
            Danger {
                step: None,
                title: ctx.t("danger.pwc.title"),
                lead: ctx.t("danger.pwc.lead"),
                lose: vec![ctx.t("danger.pwc.lose")],
                keep: vec![ctx.t("danger.pwc.keep1"), ctx.t("danger.pwc.keep2")],
                warn: None,
                confirm: Confirm::Slide(ctx.t("danger.pwc.slide")),
                working: Some(ctx.t("danger.pwc.working")),
                on_cancel: Rc::new(move || c1.back_to("password")),
                on_confirm: Rc::new(move |h| {
                    let c = c2.clone();
                    let body = (*body).clone();
                    c2.run(
                        move |cl| {
                            let mut v: Value = serde_json::from_str(&body).unwrap_or_default();
                            let r = cl.post_slow("live/password/change", &v);
                            wipe_json(&mut v);
                            r
                        },
                        move |r| match r {
                            Ok(_) => {
                                c.refresh();
                                let c3 = c.clone();
                                dialogs::done_page(
                                    &c,
                                    &c.t("danger.pwc.ok"),
                                    None,
                                    None,
                                    move || c3.back_to("password"),
                                );
                            }
                            Err(e) => h.fail(&e),
                        },
                    );
                }),
                extra: None,
            },
        );
    }

    // ------------------------------------------------ recovery code

    /// Type the words someone kept; alpd says whether they open the archive.
    fn check_recovery(self: &Rc<Self>, from: &gtk4::Button) {
        let ctx = &self.ctx;
        let (sheet, words) = crate::setup::word_sheet(&ctx.texts);
        let strong = self.now.borrow().strong();
        let pp = pw_entry(ctx, &ctx.t("where.reopen.pp"));
        let note = Rc::new(style::Note::new("", ""));
        let go = style::button(
            "object-select-symbolic",
            &ctx.t("rcheck.go"),
            &["suggested-action"],
        );
        let close = gtk4::Button::builder()
            .label(ctx.t("common.close"))
            .css_classes(["flat"])
            .build();
        let buttons = gtk4::Box::builder()
            .spacing(style::px(8))
            .halign(gtk4::Align::End)
            .build();
        buttons.append(&close);
        buttons.append(&go);
        let col = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(12))
            .margin_top(style::px(20))
            .margin_bottom(style::px(20))
            .margin_start(style::px(24))
            .margin_end(style::px(24))
            .build();
        col.append(&style::text(&ctx.t("rcheck.title"), &["title-3"], false));
        col.append(&style::explained(&ctx.t("rcheck.sub"), &[], false));
        col.append(&sheet);
        if strong {
            col.append(&style::field(&ctx.t("where.reopen.pp"), &pp));
        }
        col.append(&note.root);
        col.append(&buttons);
        let dialog = adw::Dialog::builder()
            .title(ctx.t("rcheck.title"))
            .content_width(style::px(760))
            .child(&col)
            .build();
        let d = dialog.clone();
        close.connect_clicked(move |_| {
            d.close();
        });
        // The typed words are forgotten when the window closes.
        let w2 = words.clone();
        let pp2 = pp.clone();
        dialog.connect_closed(move |_| {
            for e in &w2 {
                e.set_text("");
            }
            pp2.set_text("");
        });
        let ctx2 = ctx.clone();
        go.connect_clicked(move |go2| {
            // Only the shown entries (12, or 15 for a paper made before
            // 0.3): words left in hidden ones are never sent.
            let typed: Vec<Zeroizing<String>> = words
                .iter()
                .filter(|e| gtk4::prelude::WidgetExt::is_visible(*e))
                .map(|e| Zeroizing::new(e.text().trim().to_lowercase()))
                .filter(|w| !w.is_empty())
                .collect();
            let joined = Zeroizing::new(
                typed
                    .iter()
                    .map(|w| w.as_str())
                    .collect::<Vec<_>>()
                    .join(" "),
            );
            let pass = Zeroizing::new(pp.text().to_string());
            go2.set_sensitive(false);
            note.wait(&ctx2.t("rcheck.working"));
            let body = if strong && !pass.is_empty() {
                json!({"recovery_key": joined.as_str(), "passphrase": pass.as_str()})
            } else {
                json!({"recovery_key": joined.as_str()})
            };
            let (note, go3, c) = (note.clone(), go2.clone(), ctx2.clone());
            ctx2.run(
                move |cl| cl.post_slow("live/recovery/check", &body),
                move |r| {
                    go3.set_sensitive(true);
                    match r {
                        Ok(v) if v["opens"].as_bool().unwrap_or(false) => {
                            note.say("ok", &c.t("rcheck.ok"))
                        }
                        Ok(_) => note.say("bad", &c.t("rcheck.bad")),
                        Err(e) => note.say("bad", &c.err_text(&e)),
                    }
                },
            );
        });
        dialog.present(Some(from));
    }

    /// Replace: password, warning (what stops working), slide; the old
    /// code keeps working until three words of the new one are typed back.
    fn replace_recovery(self: &Rc<Self>, from: &gtk4::Button) {
        let me = self.clone();
        dialogs::ask_password(&self.ctx, from, "confirm.recovery.replace", move |pw| {
            me.replace_danger(pw)
        });
    }

    fn replace_danger(self: &Rc<Self>, pw: Zeroizing<String>) {
        let ctx = &self.ctx;
        let made = self
            .now
            .borrow()
            .recovery_made
            .as_deref()
            .map(day)
            .filter(|d| !d.is_empty());
        let lose = match made {
            Some(d) => ctx.fill("danger.rec.lose.on", &[("date", &d)]),
            None => ctx.t("danger.rec.lose"),
        };
        let check = gtk4::Button::builder()
            .label(ctx.t("danger.rec.check"))
            .css_classes(["flat"])
            .halign(gtk4::Align::Center)
            .build();
        let me = self.clone();
        check.connect_clicked(move |b| me.check_recovery(b));
        let (c1, c2) = (ctx.clone(), ctx.clone());
        let setup = self.setup.clone();
        let pw = Rc::new(pw);
        dialogs::danger(
            ctx,
            Danger {
                step: None,
                title: ctx.t("danger.rec.title"),
                lead: ctx.t("danger.rec.lead"),
                lose: vec![lose],
                keep: vec![ctx.t("danger.rec.keep")],
                warn: None,
                confirm: Confirm::Slide(ctx.t("danger.rec.slide")),
                working: Some(ctx.t("recovery.making")),
                on_cancel: Rc::new(move || c1.back_to("password")),
                on_confirm: Rc::new(move |h| {
                    let setup = setup.clone();
                    let pw = Zeroizing::new(pw.as_str().to_string());
                    c2.run(
                        move |cl| {
                            cl.post_slow(
                                "live/recovery/create",
                                &json!({"password": pw.as_str(), "replace": true}),
                            )
                        },
                        move |r| match r {
                            Ok(v) => setup.open_recovery(Some(v)),
                            Err(e) => h.fail(&e),
                        },
                    );
                }),
                extra: Some(check.upcast()),
            },
        );
    }

    // ------------------------------------------------ encrypt later

    /// "Encrypt later": three screens (what happens, the password, a slide).
    // Not offered for now (owner 2026-12-12: an open archive is not
    // encrypted in place); kept for the later copy-to-a-new-disk flow.
    #[allow(dead_code)]
    pub fn start_encrypt(self: &Rc<Self>) {
        self.encrypt_step1();
    }

    /// Step 1: what happens.
    fn encrypt_step1(self: &Rc<Self>) {
        let ctx = &self.ctx;
        let room = alp_screen::model::home::size(self.disk.borrow().used());
        let mut items: Vec<gtk4::Widget> = Vec::new();
        for k in ["enc.1.a", "enc.1.b", "enc.1.c", "enc.1.d", "enc.1.e"] {
            let row = gtk4::Box::builder().spacing(style::px(10)).build();
            row.append(&style::chip("dialog-information-symbolic", Tone::Blue, 14));
            let l = style::text(&ctx.fill(k, &[("room", &room)]), &[], false);
            l.set_hexpand(true);
            row.append(&l);
            items.push(row.upcast());
        }
        let go = style::button(
            "go-next-symbolic",
            &ctx.t("common.continue"),
            &["suggested-action", "pill"],
        );
        go.set_halign(gtk4::Align::Center);
        let cancel = gtk4::Button::builder()
            .label(ctx.t("common.cancel"))
            .css_classes(["flat", "pill"])
            .halign(gtk4::Align::Center)
            .build();
        let mut rest: Vec<&gtk4::Widget> = items.iter().collect();
        rest.push(go.upcast_ref());
        rest.push(cancel.upcast_ref());
        form_page(
            ctx,
            "encrypt",
            "system-lock-screen-symbolic",
            Tone::Teal,
            &ctx.t("enc.1.title"),
            "",
            &rest,
        );
        let c = ctx.clone();
        cancel.connect_clicked(move |_| c.back_to("password"));
        let me = self.clone();
        go.connect_clicked(move |_| me.encrypt_step2());
    }

    /// Step 2: the password. Level 2 types the screen's own, level 1 a new
    /// one twice.
    fn encrypt_step2(self: &Rc<Self>) {
        let ctx = &self.ctx;
        let console = self.now.borrow().protection.as_deref() == Some("console");
        let first = if console { "enc.2.current" } else { "pw.label" };
        let p1 = pw_entry(ctx, &ctx.t(first));
        let p2 = pw_entry(ctx, &ctx.t("pw.again"));
        let note = Rc::new(style::Note::new("bad", ""));
        let go = style::button(
            "go-next-symbolic",
            &ctx.t("common.continue"),
            &["suggested-action", "pill"],
        );
        go.set_halign(gtk4::Align::Center);
        let cancel = gtk4::Button::builder()
            .label(ctx.t("common.cancel"))
            .css_classes(["flat", "pill"])
            .halign(gtk4::Align::Center)
            .build();
        let f1 = style::field(&ctx.t(first), &p1);
        let f2 = style::field(&ctx.t("pw.again"), &p2);
        let mut rest: Vec<&gtk4::Widget> = vec![f1.upcast_ref()];
        if !console {
            rest.push(f2.upcast_ref());
        }
        rest.push(note.root.upcast_ref());
        rest.push(go.upcast_ref());
        rest.push(cancel.upcast_ref());
        form_page(
            ctx,
            "encrypt",
            "dialog-password-symbolic",
            Tone::Bad,
            &ctx.t("enc.2.title"),
            &ctx.t(if console {
                "enc.2.sub.console"
            } else {
                "enc.2.sub"
            }),
            &rest,
        );
        p1.grab_focus();
        let (p1b, p2b) = (p1.clone(), p2.clone());
        let c = ctx.clone();
        cancel.connect_clicked(move |_| c.back_to("password"));
        clear_on_typing(&note, &[&p1, &p2]);
        let submit = {
            let me = self.clone();
            move || {
                let a = Zeroizing::new(p1.text().to_string());
                let b = Zeroizing::new(p2.text().to_string());
                if a.chars().count() < 8 {
                    note.say("bad", &me.ctx.err_text(&local_error("password.too_short")));
                    return;
                }
                if !console && *a != *b {
                    note.say("bad", &me.ctx.t("pw.mismatch"));
                    return;
                }
                p1.set_text("");
                p2.set_text("");
                me.encrypt_step3(a);
            }
        };
        let submit = Rc::new(submit);
        let s = submit.clone();
        go.connect_clicked(move |_| s());
        if console {
            p1b.connect_activate(move |_| submit());
        } else {
            let p2c = p2b.clone();
            p1b.connect_activate(move |_| style::focus_next(&p2c));
            p2b.connect_activate(move |_| submit());
        }
    }

    /// 3. The slide, then the work.
    fn encrypt_step3(self: &Rc<Self>, pw: Zeroizing<String>) {
        let ctx = &self.ctx;
        let (c1, c2, me) = (ctx.clone(), ctx.clone(), self.clone());
        let pw = Rc::new(pw);
        dialogs::danger(
            ctx,
            Danger {
                step: None,
                title: ctx.t("enc.3.title"),
                lead: ctx.t("enc.3.sub"),
                lose: vec![],
                keep: vec![],
                warn: None,
                confirm: Confirm::Slide(ctx.t("enc.3.slide")),
                working: None,
                on_cancel: Rc::new(move || c1.back_to("password")),
                on_confirm: Rc::new(move |h| {
                    let me = me.clone();
                    let pw = Zeroizing::new(pw.as_str().to_string());
                    c2.run(
                        move |cl| {
                            cl.post_slow("live/archive/encrypt", &json!({"password": pw.as_str()}))
                        },
                        move |r| match r {
                            Ok(_) => me.encrypt_running(),
                            Err(e) => h.fail(&e),
                        },
                    );
                }),
                extra: None,
            },
        );
    }

    fn encrypt_running(self: &Rc<Self>) {
        self.run_bar.set_fraction(0.0);
        self.run_bar.set_text(Some("0 %"));
        self.run_line.set("");
        self.run_done.set_visible(false);
        self.watching.set(true);
        self.ctx.stack.set_visible_child_name("encrypt-run");
    }

    /// While the progress page shows, follows the archive job.
    fn watch_job(&self, w: &Value) {
        if !self.watching.get() {
            return;
        }
        let j = &w["archive"]["job"];
        let pct = j["percent"].as_u64().unwrap_or(0).min(100);
        self.run_bar.set_fraction(pct as f64 / 100.0);
        self.run_bar.set_text(Some(&format!("{pct} %")));
        match j["state"].as_str() {
            Some("done") => {
                self.run_line.say("ok", &self.ctx.t("enc.done"));
                self.finish_run();
            }
            Some("failed") => {
                let m = j["error"]["message"]
                    .as_str()
                    .or(j["message"].as_str())
                    .unwrap_or_default();
                self.run_line.say("bad", m);
                self.finish_run();
            }
            _ => {
                if let Some(m) = j["message"].as_str() {
                    self.run_line.wait(m);
                }
            }
        }
    }

    fn finish_run(&self) {
        self.watching.set(false);
        self.run_done.set_visible(true);
    }
}
