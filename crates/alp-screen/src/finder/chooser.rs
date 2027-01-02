// SPDX-License-Identifier: AGPL-3.0-or-later
//! The finder as the window "Choose photos" (demo 0.70 `fopen69`): one line
//! over the photos, and folders and photos as cards that a click ticks.

use std::rc::Rc;

use alp_screen::finder_view::rows::Item;
use alp_screen::finder_view::{ALL, Look, Step};
use gtk4::prelude::*;

use super::cell::{column_box, line, row_box, tick};
use super::signs::{self, sign};
use super::tools::{gap, part, segment, tool};
use super::{Finder, Out, sheet};
use crate::style;

/// The demo's sizes: a card, its picture, and the search field.
pub const CARD_W: i32 = 132;
const PICTURE: (i32, i32) = (108, 74);
const SMALL: (i32, i32) = (42, 30);
const FOLDER: i32 = 84;
const FOLDER_SMALL: i32 = 30;
const SEARCH_W: i32 = 250;

/// What a card says: its picture, its name, and how many or from when.
struct Card {
    picture: gtk4::Widget,
    name: String,
    small: String,
}

impl Finder {
    /// The folder above, the way, Icons or List, the search, and the cross.
    pub(super) fn draw_choose(self: &Rc<Self>) {
        let t = self.ctx.texts.clone();
        let s = self.state.borrow().clone();
        let (left, right) = (&self.tools.left, &self.tools.right);
        sheet::empty(left);
        sheet::empty(right);
        left.set_hexpand(true);
        let field = &self.tools.field;
        field.set_hexpand(false);
        field.set_width_request(style::px(SEARCH_W));

        let up = tool("left", None, &t.t("files3.choose.up"));
        up.set_sensitive(s.above().is_some());
        self.on_click(&up, |me, _| me.go_above());
        left.append(&up);
        left.append(&self.crumbs(&s));
        left.append(&gap());
        let looks = segment(false);
        for (l, icon, key) in [
            (Look::Icons, "icons", "files3.icons"),
            (Look::List, "list", "files3.list"),
        ] {
            let b = part(icon, &t.t(key), false, s.look == l);
            self.on_click(&b, move |me, _| me.look_as(l));
            looks.append(&b);
        }
        left.append(&looks);
        self.draw_search(&s);
        let close = tool("close", None, &t.t("files3.sort.close"));
        self.on_click(&close, |me, _| me.tell(Out::Close));
        right.append(&close);
    }

    /// Up, as far as all photos.
    pub(super) fn go_above(self: &Rc<Self>) {
        let above = self.state.borrow().above();
        match above {
            Some(Step::Everything) => self.visit(ALL),
            Some(Step::Up(n)) => {
                let path = self.state.borrow().path[..n].to_vec();
                self.open_path(path);
            }
            None => {}
        }
    }

    fn card(self: &Rc<Self>, item: usize, icons: bool) -> Card {
        let t = &self.ctx.texts;
        match self.item_at(0, item) {
            Item::Folder(n) => {
                let d = self.folder_at(0, n).unwrap_or_default();
                let size = if icons { FOLDER } else { FOLDER_SMALL };
                Card {
                    picture: signs::folder(size).upcast(),
                    small: if d.name.is_empty() {
                        String::new()
                    } else {
                        self.source().count(t, d.files)
                    },
                    name: d.name,
                }
            }
            Item::File(n) => {
                let f = self.file_of(0, n);
                let (w, h) = if icons { PICTURE } else { SMALL };
                Card {
                    picture: self.thumb(f.as_ref(), style::px(w), style::px(h), true),
                    small: f.as_ref().map(|f| f.day.clone()).unwrap_or_default(),
                    name: f.map(|f| f.name).unwrap_or_default(),
                }
            }
        }
    }

    /// A folder or photo as a card.
    pub(super) fn choose_icon(self: &Rc<Self>, item: usize) -> gtk4::Widget {
        let c = self.card(item, true);
        let b = column_box(3, &["fi-card-in"]);
        let place = gtk4::CenterBox::builder()
            .height_request(style::px(PICTURE.1))
            .center_widget(&c.picture)
            .build();
        b.append(&place);
        for (words, class) in [(&c.name, "fi-card-name"), (&c.small, "fi-small")] {
            let l = line(words, &[class]);
            l.set_halign(gtk4::Align::Center);
            b.append(&l);
        }
        let o = gtk4::Overlay::builder()
            .child(&b)
            .css_classes(["fi-item", "fi-card"])
            .valign(gtk4::Align::Start)
            .build();
        o.add_overlay(&tick(&[]));
        self.name_it(o.upcast_ref(), 0, item, Some(&c.name));
        o.upcast()
    }

    /// The same as a line.
    pub(super) fn choose_line(self: &Rc<Self>, item: usize) -> gtk4::Widget {
        let c = self.card(item, false);
        let b = row_box(12, &["fi-item", "fi-card", "line"]);
        let mark = tick(&[]);
        mark.set_valign(gtk4::Align::Center);
        b.append(&mark);
        let place = gtk4::CenterBox::builder()
            .width_request(style::px(44))
            .center_widget(&c.picture)
            .build();
        b.append(&place);
        let name = line(&c.name, &["fi-card-name"]);
        name.set_hexpand(true);
        b.append(&name);
        b.append(&line(&c.small, &["fi-small"]));
        self.name_it(b.upcast_ref(), 0, item, Some(&c.name));
        b.upcast()
    }

    /// The words of a photo's place are in the search field at once.
    pub fn grab_search(&self) {
        self.tools.search.grab_focus();
    }

    /// The window's own foot stands under the photos, beside the places.
    pub fn add_foot(&self, w: &impl IsA<gtk4::Widget>) {
        self.mid.append(w);
    }
}

/// The sign of an empty page, where it has one.
pub(super) fn empty_sign(icon: &str) -> Option<gtk4::Image> {
    (!icon.is_empty()).then(|| {
        let i = sign(icon, 46);
        i.set_halign(gtk4::Align::Center);
        i
    })
}
