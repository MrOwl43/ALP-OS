// SPDX-License-Identifier: AGPL-3.0-or-later
//! The information beside the files: one file, or what a folder or a choice
//! holds. In Import and Export the list of what is ticked stands there.

use std::rc::Rc;

use alp_screen::files_view::FileType;
use alp_screen::finder_view::menus::Act;
use alp_screen::finder_view::{File, Source, files, info};
use gtk4::prelude::*;

use super::cell::{column_box, in_width, row_box};
use super::signs::{self, sign};
use super::{Finder, PANE_W, What, menu, sheet};
use crate::style;

pub struct Pane {
    pub root: gtk4::Overlay,
    /// What it holds, drawn anew.
    pub inner: gtk4::Box,
    /// Under the list, always in view.
    pub low: gtk4::Box,
}

impl Pane {
    pub fn new(width: i32) -> Self {
        let inner = column_box(0, &["fi-pane-in"]);
        let low = column_box(0, &["fi-pane-low"]);
        let scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .child(&inner)
            .vexpand(true)
            .build();
        let root = column_box(0, &["fi-pane"]);
        root.append(&scroll);
        root.append(&low);
        Pane {
            root: in_width(&root, width),
            inner,
            low,
        }
    }
}

fn facts(of: &info::Facts) -> gtk4::Box {
    let b = column_box(0, &["fi-facts"]);
    for (k, v) in of {
        let row = row_box(8, &[]);
        let name = gtk4::Label::builder()
            .label(k)
            .xalign(0.0)
            .valign(gtk4::Align::Start)
            .width_request(style::px(74))
            .css_classes(["fi-fact-name"])
            .build();
        let words = gtk4::Label::builder()
            .label(v)
            .tooltip_text(v)
            .xalign(0.0)
            .hexpand(true)
            .wrap(true)
            .wrap_mode(gtk4::pango::WrapMode::WordChar)
            .build();
        row.append(&name);
        row.append(&words);
        b.append(&row);
    }
    b
}

fn title(words: &str) -> gtk4::Label {
    let l = gtk4::Label::builder()
        .label(words)
        .tooltip_text(words)
        .css_classes(["fi-pane-title"])
        .wrap(true)
        .wrap_mode(gtk4::pango::WrapMode::WordChar)
        .lines(3)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .justify(gtk4::Justification::Center)
        .build();
    l.set_max_width_chars(10);
    l
}

impl Finder {
    pub(super) fn draw_pane(self: &Rc<Self>) {
        if !self.pane.root.is_visible() {
            return;
        }
        if self.source().cart() {
            return self.draw_cart();
        }
        let b = self.pane.inner.clone();
        sheet::empty(&b);
        let marked = self.marked.borrow().clone().filter(|_| !self.picking.get());
        match marked.map(|m| m.what) {
            Some(What::File(f)) => self.about_file(&b, &f),
            Some(What::Folder(_, f)) => {
                let x = self.chosen_total();
                self.about_many(&b, &f.name, &x, signs::folder(84).upcast_ref());
            }
            None => self.about_here(&b),
        }
    }

    fn about_many(
        &self,
        b: &gtk4::Box,
        words: &str,
        x: &alp_screen::finder_view::Total,
        picture: &gtk4::Widget,
    ) {
        picture.set_halign(gtk4::Align::Center);
        picture.set_valign(gtk4::Align::Center);
        picture.set_vexpand(true);
        let place = column_box(0, &["fi-pane-sign"]);
        place.append(picture);
        place.set_vexpand(false);
        b.append(&place);
        b.append(&title(words));
        b.append(&facts(&info::of_total(&self.ctx.texts, x)));
    }

    /// The choice, or else the open folder.
    fn about_here(&self, b: &gtk4::Box) {
        let t = &self.ctx.texts;
        if self.picking.get() && self.chosen_files() > 0 {
            let x = self.chosen_total();
            let words = t.fill("files3.sort.selected", &[("what", &files(t, x.files))]);
            let stack = signs::sign("all", 80);
            return self.about_many(b, &words, &x, stack.upcast_ref());
        }
        let Some(l) = self.front() else { return };
        let x = l.list.borrow().total;
        let s = self.state.borrow();
        let picture: gtk4::Widget = if s.in_bin() {
            signs::bin(84).upcast()
        } else {
            signs::folder(84).upcast()
        };
        self.about_many(b, &s.here(t, None), &x, &picture);
    }

    fn about_file(self: &Rc<Self>, b: &gtk4::Box, f: &File) {
        let t = &self.ctx.texts;
        let s = self.state.borrow().clone();
        let picture = gtk4::Button::builder()
            .child(&self.large(f, style::px(PANE_W - 32)))
            .css_classes(["fi-pane-picture", "tile-btn"])
            .build();
        style::name(&picture, &t.t("files3.preview"));
        let w = Rc::downgrade(self);
        picture.connect_clicked(move |_| {
            if let Some(me) = w.upgrade() {
                me.act(Act::Preview);
            }
        });
        b.append(&picture);
        b.append(&title(&f.name));
        if s.source == Source::Files && !s.in_bin() {
            b.append(&self.file_tools(f));
        }
        b.append(&facts(&info::of_file(t, &s, f)));
    }

    /// The star, the wallpaper and everything else, under the picture.
    fn file_tools(self: &Rc<Self>, f: &File) -> gtk4::Box {
        let t = &self.ctx.texts;
        let b = row_box(6, &["fi-pane-tools"]);
        b.set_halign(gtk4::Align::Center);
        let star = if f.favourite {
            signs::star(18)
        } else {
            sign("star", 18)
        };
        let button = |child: &gtk4::Image, words: &str| {
            child.set_halign(gtk4::Align::Center);
            child.set_valign(gtk4::Align::Center);
            let b = gtk4::Button::builder()
                .child(child)
                .css_classes(["tile-btn"])
                .build();
            style::name(&b, words);
            b
        };
        let fav = button(
            &star,
            &t.t(if f.favourite {
                "files3.fav.remove"
            } else {
                "files3.fav.add"
            }),
        );
        if f.favourite {
            fav.add_css_class("on");
        }
        let w = Rc::downgrade(self);
        let on = !f.favourite;
        fav.connect_clicked(move |_| {
            if let Some(me) = w.upgrade() {
                me.act(Act::Favourite(on));
            }
        });
        b.append(&fav);
        if f.kind == FileType::Photo {
            let wall = button(&sign("wallpaper", 18), &t.t("files3.do.wallpaper"));
            let w = Rc::downgrade(self);
            wall.connect_clicked(move |_| {
                if let Some(me) = w.upgrade() {
                    me.act(Act::Wallpaper);
                }
            });
            b.append(&wall);
        }
        let more = button(&sign("dots", 18), &t.t("files3.more_do"));
        let w = Rc::downgrade(self);
        more.connect_clicked(move |b| {
            if let Some(me) = w.upgrade() {
                let at = menu::under(b, &me.root);
                me.menu_of_files(at);
            }
        });
        b.append(&more);
        b
    }
}
