// SPDX-License-Identifier: AGPL-3.0-or-later
//! The pages in front of the Secret folder (ADR 0037), drawn from the pure
//! model [`alp_screen::secret_view`]: making it, its password, closing,
//! and another password. Deleting it is in Settings, Advanced. What is in it shows on the Files page.
//!
//! A typed password leaves its field as soon as it is sent; nothing here
//! keeps one.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use alp_screen::secret_view::{Form, Phase, SecretView, Taking, next_view, traces_key};
use gtk4::glib;
use gtk4::prelude::*;
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::dialogs::Ctx;
use crate::style::{self, Tone};

/// The page's name in the stack.
pub const PAGE: &str = "secret";

/// What the page shows; more than the folder's own state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Show {
    /// What fits the state: make it, open it, closing.
    State,
    Change,
}

/// Which page, and all of the state that changes it.
type Drawn = (Show, Phase, bool, bool, Taking, bool, Option<(u64, u64)>);

pub struct SecretUi {
    ctx: Ctx,
    list: gtk4::Box,
    foot: gtk4::Box,
    title: gtk4::Label,
    lead: gtk4::Label,
    note: Rc<style::Note>,
    /// The loading screen while the folder is made: it stands in for the
    /// whole form and its buttons (owner 2026-12-25).
    wait: gtk4::Box,
    /// Why it takes long.
    wait_words: gtk4::Label,
    view: RefCell<SecretView>,
    show: Cell<Show>,
    /// What to show when the page comes up; else what fits the state.
    coming: Cell<Option<Show>>,
    /// What was drawn last: a page with typed words is not drawn again for
    /// nothing.
    drawn: Cell<Option<Drawn>>,
    /// A question of ours is not answered yet: the page waits for that, not
    /// for the state.
    busy: Cell<bool>,
    on_back: Rc<dyn Fn()>,
    on_open: Rc<dyn Fn()>,
    /// The Back button's words: "Back to Files", or "Back to Photos" when
    /// the gallery's own button opened the page (QA 0.3.0 Immich #21).
    back_key: Cell<&'static str>,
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
        let wait = col(18);
        wait.set_visible(false);
        wait.append(&style::text(&ctx.t("secret.making"), &["title-2"], true));
        wait.append(
            &gtk4::Spinner::builder()
                .spinning(true)
                .height_request(style::px(48))
                .build(),
        );
        let wait_words = style::text("", &["dim-label"], true);
        wait_words.set_visible(false);
        wait.append(&wait_words);
        let page = col(0);
        page.append(&style::panel_pinned(
            &[
                style::hero("alp:lockC", Tone::Violet).upcast_ref(),
                tape().upcast_ref(),
                title.upcast_ref(),
                style::with_more(&lead).upcast_ref(),
                note.root.upcast_ref(),
                wait.upcast_ref(),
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
            wait,
            wait_words,
            view: RefCell::default(),
            show: Cell::new(Show::State),
            coming: Cell::new(None),
            drawn: Cell::new(None),
            busy: Cell::new(false),
            on_back: Rc::new(on_back),
            back_key: Cell::new("import3.back"),
            on_open: Rc::new(on_open),
        });
        // Also when Settings brings it up.
        let w = Rc::downgrade(&me);
        page.connect_map(move |_| {
            if let Some(me) = w.upgrade()
                && !me.wait.get_visible()
            {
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

    /// Where Back leads, in words (a text key).
    pub fn set_back(&self, key: &'static str) {
        if self.back_key.replace(key) != key {
            self.drawn.set(None);
        }
    }

    /// Shows the page; an open folder is shown at once.
    pub fn open(&self) {
        if self.view.borrow().phase == Phase::Open {
            (self.on_open)();
        } else {
            self.ctx.go(PAGE);
        }
    }

    /// To the page for another password; it draws itself when it shows.
    pub fn open_change(&self) {
        self.coming.set(Some(Show::Change));
        self.ctx.go(PAGE);
    }

    fn visible(&self) -> bool {
        self.ctx.stack.visible_child_name().as_deref() == Some(PAGE)
    }

    /// The loading screen instead of the form, or the form again.
    fn waiting(&self, on: bool) {
        self.wait.set_visible(on);
        self.wait_words.set_visible(false);
        let mut b = self.foot.first_child();
        while let Some(w) = b {
            w.set_visible(true);
            b = w.next_sibling();
        }
        for w in [
            self.title.upcast_ref::<gtk4::Widget>(),
            self.lead.upcast_ref(),
            self.list.upcast_ref(),
            self.foot.upcast_ref(),
        ] {
            w.set_visible(!on);
        }
    }

    fn go(self: &Rc<Self>, s: Show) {
        self.show.set(s);
        self.draw(true);
    }

    /// alpd's state changed (every few seconds).
    pub fn update(self: &Rc<Self>, state: &Value) {
        let v = next_view(&self.view.borrow(), state);
        self.view.replace(v);
        if !self.visible() {
            return;
        }
        if !self.busy.get() {
            return self.draw(false);
        }
        // Our question is not answered yet: say why.
        let v = self.view.borrow();
        if v.phase == Phase::Working && v.taking != Taking::Seconds {
            let words = self.taking(&v);
            if self.wait.get_visible() {
                self.wait_words.set_label(&words);
                self.wait_words.set_visible(true);
                // Leaving is possible, starting another one is not.
                let mut b = self.foot.first_child();
                let mut first = true;
                while let Some(w) = b {
                    w.set_visible(first);
                    first = false;
                    b = w.next_sibling();
                }
                self.foot.set_visible(true);
            } else {
                self.note.wait(&words);
            }
        }
    }

    /// Why it takes long, and at which step it is.
    fn taking(&self, v: &SecretView) -> String {
        let words = self.ctx.t(v.taking.words(v.making));
        if v.taking == Taking::Seconds {
            return words;
        }
        v.with_part(&self.ctx.texts, &words)
    }

    fn draw(self: &Rc<Self>, again: bool) {
        let v = self.view.borrow().clone();
        let now = (
            self.show.get(),
            v.phase,
            v.ready,
            v.damaged,
            v.taking,
            v.failed.is_some(),
            v.part,
        );
        if !again && self.drawn.get() == Some(now) {
            return;
        }
        self.drawn.set(Some(now));
        self.note.set("");
        clear(&self.list);
        clear(&self.foot);
        let back = button(&self.ctx.t(self.back_key.get()), false);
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
            Show::Change => {
                say("secret.change", "secret.first.sub");
                self.draw_change(&v);
            }
            Show::State => match v.phase {
                Phase::None if !v.ready => say("secret.title", "secret.notready"),
                Phase::None => {
                    say("secret.title", "secret.lead");
                    self.draw_make(&v);
                    self.say_failed(&v);
                }
                // Nothing to type, and no hint to delete it: it can stay.
                Phase::Locked if v.damaged => say("secret.damaged", "secret.damaged.sub"),
                Phase::Locked => {
                    say("secret.locked", "secret.locked.sub");
                    self.draw_unlock();
                    self.say_failed(&v);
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
                    self.draw_unlock();
                }
                Phase::StillOpen => say("secret.stillopen", "secret.stillopen.sub"),
                Phase::Working | Phase::Open => {
                    let title = if v.making {
                        "secret.making"
                    } else {
                        "secret.title"
                    };
                    say(title, v.taking.words(v.making));
                    if v.taking != Taking::Seconds {
                        self.lead.set_label(&self.taking(&v));
                    }
                    if v.taking != Taking::Stuck {
                        self.list.append(
                            &gtk4::Spinner::builder()
                                .spinning(true)
                                .height_request(style::px(40))
                                .build(),
                        );
                    }
                    if v.phase == Phase::Open {
                        (self.on_open)();
                    }
                }
            },
        }
    }

    /// Why making it, or opening the new one, came to nothing.
    fn say_failed(&self, v: &SecretView) {
        if let Some(key) = &v.failed {
            let words = v.with_part(&self.ctx.texts, &self.ctx.texts.err(key, ""));
            self.note.say("bad", &words);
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
        // Deriving the key takes seconds, and a disk that is busy with the
        // gallery can take minutes to have it safely.
        self.ctx.post_slow(path, body, move |r| {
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

    /// The first time: a password for this folder alone.
    fn draw_make(self: &Rc<Self>, v: &SecretView) {
        let t = self.ctx.texts.clone();
        if v.clearing {
            self.list
                .append(&style::text(&t.t("secret.clearing"), &["dim-label"], false));
        }
        let label = t.fill("secret.password.new", &[("n", &v.min_password.to_string())]);
        let new = password(&label);
        self.list.append(&style::field(&label, &new));
        let twice = self.field("secret.password.again");
        // The one thing to know before: a blue mark, a closed lock, the tick.
        let words = style::text(&t.t("secret.understood"), &[], false);
        let tick = gtk4::CheckButton::builder()
            .child(&words)
            .valign(gtk4::Align::Center)
            .build();
        let row = gtk4::Box::builder().spacing(style::px(10)).build();
        for icon in ["alp:important", "alp:lockC"] {
            row.append(&style::glyph(icon, Tone::Blue, 24));
        }
        row.append(&tick);
        self.list.append(&row);
        // All else is there for who wants it, folded.
        let know = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(8))
            .margin_top(style::px(8))
            .build();
        for k in [
            "secret.know.seen",
            traces_key(v.encrypted),
            "secret.know.kinds",
            "secret.know.root",
        ] {
            know.append(&style::text(&t.t(k), &["dim-label"], false));
        }
        self.list.append(
            &gtk4::Expander::builder()
                .label(t.t("secret.know"))
                .child(&know)
                .build(),
        );
        let go = button(&t.t("secret.make"), true);
        self.foot.append(&go);

        let (me, v, twice2) = (self.clone(), v.clone(), twice.clone());
        let send = Rc::new(move |go: &gtk4::Button| {
            let f = Form {
                letters: new.text().chars().count(),
                same: new.text() == twice2.text(),
                understood: tick.is_active(),
            };
            if let Some(k) = v.needs(&f) {
                me.note.say(
                    "warn",
                    &me.ctx.fill(k, &[("n", &v.min_password.to_string())]),
                );
                if k == "secret.need.understood" {
                    // It can be below the fold.
                    tick.grab_focus();
                    style::reveal(&tick);
                }
                return;
            }
            if !go.is_sensitive() {
                return;
            }
            let pw = take(&new);
            let _ = take(&twice2);
            go.set_sensitive(false);
            me.note.set("");
            me.waiting(true);
            let (me2, go) = (me.clone(), go.clone());
            me.send(
                "live/secret/create",
                json!({"password": pw.as_str()}),
                move |r| {
                    me2.waiting(false);
                    go.set_sensitive(true);
                    // It goes on without us: the page of a folder that is
                    // being made, not the form.
                    if r.as_ref().is_err_and(|k| k == "secret.slow") {
                        {
                            let mut v = me2.view.borrow_mut();
                            v.phase = Phase::Working;
                            v.making = true;
                            v.taking = Taking::Long;
                        }
                        if me2.visible() {
                            me2.draw(true);
                        }
                        return;
                    }
                    // Whoever went to another page meanwhile stays there.
                    if r.is_ok() && me2.visible() {
                        (me2.on_open)();
                    }
                },
            );
        });
        let s = send.clone();
        go.connect_clicked(move |b| s(b));
        twice.connect_activate(move |_| send(&go));
    }

    fn draw_unlock(self: &Rc<Self>) {
        let pw = self.field("secret.password.own");
        let forgot = gtk4::Button::builder()
            .label(self.ctx.t("secret.forgot"))
            .css_classes(["flat"])
            .halign(gtk4::Align::Start)
            .build();
        self.list.append(&forgot);
        let me = self.clone();
        forgot.connect_clicked(move |_| me.note.say("warn", &me.ctx.t("secret.forgot.sub")));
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
            me.note.wait(&me.ctx.t("secret.opening"));
            let (me2, go, e) = (me.clone(), go.clone(), e.clone());
            me.send(
                "live/secret/unlock",
                json!({"password": typed.as_str()}),
                move |r| {
                    go.set_sensitive(true);
                    match r {
                        // Whoever went to another page meanwhile stays there.
                        Ok(_) if me2.visible() => (me2.on_open)(),
                        Ok(_) => {}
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
            me.note.wait(&me.ctx.t("secret.opening"));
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
}
