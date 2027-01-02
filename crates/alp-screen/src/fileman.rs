// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Advanced > "All files on this computer" (owner, 2026-12-25;
//! ADR 0085): the list of disks before GNOME's Files opens over the screen.
//! Everything opens look-only. The switches choose the disks that may be
//! changed; opening with some asks for the ALP-OS Password and one slide for
//! all of them (owner, 2026-12-27). It holds until the file manager closes.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use alp_screen::api::ApiError;
use alp_screen::fileman_view::{self as view, Row};
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::dialogs::{self, Confirm, Ctx, Danger, DangerHandle};
use crate::pages::row;
use crate::style::{self, Tone};

/// The page's name in the window's stack.
const PAGE: &str = "fileman";

pub struct FileManUi {
    ctx: Ctx,
    list: gtk4::ListBox,
    open: gtk4::Button,
    spin: gtk4::Spinner,
    note: style::Note,
    rows: RefCell<Vec<Row>>,
    /// The disks chosen for changes, by their id, with the name shown.
    chosen: RefCell<Vec<(String, String)>>,
    /// The open file manager may change them.
    changing: Cell<bool>,
    /// The page says that it is closing.
    said: Cell<bool>,
    /// The page says that a disk does not answer.
    stuck: Cell<bool>,
    /// A question about how it is doing is on its way.
    asking: Cell<bool>,
    running: Cell<bool>,
    busy: Cell<bool>,
    from: RefCell<String>,
}

impl FileManUi {
    pub fn new(ctx: &Ctx) -> Rc<Self> {
        let body = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(12))
            .build();
        body.append(&style::text(&ctx.t("fileman.title"), &["title-set"], false));
        body.append(&style::text(&ctx.t("fileman.lead"), &["dim-label"], false));
        let list = gtk4::ListBox::builder()
            .selection_mode(gtk4::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();
        body.append(&list);
        body.set_margin_top(style::px(14));
        body.set_margin_bottom(style::px(14));
        style::edge(&body, 900);
        let sc = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .child(&body)
            .vexpand(true)
            .build();
        let note = style::Note::new("bad", "");
        let back = gtk4::Button::builder()
            .label(ctx.t("common.back"))
            .css_classes(["pill", "way-back"])
            .build();
        let spin = gtk4::Spinner::new();
        let open = style::button(
            "alp:folder",
            &ctx.t("fileman.open"),
            &["suggested-action", "pill"],
        );
        let foot = gtk4::Box::builder()
            .spacing(style::px(12))
            .halign(gtk4::Align::End)
            .build();
        for w in [
            spin.upcast_ref::<gtk4::Widget>(),
            back.upcast_ref(),
            open.upcast_ref(),
        ] {
            foot.append(w);
        }
        let page = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        page.append(&style::with_messages(&sc, &[note.root.upcast_ref()]));
        page.append(&style::foot_bar(foot.upcast_ref()));
        ctx.stack.add_named(&page, Some(PAGE));
        let me = Rc::new(Self {
            ctx: ctx.clone(),
            list,
            open,
            spin,
            note,
            rows: RefCell::default(),
            chosen: RefCell::default(),
            changing: Cell::new(false),
            said: Cell::new(false),
            stuck: Cell::new(false),
            asking: Cell::new(false),
            running: Cell::new(false),
            busy: Cell::new(false),
            from: RefCell::new("home".into()),
        });
        let m = me.clone();
        me.open.connect_clicked(move |_| {
            m.open();
        });
        let m = me.clone();
        back.connect_clicked(move |_| {
            let from = m.from.borrow().clone();
            m.ctx.stack.set_visible_child_name(&from);
        });
        // A disk that is plugged in or pulled out while the page is open.
        let m = Rc::downgrade(&me);
        glib::timeout_add_local(Duration::from_secs(5), move || {
            let Some(m) = m.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if m.shown() && !m.running.get() && !m.busy.get() {
                m.read();
            }
            glib::ControlFlow::Continue
        });
        // While it is open: so the page is usable as soon as it has ended.
        let m = Rc::downgrade(&me);
        glib::timeout_add_local(Duration::from_millis(500), move || {
            let Some(m) = m.upgrade() else {
                return glib::ControlFlow::Break;
            };
            m.watch();
            glib::ControlFlow::Continue
        });
        me
    }

    fn shown(&self) -> bool {
        self.ctx.stack.visible_child_name().as_deref() == Some(PAGE)
    }

    pub fn show(self: &Rc<Self>) {
        let now = self.ctx.stack.visible_child_name().unwrap_or_default();
        if now != PAGE {
            *self.from.borrow_mut() = now.to_string();
        }
        self.note.set("");
        self.said.set(false);
        if !self.running.get() {
            self.forget();
        }
        self.ctx.stack.set_visible_child_name(PAGE);
        self.read();
    }

    fn read(self: &Rc<Self>) {
        let me = self.clone();
        self.ctx
            .post_slow("live/file-manager/list", json!({}), move |r| match r {
                Ok(v) => me.draw(view::rows(&v)),
                Err(e) => me.note.say("bad", &me.ctx.err_text(&e)),
            });
    }

    /// Only when a disk came or went: nothing jumps under the pointer.
    fn draw(self: &Rc<Self>, rows: Vec<Row>) {
        if *self.rows.borrow() == rows && self.list.first_child().is_some() {
            return;
        }
        while let Some(c) = self.list.first_child() {
            self.list.remove(&c);
        }
        // A disk that is gone is not chosen any more.
        self.chosen
            .borrow_mut()
            .retain(|(id, _)| rows.iter().any(|r| r.id == *id && r.may_change));
        for r in &rows {
            let words: Vec<String> = r
                .keys
                .iter()
                .map(|k| self.ctx.t(k))
                .chain((!r.size.is_empty()).then(|| r.size.clone()))
                .collect();
            let name = if r.name.is_empty() {
                self.ctx.t("fileman.noname")
            } else {
                r.name.clone()
            };
            let line = row(
                &name,
                &words.join(" · "),
                r.icon,
                if r.opens { Tone::Blue } else { Tone::Grey },
            );
            line.set_sensitive(r.opens);
            if r.may_change {
                // One line: `style::text` would break it beside the switch.
                line.add_suffix(
                    &gtk4::Label::builder()
                        .label(self.ctx.t("fileman.allow"))
                        .css_classes(["dim-label"])
                        .build(),
                );
                let sw = gtk4::Switch::builder()
                    .valign(gtk4::Align::Center)
                    .active(self.chosen.borrow().iter().any(|(id, _)| *id == r.id))
                    .build();
                style::name(&sw, &format!("{}: {name}", self.ctx.t("fileman.allow")));
                let (me, id, n) = (Rc::downgrade(self), r.id.clone(), name.clone());
                sw.connect_active_notify(move |sw| {
                    let Some(me) = me.upgrade() else {
                        return;
                    };
                    let mut chosen = me.chosen.borrow_mut();
                    chosen.retain(|(c, _)| *c != id);
                    if sw.is_active() {
                        chosen.push((id.clone(), n.clone()));
                    }
                });
                line.add_suffix(&sw);
                line.set_activatable_widget(Some(&sw));
            }
            self.list.append(&line);
        }
        self.rows.replace(rows);
    }

    /// Nothing is chosen any more: the next look draws every switch off.
    fn forget(&self) {
        self.chosen.borrow_mut().clear();
        self.changing.set(false);
        self.rows.borrow_mut().clear();
        // No switch may look on while nothing is chosen.
        while let Some(c) = self.list.first_child() {
            self.list.remove(&c);
        }
    }

    /// "Open the file manager": with disks chosen for changes the password
    /// and the slide come first, once for all of them.
    fn open(self: &Rc<Self>) {
        if self.chosen.borrow().is_empty() {
            self.busy(true);
            self.start(json!({}), None);
            return;
        }
        let me = self.clone();
        dialogs::ask_password(&self.ctx, &self.list, "fileman.pw", move |pw| me.warn(pw));
    }

    fn busy(&self, on: bool) {
        self.busy.set(on);
        self.open.set_sensitive(!on && !self.running.get());
        self.list.set_sensitive(!on);
        self.spin.set_spinning(on);
    }

    fn warn(self: &Rc<Self>, pw: Zeroizing<String>) {
        let ctx = &self.ctx;
        let (ids, names): (Vec<String>, Vec<String>) = self.chosen.borrow().iter().cloned().unzip();
        let n = ids.len();
        if n == 0 {
            return; // Pulled out while the password was typed.
        }
        let (back, me) = (self.clone(), self.clone());
        let (count, all) = (n.to_string(), names.join(", "));
        let of = |k: &str| ctx.fill(&view::many(k, n), &[("name", &all), ("n", &count)]);
        dialogs::danger(
            ctx,
            Danger {
                step: None,
                title: of("fileman.warn.title"),
                lead: of("fileman.warn.lead"),
                lose: vec![ctx.t("fileman.warn.lose")],
                keep: vec![ctx.t("fileman.warn.keep"), of("fileman.warn.keep2")],
                warn: None,
                confirm: Confirm::Slide(ctx.t("fileman.warn.slide")),
                working: Some(ctx.t("fileman.opening")),
                on_cancel: Rc::new(move || back.ctx.stack.set_visible_child_name(PAGE)),
                on_confirm: Rc::new(move |h| {
                    me.start(json!({"change": ids, "password": pw.as_str()}), Some(h));
                }),
                extra: None,
            },
        );
    }

    fn start(self: &Rc<Self>, body: Value, from: Option<Rc<DangerHandle>>) {
        self.note.set("");
        let me = self.clone();
        let changes = from.is_some();
        self.ctx
            .post_slow("live/file-manager/start", body, move |r| {
                match r {
                    Ok(_) => {
                        me.running.set(true);
                        me.changing.set(changes);
                        me.said.set(false);
                        me.ctx.go(PAGE);
                        // The slide's page holds the password.
                        if let Some(p) = me.ctx.stack.child_by_name("danger") {
                            me.ctx.stack.remove(&p);
                        }
                    }
                    Err(e) => match &from {
                        Some(h) => h.fail_text(&me.why_not(&e)),
                        None => me.note.say("bad", &me.ctx.err_text(&e)),
                    },
                }
                me.busy(false);
                me.ctx.refresh();
            });
    }

    /// Why it did not open: with more than one disk chosen, also which one.
    fn why_not(&self, e: &ApiError) -> String {
        let text = self.ctx.err_text(e);
        let chosen = self.chosen.borrow();
        match e.index.and_then(|i| chosen.get(i.checked_sub(1)?)) {
            Some((_, name)) if chosen.len() > 1 => format!("{name}: {text}"),
            _ => text,
        }
    }

    /// Half a second of an open file manager: alpd is asked often until it has
    /// ended, also when the person has left the page meanwhile.
    fn watch(self: &Rc<Self>) {
        if self.running.get() {
            self.ask(None);
        }
    }

    /// How the file manager is doing now, from alpd. `old`: what the state
    /// said, for when alpd does not answer this (the console is locked).
    fn ask(self: &Rc<Self>, old: Option<Value>) {
        if self.asking.replace(true) {
            return;
        }
        let me = self.clone();
        self.ctx.run(
            |c| c.get("live/file-manager/state"),
            move |r| {
                me.asking.set(false);
                if let Some(w) = r.ok().or(old) {
                    me.apply(&w);
                }
            },
        );
    }

    /// Whether it is open now (the photo frame waits; alpd locks).
    pub fn is_running(&self) -> bool {
        self.running.get()
    }

    /// The state from alpd. It may be seconds old and from before a start or
    /// an end, so it only says that there is something to ask.
    pub fn update(self: &Rc<Self>, w: &Value) {
        if self.running.get() || view::running(w) {
            self.ask(Some(json!({"file_manager": w["file_manager"]})));
        }
    }

    fn apply(self: &Rc<Self>, w: &Value) {
        let now = view::running(w);
        let was = self.running.replace(now);
        let busy = self.busy.get();
        self.open.set_sensitive(!now && !busy);
        self.list.set_sensitive(!now && !busy);
        if busy || (view::closing(w) && view::stuck(w).is_none()) {
            self.spin.set_spinning(true);
        } else if !now {
            self.spin.set_spinning(false);
        }
        let n = self.chosen.borrow().len();
        let stuck = view::stuck(w);
        if self.stuck.replace(stuck.is_some()) != stuck.is_some() {
            match stuck {
                Some(k) => {
                    self.spin.set_spinning(false);
                    self.note.say("bad", &self.ctx.t(&view::many(k, n)));
                }
                // It goes on: the words for closing again.
                None => self.said.set(false),
            }
        }
        if stuck.is_none() && view::closing(w) && !self.said.replace(true) {
            if self.changing.get() {
                let k = view::many("fileman.closing", n);
                self.note.say("warn", &self.ctx.t(&k));
            } else {
                self.note.wait(&self.ctx.t("fileman.ending"));
            }
        }
        if was && !now {
            match view::ended(w) {
                Some((kind, k)) => {
                    let words = self.ctx.t(&view::many(k, n));
                    self.note.say(kind, &words);
                    // On another page: said there, and kept in the
                    // Notification Center (alpd's event).
                    if !self.shown() {
                        crate::refresh::tell(&words);
                    }
                }
                None => self.note.set(""),
            }
            self.forget();
            if self.shown() {
                self.read();
            }
        }
    }
}

/// The line in Settings > Advanced.
pub fn settings_row(ctx: &Ctx, open: gtk4::Button) -> adw::ActionRow {
    let r = row(
        &ctx.t("fileman.title"),
        &ctx.t("fileman.d"),
        "alp:folder",
        Tone::Blue,
    );
    let tx = ctx.tx.clone();
    open.connect_clicked(move |_| {
        let _ = tx.send(crate::Msg::OpenFileManager);
    });
    r.add_suffix(&open);
    r.set_activatable_widget(Some(&open));
    r
}
