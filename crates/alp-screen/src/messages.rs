// SPDX-License-Identifier: AGPL-3.0-or-later
//! The messages behind the (i) in the top bar, and the reminders on home
//! (0.2.7 `openErrors`, `needsYou`, `reminders`).
//!
//! - The messages: "Needs you" (one button each), then "Recent" with the
//!   time and a Resolved mark; a row opens its details (when, code, step,
//!   technical text) and, when alpd offers it, "Save report to USB".
//!   The text of a message comes from the error catalog (the state's own
//!   words, or alpd's sentence for a key), never made up here.
//! - Reminders: a step that was skipped in setup stays in Home's status
//!   window with a button that takes the person to the right place in Settings.

/// The graphics card's rows, on Home and in Settings.
#[path = "card_page.rs"]
pub mod card_page;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use alp_screen::msgkind::{ALL, kind_of};
use alp_screen::set::{self, HOT_ID, Msg};
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};

use crate::dialogs::{self, Ctx};
use crate::style::{self, Tone};

/// See [`MessagesUi::content`].
#[derive(PartialEq)]
struct Content {
    needs: Vec<(&'static str, &'static str, String)>,
    missing: String,
    zone: Option<String>,
    events: bool,
    list: Vec<Msg>,
}

pub struct MessagesUi {
    ctx: Ctx,
    state: RefCell<Value>,
    dialog: RefCell<Option<adw::Dialog>>,
    body: gtk4::Box,
    back: gtk4::Button,
    title: adw::WindowTitle,
    detail: RefCell<Option<Msg>>,
    /// The line under "Save report".
    saved: RefCell<Option<(gtk4::Label, gtk4::Button)>>,
    /// The report is being saved, and what came of the last one.
    saving: Cell<bool>,
    report: RefCell<Option<String>>,
    /// What the open window shows.
    drawn: RefCell<Option<Content>>,
}

/// Where a reminder or a need takes the person: the Settings category.
pub fn place_of(step: &str) -> &'static str {
    match step {
        "network" => "network",
        "where" | "disk" => "disk",
        "phone" => "phones",
        _ => "password",
    }
}

impl MessagesUi {
    pub fn new(ctx: &Ctx) -> Rc<Self> {
        let body = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(16))
            .margin_top(style::px(12))
            .margin_bottom(style::px(20))
            .margin_start(style::px(20))
            .margin_end(style::px(20))
            .build();
        let back = gtk4::Button::from_icon_name("go-previous-symbolic");
        style::name(&back, &ctx.t("common.back"));
        back.set_visible(false);
        let title = adw::WindowTitle::new(&ctx.t("errs.title"), "");
        let ui = Rc::new(MessagesUi {
            ctx: ctx.clone(),
            state: RefCell::new(Value::Null),
            dialog: RefCell::new(None),
            body,
            back,
            title,
            detail: RefCell::new(None),
            saved: RefCell::new(None),
            saving: Cell::new(false),
            report: RefCell::new(None),
            drawn: RefCell::new(None),
        });
        // Once, not at each opening: every one more drew the list again.
        let me = Rc::downgrade(&ui);
        ui.back.connect_clicked(move |_| {
            if let Some(me) = me.upgrade() {
                *me.detail.borrow_mut() = None;
                me.draw();
            }
        });
        ui
    }

    /// Follows the state (for the "Needs you" part and the report button).
    ///
    /// Drawn again only when a line of it changed: this comes every two
    /// seconds, and a new list loses the place, the key focus and a press.
    pub fn update(self: &Rc<Self>, w: &Value) {
        *self.state.borrow_mut() = w.clone();
        if self.dialog.borrow().is_some() && *self.drawn.borrow() != Some(self.content()) {
            self.draw();
        }
    }

    /// The list changed (a message came or was resolved).
    pub fn changed(self: &Rc<Self>) {
        if self.dialog.borrow().is_some() {
            self.draw();
        }
    }

    pub fn is_open(&self) -> bool {
        self.dialog.borrow().is_some()
    }

    pub fn close(&self) {
        // Take it out first: closing runs the `closed` handler, which
        // borrows the same cell.
        let open = self.dialog.borrow_mut().take();
        if let Some(d) = open {
            d.close();
        }
        *self.detail.borrow_mut() = None;
    }

    /// Opens the messages (or closes them when open already).
    pub fn toggle(self: &Rc<Self>, parent: &impl IsA<gtk4::Widget>) {
        if self.is_open() {
            self.close();
            return;
        }
        self.ctx.errs.borrow_mut().mark_seen(dialogs::now());
        let _ = self.ctx.tx.send(crate::Msg::ErrorsChanged);
        *self.detail.borrow_mut() = None;
        self.let_go();
        let header = adw::HeaderBar::builder().title_widget(&self.title).build();
        header.pack_start(&self.back);
        let tv = adw::ToolbarView::new();
        tv.add_top_bar(&header);
        // As tall as the messages, up to 620 px: one line is a small panel.
        let sc = style::scroll(&self.body);
        sc.set_propagate_natural_height(true);
        sc.set_max_content_height(style::px(620));
        tv.set_content(Some(&sc));
        let d = adw::Dialog::builder()
            .title(self.ctx.t("errs.title"))
            .content_width(style::px(480))
            .child(&tv)
            .build();
        let me = self.clone();
        d.connect_closed(move |d| {
            // Opened again while this one was closing: not this one's.
            if me.dialog.borrow().as_ref().is_none_or(|now| now == d) {
                *me.dialog.borrow_mut() = None;
                *me.detail.borrow_mut() = None;
            }
        });
        *self.dialog.borrow_mut() = Some(d.clone());
        self.draw();
        d.present(Some(parent));
    }

    /// Takes the parts that stay out of a window still closing, so the new
    /// one can hold them.
    fn let_go(&self) {
        let port = self.body.parent().and_downcast::<gtk4::Viewport>();
        if let Some(p) = port {
            p.set_child(None::<&gtk4::Widget>);
        }
        let head = self.title.ancestor(adw::HeaderBar::static_type());
        if let Some(h) = head.and_downcast::<adw::HeaderBar>() {
            h.set_title_widget(None::<&gtk4::Widget>);
            h.remove(&self.back);
        }
    }

    /// All that the window is drawn from.
    fn content(&self) -> Content {
        let w = self.state.borrow();
        Content {
            needs: if w.is_null() {
                Vec::new()
            } else {
                set::needs_you(&w)
            },
            missing: set::missing_disks(&w),
            zone: dialogs::zone_of(&w),
            events: set::has(&w, "events"),
            list: (self.ctx.errs.borrow().window_rows())
                .into_iter()
                .take(60)
                .cloned()
                .collect(),
        }
    }

    fn zone(&self) -> Option<String> {
        dialogs::zone_of(&self.state.borrow())
    }

    fn draw(self: &Rc<Self>) {
        while let Some(c) = self.body.first_child() {
            self.body.remove(&c);
        }
        *self.saved.borrow_mut() = None;
        *self.drawn.borrow_mut() = Some(self.content());
        let detail = self.detail.borrow().clone();
        self.back.set_visible(detail.is_some());
        match detail {
            Some(m) => {
                self.title.set_title(&self.ctx.t("errs.details"));
                self.draw_detail(&m);
            }
            None => {
                self.title.set_title(&self.ctx.t("errs.title"));
                self.draw_list();
            }
        }
    }

    fn draw_list(self: &Rc<Self>) {
        let ctx = &self.ctx;
        let w = self.state.borrow().clone();

        // --- Legend heading and chips ---------------------------------------
        self.body.append(&style::text(
            &ctx.t("msg.legend"),
            &["caption", "dim-label"],
            false,
        ));
        let flow = gtk4::FlowBox::builder()
            .selection_mode(gtk4::SelectionMode::None)
            .max_children_per_line(5)
            .build();
        flow.set_column_spacing(style::px(6) as u32);
        flow.set_row_spacing(style::px(6) as u32);
        for kind in ALL {
            let chip = gtk4::Box::builder()
                .css_classes(["msg-chip", kind.css_class()])
                .build();
            let dot = gtk4::Box::builder()
                .css_classes(["msg-chip-dot"])
                .valign(gtk4::Align::Center)
                .build();
            let lbl = style::text(&ctx.t(kind.text_key()), &[], false);
            chip.append(&dot);
            chip.append(&lbl);
            flow.append(&chip);
        }
        self.body.append(&flow);

        // --- Needs-you section ----------------------------------------------
        let needs = if w.is_null() {
            Vec::new()
        } else {
            set::needs_you(&w)
        };
        if !needs.is_empty() {
            self.body
                .append(&style::text(&ctx.t("errs.needs"), &["heading"], false));
            for (text, button, action) in needs {
                let row = gtk4::Box::builder()
                    .spacing(style::px(12))
                    .css_classes(["need-row"])
                    .build();
                let l = style::text(
                    &ctx.t(text).replace("{name}", &set::missing_disks(&w)),
                    &[],
                    false,
                );
                l.set_hexpand(true);
                row.append(&l);
                let b = gtk4::Button::builder().label(ctx.t(button)).build();
                let me = self.clone();
                b.connect_clicked(move |_| {
                    me.close();
                    me.ctx.stack.set_visible_child_name("settings");
                    me.ctx.open_cat(place_of(&action));
                });
                row.append(&b);
                self.body.append(&row);
            }
        }

        self.body
            .append(&style::text(&ctx.t("errs.recent"), &["heading"], false));

        // --- Clear button ----------------------------------------------------
        let me = self.clone();
        let clear_btn = gtk4::Button::builder()
            .label(ctx.t("msg.clear"))
            .css_classes(["flat"])
            .build();
        clear_btn.set_halign(gtk4::Align::End);
        clear_btn.connect_clicked(move |_| {
            let now = crate::dialogs::now();
            {
                let mut errs = me.ctx.errs.borrow_mut();
                errs.clear(now);
            }
            me.draw();
        });
        self.body.append(&clear_btn);
        let log_btn = gtk4::Button::builder()
            .label(ctx.t("msg.log.open"))
            .css_classes(["flat"])
            .halign(gtk4::Align::End)
            .build();
        let tx = ctx.tx.clone();
        log_btn.connect_clicked(move |_| {
            let _ = tx.send(crate::Msg::OpenLog);
        });
        self.body.append(&log_btn);

        // --- List of recent messages ---------------------------------------
        let list: Vec<Msg> = {
            let e = ctx.errs.borrow();
            e.window_rows().into_iter().take(60).cloned().collect()
        };
        clear_btn.set_visible(!list.is_empty());
        if list.is_empty() {
            self.body
                .append(&style::text(&ctx.t("errs.none"), &["dim-label"], false));
            return;
        }

        let zone = self.zone();
        let lb = gtk4::ListBox::builder()
            .selection_mode(gtk4::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();
        lb.update_property(&[gtk4::accessible::Property::Label(&ctx.t("errs.recent"))]);

        for m in &list {
            let line = gtk4::Box::builder()
                .spacing(style::px(12))
                .margin_top(style::px(10))
                .margin_bottom(style::px(10))
                .margin_start(style::px(12))
                .margin_end(style::px(12))
                .build();

            let kind = kind_of(m);
            let img = if m.id == HOT_ID {
                style::glyph(alp_screen::model::HEAT_ICON, style::Tone::Warn, 20)
            } else {
                gtk4::Image::from_icon_name(kind.icon_name())
            };
            img.add_css_class(kind.css_class());
            img.set_valign(gtk4::Align::Center);
            line.append(&img);

            let mut words = m.text.clone();
            if m.resolved {
                words.push_str(" · ");
                words.push_str(&ctx.t("errs.resolved"));
            }
            let l = gtk4::Label::builder()
                .label(&words)
                .xalign(0.0)
                .hexpand(true)
                .wrap(true)
                .build();
            if m.resolved {
                l.add_css_class("dim-label");
            }
            line.append(&l);

            let time = crate::welcome::at(m.time as i64, zone.as_deref())
                .and_then(|d| d.format("%H:%M").ok())
                .map(|s| s.to_string())
                .unwrap_or_default();
            line.append(
                &gtk4::Label::builder()
                    .label(&time)
                    .css_classes(["caption", "dim-label"])
                    .build(),
            );

            let row = gtk4::ListBoxRow::builder().child(&line).build();
            row.update_property(&[gtk4::accessible::Property::Label(&format!(
                "{words}, {time}"
            ))]);
            lb.append(&row);
        }

        let (me, list2) = (self.clone(), list);
        lb.connect_row_activated(move |_, row| {
            if let Some(m) = list2.get(row.index() as usize) {
                *me.detail.borrow_mut() = Some(m.clone());
                *me.report.borrow_mut() = None;
                me.draw();
            }
        });
        self.body.append(&lb);
    }

    fn draw_detail(self: &Rc<Self>, m: &Msg) {
        let ctx = &self.ctx;
        self.body.append(&style::text(&m.text, &["title-3"], false));
        let zone = self.zone();
        let group = adw::PreferencesGroup::new();
        let row = |k: &str, v: &str, ltr: bool| {
            let r = adw::ActionRow::builder()
                .title(gtk4::glib::markup_escape_text(&ctx.t(k)))
                .subtitle(gtk4::glib::markup_escape_text(v))
                .subtitle_selectable(true)
                .build();
            if ltr {
                r.set_direction(gtk4::TextDirection::Ltr);
            }
            r
        };
        group.add(&row(
            "errs.when",
            &crate::welcome::wall(m.time as i64, zone.as_deref()),
            false,
        ));
        if let Some(c) = &m.code {
            group.add(&row("errs.code", c, true));
        }
        if let Some(s) = &m.step {
            group.add(&row("errs.step", s, true));
        }
        let tech: Vec<&str> = [m.key.as_deref(), m.detail.as_deref()]
            .into_iter()
            .flatten()
            .collect();
        if !tech.is_empty() {
            group.add(&row("errs.tech", &tech.join(": "), true));
        }
        self.body.append(&group);
        let res = style::text("", &["dim-label"], false);
        res.set_visible(false);
        if set::has(&self.state.borrow(), "events") {
            let b = style::button("document-save-symbolic", &ctx.t("errs.save"), &[]);
            b.set_halign(gtk4::Align::Start);
            b.set_sensitive(!self.saving.get());
            let said = self.report.borrow().clone();
            if let Some(said) = said {
                res.set_label(&said);
                res.set_visible(true);
            }
            let me = Rc::downgrade(self);
            b.connect_clicked(move |b| {
                let Some(me) = me.upgrade() else { return };
                b.set_sensitive(false);
                me.saving.set(true);
                me.ctx
                    .clone()
                    .post("live/report/save", json!({}), move |r| {
                        me.saving.set(false);
                        let said = match r {
                            Ok(_) => me.ctx.t("errs.saved"),
                            Err(e) => {
                                me.ctx.fail(&e);
                                me.ctx.err_text(&e)
                            }
                        };
                        // The details may be drawn anew by now.
                        let drawn = me.saved.borrow().clone();
                        if let Some((res, b)) = drawn {
                            res.set_label(&said);
                            res.set_visible(true);
                            b.set_sensitive(true);
                        }
                        *me.report.borrow_mut() = Some(said);
                    });
            });
            *self.saved.borrow_mut() = Some((res.clone(), b.clone()));
            self.body.append(&b);
        }
        self.body.append(&res);
    }
}

/// One thing asked of the person, in the status window: words with a mark,
/// and its buttons below (the window is narrow).
pub(crate) fn ask(title: &str, sub: &str, icon: &str, tone: Tone) -> gtk4::Box {
    let words = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(style::px(2))
        .hexpand(true)
        .build();
    for (s, class, wide) in [(title, "status-ask-title", 11), (sub, "status-sub", 12)] {
        if s.is_empty() {
            continue;
        }
        let l = style::text(s, &[class], false);
        l.set_max_width_chars(wide);
        words.append(&l);
    }
    let head = gtk4::Box::builder().spacing(style::px(6)).build();
    let mark = style::glyph(icon, tone, 18);
    mark.set_valign(gtk4::Align::Start);
    head.append(&mark);
    head.append(&words);
    let root = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(style::px(6))
        .css_classes(["status-ask"])
        .build();
    root.append(&head);
    root
}

/// A button of [`ask`]: as wide as the window.
pub(crate) fn ask_button(words: &str, main: bool) -> gtk4::Button {
    let b = gtk4::Button::builder().label(words).build();
    if main {
        b.add_css_class("suggested-action");
    }
    if let Some(l) = b.child().and_downcast::<gtk4::Label>() {
        l.set_wrap(true);
        l.set_justify(gtk4::Justification::Center);
    }
    b
}

/// Skipped setup steps, each with a button ("Set up"), in the status window:
/// nothing on Home may move its tiles (owner 2026-12-25, ADR 0082). A notice
/// that only informs also has "Hide", which hides it for good (kept by alpd
/// in `prefs.home_hide`); a problem's notice has none.
pub struct Reminders {
    pub root: gtk4::Box,
    list: gtk4::Box,
    ctx: Ctx,
    shown: RefCell<Vec<&'static str>>,
    /// `prefs.home_hide` from the last state.
    hidden: RefCell<Vec<String>>,
    /// What there is to say or ask about the graphics card (ADR 0060).
    card: Rc<card_page::CardNote>,
}

impl Reminders {
    pub fn new(ctx: &Ctx) -> Rc<Self> {
        let column = || {
            gtk4::Box::builder()
                .orientation(gtk4::Orientation::Vertical)
                .spacing(style::px(8))
                .build()
        };
        let list = column();
        list.update_property(&[gtk4::accessible::Property::Label(&ctx.t("errs.needs"))]);
        let root = column();
        root.set_visible(false);
        let card = card_page::CardNote::new(ctx);
        root.append(&card.list);
        root.append(&list);
        Rc::new(Reminders {
            root,
            list,
            ctx: ctx.clone(),
            shown: RefCell::new(Vec::new()),
            hidden: RefCell::new(Vec::new()),
            card,
        })
    }

    pub fn show(self: &Rc<Self>, w: &Value) {
        *self.hidden.borrow_mut() = set::home_hidden(w);
        let steps = set::reminders(w);
        self.list.set_visible(!steps.is_empty());
        let asked = set::has(w, "smart_search") && alp_screen::search_view::home(w).is_some();
        self.root
            .set_visible(self.card.show(&w["gpu"], asked) || !steps.is_empty());
        let keys: Vec<&'static str> = steps.iter().map(|(_, k)| *k).collect();
        if *self.shown.borrow() == keys {
            return;
        }
        *self.shown.borrow_mut() = keys;
        while let Some(c) = self.list.first_child() {
            self.list.remove(&c);
        }
        let ctx = &self.ctx;
        for (step, key) in steps {
            let more = ctx.t(&format!("{key}.d"));
            let more = if more == format!("{key}.d") {
                String::new()
            } else {
                more
            };
            let info = set::note_hideable(step);
            let r = ask(
                &ctx.t(key),
                &more,
                "dialog-information-symbolic",
                if info { Tone::Blue } else { Tone::Warn },
            );
            let b = ask_button(&ctx.t("home.rem.do"), true);
            style::name(&b, &format!("{}: {}", ctx.t(key), ctx.t("home.rem.do")));
            let c = ctx.clone();
            b.connect_clicked(move |_| {
                c.stack.set_visible_child_name("settings");
                c.open_cat(place_of(step));
            });
            r.append(&b);
            if info {
                let x = ask_button(&ctx.t("common.hide"), false);
                style::name(&x, &format!("{}: {}", ctx.t("common.hide"), ctx.t(key)));
                let (u, row) = (Rc::downgrade(self), r.downgrade());
                x.connect_clicked(move |_| {
                    if let (Some(u), Some(row)) = (u.upgrade(), row.upgrade()) {
                        u.hide(step, &row);
                    }
                });
                r.append(&x);
            }
            self.list.append(&r);
        }
    }

    /// The X of an information notice: gone now, and kept hidden by alpd.
    fn hide(self: &Rc<Self>, step: &'static str, row: &gtk4::Box) {
        let cur = self.hidden.borrow().clone();
        let next = set::home_hide_after(&cur, step);
        // The next one hidden adds to this, before the state says it.
        *self.hidden.borrow_mut() = next.clone();
        row.set_visible(false);
        let (c, row, u) = (self.ctx.clone(), row.clone(), self.clone());
        self.ctx.post(
            "live/prefs",
            json!({"home_hide": next}),
            move |res| match res {
                Ok(_) => c.refresh(),
                Err(e) => {
                    u.hidden.borrow_mut().retain(|s| s != step);
                    row.set_visible(true);
                    c.fail(&e);
                }
            },
        );
    }
}

/// Called by the one test with a display (`lockdown`).
#[cfg(test)]
pub(crate) fn the_same_messages_are_not_drawn_again(ctx: &Ctx, win: &adw::ApplicationWindow) {
    let ui = MessagesUi::new(ctx);
    let state = json!({"archive": {"state": "missing", "missing_disks": ["Blue"]}});
    ui.update(&state);
    for _ in 0..3 {
        ui.toggle(win);
        ui.close();
    }
    ui.toggle(win);
    let first = ui.body.first_child();
    let mut later = state.clone();
    later["system"] = json!({"uptime": 1234});
    ui.update(&later);
    let same = ui.body.first_child() == first;
    assert!(same, "drawn again without a change");
    later["archive"]["missing_disks"] = json!(["Red"]);
    ui.update(&later);
    let same = ui.body.first_child() == first;
    assert!(!same, "a change is not shown");
    ui.close();
}

#[cfg(test)]
mod tests {
    use super::place_of;

    #[test]
    fn every_reminder_leads_somewhere_in_settings() {
        for (step, cat) in [
            ("network", "network"),
            ("where", "disk"),
            ("disk", "disk"),
            ("phone", "phones"),
            ("recovery", "password"),
            ("pwreopen", "password"),
            ("earlier", "password"),
            ("password", "password"),
        ] {
            assert_eq!(place_of(step), cat);
        }
    }
}
