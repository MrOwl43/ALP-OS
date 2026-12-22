// SPDX-License-Identifier: AGPL-3.0-or-later
//! The pages in front of the Secret folder (ADR 0037), drawn from the pure
//! model [`alp_screen::secret_view`]: making it, its password, closing,
//! another password and deleting it. What is in it shows on the Files page.
//!
//! A typed password leaves its field as soon as it is sent and is wiped
//! after use; nothing here keeps one.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use alp_screen::secret_view::{Form, Phase, SecretView, secret_view};
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::dialogs::{self, Confirm, Ctx, Danger};
use crate::import_page::{boxed, row};
use crate::style::{self, Tone};

/// The page's name in the stack.
pub const PAGE: &str = "secret";

/// What the page shows; more than the folder's own state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Show {
    /// What fits the state: make it, open it, closing.
    State,
    /// The folder still has an earlier ALP-OS Password.
    Old,
    /// Delete it, with its password or without.
    Delete {
        forgotten: bool,
    },
    Change,
}

pub struct SecretUi {
    ctx: Ctx,
    list: gtk4::Box,
    foot: gtk4::Box,
    title: gtk4::Label,
    lead: gtk4::Label,
    note: Rc<style::Note>,
    view: RefCell<SecretView>,
    show: Cell<Show>,
    /// What to show when the page comes up; else what fits the state.
    coming: Cell<Option<Show>>,
    /// What was drawn last: a page with typed words is not drawn again for
    /// nothing.
    drawn: Cell<Option<(Show, Phase, bool, bool)>>,
    /// A question of ours is not answered yet: the page waits for that, not
    /// for the state.
    busy: Cell<bool>,
    on_back: Rc<dyn Fn()>,
    on_open: Rc<dyn Fn()>,
}

fn clear(b: &gtk4::Box) {
    while let Some(c) = b.first_child() {
        b.remove(&c);
    }
}

/// The folder's stripes.
pub fn tape() -> gtk4::Box {
    gtk4::Box::builder()
        .css_classes(["secret-tape"])
        .hexpand(true)
        .build()
}

fn password(label: &str) -> gtk4::PasswordEntry {
    let e = gtk4::PasswordEntry::builder()
        .show_peek_icon(true)
        .hexpand(true)
        .build();
    style::name(&e, label);
    e
}

/// The words of a field, which is empty afterwards.
fn take(e: &gtk4::PasswordEntry) -> Zeroizing<String> {
    let v = Zeroizing::new(e.text().to_string());
    e.set_text("");
    v
}

fn button(words: &str, main: bool) -> gtk4::Button {
    gtk4::Button::builder()
        .label(words)
        .css_classes(if main {
            &["suggested-action", "pill"][..]
        } else {
            &["pill"][..]
        })
        .valign(gtk4::Align::Center)
        .build()
}

impl SecretUi {
    pub fn new(ctx: &Ctx, on_back: impl Fn() + 'static, on_open: impl Fn() + 'static) -> Rc<Self> {
        let col = |space| {
            gtk4::Box::builder()
                .orientation(gtk4::Orientation::Vertical)
                .spacing(style::px(space))
                .build()
        };
        let list = col(12);
        let foot = gtk4::Box::builder()
            .spacing(style::px(12))
            .halign(gtk4::Align::End)
            .build();
        let title = style::text(&ctx.t("secret.title"), &["title-1"], true);
        let lead = style::text(&ctx.t("secret.lead"), &["lead"], true);
        let note = Rc::new(style::Note::new("bad", ""));
        let page = col(0);
        page.append(&style::panel_pinned(
            &[
                style::hero("alp:lockC", Tone::Violet).upcast_ref(),
                tape().upcast_ref(),
                title.upcast_ref(),
                lead.upcast_ref(),
                note.root.upcast_ref(),
                list.upcast_ref(),
            ],
            foot.upcast_ref(),
            760,
        ));
        ctx.stack.add_named(&page, Some(PAGE));
        let me = Rc::new(SecretUi {
            ctx: ctx.clone(),
            list,
            foot,
            title,
            lead,
            note,
            view: RefCell::default(),
            show: Cell::new(Show::State),
            coming: Cell::new(None),
            drawn: Cell::new(None),
            busy: Cell::new(false),
            on_back: Rc::new(on_back),
            on_open: Rc::new(on_open),
        });
        // Also when Settings brings it up.
        let w = Rc::downgrade(&me);
        page.connect_map(move |_| {
            if let Some(me) = w.upgrade() {
                me.show.set(me.coming.take().unwrap_or(Show::State));
                me.draw(true);
            }
        });
        // No typed words stay behind.
        let w = Rc::downgrade(&me);
        page.connect_unmap(move |_| {
            if let Some(me) = w.upgrade() {
                clear(&me.list);
                clear(&me.foot);
                me.drawn.set(None);
            }
        });
        me
    }

    pub fn view(&self) -> SecretView {
        self.view.borrow().clone()
    }

    /// Shows the page; an open folder is shown at once.
    pub fn open(&self) {
        if self.view.borrow().phase == Phase::Open {
            (self.on_open)();
        } else {
            self.ctx.stack.set_visible_child_name(PAGE);
        }
    }

    pub fn open_delete(&self) {
        self.come(Show::Delete { forgotten: false });
    }

    pub fn open_change(&self) {
        self.come(Show::Change);
    }

    /// To the page, which draws itself when it shows.
    fn come(&self, s: Show) {
        self.coming.set(Some(s));
        self.ctx.stack.set_visible_child_name(PAGE);
    }

    fn visible(&self) -> bool {
        self.ctx.stack.visible_child_name().as_deref() == Some(PAGE)
    }

    fn go(self: &Rc<Self>, s: Show) {
        self.show.set(s);
        self.draw(true);
    }

    /// alpd's state changed (every few seconds).
    pub fn update(self: &Rc<Self>, state: &Value) {
        self.view.replace(secret_view(state));
        if self.visible() && !self.busy.get() {
            self.draw(false);
        }
    }

    fn draw(self: &Rc<Self>, again: bool) {
        let v = self.view.borrow().clone();
        let now = (self.show.get(), v.phase, v.own, v.ready);
        if !again && self.drawn.get() == Some(now) {
            return;
        }
        self.drawn.set(Some(now));
        self.note.set("");
        clear(&self.list);
        clear(&self.foot);
        let back = button(&self.ctx.t("import3.back"), false);
        let me = self.clone();
        back.connect_clicked(move |_| match me.show.get() {
            Show::State => (me.on_back)(),
            _ if me.view.borrow().phase == Phase::Open => (me.on_open)(),
            _ => me.go(Show::State),
        });
        self.foot.append(&back);
        let say = |title: &str, lead: &str| {
            self.title.set_label(&self.ctx.t(title));
            self.lead.set_label(&self.ctx.t(lead));
        };
        match self.show.get() {
            Show::Old => {
                say("secret.old", "secret.old.sub");
                self.draw_old();
            }
            Show::Delete { forgotten } => {
                say(
                    "secret.delete",
                    if forgotten {
                        "secret.delete.forgot"
                    } else {
                        "secret.delete.sub"
                    },
                );
                self.draw_delete(&v, forgotten);
            }
            Show::Change => {
                say("secret.change", "secret.with.own.sub");
                self.draw_change(&v);
            }
            Show::State => match v.phase {
                Phase::None if !v.ready => say("secret.title", "secret.notready"),
                Phase::None => {
                    say("secret.title", "secret.lead");
                    self.draw_make(&v);
                }
                Phase::Locked => {
                    say(
                        "secret.locked",
                        if v.own {
                            "secret.locked.own"
                        } else {
                            "secret.locked.main"
                        },
                    );
                    self.draw_unlock(&v);
                }
                Phase::Closing => {
                    say("secret.closing", "secret.closing.sub");
                    let stop = button(&self.ctx.t("secret.closing.now"), false);
                    let me = self.clone();
                    stop.connect_clicked(move |b| {
                        b.set_sensitive(false);
                        me.send("live/secret/lock", json!({"stop": true}), |_| {});
                    });
                    self.foot.append(&stop);
                    // Still open for its copy: the password opens it again.
                    self.draw_unlock(&v);
                }
                Phase::StillOpen => say("secret.stillopen", "secret.stillopen.sub"),
                Phase::Working | Phase::Open => {
                    say("secret.title", "secret.opening");
                    self.list.append(
                        &gtk4::Spinner::builder()
                            .spinning(true)
                            .height_request(style::px(40))
                            .build(),
                    );
                    if v.phase == Phase::Open {
                        (self.on_open)();
                    }
                }
            },
        }
    }

    /// Sends it; a refusal is shown, and `then` hears of it.
    fn send(
        self: &Rc<Self>,
        path: &'static str,
        body: Value,
        then: impl FnOnce(Result<Value, String>) + 'static,
    ) {
        let me = self.clone();
        self.busy.set(true);
        self.ctx.post(path, body, move |r| {
            me.busy.set(false);
            me.ctx.refresh();
            match r {
                Ok(v) => then(Ok(v)),
                Err(e) => {
                    let words = if e.key == "password.wait" && e.retry_after > 0 {
                        me.ctx
                            .fill("unlock.wait", &[("n", &e.retry_after.to_string())])
                    } else {
                        me.ctx.err_text(&e)
                    };
                    me.note.say("bad", &words);
                    then(Err(e.key));
                }
            }
        });
    }

    fn field(&self, key: &str) -> gtk4::PasswordEntry {
        let words = self.ctx.t(key);
        let e = password(&words);
        self.list.append(&style::field(&words, &e));
        e
    }

    fn draw_make(self: &Rc<Self>, v: &SecretView) {
        let t = self.ctx.texts.clone();
        let choice = |title: &str, sub: &str, group: Option<&gtk4::CheckButton>| {
            let c = gtk4::CheckButton::builder()
                .valign(gtk4::Align::Center)
                .build();
            c.set_group(group);
            let r = adw::ActionRow::builder()
                .use_markup(false)
                .title(t.t(title))
                .subtitle(t.t(sub))
                .activatable_widget(&c)
                .build();
            r.add_prefix(&c);
            (r, c)
        };
        let main = choice(
            "secret.with.main",
            if v.encrypted {
                "secret.with.main.words"
            } else {
                "secret.with.main.plain"
            },
            None,
        );
        let own = choice("secret.with.own", "secret.with.own.sub", Some(&main.1));
        self.list
            .append(&style::text(&t.t("secret.with"), &["title-3"], false));
        if v.has_password {
            main.1.set_active(true);
            self.list
                .append(&boxed(&[main.0.upcast_ref(), own.0.upcast_ref()]));
        } else {
            own.1.set_active(true);
            self.list.append(&boxed(&[own.0.upcast_ref()]));
        }
        let of_main = self.field("secret.password.main");
        let words = password(&t.t("secret.words"));
        let words_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(4))
            .build();
        words_box.append(&style::field(&t.t("secret.words"), &words));
        words_box.append(&style::text(
            &t.t("secret.words.sub"),
            &["dim-label"],
            false,
        ));
        self.list.append(&words_box);
        let label = t.fill("secret.password.new", &[("n", &v.min_password.to_string())]);
        let new = password(&label);
        let new_box = style::field(&label, &new);
        self.list.append(&new_box);
        let twice = password(&t.t("secret.password.again"));
        let twice_box = style::field(&t.t("secret.password.again"), &twice);
        self.list.append(&twice_box);
        let mut know = vec!["secret.know.seen"];
        if !v.encrypted {
            know.push("secret.know.traces");
        }
        know.extend(["secret.know.kinds", "secret.know.root"]);
        self.list
            .append(&style::text(&t.t("secret.know"), &["title-3"], false));
        for k in know {
            self.list.append(&style::text(&t.t(k), &[], false));
        }
        let tick = gtk4::CheckButton::builder()
            .label(t.t("secret.understood"))
            .build();
        self.list.append(&tick);
        let go = button(&t.t("secret.make"), true);
        self.foot.append(&go);

        let form = {
            let (own, of_main, new, twice, words, tick) = (
                own.1.clone(),
                of_main.clone(),
                new.clone(),
                twice.clone(),
                words.clone(),
                tick.clone(),
            );
            move || {
                let is_own = own.is_active();
                Form {
                    own: is_own,
                    letters: if is_own { &new } else { &of_main }.text().chars().count(),
                    same: new.text() == twice.text(),
                    words: !words.text().trim().is_empty(),
                    understood: tick.is_active(),
                }
            }
        };
        let main_box = of_main.parent();
        let look = {
            let (v, form, tick) = (v.clone(), form.clone(), tick.clone());
            let (words_box, new_box, twice_box) =
                (words_box.clone(), new_box.clone(), twice_box.clone());
            Rc::new(move || {
                let f = form();
                if let Some(b) = &main_box {
                    b.set_visible(!f.own);
                }
                words_box.set_visible(!f.own && v.encrypted);
                new_box.set_visible(f.own);
                twice_box.set_visible(f.own);
                tick.set_visible(v.must_understand(&f));
            })
        };
        look();
        let l = look.clone();
        own.1.connect_toggled(move |_| l());
        let l = look;
        words.connect_changed(move |_| l());
        let tick2 = tick.clone();
        let enter = [of_main.clone(), words.clone(), twice.clone()];
        let (me, v) = (self.clone(), v.clone());
        let send = Rc::new(move |go: &gtk4::Button| {
            let f = form();
            if let Some(k) = v.needs(&f) {
                me.note.say(
                    "warn",
                    &me.ctx.fill(k, &[("n", &v.min_password.to_string())]),
                );
                if k == "secret.need.understood" {
                    // It can be below the fold.
                    tick2.grab_focus();
                    style::reveal(&tick2);
                }
                return;
            }
            let pw = take(if f.own { &new } else { &of_main });
            let _ = take(&twice);
            let w = take(&words);
            let body = if f.own {
                json!({"password": pw.as_str(), "own": true})
            } else {
                json!({"password": pw.as_str(), "own": false, "words": w.as_str()})
            };
            go.set_sensitive(false);
            me.note.say("", &me.ctx.t("secret.making"));
            let (me2, go) = (me.clone(), go.clone());
            me.send("live/secret/create", body, move |r| {
                go.set_sensitive(true);
                if r.is_ok() {
                    (me2.on_open)();
                }
            });
        });
        let s = send.clone();
        go.connect_clicked(move |b| s(b));
        for e in enter {
            let (s, go) = (send.clone(), go.clone());
            e.connect_activate(move |_| s(&go));
        }
    }

    fn draw_unlock(self: &Rc<Self>, v: &SecretView) {
        let pw = self.field(if v.own {
            "secret.password.own"
        } else {
            "secret.password.main"
        });
        let forgot = gtk4::Button::builder()
            .label(self.ctx.t("secret.forgot"))
            .css_classes(["flat"])
            .halign(gtk4::Align::Start)
            .build();
        self.list.append(&forgot);
        let me = self.clone();
        forgot.connect_clicked(move |_| me.go(Show::Delete { forgotten: true }));
        let go = button(&self.ctx.t("secret.open"), true);
        self.foot.append(&go);
        let me = self.clone();
        let e = pw.clone();
        let send = Rc::new(move |go: &gtk4::Button| {
            let typed = take(&e);
            if typed.is_empty() || !go.is_sensitive() {
                return;
            }
            go.set_sensitive(false);
            me.note.say("", &me.ctx.t("secret.opening"));
            let (me2, go, e) = (me.clone(), go.clone(), e.clone());
            me.send(
                "live/secret/unlock",
                json!({"password": typed.as_str()}),
                move |r| {
                    go.set_sensitive(true);
                    match r {
                        Ok(_) => (me2.on_open)(),
                        Err(k) if k == "secret.old_password" => me2.go(Show::Old),
                        Err(_) => {
                            e.grab_focus();
                        }
                    }
                },
            );
        });
        let s = send.clone();
        go.connect_clicked(move |b| s(b));
        let g = go.clone();
        pw.connect_activate(move |_| send(&g));
        // Once the page is really there; before that the focus would go to
        // whatever comes first.
        glib::idle_add_local_once(move || {
            pw.grab_focus();
        });
    }

    fn draw_old(self: &Rc<Self>) {
        let now = self.field("secret.password.main");
        let old = self.field("secret.old.password");
        let words = self.field("secret.old.words");
        let go = button(&self.ctx.t("secret.old.go"), true);
        self.foot.append(&go);
        let me = self.clone();
        go.connect_clicked(move |b| {
            let (now, old, words) = (take(&now), take(&old), take(&words));
            if now.is_empty() || (old.is_empty() && words.trim().is_empty()) {
                me.note.say("warn", &me.ctx.t("secret.need.password"));
                return;
            }
            b.set_sensitive(false);
            me.note.say("", &me.ctx.t("secret.opening"));
            let (me2, b) = (me.clone(), b.clone());
            let body = json!({"password": now.as_str(), "old": old.as_str(),
                "words": words.as_str()});
            me.send("live/secret/rewrap", body, move |r| {
                b.set_sensitive(true);
                if r.is_ok() {
                    // The password of today opens it now.
                    let me3 = me2.clone();
                    me2.send(
                        "live/secret/unlock",
                        json!({"password": now.as_str()}),
                        move |r| match r {
                            Ok(_) => (me3.on_open)(),
                            Err(_) => me3.go(Show::State),
                        },
                    );
                }
            });
        });
    }

    fn draw_change(self: &Rc<Self>, v: &SecretView) {
        let old = self.field("secret.password.own");
        let label = self
            .ctx
            .fill("secret.password.new", &[("n", &v.min_password.to_string())]);
        let new = password(&label);
        self.list.append(&style::field(&label, &new));
        let twice = self.field("secret.password.again");
        let go = button(&self.ctx.t("secret.change"), true);
        self.foot.append(&go);
        let (me, min) = (self.clone(), v.min_password);
        go.connect_clicked(move |b| {
            let need = if new.text().chars().count() < min {
                Some("secret.need.longer")
            } else if new.text() != twice.text() {
                Some("secret.need.same")
            } else if old.text().is_empty() {
                Some("secret.need.password")
            } else {
                None
            };
            if let Some(k) = need {
                me.note
                    .say("warn", &me.ctx.fill(k, &[("n", &min.to_string())]));
                return;
            }
            let (o, n) = (take(&old), take(&new));
            let _ = take(&twice);
            b.set_sensitive(false);
            me.note.say("", &me.ctx.t("secret.opening"));
            let (me2, b) = (me.clone(), b.clone());
            me.send(
                "live/secret/password",
                json!({"password": o.as_str(), "new": n.as_str()}),
                move |r| {
                    b.set_sensitive(true);
                    if r.is_ok() {
                        me2.note.say("ok", &me2.ctx.t("secret.changed"));
                    }
                },
            );
        });
    }

    fn draw_delete(self: &Rc<Self>, v: &SecretView, forgotten: bool) {
        // Forgotten: the ALP-OS Password says who asks, where there is one.
        let ask = !forgotten || v.has_password;
        let pw = ask.then(|| {
            self.field(if v.own && !forgotten {
                "secret.password.own"
            } else {
                "secret.password.main"
            })
        });
        let word = forgotten.then(|| {
            let e = gtk4::Entry::builder().hexpand(true).build();
            let l = self.ctx.t("secret.delete.type");
            style::name(&e, &l);
            self.list.append(&style::field(&l, &e));
            e
        });
        if !forgotten && v.own {
            let b = gtk4::Button::builder()
                .label(self.ctx.t("secret.forgot"))
                .css_classes(["flat"])
                .halign(gtk4::Align::Start)
                .build();
            let me = self.clone();
            b.connect_clicked(move |_| me.go(Show::Delete { forgotten: true }));
            self.list.append(&b);
        }
        self.list.append(&boxed(&[row(
            "dialog-warning-symbolic",
            Tone::Bad,
            &self.ctx.t("secret.delete.lead"),
            "",
        )
        .upcast_ref()]));
        let next = button(&self.ctx.t("secret.delete.next"), false);
        next.add_css_class("destructive-action");
        self.foot.append(&next);
        let me = self.clone();
        next.connect_clicked(move |b| {
            let typed = pw.as_ref().map(take).unwrap_or_default();
            if pw.is_some() && typed.is_empty() {
                me.note.say("warn", &me.ctx.t("secret.need.password"));
                return;
            }
            let body = json!({"password": typed.as_str(), "forgotten": forgotten,
                "word": word.as_ref().map(|w| w.text().trim().to_string())});
            b.set_sensitive(false);
            let (me2, b) = (me.clone(), b.clone());
            me.send("live/secret/delete/confirm", body, move |r| {
                b.set_sensitive(true);
                if let Ok(v) = r {
                    me2.last_chance(v["confirm"].as_str().unwrap_or_default().to_string());
                }
            });
        });
    }

    fn last_chance(self: &Rc<Self>, confirm: String) {
        let ctx = &self.ctx;
        let back = {
            let me = self.clone();
            move || {
                me.ctx.stack.set_visible_child_name(PAGE);
                me.go(Show::State);
            }
        };
        let b2 = back.clone();
        let me = self.clone();
        dialogs::danger(
            ctx,
            Danger {
                step: None,
                title: ctx.t("secret.delete.last"),
                lead: ctx.t("secret.delete.last.sub"),
                lose: vec![ctx.t("secret.delete.lose")],
                keep: vec![ctx.t("secret.delete.keep")],
                warn: None,
                confirm: Confirm::Slide(ctx.t("secret.delete.slide")),
                working: None,
                on_cancel: Rc::new(back),
                on_confirm: Rc::new(move |h| {
                    let (me, b2) = (me.clone(), b2.clone());
                    me.ctx.clone().post(
                        "live/secret/delete",
                        json!({"confirm": confirm}),
                        move |r| {
                            me.ctx.refresh();
                            match r {
                                Ok(_) => {
                                    me.view.borrow_mut().phase = Phase::None;
                                    b2();
                                    me.note.say("ok", &me.ctx.t("secret.deleted"));
                                }
                                Err(e) => h.fail(&e),
                            }
                        },
                    );
                }),
                extra: None,
            },
        );
    }
}
