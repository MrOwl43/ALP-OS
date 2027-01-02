// SPDX-License-Identifier: AGPL-3.0-or-later
//! The finder's side menu: the places of the archive, in Import the disks;
//! and the menu that says what it shows, where tags get a name and a colour.

use std::cell::RefCell;
use std::rc::Rc;

use alp_screen::finder_view::side::{
    BadTag, COLOURS, DEVICE_COLOURS, Entry, Menu, SECRET, TAG_MOST, everything, fixed, side,
};
use alp_screen::finder_view::{Source, View};
use gtk4::prelude::*;
use gtk4::{gdk, glib};
use serde_json::json;

use super::cell::{column_box, in_width, line, row_box};
use super::signs::sign;
use super::{Finder, Out, menu, sheet};
use crate::style;

/// What an entry of a place's menu does.
type Act = Box<dyn Fn(&Rc<Finder>)>;

/// The class of one of the colours to choose from.
fn colour_class(c: &str) -> String {
    let n = COLOURS.iter().position(|x| x.0 == c).unwrap_or(0);
    format!("fi-c{n}")
}

/// A round point in a colour.
pub fn point(colour: &str, size: i32) -> gtk4::Box {
    let b = gtk4::Box::builder()
        .css_classes(["fi-point", &colour_class(colour)])
        .width_request(style::px(size))
        .height_request(style::px(size))
        .halign(gtk4::Align::Center)
        .valign(gtk4::Align::Center)
        .build();
    b.set_accessible_role(gtk4::AccessibleRole::Presentation);
    b
}

/// The side menu's own parts.
pub struct Side {
    pub root: gtk4::Overlay,
    list: gtk4::Box,
    low: gtk4::Box,
    /// The places in it, as alpd calls them.
    places: RefCell<Vec<(String, gtk4::Button)>>,
}

impl Side {
    pub fn new(width: i32) -> Self {
        let (list, low) = (column_box(1, &["fi-places"]), column_box(1, &["fi-low"]));
        let scroll = gtk4::ScrolledWindow::builder()
            .child(&list)
            .vexpand(true)
            .build();
        style::no_bar(&scroll);
        let root = column_box(0, &["fi-side"]);
        root.append(&scroll);
        root.append(&low);
        Side {
            root: in_width(&root, width),
            list,
            low,
            places: RefCell::default(),
        }
    }

    pub(super) fn add_place(&self, place: &str, b: &gtk4::Button) {
        self.places
            .borrow_mut()
            .push((place.to_string(), b.clone()));
    }

    /// The place that the keyboard stands on.
    pub(super) fn held(&self) -> Option<String> {
        let all = self.places.borrow();
        all.iter().find(|p| p.1.is_focus()).map(|p| p.0.clone())
    }

    /// The keyboard stands there again, after the menu was drawn anew.
    pub(super) fn hold(&self, place: &str) {
        let all = self.places.borrow();
        let b = all.iter().find(|p| p.0 == place).map(|p| p.1.clone());
        drop(all);
        if let Some(b) = b {
            b.grab_focus();
        }
    }
}

impl Finder {
    pub(super) fn draw_side(self: &Rc<Self>) {
        let held = self.side.held();
        self.side.places.take();
        self.draw_places();
        if let Some(place) = held {
            self.side.hold(&place);
        }
    }

    fn draw_places(self: &Rc<Self>) {
        let (list, low) = (self.side.list.clone(), self.side.low.clone());
        sheet::empty(&list);
        sheet::empty(&low);
        low.set_visible(false);
        match self.source() {
            Source::Import => self.draw_disks(&list),
            // The Secret folder has no other places; its page says where the
            // person is.
            s if s.secret() => {
                let e = self.place_button(
                    &Entry {
                        place: self.state.borrow().place.clone(),
                        icon: "lock",
                        words: self.ctx.t("files3.secret"),
                        colour: None,
                    },
                    false,
                );
                list.append(&e);
            }
            s => {
                let g = side(
                    &self.ctx.texts,
                    &self.offer.borrow(),
                    &self.menu.borrow(),
                    s,
                );
                for (n, g) in g.iter().enumerate().filter(|(_, g)| !g.entries.is_empty()) {
                    let to = if n == 3 { &low } else { &list };
                    to.append(&self.group_head(g.title, n == 0 && s == Source::Files));
                    for e in &g.entries {
                        to.append(&self.place_button(e, true));
                    }
                }
                low.set_visible(low.first_child().is_some());
            }
        }
    }

    /// "Favourites"; on the first one in Files the button for what this menu
    /// shows.
    fn group_head(self: &Rc<Self>, key: &str, tune: bool) -> gtk4::Widget {
        let l = line(&self.ctx.t(key), &["fi-sg"]);
        if !tune {
            return l.upcast();
        }
        let b = row_box(0, &[]);
        l.set_hexpand(true);
        b.append(&l);
        let t = gtk4::Button::builder()
            .child(&sign("tune", 16))
            .css_classes(["fi-tune", "tile-btn"])
            .build();
        style::name(&t, &self.ctx.t("files3.side.tip"));
        let w = Rc::downgrade(self);
        t.connect_clicked(move |t| {
            if let Some(me) = w.upgrade() {
                me.tune_menu(t);
            }
        });
        b.append(&t);
        b.upcast()
    }

    fn place_button(self: &Rc<Self>, e: &Entry, menu: bool) -> gtk4::Button {
        let inner = row_box(10, &[]);
        let i = match e.icon.starts_with("alp:") {
            true => style::glyph(e.icon, style::Tone::Grey, 18),
            false => sign(e.icon, 18),
        };
        if let Some(c) = &e.colour {
            i.add_css_class(&colour_class(c));
        }
        inner.append(&i);
        inner.append(&line(&e.words, &[]));
        let b = gtk4::Button::builder()
            .child(&inner)
            .css_classes(["fi-sd", "tile-btn"])
            .tooltip_text(&e.words)
            .build();
        if self.state.borrow().stands_at(&e.place) {
            b.add_css_class("on");
        }
        let (w, place) = (Rc::downgrade(self), e.place.clone());
        b.connect_clicked(move |_| {
            if let Some(me) = w.upgrade() {
                me.press_place(&place);
            }
        });
        self.side.add_place(&e.place, &b);
        if menu && e.place != SECRET {
            self.place_menu(&b, e.place.clone());
        }
        b
    }

    pub(super) fn press_place(self: &Rc<Self>, place: &str) {
        if place == SECRET {
            return self.tell(Out::Secret);
        }
        self.visit(place);
    }

    /// The right button on a place: how it opens, and its colour.
    fn place_menu(self: &Rc<Self>, b: &gtk4::Button, place: String) {
        let click = gtk4::GestureClick::builder()
            .button(gdk::BUTTON_SECONDARY)
            .build();
        let w = Rc::downgrade(self);
        click.connect_pressed(move |g, _, x, y| {
            let (Some(me), Some(b)) = (w.upgrade(), g.widget()) else {
                return;
            };
            g.set_state(gtk4::EventSequenceState::Claimed);
            let (p, m) = menu::popover(&b, x, y);
            let add = |icon: &gtk4::Widget, words: &str, on: bool, f: Act| {
                let end = on.then(|| sign("check", 14));
                let e = menu::entry(icon, words, end.as_ref().map(|e| e.upcast_ref()));
                let (w, p) = (Rc::downgrade(&me), p.downgrade());
                e.connect_clicked(move |_| {
                    if let Some(p) = p.upgrade() {
                        p.popdown();
                    }
                    if let Some(me) = w.upgrade() {
                        f(&me);
                    }
                });
                m.append(&e);
            };
            for (v, icon, key) in [
                (View::Folders, "folder", "files3.show.folders"),
                (View::Gallery, "gallery", "files3.show.gallery"),
            ] {
                let place = place.clone();
                add(
                    sign(icon, 17).upcast_ref(),
                    &me.ctx.t(key),
                    false,
                    Box::new(move |me| me.visit_as(&place, v)),
                );
            }
            let (key, n) = match place.split_once(':') {
                Some(("device", _)) => ("files3.colour.icon", DEVICE_COLOURS),
                Some(("tag", _)) => ("files3.colour.tag", COLOURS.len()),
                _ => return menu::open(&p),
            };
            m.append(&menu::title(&me.ctx.t(key)));
            let now = me.menu.borrow().colour(&place).unwrap_or("").to_string();
            for (c, name) in &COLOURS[..n] {
                let place = place.clone();
                add(
                    point(c, 14).upcast_ref(),
                    &me.ctx.t(name),
                    now == *c,
                    Box::new(move |me| {
                        me.keep_menu(|m| m.set_colour(&place, c));
                        me.redraw();
                    }),
                );
            }
            menu::open(&p);
        });
        b.add_controller(click);
    }

    /// Changes what this screen remembers of the menu, and keeps it.
    pub(super) fn keep_menu(&self, f: impl FnOnce(&mut Menu)) {
        f(&mut self.menu.borrow_mut());
        let menu = self.menu.borrow().clone();
        // A slow disk must not hold up the page.
        gtk4::gio::spawn_blocking(move || {
            let at = Menu::path(&alp_screen::set::prefs_path());
            if let Err(e) = menu.save(&at) {
                eprintln!("alp-screen: the files menu was not kept: {e}");
            }
        });
    }

    /// "Show in this menu", under its button.
    fn tune_menu(self: &Rc<Self>, t: &gtk4::Button) {
        let (x, y) = menu::under(t, &self.root);
        let (p, b) = menu::popover(&self.root, x, y);
        p.add_css_class("fi-tune-menu");
        let inner = column_box(0, &[]);
        b.append(&inner);
        let m = Rc::new(Tune {
            finder: self.clone(),
            inner,
            editing: RefCell::new(None),
        });
        m.draw();
        // The menu holds itself only while it is open.
        let keep = RefCell::new(Some(m));
        p.connect_closed(move |_| {
            keep.take();
        });
        menu::open(&p);
    }

    /// A tag gets another name, on every file that has it.
    fn rename_tag(self: &Rc<Self>, old: &str, new: &str, then: impl Fn() + 'static) {
        let known = self.offer.borrow().tags.iter().any(|t| t == old);
        let (me, was, name) = (self.clone(), old.to_string(), new.to_string());
        let done = move || {
            me.keep_menu(|m| m.tag_renamed(&was, &name));
            (me.offer.borrow_mut().tags.iter_mut())
                .filter(|t| **t == was)
                .for_each(|t| t.clone_from(&name));
            {
                let mut s = me.state.borrow_mut();
                if s.place == format!("tag:{was}") {
                    s.place = format!("tag:{name}");
                }
            }
            me.load();
            then();
        };
        if !known {
            return done();
        }
        let me = self.clone();
        self.ctx.post(
            "live/files/tags/rename",
            json!({"tag": old, "name": new}),
            move |r| match r {
                Ok(_) => done(),
                Err(e) => me.failed(&e),
            },
        );
    }
}

/// What is being written: a new tag, or the name and colour of one.
#[derive(Clone)]
struct Editing {
    old: Option<String>,
    colour: &'static str,
    error: Option<&'static str>,
    words: String,
}

/// The menu that says what the side menu shows.
struct Tune {
    finder: Rc<Finder>,
    inner: gtk4::Box,
    editing: RefCell<Option<Editing>>,
}

impl Tune {
    fn draw(self: &Rc<Self>) {
        sheet::empty(&self.inner);
        let f = &self.finder;
        let t = &f.ctx.texts;
        self.inner.append(&menu::title(&t.t("files3.side.show")));
        let g = everything(t, &f.offer.borrow(), &f.menu.borrow());
        let editing = self.editing.borrow().clone();
        for (n, g) in g.iter().enumerate() {
            if n > 0 && (n != 1 || !g.entries.is_empty()) {
                self.inner.append(&menu::divider());
            }
            for e in &g.entries {
                let old = e.place.strip_prefix("tag:");
                match &editing {
                    Some(x) if old.is_some() && x.old.as_deref() == old => {
                        self.inner.append(&self.editor(x));
                    }
                    _ => self.inner.append(&self.place(e)),
                }
            }
            if n == 2 {
                match &editing {
                    Some(x) if x.old.is_none() => self.inner.append(&self.editor(x)),
                    _ => self.inner.append(&self.add_tag()),
                }
            }
        }
    }

    /// A place with its tick; All files and Favourites have a lock.
    fn place(self: &Rc<Self>, e: &Entry) -> gtk4::Widget {
        let always = fixed(&e.place);
        let on = always || !self.finder.menu.borrow().hidden.contains(&e.place);
        let box_ = gtk4::Box::builder()
            .css_classes([if always { "fi-ck-fixed" } else { "fi-ck" }])
            .valign(gtk4::Align::Center)
            .build();
        if on {
            box_.add_css_class("on");
        }
        let s = sign(if always { "lock" } else { "check" }, 13);
        s.set_visible(on);
        s.set_hexpand(true);
        box_.append(&s);
        box_.set_hexpand(false);
        let inner = row_box(10, &[]);
        inner.append(&box_);
        let i = sign(e.icon, 16);
        if let Some(c) = &e.colour {
            i.add_css_class(&colour_class(c));
        }
        inner.append(&i);
        let l = line(&e.words, &[]);
        l.set_hexpand(true);
        inner.append(&l);
        if always {
            inner.add_css_class("fi-menu-fixed");
            inner.set_tooltip_text(Some(&self.finder.ctx.t("files3.side.always")));
            return inner.upcast();
        }
        let b = gtk4::Button::builder()
            .child(&inner)
            .css_classes(["fi-menu-item", "tile-btn"])
            .hexpand(true)
            .tooltip_text(&e.words)
            .build();
        b.set_accessible_role(gtk4::AccessibleRole::MenuItemCheckbox);
        b.update_state(&[gtk4::accessible::State::Checked(if on {
            gtk4::AccessibleTristate::True
        } else {
            gtk4::AccessibleTristate::False
        })]);
        let (w, place) = (Rc::downgrade(self), e.place.clone());
        b.connect_clicked(move |_| {
            let Some(me) = w.upgrade() else { return };
            me.finder.keep_menu(|m| m.flip(&place));
            let gone = me.finder.menu.borrow().hidden.contains(&place)
                && me.finder.state.borrow().place == place;
            if gone {
                me.finder.visit(alp_screen::finder_view::ALL);
            } else {
                me.finder.draw_side();
            }
            me.draw();
        });
        let Some(tag) = e.place.strip_prefix("tag:") else {
            return b.upcast();
        };
        let row = row_box(0, &[]);
        row.append(&b);
        let pen = gtk4::Button::builder()
            .child(&sign("edit", 15))
            .css_classes(["fi-menu-item", "fi-pen", "tile-btn"])
            .build();
        style::name(
            &pen,
            &self
                .finder
                .ctx
                .fill("files3.side.edit_tag", &[("tag", tag)]),
        );
        let (w, tag) = (Rc::downgrade(self), tag.to_string());
        let now = e.colour.clone().unwrap_or_default();
        pen.connect_clicked(move |_| {
            if let Some(me) = w.upgrade() {
                me.edit(Some(tag.clone()), &now);
            }
        });
        row.append(&pen);
        row.upcast()
    }

    fn add_tag(self: &Rc<Self>) -> gtk4::Button {
        let icons = row_box(10, &[]);
        let plus = sign("plus", 14);
        plus.set_size_request(style::px(17), -1);
        icons.append(&plus);
        icons.append(&sign("tag", 16));
        let b = menu::entry(
            icons.upcast_ref(),
            &self.finder.ctx.t("files3.side.add_tag"),
            None,
        );
        let w = Rc::downgrade(self);
        b.connect_clicked(move |_| {
            if let Some(me) = w.upgrade() {
                me.edit(None, "");
            }
        });
        b
    }

    fn edit(self: &Rc<Self>, old: Option<String>, colour: &str) {
        let colour = COLOURS.iter().find(|c| c.0 == colour).map_or("", |c| c.0);
        self.editing.replace(Some(Editing {
            words: old.clone().unwrap_or_default(),
            old,
            colour,
            error: None,
        }));
        self.draw();
    }

    /// The field for a tag's name, and its colours.
    fn editor(self: &Rc<Self>, x: &Editing) -> gtk4::Box {
        let t = &self.finder.ctx.texts;
        let b = column_box(0, &[]);
        let row = row_box(4, &["fi-tag-name"]);
        let e = gtk4::Entry::builder()
            .max_length(TAG_MOST as i32)
            .text(&x.words)
            .placeholder_text(t.t("files3.side.tag_name"))
            .hexpand(true)
            .build();
        style::name(&e, &t.t("files3.side.tag_name"));
        row.append(&e);
        let ok = gtk4::Button::builder()
            .child(&sign("check", 15))
            .css_classes(["fi-menu-item", "fi-pen", "tile-btn"])
            .build();
        style::name(&ok, &t.t("files3.side.save"));
        row.append(&ok);
        b.append(&row);
        let colours = row_box(7, &["fi-tag-colours"]);
        for (c, name) in COLOURS {
            let p = gtk4::Button::builder()
                .css_classes(["fi-swatch", &colour_class(c), "tile-btn"])
                .build();
            if c == x.colour {
                p.add_css_class("on");
            }
            style::name(&p, &t.t(name));
            let (w, e) = (Rc::downgrade(self), e.downgrade());
            p.connect_clicked(move |_| {
                let Some(me) = w.upgrade() else { return };
                let old = {
                    let mut x = me.editing.borrow_mut();
                    let Some(x) = x.as_mut() else { return };
                    x.colour = c;
                    if let Some(e) = e.upgrade() {
                        x.words = e.text().into();
                    }
                    x.old.clone()
                };
                if let Some(old) = old {
                    me.finder
                        .keep_menu(|m| m.set_colour(&format!("tag:{old}"), c));
                    me.finder.redraw();
                }
                me.draw();
            });
            colours.append(&p);
        }
        b.append(&colours);
        if let Some(k) = x.error {
            b.append(&line(&t.t(k), &["fi-red", "fi-tag-error"]));
        }
        let w = Rc::downgrade(self);
        let save = {
            let e = e.downgrade();
            Rc::new(move || {
                if let (Some(me), Some(e)) = (w.upgrade(), e.upgrade()) {
                    me.save(&e.text());
                }
            })
        };
        let s = save.clone();
        ok.connect_clicked(move |_| s());
        e.connect_activate(move |_| save());
        glib::idle_add_local_once(move || {
            e.grab_focus();
        });
        b
    }

    fn save(self: &Rc<Self>, words: &str) {
        let Some(x) = self.editing.borrow().clone() else {
            return;
        };
        let f = &self.finder;
        let good = f
            .menu
            .borrow()
            .good_tag(&f.offer.borrow(), x.old.as_deref(), words);
        match (good, x.old.clone()) {
            (Err(BadTag::Empty), _) => self.close(),
            (Err(BadTag::Taken), _) => {
                self.editing.replace(Some(Editing {
                    words: words.into(),
                    error: Some("files3.side.tag_taken"),
                    ..x
                }));
                self.draw();
            }
            (Ok(new), None) => {
                f.keep_menu(|m| {
                    m.set_colour(&format!("tag:{new}"), x.colour);
                    m.tags.insert(new);
                });
                f.redraw();
                self.close();
            }
            (Ok(new), Some(old)) if new == old => self.close(),
            (Ok(new), Some(old)) => {
                let w = Rc::downgrade(self);
                f.rename_tag(&old, &new, move || {
                    if let Some(me) = w.upgrade() {
                        me.close();
                    }
                });
            }
        }
    }

    fn close(self: &Rc<Self>) {
        self.editing.replace(None);
        self.draw();
    }
}
