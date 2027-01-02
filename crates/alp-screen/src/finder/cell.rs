// SPDX-License-Identifier: AGPL-3.0-or-later
//! How a file or a folder looks in the finder: a picture of the gallery, an
//! icon, a line of the list and of a column; and the marks on them.

use std::ops::Range;
use std::rc::Rc;

use alp_screen::files_view::FileType;
use alp_screen::finder_view::pick::Part;
use alp_screen::finder_view::rows::{Head, ICON_GAP, Item, Row, Tile};
use alp_screen::finder_view::{self, File, Folder, Look, View, size};
use gtk4::gdk;
use gtk4::prelude::*;
use serde_json::json;

use super::signs::{self, sign};
use super::{Finder, sheet, small};
use crate::style;

/// An icon of a folder or file, to its picture: what the demo's drawings
/// have.
const ICON_SHAPE: f64 = 200.0 / 140.0;

pub fn row_box(space: i32, classes: &[&str]) -> gtk4::Box {
    gtk4::Box::builder()
        .spacing(style::px(space))
        .css_classes(classes.to_vec())
        .build()
}

pub fn column_box(space: i32, classes: &[&str]) -> gtk4::Box {
    let b = row_box(space, classes);
    b.set_orientation(gtk4::Orientation::Vertical);
    b
}

/// One line of plain text that never makes its place wider.
/// `inside` in `width` pixels, whatever is in it: what stands beside the
/// files never moves them.
pub fn in_width(inside: &impl IsA<gtk4::Widget>, width: i32) -> gtk4::Overlay {
    let room = gtk4::Box::builder().width_request(style::px(width)).build();
    let o = gtk4::Overlay::builder().child(&room).build();
    o.set_hexpand(false);
    o.add_overlay(inside);
    o
}

pub fn line(words: &str, classes: &[&str]) -> gtk4::Label {
    gtk4::Label::builder()
        .label(words)
        .css_classes(classes.to_vec())
        .xalign(0.0)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .build()
}

/// The round mark on a file or folder: a tick, or a line when only some of it
/// is chosen.
pub fn tick(classes: &[&str]) -> gtk4::Widget {
    let o = gtk4::Overlay::builder()
        .css_classes(["fi-tk"])
        .halign(gtk4::Align::Start)
        .valign(gtk4::Align::Start)
        .build();
    for c in classes {
        o.add_css_class(c);
    }
    let check = sign("check", 13);
    check.add_css_class("fi-check");
    o.set_child(Some(&check));
    let dash = gtk4::Box::builder()
        .css_classes(["fi-dash"])
        .halign(gtk4::Align::Center)
        .valign(gtk4::Align::Center)
        .build();
    o.add_overlay(&dash);
    o.upcast()
}

/// The mark of a file that is in the Archive.
fn in_archive(words: &str, classes: &[&str], px: i32) -> gtk4::Widget {
    let b = gtk4::Box::builder()
        .css_classes(classes.to_vec())
        .tooltip_text(words)
        .valign(gtk4::Align::Center)
        .build();
    b.append(&sign("archive", px));
    b.upcast()
}

pub fn icon_of(kind: FileType) -> &'static str {
    match kind {
        FileType::Photo => "picture",
        FileType::Video => "video",
        FileType::Document => "document",
        FileType::Other => "all",
    }
}

impl Finder {
    /// The picture of a file in a box of `w` by `h`: its sign at once, the
    /// picture when it comes.
    pub(super) fn thumb(&self, f: Option<&File>, w: i32, h: i32, fill: bool) -> gtk4::Widget {
        let frame = gtk4::Overlay::builder()
            .width_request(w)
            .height_request(h)
            .css_classes(["fi-th"])
            .overflow(gtk4::Overflow::Hidden)
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::Center)
            .build();
        let Some(f) = f else {
            return frame.upcast();
        };
        let mark = sign(icon_of(f.kind), 24);
        mark.set_pixel_size((h * 2 / 5).clamp(style::px(12), style::px(44)));
        mark.add_css_class("fi-kind");
        frame.set_child(Some(&mark));
        // Inside the Secret folder no small pictures are asked for.
        if !f.picture() || self.source().secret() {
            return frame.upcast();
        }
        let disk = self.disk();
        let key = match &disk {
            Some(_) => json!({"path": f.key["at"]}),
            None => f.small_key(),
        };
        // Sharp for a picture that fills the box with its other side.
        let px = w.max(h) * 4 / 3 * self.ctx.stack.scale_factor();
        let px = (px + 63) / 64 * 64;
        let video = f.kind == FileType::Video && h >= style::px(60);
        small::show(&self.ctx, disk.as_deref(), &key, px, &frame, {
            let (frame, mark) = (frame.downgrade(), mark.clone());
            move |t: &gdk::Texture| {
                let Some(frame) = frame.upgrade() else { return };
                let p = gtk4::Picture::for_paintable(t);
                p.set_content_fit(if fill {
                    gtk4::ContentFit::Cover
                } else {
                    gtk4::ContentFit::Contain
                });
                p.add_css_class("fi-picture");
                p.set_accessible_role(gtk4::AccessibleRole::Presentation);
                // Over the sign, so the box keeps its size when it comes.
                mark.set_opacity(0.0);
                frame.add_css_class("fi-has");
                frame.add_overlay(&p);
                if video {
                    let play = gtk4::Box::builder()
                        .css_classes(["fi-play"])
                        .halign(gtk4::Align::Center)
                        .valign(gtk4::Align::Center)
                        .build();
                    play.append(&gtk4::Image::from_icon_name(
                        "media-playback-start-symbolic",
                    ));
                    frame.add_overlay(&play);
                }
            }
        });
        frame.upcast()
    }

    /// The coloured points of a file's tags.
    fn points(&self, f: &File) -> Option<gtk4::Widget> {
        let menu = self.menu.borrow();
        let b = row_box(3, &["fi-points"]);
        for t in &f.tags {
            if let Some(c) = menu.colour(&format!("tag:{t}")) {
                b.append(&super::side::point(c, 9));
            }
        }
        b.first_child()?;
        b.set_tooltip_text(Some(&f.tags.join(", ")));
        b.set_valign(gtk4::Align::Center);
        Some(b.upcast())
    }

    /// How long ago a file in the recycle bin was deleted.
    fn age(&self, f: &File, classes: &[&str]) -> Option<gtk4::Label> {
        let (words, soon) = finder_view::deleted(&self.ctx.texts, f.days_left?);
        let l = line(&words, classes);
        if soon {
            l.add_css_class("fi-soon");
        }
        Some(l)
    }

    /// The widget of a row; `at`: its column, 0 where there are none.
    pub(super) fn draw_row(self: &Rc<Self>, at: usize, row: &Row) -> gtk4::Widget {
        match row {
            Row::Month(days) => self.month_head(days.clone()).upcast(),
            Row::Days(heads) => self.day_heads(heads),
            Row::Tiles { tiles, last } => self.tiles(tiles, *last),
            Row::Icons(r) => self.icons(r.clone()),
            Row::Line(n) if self.chooser() => self.choose_line(*n),
            Row::Line(n) if self.state.borrow().columns() => self.column_line(at, *n),
            Row::Line(n) => self.list_line(*n),
            Row::Rest(n) => self.rest(*n),
        }
    }

    /// "3 files without a picture · Show in Folders".
    pub(super) fn rest(self: &Rc<Self>, n: u64) -> gtk4::Widget {
        let b = gtk4::Button::builder()
            .label(finder_view::many(&self.ctx.texts, "files3.rest", n))
            .css_classes(["fi-rest", "tile-btn"])
            .halign(gtk4::Align::Center)
            .build();
        let w = Rc::downgrade(self);
        b.connect_clicked(move |_| {
            if let Some(me) = w.upgrade() {
                {
                    let mut s = me.state.borrow_mut();
                    (s.view, s.look) = (View::Folders, Look::List);
                }
                me.load();
            }
        });
        b.upcast()
    }

    /// A day's or month's name; a press chooses all of it.
    fn head(self: &Rc<Self>, days: Range<usize>, words: &str, month: bool) -> gtk4::Button {
        let inner = row_box(8, &[]);
        let mark = tick(&["fi-of-day"]);
        mark.set_valign(gtk4::Align::Center);
        inner.append(&mark);
        inner.append(&line(words, &[]));
        let b = gtk4::Button::builder()
            .child(&inner)
            .halign(gtk4::Align::Start)
            .css_classes([if month { "fi-month" } else { "fi-day" }, "tile-btn"])
            .focus_on_click(false)
            .build();
        b.set_widget_name(&format!("{}{}", if month { 'm' } else { 'd' }, days.start));
        let none = (self.front()).is_some_and(|l| {
            (l.list.borrow().days.get(days.start)).is_some_and(|d| d.0.is_empty())
        });
        let key = match month {
            _ if none => "files3.select.group",
            true => "files3.select.month",
            false => "files3.select.day",
        };
        b.set_tooltip_text(Some(&self.ctx.t(key)));
        let w = Rc::downgrade(self);
        b.connect_clicked(move |_| {
            if let Some(me) = w.upgrade() {
                me.pick_days(days.start, month);
            }
        });
        self.dress_days(b.upcast_ref(), month);
        b
    }

    pub(super) fn month_head(self: &Rc<Self>, days: Range<usize>) -> gtk4::Button {
        let day = (self.front())
            .and_then(|l| l.list.borrow().days.get(days.start).map(|d| d.0.clone()))
            .unwrap_or_default();
        self.head(days, &finder_view::month(&self.ctx.texts, &day), true)
    }

    fn day_heads(self: &Rc<Self>, heads: &[Head]) -> gtk4::Widget {
        let b = gtk4::Fixed::new();
        let days = self.front();
        for h in heads {
            let day = (days.as_ref())
                .and_then(|l| l.list.borrow().days.get(h.day).map(|d| d.0.clone()))
                .unwrap_or_default();
            let head = self.head(
                h.day..h.day + 1,
                &finder_view::short_day(&self.ctx.texts, &day),
                false,
            );
            head.set_size_request(h.w, -1);
            b.put(&head, f64::from(h.x), 0.0);
        }
        b.upcast()
    }

    fn tiles(self: &Rc<Self>, tiles: &[Tile], last: bool) -> gtk4::Widget {
        let b = gtk4::Fixed::new();
        b.set_margin_bottom(style::px(if last { 10 } else { 4 }));
        let h = style::px(self.state.borrow().size);
        for t in tiles {
            b.put(&self.tile(t.item, t.w, h), f64::from(t.x), 0.0);
        }
        b.upcast()
    }

    /// A picture of the gallery.
    fn tile(self: &Rc<Self>, item: usize, w: i32, h: i32) -> gtk4::Widget {
        let f = self.file_at(0, item);
        let o = gtk4::Overlay::builder()
            .child(&self.thumb(f.as_ref(), w, h, true))
            .css_classes(["fi-item", "fi-gt"])
            .overflow(gtk4::Overflow::Hidden)
            .width_request(w)
            .height_request(h)
            .build();
        o.add_overlay(&tick(&[]));
        if let Some(f) = &f {
            self.badges(&o, f);
            if let Some(l) = self.age(f, &["fi-age"]) {
                l.set_halign(gtk4::Align::Start);
                l.set_valign(gtk4::Align::End);
                o.add_overlay(&l);
            }
            if let Some(p) = self.points(f) {
                let b = row_box(0, &["fi-points-box"]);
                b.append(&p);
                b.set_halign(gtk4::Align::End);
                b.set_valign(gtk4::Align::End);
                o.add_overlay(&b);
            }
        }
        self.name_it(o.upcast_ref(), 0, item, f.as_ref().map(|f| f.name.as_str()));
        o.upcast()
    }

    /// The star and the Archive's box over a picture.
    fn badges(&self, o: &gtk4::Overlay, f: &File) {
        if f.archived {
            let b = in_archive(&self.ctx.t("files3.archive.in"), &["fi-ar"], 13);
            b.set_halign(gtk4::Align::Start);
            b.set_valign(gtk4::Align::End);
            o.add_overlay(&b);
        }
        if f.favourite {
            let s = signs::star(13);
            s.add_css_class("fi-star");
            s.set_halign(gtk4::Align::End);
            s.set_valign(gtk4::Align::End);
            o.add_overlay(&s);
        }
    }

    /// What every item's widget needs: its number, its name for a screen
    /// reader and its marks.
    pub(super) fn name_it(&self, w: &gtk4::Widget, at: usize, item: usize, name: Option<&str>) {
        w.set_widget_name(&sheet::name_of(item));
        if let Some(n) = name {
            w.set_tooltip_text(Some(n));
        }
        self.dress(at, item, w);
    }

    fn icons(self: &Rc<Self>, r: Range<usize>) -> gtk4::Widget {
        let b = gtk4::Box::builder()
            .spacing(style::px(ICON_GAP))
            .homogeneous(true)
            .margin_bottom(style::px(14))
            .build();
        let columns = self.columns_of_icons();
        for n in r.clone() {
            b.append(&if self.chooser() {
                self.choose_icon(n)
            } else {
                self.icon(n)
            });
        }
        for _ in r.len()..columns {
            b.append(&gtk4::Box::new(gtk4::Orientation::Vertical, 0));
        }
        b.upcast()
    }

    /// A folder or file as an icon with its name.
    fn icon(self: &Rc<Self>, item: usize) -> gtk4::Widget {
        let t = &self.ctx.texts;
        let w = self.icon_width();
        let high = w * 64 / 100;
        let pc = gtk4::Overlay::builder()
            .height_request(high)
            .css_classes(["fi-pc"])
            .build();
        let b = column_box(4, &["fi-ii"]);
        b.append(&pc);
        let words = row_box(5, &["fi-name"]);
        words.set_halign(gtk4::Align::Center);
        let name = gtk4::Label::builder()
            .wrap(true)
            .wrap_mode(gtk4::pango::WrapMode::WordChar)
            .lines(2)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .justify(gtk4::Justification::Center)
            .build();
        let small = match self.item_at(0, item) {
            Item::Folder(n) => {
                let d = self.folder_at(0, n).unwrap_or_default();
                let p = signs::folder(self.state.borrow().size * 6 / 10);
                p.set_valign(gtk4::Align::End);
                pc.set_child(Some(&p));
                name.set_label(&d.name);
                (!d.name.is_empty()).then(|| line(&self.source().count(t, d.files), &[]))
            }
            Item::File(n) => {
                let f = self.file_of(0, n);
                let wide = (f64::from(high) * ICON_SHAPE).round() as i32;
                let th = self.thumb(f.as_ref(), wide, high, false);
                th.set_valign(gtk4::Align::End);
                let over = gtk4::Overlay::builder()
                    .child(&th)
                    .halign(gtk4::Align::Center)
                    .valign(gtk4::Align::End)
                    .build();
                pc.set_child(Some(&over));
                if let Some(f) = &f {
                    self.badges(&over, f);
                    if let Some(p) = self.points(f) {
                        words.append(&p);
                    }
                    name.set_label(&f.name);
                }
                f.as_ref().and_then(|f| self.age(f, &[]))
            }
        };
        words.append(&name);
        b.append(&words);
        if let Some(l) = small {
            l.add_css_class("fi-small");
            l.set_halign(gtk4::Align::Center);
            b.append(&l);
        }
        let o = gtk4::Overlay::builder()
            .child(&b)
            .css_classes(["fi-item", "fi-icon"])
            .valign(gtk4::Align::Start)
            .build();
        o.add_overlay(&tick(&[]));
        let label = name.label();
        self.name_it(
            o.upcast_ref(),
            0,
            item,
            (!label.is_empty()).then_some(&label),
        );
        o.upcast()
    }

    /// A line of the list: tick, name, day, kind, size.
    fn list_line(self: &Rc<Self>, item: usize) -> gtk4::Widget {
        let t = &self.ctx.texts;
        let b = row_box(10, &["fi-item", "fi-lr"]);
        if item.is_multiple_of(2) {
            b.add_css_class("fi-odd");
        }
        let mark = tick(&["fi-in-line"]);
        mark.set_valign(gtk4::Align::Center);
        b.append(&mark);
        let name = row_box(9, &["fi-ln"]);
        name.set_hexpand(true);
        let (title, day, kind, bytes) = match self.item_at(0, item) {
            Item::Folder(n) => {
                let d: Folder = self.folder_at(0, n).unwrap_or_default();
                name.append(&signs::folder(26));
                (
                    d.name.clone(),
                    if d.day.is_empty() {
                        line("", &[])
                    } else {
                        line(&finder_view::day(t, &d.day), &[])
                    },
                    t.t("files3.kind.folder"),
                    if d.files > 0 {
                        size(d.bytes)
                    } else {
                        String::new()
                    },
                )
            }
            Item::File(n) => {
                let f = self.file_of(0, n);
                let th = self.thumb(f.as_ref(), style::px(36), style::px(26), true);
                name.append(&th);
                let Some(f) = f else {
                    b.append(&name);
                    self.name_it(b.upcast_ref(), 0, item, None);
                    return b.upcast();
                };
                if let Some(p) = self.points(&f) {
                    name.append(&p);
                }
                let day = self
                    .age(&f, &[])
                    .unwrap_or_else(|| line(&finder_view::day(t, &f.day), &[]));
                (f.name.clone(), day, t.t(f.kind_key()), size(f.bytes))
            }
        };
        let l = line(&title, &["fi-file"]);
        name.append(&l);
        if let Item::File(n) = self.item_at(0, item)
            && let Some(f) = self.file_of(0, n)
        {
            if f.archived {
                name.append(&in_archive(&t.t("files3.archive.in"), &["fi-ar-in"], 13));
            }
            if f.favourite {
                let s = signs::star(12);
                s.add_css_class("fi-star-in");
                name.append(&s);
            }
        }
        b.append(&name);
        for (l, w) in [
            (day, super::DAY_W),
            (line(&kind, &[]), super::KIND_W),
            (line(&bytes, &[]), super::SIZE_W),
        ] {
            l.set_width_request(style::px(w));
            l.add_css_class("fi-fact");
            b.append(&l);
        }
        self.name_it(b.upcast_ref(), 0, item, Some(&title));
        b.upcast()
    }

    /// A line of a column.
    fn column_line(self: &Rc<Self>, at: usize, item: usize) -> gtk4::Widget {
        let b = row_box(8, &["fi-item", "fi-cr"]);
        let (name, folder) = match self.item_at(at, item) {
            Item::Folder(n) => {
                let d = self.folder_at(at, n).unwrap_or_default();
                b.append(&signs::folder(20));
                (d.name, true)
            }
            Item::File(n) => {
                let f = self.file_of(at, n);
                b.append(&self.thumb(f.as_ref(), style::px(26), style::px(19), true));
                if let Some(p) = f.as_ref().and_then(|f| self.points(f)) {
                    b.append(&p);
                }
                (f.map(|f| f.name).unwrap_or_default(), false)
            }
        };
        let l = line(&name, &["fi-file"]);
        l.set_hexpand(true);
        b.append(&l);
        let mark = tick(&["fi-in-line"]);
        mark.set_valign(gtk4::Align::Center);
        b.append(&mark);
        if folder {
            b.append(&sign("right", 13));
        }
        self.name_it(b.upcast_ref(), at, item, Some(&name));
        b.upcast()
    }

    /// The marks on an item: chosen, partly chosen, and the one a click
    /// marked.
    pub(super) fn dress(&self, at: usize, item: usize, w: &gtk4::Widget) {
        let part = self.part_of(at, item);
        let marked = self.is_marked(at, item);
        let cart = self.source().cart();
        let picking = self.picking.get();
        let open = self.is_open(at, item);
        let sel = part == Part::All && (cart || picking) || marked && !cart && !picking;
        for (class, on) in [
            ("sel", sel),
            ("prt", part == Part::Some && (cart || picking)),
            ("mk", marked && cart),
            ("cur", picking && self.cursor.get() == Some((at, item))),
            ("op", open),
            ("kc", open && self.cursor.get() == Some((at, item))),
        ] {
            if on {
                w.add_css_class(class);
            } else {
                w.remove_css_class(class);
            }
        }
        w.update_state(&[gtk4::accessible::State::Selected(Some(sel))]);
    }

    /// The marks on the names of days and months.
    pub(super) fn dress_days(&self, w: &gtk4::Widget, month: bool) {
        let n = w.widget_name();
        let Some(start) = n.get(1..).and_then(|n| n.parse::<usize>().ok()) else {
            return;
        };
        let part = self.part_of_days(start, month);
        // Room for the tick only while something is chosen.
        if let Some(mark) = w.first_child().and_then(|b| b.first_child()) {
            mark.set_visible(self.picking.get() || part != Part::None);
        }
        for (class, on) in [("sel", part == Part::All), ("prt", part == Part::Some)] {
            if on {
                w.add_css_class(class);
            } else {
                w.remove_css_class(class);
            }
        }
    }

    /// The big picture of the information beside the files.
    pub(super) fn large(&self, f: &File, w: i32) -> gtk4::Widget {
        self.thumb(Some(f), w, w * 2 / 3, false)
    }
}
