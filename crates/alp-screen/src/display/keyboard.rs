// SPDX-License-Identifier: AGPL-3.0-or-later
//! Keyboard layouts on the screen (ADR 0059): the section in Settings >
//! Time and language, the button in the top bar, and the same button beside
//! a password field. Which layout is in use comes from the keyboard itself
//! (GTK 4.18: `active-layout-index`), so the button is right after the
//! switch keys as well as after a click.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

use alp_screen::api::Client;
use alp_screen::i18n::Texts;
use alp_screen::keyboard::{self as model, Chosen, Layout};
use alp_screen::netset;
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};

use crate::dialogs::{self, Ctx};
use crate::style::{self, Tone};

/// Something that shows the layout in use.
/// `false`: its widget is gone.
type Shower = Rc<dyn Fn(&Chosen, usize) -> bool>;

#[derive(Default)]
struct Now {
    chosen: Chosen,
    shown: Option<(Chosen, usize)>,
    showers: Vec<Shower>,
    watching: bool,
}

thread_local! {
    static NOW: RefCell<Now> = RefCell::new(Now::default());
}

/// The number of the layout in use now (0 where GTK cannot tell).
fn index() -> usize {
    const KEY: &str = "active-layout-index";
    gtk4::gdk::Display::default()
        .and_then(|d| d.default_seat())
        .and_then(|s| s.keyboard())
        .filter(|k| k.find_property(KEY).is_some())
        .and_then(|k| usize::try_from(k.property::<i32>(KEY)).ok())
        .unwrap_or(0)
}

/// Tells every button when the layout or the list changed.
fn show_all() {
    let i = index();
    let (chosen, showers) = NOW.with(|n| {
        let mut n = n.borrow_mut();
        let now = (n.chosen.clone(), i);
        if n.shown.as_ref() == Some(&now) {
            return (None, Vec::new());
        }
        n.shown = Some(now);
        (Some(n.chosen.clone()), n.showers.clone())
    });
    if let Some(c) = chosen {
        let gone: Vec<Shower> = showers.into_iter().filter(|s| !s(&c, i)).collect();
        forget(&gone);
    }
}

fn watch() {
    let Some(k) = gtk4::gdk::Display::default()
        .and_then(|d| d.default_seat())
        .and_then(|s| s.keyboard())
    else {
        return;
    };
    if NOW.with(|n| std::mem::replace(&mut n.borrow_mut().watching, true)) {
        return;
    }
    if k.find_property("active-layout-index").is_some() {
        k.connect_notify_local(Some("active-layout-index"), |_, _| show_all());
        k.connect_notify_local(Some("layout-names"), |_, _| show_all());
    }
}

/// Follows the state (every one, also while the screen is locked).
pub fn follow(w: &Value) {
    watch();
    let c = Chosen::from_state(w);
    NOW.with(|n| n.borrow_mut().chosen = c);
    show_all();
}

/// How many layouts there are (the top bar shows its button from two on).
pub fn count() -> usize {
    NOW.with(|n| n.borrow().chosen.layouts.len())
}

fn on_change(s: Shower) {
    // Those of closed dialogs go as new ones come, not only when the layout
    // changes.
    let (c, all) = NOW.with(|n| (n.borrow().chosen.clone(), n.borrow().showers.clone()));
    let i = index();
    let gone: Vec<Shower> = all.into_iter().filter(|s| !s(&c, i)).collect();
    forget(&gone);
    s(&c, i);
    NOW.with(|n| n.borrow_mut().showers.push(s));
}

fn forget(gone: &[Shower]) {
    if !gone.is_empty() {
        NOW.with(|n| {
            n.borrow_mut()
                .showers
                .retain(|s| !gone.iter().any(|g| Rc::ptr_eq(g, s)));
        });
    }
}

/// A click is the next layout, as with the switch keys. alpd takes this
/// without a sign-in: the lock screen needs it most.
fn next_on_click(b: &gtk4::Button) {
    // One press at a time.
    static BUSY: AtomicBool = AtomicBool::new(false);
    b.connect_clicked(|_| {
        if BUSY.swap(true, Ordering::AcqRel) {
            return;
        }
        std::thread::spawn(|| {
            if let Err(e) = Client::default().post("live/keyboard/next", &json!({})) {
                eprintln!("alp-screen: keyboard layout: {}: {}", e.key, e.message);
            }
            BUSY.store(false, Ordering::Release);
        });
    });
}

/// `words`: the text "kb.now", with its place for the name.
fn describe(b: &gtk4::Button, words: &str, l: &Layout) {
    style::name(b, &words.replace("{name}", &l.name));
}

/// The top bar's button: `label` shows the short name ("EN").
pub fn wire_top(b: &gtk4::Button, label: &gtk4::Label, texts: &Texts) {
    b.set_can_focus(false);
    next_on_click(b);
    let (b, label, words) = (b.downgrade(), label.downgrade(), texts.t("kb.now"));
    on_change(Rc::new(move |c, i| {
        let (Some(b), Some(label)) = (b.upgrade(), label.upgrade()) else {
            return false;
        };
        if let Some(l) = c.active(i) {
            label.set_label(&l.short);
            describe(&b, &words, l);
        }
        true
    }));
}

/// A small button for beside a password field: the layout in use, and a
/// click for the next one. Not there while there is only one layout. The
/// field keeps the cursor.
pub fn beside_password(texts: &Texts) -> gtk4::Button {
    let label = gtk4::Label::new(None);
    let line = gtk4::Box::builder().spacing(style::px(6)).build();
    line.append(&style::icon("input-keyboard-symbolic", 16));
    line.append(&label);
    let b = gtk4::Button::builder()
        .child(&line)
        .css_classes(["flat"])
        .valign(gtk4::Align::Center)
        .halign(gtk4::Align::Start)
        .focus_on_click(false)
        .visible(false)
        .build();
    next_on_click(&b);
    let (weak, label, words) = (b.downgrade(), label.downgrade(), texts.t("kb.now"));
    on_change(Rc::new(move |c, i| {
        let (Some(b), Some(label)) = (weak.upgrade(), label.upgrade()) else {
            return false;
        };
        b.set_visible(c.layouts.len() > 1);
        if let Some(l) = c.active(i) {
            label.set_label(&l.name);
            describe(&b, &words, l);
        }
        true
    }));
    b
}

/// Settings > Time and language > Keyboard layouts.
pub struct KeyboardUi {
    ctx: Ctx,
    pub wait_group: adw::PreferencesGroup,
    wait_row: adw::ActionRow,
    pub group: adw::PreferencesGroup,
    rows: RefCell<Vec<adw::ActionRow>>,
    add_row: adw::ActionRow,
    add: gtk4::Button,
    picker: gtk4::Box,
    search: gtk4::SearchEntry,
    list: gtk4::ListBox,
    none: gtk4::Label,
    /// A group of its own: in one group it would come before the list.
    pub switch_group: adw::PreferencesGroup,
    switch: adw::ComboRow,
    offered: RefCell<Vec<Layout>>,
    most: Cell<usize>,
    chosen: RefCell<Chosen>,
    needs_pw: Cell<bool>,
    left: Cell<u64>,
    quiet: Cell<bool>,
}

impl KeyboardUi {
    pub fn new(ctx: &Ctx) -> Rc<Self> {
        let wait_group = adw::PreferencesGroup::builder()
            .title(ctx.t("kb.wait.title"))
            .visible(false)
            .build();
        let wait_row = crate::pages::row("", "", "dialog-warning-symbolic", Tone::Warn);
        wait_row.set_title_lines(0);
        let undo = gtk4::Button::builder()
            .label(ctx.t("net.ip.undo"))
            .valign(gtk4::Align::Center)
            .build();
        let keep = style::button(
            "object-select-symbolic",
            &ctx.t("net.ip.keep"),
            &["suggested-action"],
        );
        keep.set_valign(gtk4::Align::Center);
        wait_row.add_suffix(&undo);
        wait_row.add_suffix(&keep);
        wait_group.add(&wait_row);

        let group = adw::PreferencesGroup::builder()
            .title(ctx.t("kb.title"))
            .description(ctx.t("kb.d"))
            .visible(false)
            .build();
        let add_row = adw::ActionRow::builder().build();
        let add = gtk4::Button::builder()
            .label(ctx.t("kb.add"))
            .valign(gtk4::Align::Center)
            .build();
        add_row.add_prefix(&add);

        let search = gtk4::SearchEntry::builder()
            .placeholder_text(ctx.t("kb.search"))
            .build();
        let list = gtk4::ListBox::builder()
            .selection_mode(gtk4::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();
        let none = style::text(&ctx.t("kb.nothing"), &["dim-label"], false);
        none.set_visible(false);
        let scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .min_content_height(style::px(230))
            .child(&list)
            .build();
        let picker = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(8))
            .margin_top(style::px(10))
            .margin_bottom(style::px(10))
            .visible(false)
            .build();
        picker.append(&search);
        picker.append(&none);
        picker.append(&scroll);

        let names: Vec<&str> = model::SWITCHES.iter().map(|s| s.1).collect();
        let switch = adw::ComboRow::builder()
            .title(ctx.t("kb.switch"))
            .subtitle(ctx.t("kb.switch.d"))
            .model(&gtk4::StringList::new(&names))
            .build();
        crate::style::as_select(&switch);
        switch.add_prefix(&style::chip("dialog-password-symbolic", Tone::Grey, 20));
        let switch_group = adw::PreferencesGroup::builder().visible(false).build();
        switch_group.add(&switch);

        let u = Rc::new(KeyboardUi {
            ctx: ctx.clone(),
            wait_group,
            wait_row,
            group,
            rows: RefCell::new(Vec::new()),
            add_row,
            add,
            picker,
            search,
            list,
            none,
            switch_group,
            switch,
            offered: RefCell::new(Vec::new()),
            most: Cell::new(3),
            chosen: RefCell::new(Chosen::default()),
            needs_pw: Cell::new(true),
            left: Cell::new(0),
            quiet: Cell::new(false),
        });
        u.wire(&undo, &keep);
        u
    }

    fn wire(self: &Rc<Self>, undo: &gtk4::Button, keep: &gtk4::Button) {
        let u = self.clone();
        undo.connect_clicked(move |_| u.undo());
        let u = self.clone();
        keep.connect_clicked(move |_| u.keep());
        let u = self.clone();
        self.add.connect_clicked(move |_| {
            let open = !u.picker.is_visible();
            u.picker.set_visible(open);
            u.add
                .set_label(&u.ctx.t(if open { "kb.close" } else { "kb.add" }));
            if open {
                u.load();
                u.search.grab_focus();
            }
        });
        let u = self.clone();
        self.search.connect_search_changed(move |_| u.fill());
        let u = self.clone();
        self.switch.connect_selected_notify(move |r| {
            if u.quiet.get() {
                return;
            }
            let Some((id, _)) = model::SWITCHES.get(r.selected() as usize) else {
                return;
            };
            let body = u.chosen.borrow().with_switch(id);
            u.send(body);
        });
        // "In use now" follows the keyboard.
        let weak = Rc::downgrade(self);
        on_change(Rc::new(move |_, i| {
            let Some(u) = weak.upgrade() else {
                return false;
            };
            u.mark(i);
            true
        }));
        // The countdown between two state reads.
        let weak = Rc::downgrade(self);
        glib::timeout_add_seconds_local(1, move || {
            let Some(u) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if u.wait_group.is_visible() && u.left.get() > 0 {
                u.left.set(u.left.get() - 1);
                u.say_left();
            }
            glib::ControlFlow::Continue
        });
    }

    fn say_left(&self) {
        let key = if self.needs_pw.get() {
            "kb.wait.pw"
        } else {
            "kb.wait"
        };
        self.wait_row
            .set_title(&self.ctx.fill(key, &[("n", &self.left.get().to_string())]));
    }

    fn load(self: &Rc<Self>) {
        if !self.offered.borrow().is_empty() {
            self.fill();
            return;
        }
        let u = self.clone();
        self.ctx.run(
            |c| c.get("live/keyboard"),
            move |r| match r {
                Ok(v) => {
                    let (all, most) = model::choices(&v);
                    *u.offered.borrow_mut() = all;
                    u.most.set(most);
                    u.fill();
                }
                Err(e) => u.ctx.fail(&e),
            },
        );
    }

    /// The list under "Add a layout".
    fn fill(self: &Rc<Self>) {
        self.list.remove_all();
        let typed = self.search.text().to_string();
        let chosen = self.chosen.borrow().clone();
        let full = chosen.layouts.len() >= self.most.get();
        let mut any = false;
        for l in self.offered.borrow().iter() {
            if !model::matches(l, &typed) {
                continue;
            }
            any = true;
            let on = chosen.has(&l.id);
            let row = adw::ActionRow::builder()
                .title(&l.name)
                .use_markup(false)
                .activatable(true)
                .sensitive(on || !full)
                .build();
            row.set_subtitle(&l.short);
            if on {
                row.add_suffix(
                    &gtk4::Label::builder()
                        .label(self.ctx.t("kb.selected"))
                        .css_classes(["pill-chip", Tone::Blue.class()])
                        .valign(gtk4::Align::Center)
                        .build(),
                );
            }
            let (u, id) = (self.clone(), l.id.clone());
            row.connect_activated(move |_| u.toggle(&id));
            self.list.append(&row);
        }
        self.none.set_visible(!any);
        self.list.set_visible(any);
    }

    fn toggle(self: &Rc<Self>, id: &str) {
        let body = self.chosen.borrow().toggled(id);
        self.send(body);
    }

    fn send(self: &Rc<Self>, body: Value) {
        let u = self.clone();
        self.ctx.post("live/keyboard", body, move |r| {
            match r {
                Ok(v) => {
                    u.ctx.note.set("");
                    if let Some(n) = v["try_seconds"].as_u64() {
                        // At once, before the next state: the person must
                        // answer.
                        u.left.set(n);
                        u.say_left();
                        u.wait_group.set_visible(true);
                        // The password is asked for at once. Without one the
                        // row's own button says yes, and nothing else does.
                        if u.needs_pw.get() {
                            u.keep();
                        }
                    }
                }
                Err(e) => {
                    u.redraw();
                    u.ctx.fail(&e);
                }
            }
            u.ctx.refresh();
        });
    }

    fn keep(self: &Rc<Self>) {
        if !self.needs_pw.get() {
            // Nothing to type: the row on the page asks.
            if self.wait_group.is_mapped() && self.left.get() > 0 {
                self.send_keep(json!({}));
            }
            return;
        }
        let u = self.clone();
        dialogs::ask_password(&self.ctx, &self.group, "kb.wait.title", move |pw| {
            u.send_keep(json!({"password": pw.as_str()}));
        });
    }

    fn send_keep(self: &Rc<Self>, body: Value) {
        let u = self.clone();
        self.ctx.post("live/keyboard/keep", body, move |r| {
            match r {
                Ok(_) => u.ctx.note.say("ok", &u.ctx.t("kb.kept")),
                Err(e) if e.key == "keyboard.no_pending" => {
                    u.ctx.note.say("", &u.ctx.t("kb.back"));
                }
                Err(e) => u.ctx.fail(&e),
            }
            u.ctx.refresh();
        });
    }

    fn undo(self: &Rc<Self>) {
        let u = self.clone();
        self.ctx.post("live/keyboard/revert", json!({}), move |r| {
            match r {
                Err(e) if e.key != "keyboard.no_pending" => u.ctx.fail(&e),
                _ => u.ctx.note.say("", &u.ctx.t("kb.back")),
            }
            u.ctx.refresh();
        });
    }

    fn mark(&self, i: usize) {
        let rows = self.rows.borrow();
        for (n, r) in rows.iter().enumerate() {
            r.set_subtitle(&if rows.len() > 1 && n == i.min(rows.len() - 1) {
                self.ctx.t("kb.inuse")
            } else {
                String::new()
            });
        }
    }

    /// The chosen layouts, each with Remove while there is more than one.
    fn redraw(self: &Rc<Self>) {
        let c = self.chosen.borrow().clone();
        for r in self.rows.borrow_mut().drain(..) {
            self.group.remove(&r);
        }
        // A group only adds at its end: what comes after goes and returns.
        for w in [
            self.add_row.upcast_ref::<gtk4::Widget>(),
            self.picker.upcast_ref(),
        ] {
            if w.parent().is_some() {
                self.group.remove(w);
            }
        }
        for l in &c.layouts {
            let r = crate::pages::row(&l.name, "", "input-keyboard-symbolic", Tone::Grey);
            if c.layouts.len() > 1 && c.pending.is_none() {
                let b = gtk4::Button::builder()
                    .label(self.ctx.t("kb.remove"))
                    .valign(gtk4::Align::Center)
                    .build();
                style::name(&b, &self.ctx.fill("kb.remove.name", &[("name", &l.name)]));
                let (u, id) = (self.clone(), l.id.clone());
                b.connect_clicked(move |_| u.toggle(&id));
                r.add_suffix(&b);
            }
            self.group.add(&r);
            self.rows.borrow_mut().push(r);
        }
        self.group.add(&self.add_row);
        self.group.add(&self.picker);
        self.add_row.set_visible(c.pending.is_none());
        if c.pending.is_some() {
            self.picker.set_visible(false);
            self.add.set_label(&self.ctx.t("kb.add"));
        }
        self.switch_group
            .set_visible(c.layouts.len() > 1 && c.pending.is_none());
        self.quiet.set(true);
        if let Some(i) = model::SWITCHES.iter().position(|s| s.0 == c.switch) {
            self.switch.set_selected(i as u32);
        }
        self.quiet.set(false);
        self.mark(index());
        if self.picker.is_visible() {
            self.fill();
        }
    }

    pub fn update(self: &Rc<Self>, w: &Value) {
        self.group.set_visible(model::offered(w));
        self.needs_pw.set(netset::needs_password(w));
        let c = Chosen::from_state(w);
        self.wait_group.set_visible(c.pending.is_some());
        if let Some(n) = c.pending {
            self.left.set(n);
            self.say_left();
        }
        let same = {
            let last = self.chosen.borrow();
            last.layouts == c.layouts
                && last.switch == c.switch
                && last.pending.is_some() == c.pending.is_some()
        };
        *self.chosen.borrow_mut() = c;
        if !same || self.rows.borrow().is_empty() {
            self.redraw();
        }
    }
}
