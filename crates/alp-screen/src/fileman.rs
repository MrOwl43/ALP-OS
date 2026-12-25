// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Advanced > "All files on this computer" (owner, 2026-12-25;
//! ADR 0085): the list of disks before GNOME's Files opens over the screen.
//! Everything opens look-only. A switch lets one disk be changed, after the
//! ALP-OS Password and a slide, until the file manager closes.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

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
    /// The switches, by the disk's id: they show which disk may be changed.
    switches: RefCell<Vec<(String, gtk4::Switch)>>,
    /// The disk that may be changed in the open file manager.
    changing: RefCell<Option<String>>,
    /// A switch moved by the program, not by the person.
    setting: Cell<bool>,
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
            switches: RefCell::default(),
            changing: RefCell::default(),
            setting: Cell::new(false),
            running: Cell::new(false),
            busy: Cell::new(false),
            from: RefCell::new("home".into()),
        });
        let m = me.clone();
        me.open.connect_clicked(move |_| {
            m.busy(true);
            m.start(json!({}), None);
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
        let mut switches = Vec::new();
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
                let sw = gtk4::Switch::builder().valign(gtk4::Align::Center).build();
                style::name(&sw, &format!("{}: {name}", self.ctx.t("fileman.allow")));
                let (me, id, n) = (Rc::downgrade(self), r.id.clone(), name.clone());
                sw.connect_active_notify(move |sw| {
                    if let Some(me) = me.upgrade()
                        && !me.setting.get()
                        && sw.is_active()
                    {
                        me.ask(&id, &n);
                    }
                });
                line.add_suffix(&sw);
                line.set_activatable_widget(Some(&sw));
                switches.push((r.id.clone(), sw));
            }
            self.list.append(&line);
        }
        self.rows.replace(rows);
        self.switches.replace(switches);
        self.set_switches();
    }

    /// On: only the disk that may be changed right now.
    fn set_switches(&self) {
        self.setting.set(true);
        let now = self.changing.borrow();
        for (id, sw) in self.switches.borrow().iter() {
            sw.set_active(now.as_deref() == Some(id));
        }
        self.setting.set(false);
    }

    fn busy(&self, on: bool) {
        self.busy.set(on);
        self.open.set_sensitive(!on && !self.running.get());
        self.list.set_sensitive(!on);
        self.spin.set_spinning(on);
    }

    /// The switch: password, then the slide. Until then it stays off.
    fn ask(self: &Rc<Self>, id: &str, name: &str) {
        self.set_switches();
        let (me, id, name) = (self.clone(), id.to_string(), name.to_string());
        dialogs::ask_password(&self.ctx, &self.list, "fileman.pw", move |pw| {
            me.warn(&id, &name, pw);
        });
    }

    fn warn(self: &Rc<Self>, id: &str, name: &str, pw: Zeroizing<String>) {
        let ctx = &self.ctx;
        let (back, me, id) = (self.clone(), self.clone(), id.to_string());
        let of = |k: &str| ctx.fill(k, &[("name", name)]);
        dialogs::danger(
            ctx,
            Danger {
                step: None,
                title: of("fileman.warn.title"),
                lead: ctx.t("fileman.warn.lead"),
                lose: vec![ctx.t("fileman.warn.lose")],
                keep: vec![ctx.t("fileman.warn.keep"), ctx.t("fileman.warn.keep2")],
                warn: None,
                confirm: Confirm::Slide(ctx.t("fileman.warn.slide")),
                working: Some(ctx.t("fileman.opening")),
                on_cancel: Rc::new(move || back.ctx.stack.set_visible_child_name(PAGE)),
                on_confirm: Rc::new(move |h| {
                    *me.changing.borrow_mut() = Some(id.clone());
                    me.start(json!({"change": id, "password": pw.as_str()}), Some(h));
                }),
                extra: None,
            },
        );
    }

    fn start(self: &Rc<Self>, body: Value, from: Option<Rc<DangerHandle>>) {
        self.note.set("");
        let me = self.clone();
        self.ctx
            .post_slow("live/file-manager/start", body, move |r| {
                match r {
                    Ok(_) => {
                        me.running.set(true);
                        me.ctx.stack.set_visible_child_name(PAGE);
                    }
                    Err(e) => {
                        *me.changing.borrow_mut() = None;
                        match &from {
                            Some(h) => h.fail(&e),
                            None => me.note.say("bad", &me.ctx.err_text(&e)),
                        }
                    }
                }
                me.busy(false);
                me.set_switches();
                me.ctx.refresh();
            });
    }

    /// Whether it is open now (the photo frame waits; alpd locks).
    pub fn is_running(&self) -> bool {
        self.running.get()
    }

    /// The state from alpd.
    pub fn update(self: &Rc<Self>, w: &Value) {
        let now = view::running(w);
        let was = self.running.replace(now);
        let busy = self.busy.get();
        self.open.set_sensitive(!now && !busy);
        self.list.set_sensitive(!now && !busy);
        self.spin.set_spinning(busy || view::closing(w));
        if view::closing(w) && self.changing.borrow().is_some() {
            self.note.say("warn", &self.ctx.t("fileman.closing"));
        }
        if was && !now {
            *self.changing.borrow_mut() = None;
            self.set_switches();
            match view::ended(w) {
                Some((kind, k)) => self.note.say(kind, &self.ctx.t(k)),
                None => self.note.set(""),
            }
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
