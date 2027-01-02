// SPDX-License-Identifier: AGPL-3.0-or-later
//! Everything over the files: Back and Forward, Gallery or Folders, the order,
//! the search, the way to the open folder, and the filters.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use alp_screen::finder_view::menus::{of_order, pane_key, words_key};
use alp_screen::finder_view::{BEST, BIN_DAYS, Filter, Look, Source, Step, View};
use gtk4::glib;
use gtk4::prelude::*;

use super::cell::{line, row_box};
use super::signs::sign;
use super::{Finder, Out, menu, sheet};
use crate::style;

/// Typing goes on: only the last words are looked for.
const TYPED: Duration = Duration::from_millis(300);

pub struct Tools {
    /// Back, the views and the search; the way; the filters.
    pub first: gtk4::Box,
    pub way: gtk4::Box,
    pub filters: gtk4::Box,
    pub left: gtk4::Box,
    pub right: gtk4::Box,
    pub search: gtk4::Text,
    clear: gtk4::Button,
    smart: gtk4::Button,
    pub field: gtk4::Box,
    /// The field is being set, not typed in.
    setting: Cell<bool>,
    waits: RefCell<Option<glib::SourceId>>,
}

/// A flat button with a sign and words.
pub fn tool(icon: &str, words: Option<&str>, tip: &str) -> gtk4::Button {
    let b = row_box(6, &[]);
    b.append(&sign(icon, 16));
    if let Some(w) = words {
        b.append(&gtk4::Label::new(Some(w)));
    }
    let b = gtk4::Button::builder()
        .child(&b)
        .css_classes(["fi-tb", "tile-btn"])
        .valign(gtk4::Align::Center)
        .focus_on_click(false)
        .build();
    style::name(&b, tip);
    b
}

/// One of a few: buttons in one frame.
pub fn segment(big: bool) -> gtk4::Box {
    let b = row_box(0, &["fi-sgm"]);
    if big {
        b.add_css_class("big");
    }
    b.set_valign(gtk4::Align::Center);
    b
}

pub fn part(icon: &str, words: &str, said: bool, on: bool) -> gtk4::Button {
    let b = tool(icon, said.then_some(words), words);
    b.remove_css_class("fi-tb");
    press(&b, on);
    b
}

/// One of a few with words alone.
fn said_part(words: &str, on: bool) -> gtk4::Button {
    let b = gtk4::Button::builder()
        .label(words)
        .css_classes(["tile-btn"])
        .build();
    press(&b, on);
    b
}

/// Is this the one of a few that counts?
fn press(b: &gtk4::Button, on: bool) {
    if on {
        b.add_css_class("on");
    }
    b.set_accessible_role(gtk4::AccessibleRole::ToggleButton);
    b.update_state(&[gtk4::accessible::State::Pressed(if on {
        gtk4::AccessibleTristate::True
    } else {
        gtk4::AccessibleTristate::False
    })]);
}

pub fn gap() -> gtk4::Box {
    gtk4::Box::builder().hexpand(true).build()
}

impl Tools {
    pub fn new(finder: &std::rc::Weak<Finder>, t: &alp_screen::i18n::Texts) -> Self {
        let first = row_box(6, &["fi-t1"]);
        let (left, right) = (row_box(6, &[]), row_box(6, &[]));
        let field = row_box(7, &["fi-sr"]);
        field.set_hexpand(true);
        field.set_valign(gtk4::Align::Center);
        field.append(&sign("search", 17));
        let search = gtk4::Text::builder().hexpand(true).build();
        style::say(&search, &t.t("files3.search"));
        field.append(&search);
        let clear = gtk4::Button::builder()
            .child(&sign("close", 13))
            .css_classes(["fi-x", "tile-btn"])
            .valign(gtk4::Align::Center)
            .build();
        style::name(&clear, &t.t("files3.search.clear"));
        field.append(&clear);
        let smart = gtk4::Button::builder()
            .css_classes(["fi-smart", "tile-btn"])
            .valign(gtk4::Align::Center)
            .build();
        smart.set_accessible_role(gtk4::AccessibleRole::Switch);
        field.append(&smart);
        first.append(&left);
        first.append(&field);
        first.append(&right);
        let w = finder.clone();
        clear.connect_clicked(move |_| {
            if let Some(me) = w.upgrade() {
                me.search_for("");
            }
        });
        let w = finder.clone();
        smart.connect_clicked(move |_| {
            if let Some(me) = w.upgrade() {
                let on = {
                    let mut s = me.state.borrow_mut();
                    s.smart = !s.smart;
                    s.smart
                };
                me.load();
                me.say(
                    &me.ctx.t(if on {
                        "files3.smart.on"
                    } else {
                        "files3.smart.off"
                    }),
                    None,
                );
            }
        });
        let w = finder.clone();
        search.connect_changed(move |_| {
            if let Some(me) = w.upgrade().filter(|me| !me.tools.setting.get()) {
                me.typed();
            }
        });
        let filters = row_box(6, &["fi-t3"]);
        style::wrap(&filters, 6);
        Tools {
            first,
            way: row_box(8, &["fi-t2"]),
            filters,
            left,
            right,
            search,
            clear,
            smart,
            field,
            setting: Cell::new(false),
            waits: RefCell::default(),
        }
    }

    /// Nothing typed stays, nor is looked for later.
    pub fn forget(&self) {
        if let Some(s) = self.waits.take() {
            s.remove();
        }
        self.set("");
    }

    /// The field says `words`, and nothing is looked for.
    fn set(&self, words: &str) {
        if self.search.text() != words {
            self.setting.set(true);
            self.search.set_text(words);
            self.setting.set(false);
        }
    }
}

impl Finder {
    fn typed(self: &Rc<Self>) {
        self.tools
            .clear
            .set_visible(!self.tools.search.text().is_empty());
        if let Some(s) = self.tools.waits.take() {
            s.remove();
        }
        let w = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(TYPED, move || {
            if let Some(me) = w.upgrade() {
                me.tools.waits.take();
                let words = me.tools.search.text();
                me.search_for(&words);
            }
        });
        self.tools.waits.replace(Some(id));
    }

    pub(super) fn search_for(self: &Rc<Self>, words: &str) {
        if let Some(s) = self.tools.waits.take() {
            s.remove();
        }
        self.tools.set(words);
        self.tools.clear.set_visible(!words.is_empty());
        if self.state.borrow().search.trim() == words.trim() {
            return;
        }
        self.state.borrow_mut().search = words.into();
        self.unmark();
        self.load();
    }

    /// Everything over the files, as the page is now.
    pub(super) fn draw_tools(self: &Rc<Self>) {
        if self.chooser() {
            return self.draw_choose();
        }
        self.draw_first();
        self.draw_way();
        self.draw_filters();
    }

    /// The words of the tools; without them only their signs.
    pub(super) fn words_on(&self) -> bool {
        self.words.get() && (self.chooser() || self.shown().words)
    }

    pub(super) fn on_click(
        self: &Rc<Self>,
        b: &gtk4::Button,
        f: impl Fn(&Rc<Self>, &gtk4::Button) + 'static,
    ) {
        let w = Rc::downgrade(self);
        b.connect_clicked(move |b| {
            if let Some(me) = w.upgrade() {
                f(&me, b);
            }
        });
    }

    fn draw_first(self: &Rc<Self>) {
        let t = self.ctx.texts.clone();
        let s = self.state.borrow().clone();
        let said = self.words_on();
        let (left, right) = (&self.tools.left, &self.tools.right);
        sheet::empty(left);
        sheet::empty(right);
        let go = row_box(0, &["fi-nv"]);
        for (icon, key, on, back) in [
            ("left", "files3.back", !s.behind.is_empty(), true),
            ("right", "files3.forward", !s.ahead.is_empty(), false),
        ] {
            let b = tool(icon, None, &t.t(key));
            b.set_sensitive(on);
            self.on_click(&b, move |me, _| me.go_back(back));
            go.append(&b);
        }
        left.append(&go);
        let views = segment(true);
        for (v, icon, key) in [
            (View::Gallery, "gallery", "files3.gallery"),
            (View::Folders, "folder", "files3.folders"),
        ] {
            let b = part(icon, &t.t(key), said, s.view == v);
            self.on_click(&b, move |me, _| me.show_as(v));
            views.append(&b);
        }
        left.append(&views);
        if s.view == View::Folders {
            let looks = segment(false);
            for (l, icon, key) in [
                (Look::Icons, "icons", "files3.icons"),
                (Look::List, "list", "files3.list"),
                (Look::Columns, "columns", "files3.columns"),
            ] {
                let b = part(icon, &t.t(key), false, s.look == l);
                self.on_click(&b, move |me, _| me.look_as(l));
                looks.append(&b);
            }
            left.append(&looks);
        }
        let way = t.t(s.order.way(s.down));
        let tip = t.fill(
            "files3.sort.tip",
            &[("order", &t.t(s.order.key())), ("way", &way)],
        );
        let b = tool(
            if s.down { "down" } else { "up" },
            said.then_some(way.as_str()),
            &tip,
        );
        self.on_click(&b, |me, b| me.order_menu(menu::under(b, &me.root)));
        left.append(&b);
        self.draw_search(&s);
        if matches!(s.source, Source::Files | Source::Secret) {
            for (icon, key, export) in [
                ("import", "files3.import", false),
                ("export", "files3.export", true),
            ] {
                let w = t.t(key);
                let b = tool(icon, said.then_some(w.as_str()), &w);
                self.on_click(&b, move |me, _| match export {
                    true => me.export(),
                    false => me.tell(Out::Import),
                });
                right.append(&b);
            }
        }
        right.set_visible(right.first_child().is_some());
    }

    pub(super) fn smart_there(&self) -> bool {
        self.can_smart.get().unwrap_or_else(|| super::SMART.get())
    }

    /// The field, and the switch of smart search where there is one.
    pub(super) fn draw_search(&self, s: &alp_screen::finder_view::State) {
        let t = &self.ctx.texts;
        // Letters that are not looked for yet stay: a list that came
        // meanwhile knows nothing of them.
        if self.tools.waits.borrow().is_none() {
            self.tools.set(&s.search);
            self.tools.clear.set_visible(!s.search.is_empty());
        }
        let can = self.smart_there() && s.source.archive();
        let finds = can && s.smart;
        self.tools.search.set_placeholder_text(Some(&t.t(if finds {
            "files3.search"
        } else {
            "files3.search.name"
        })));
        self.tools.field.set_tooltip_text(Some(&t.t(if finds {
            "files3.search.tip"
        } else {
            "files3.search.tip.name"
        })));
        let b = &self.tools.smart;
        b.set_visible(can);
        let inner = row_box(5, &[]);
        let chooser = self.chooser();
        // In a narrow page only the switch itself stands there.
        if chooser || !self.shown().tight {
            let alone = s.view == View::Gallery || !self.words_on() || s.source.cart();
            if alone && !chooser {
                inner.append(&sign("spark", 15));
            }
            inner.append(&gtk4::Label::new(Some(&t.t("files3.smart"))));
        }
        let knob = gtk4::Box::builder()
            .css_classes(["fi-knob"])
            .valign(gtk4::Align::Center)
            .build();
        knob.append(&gtk4::Box::builder().css_classes(["fi-dot"]).build());
        inner.append(&knob);
        b.set_child(Some(&inner));
        if s.smart {
            b.add_css_class("on");
        } else {
            b.remove_css_class("on");
        }
        b.update_state(&[gtk4::accessible::State::Checked(if s.smart {
            gtk4::AccessibleTristate::True
        } else {
            gtk4::AccessibleTristate::False
        })]);
        style::name(
            b,
            &t.t(if s.smart {
                "files3.smart.tip.on"
            } else {
                "files3.smart.tip.off"
            }),
        );
    }

    pub(super) fn order_menu(self: &Rc<Self>, at: (f64, f64)) {
        let entries = of_order(&self.ctx.texts, &self.state.borrow());
        let w = Rc::downgrade(self);
        menu::show(&self.root, &self.main, at, &entries, move |a| {
            if let Some(me) = w.upgrade() {
                me.act(a);
            }
        });
    }

    /// The way to the open folder, and what can be done here.
    pub(super) fn draw_way(self: &Rc<Self>) {
        let t = self.ctx.texts.clone();
        let way = &self.tools.way;
        sheet::empty(way);
        let s = self.state.borrow().clone();
        way.append(&self.crumbs(&s));
        way.append(&gap());
        let said = self.words_on();
        if self.picking.get() {
            let b = tool("all", Some(&t.t("files3.do.all")), &t.t("files3.do.all"));
            self.on_click(&b, |me, _| me.pick_all());
            way.append(&b);
        }
        let (key, tip) = if self.picking.get() {
            ("files3.done", "files3.done")
        } else {
            ("files3.do.select", "files3.select.tip")
        };
        let b = tool("check", Some(&t.t(key)), &t.t(tip));
        b.add_css_class("fi-pick");
        if self.picking.get() {
            b.add_css_class("on");
        }
        self.on_click(&b, |me, _| me.pick_mode(!me.picking.get()));
        way.append(&b);
        if !s.source.cart() && self.shown().words {
            let w = t.t(words_key(said));
            let b = tool("text", Some(&w), &w);
            self.on_click(&b, |me, _| me.toggle_words());
            way.append(&b);
        }
        let on = self.shown().pane;
        let w = t.t(pane_key(s.source, on));
        let b = tool(
            if s.source.cart() { "list" } else { "info" },
            said.then_some(w.as_str()),
            &w,
        );
        self.on_click(&b, |me, _| me.toggle_pane());
        way.append(&b);
        let b = tool("dots", None, &t.t("files3.more_do"));
        self.on_click(&b, |me, b| {
            let at = menu::under(b, &me.root);
            me.menu_here(at);
        });
        way.append(&b);
    }

    /// The way to the open folder; each part of it leads there.
    pub(super) fn crumbs(self: &Rc<Self>, s: &alp_screen::finder_view::State) -> gtk4::Box {
        let t = &self.ctx.texts;
        let crumbs = s.crumbs(t, self.disk_name().as_deref());
        let path = row_box(0, &["fi-cb"]);
        let last = crumbs.len() - 1;
        for (n, c) in crumbs.into_iter().enumerate() {
            if n > 0 {
                path.append(&gtk4::Label::new(Some("›")));
            }
            let l = gtk4::Label::builder()
                .label(&c.words)
                .ellipsize(gtk4::pango::EllipsizeMode::End)
                .build();
            let b = gtk4::Button::builder()
                .child(&l)
                .tooltip_text(&c.words)
                .css_classes(if n == last {
                    vec!["tile-btn", "last"]
                } else {
                    vec!["tile-btn"]
                })
                .build();
            let to = c.to;
            self.on_click(&b, move |me, _| match to {
                Step::Everything => me.visit(alp_screen::finder_view::ALL),
                Step::Up(n) => {
                    let path = me.state.borrow().path[..n].to_vec();
                    me.open_path(path);
                }
            });
            path.append(&b);
        }
        path
    }

    /// What narrows the list; in the recycle bin what can be done with it.
    pub(super) fn draw_filters(self: &Rc<Self>) {
        if self.chooser() {
            return;
        }
        let to = &self.tools.filters;
        sheet::empty(to);
        let s = self.state.borrow().clone();
        if s.in_bin() {
            self.draw_bin_tools();
        } else if s.place == BEST && !s.searching() {
            self.draw_shapes(&s);
        } else {
            self.draw_owner(&s);
            self.draw_scope(&s);
            for f in Filter::ALL {
                self.draw_filter(&s, f);
            }
            if s.filtered() {
                let b = gtk4::Button::builder()
                    .label(self.ctx.t("files3.f.clear"))
                    .css_classes(["fi-chip", "fi-clear", "tile-btn"])
                    .build();
                self.on_click(&b, |me, _| {
                    me.state.borrow_mut().filters = Default::default();
                    me.load();
                });
                to.append(&b);
            }
        }
        to.set_visible(to.first_child().is_some());
    }

    /// The best backgrounds: for a computer, for a phone, or both.
    fn draw_shapes(self: &Rc<Self>, s: &alp_screen::finder_view::State) {
        let t = &self.ctx.texts;
        let b = segment(false);
        b.add_css_class("fi-scope");
        for (wide, key) in [
            (None, "files3.best.both"),
            (Some(true), "files3.best.wide"),
            (Some(false), "files3.best.tall"),
        ] {
            let w = t.t(key);
            let x = said_part(&w, s.wide == wide);
            self.on_click(&x, move |me, _| {
                me.leave();
                me.state.borrow_mut().wide = wide;
                me.load();
            });
            b.append(&x);
        }
        self.tools.filters.append(&b);
        let help = style::Help::new(&t.t("files3.best.help"), &t.t("files3.best"));
        self.tools.filters.append(&help.button);
    }

    /// Import from a phone: under which name its photos go in Files.
    fn draw_owner(self: &Rc<Self>, s: &alp_screen::finder_view::State) {
        let owner = self.owner.borrow().clone();
        let Some(o) = owner.filter(|o| o.phone.id == s.place) else {
            return;
        };
        let t = &self.ctx.texts;
        let mut names = o.phone.names(t, &o.name, &self.offer.borrow().phones);
        let new = names.len();
        names.push(t.t("import3.whose.new"));
        let words: Vec<&str> = names.iter().map(String::as_str).collect();
        let d = gtk4::DropDown::from_strings(&words);
        d.add_css_class("fi-chip");
        d.add_css_class("on");
        d.set_valign(gtk4::Align::Center);
        style::say(&d, &t.t("import3.whose"));
        let at = names.iter().position(|n| *n == o.name).unwrap_or(0);
        d.set_selected(at as u32);
        let w = Rc::downgrade(self);
        d.connect_selected_notify(move |d| {
            let n = d.selected() as usize;
            let (w, name) = (w.clone(), names.get(n).cloned());
            // Not while the menu still closes: the chips are made anew.
            glib::idle_add_local_once(move || match (w.upgrade(), name) {
                (Some(me), _) if n == new => me.ask_phone(),
                (Some(me), Some(name)) => me.tell(Out::Whose(name)),
                _ => {}
            });
        });
        let to = &self.tools.filters;
        to.append(&line(&t.t("import3.whose"), &["fi-whose"]));
        to.append(&d);
        let help = style::Help::new(&o.phone.help(t), &t.t("import3.whose"));
        to.append(&help.button);
    }

    /// "This folder" or everything, for a search in a folder.
    fn draw_scope(self: &Rc<Self>, s: &alp_screen::finder_view::State) {
        let inside = !s.path.is_empty();
        if !s.searching() || !inside {
            return;
        }
        let b = segment(false);
        b.add_css_class("fi-scope");
        for (all, key) in [
            (false, "files3.scope.folder"),
            (
                true,
                if s.source == Source::Import {
                    "import3.whole"
                } else {
                    "files3.scope.all"
                },
            ),
        ] {
            let w = self.ctx.t(key);
            let x = said_part(&w, s.everywhere == all);
            self.on_click(&x, move |me, _| {
                me.state.borrow_mut().everywhere = all;
                me.load();
            });
            b.append(&x);
        }
        self.tools.filters.append(&b);
    }

    fn draw_filter(self: &Rc<Self>, s: &alp_screen::finder_view::State, f: Filter) {
        let t = &self.ctx.texts;
        let now = s.filter(f);
        let mut offers = self
            .front()
            .map(|l| l.list.borrow().offers[f as usize].clone())
            .unwrap_or_default();
        if offers.len() < 2 && now.is_none() {
            return;
        }
        // What is chosen can always be taken back.
        if let Some(w) = now
            && !offers.iter().any(|o| o == w)
        {
            offers.insert(0, w.to_string());
        }
        let mut words = vec![t.t(f.key())];
        words.extend(offers.iter().map(|o| f.say(t, o)));
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        let d = gtk4::DropDown::from_strings(&words);
        d.add_css_class("fi-chip");
        d.set_valign(gtk4::Align::Center);
        style::say(&d, &t.t(f.key()));
        let at = now.and_then(|w| offers.iter().position(|o| o == w));
        d.set_selected(at.map_or(0, |n| n as u32 + 1));
        if at.is_some() {
            d.add_css_class("on");
        }
        let w = Rc::downgrade(self);
        d.connect_selected_notify(move |d| {
            let Some(me) = w.upgrade() else { return };
            let word = (d.selected() as usize)
                .checked_sub(1)
                .and_then(|n| offers.get(n).cloned());
            me.state.borrow_mut().set_filter(f, word);
            // Not while the menu still closes: the chips are made anew.
            let w = Rc::downgrade(&me);
            glib::idle_add_local_once(move || {
                if let Some(me) = w.upgrade() {
                    me.unmark();
                    me.load();
                }
            });
        });
        self.tools.filters.append(&d);
    }

    fn draw_bin_tools(self: &Rc<Self>) {
        let t = &self.ctx.texts;
        let to = &self.tools.filters;
        let l = gtk4::Label::builder()
            .label(t.fill("files3.bin.after", &[("n", &BIN_DAYS.to_string())]))
            .css_classes(["fi-bin-words"])
            .build();
        to.append(&l);
        let Some(all) = self.front().map(|l| l.list.borrow().total.files) else {
            return;
        };
        if all == 0 {
            return;
        }
        let n = self.chosen_files();
        let add = |icon: &str, words: &str, red: bool, f: fn(&Rc<Self>)| {
            let b = tool(icon, Some(words), words);
            b.add_css_class("fi-bin-do");
            if red {
                b.add_css_class("fi-red");
            }
            self.on_click(&b, move |me, _| f(me));
            to.append(&b);
        };
        if n > 0 {
            let words = if n > 1 {
                t.fill(
                    "files3.bin.restore.n",
                    &[("n", &alp_screen::finder_view::number(n))],
                )
            } else {
                t.t("files3.bin.restore")
            };
            add("restore", &words, false, |me| me.restore());
            add("bin", &t.t("files3.do.delete_now"), true, |me| me.delete());
        } else {
            add("bin", &t.t("files3.bin.empty"), false, |me| {
                me.tell(Out::EmptyBin);
            });
        }
    }
}
