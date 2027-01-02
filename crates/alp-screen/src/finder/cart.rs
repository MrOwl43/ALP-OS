// SPDX-License-Identifier: AGPL-3.0-or-later
//! The list beside Import and Export: everything that is ticked, a whole
//! folder in one line, and in Export the disk it goes to.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use alp_screen::finder_view::pick::Line;
use alp_screen::finder_view::{ALL, Source, View, many};
use gtk4::prelude::*;
use gtk4::{gdk, glib};

use super::cell::{column_box, line, row_box};
use super::signs::{self, sign};
use super::{Disk, Finder, Out, sheet};
use crate::style;

/// How long "Hold to deselect everything" is held.
const HELD: Duration = Duration::from_secs(3);

/// A button that works only when it is held, with the mouse or the keys; it
/// fills up meanwhile.
fn hold_button(words: &str, tip: &str, done: impl Fn() + 'static) -> gtk4::Button {
    let fill = gtk4::Box::builder()
        .css_classes(["fi-hold-fill"])
        .halign(gtk4::Align::Start)
        .width_request(0)
        .build();
    let over = gtk4::Overlay::builder().child(&fill).build();
    over.add_overlay(&gtk4::Label::new(Some(words)));
    let b = gtk4::Button::builder()
        .child(&over)
        .tooltip_text(tip)
        .css_classes(["fi-hold", "tile-btn"])
        .overflow(gtk4::Overflow::Hidden)
        .build();
    let since: Rc<Cell<Option<Instant>>> = Rc::default();
    let done = Rc::new(done);
    let start = {
        let (since, b, fill) = (since.clone(), b.downgrade(), fill.downgrade());
        Rc::new(move || {
            let Some(b) = b.upgrade().filter(|_| since.get().is_none()) else {
                return;
            };
            since.set(Some(Instant::now()));
            b.add_css_class("held");
            let (since, fill, done) = (since.clone(), fill.clone(), done.clone());
            b.add_tick_callback(move |b, _| {
                let Some(f) = fill.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                let part = since
                    .get()
                    .map(|s| s.elapsed().as_secs_f64() / HELD.as_secs_f64());
                let Some(part) = part.filter(|p| *p < 1.0) else {
                    f.set_width_request(0);
                    b.remove_css_class("held");
                    if since.take().is_some() {
                        // Not in the middle of a frame: the button goes.
                        let done = done.clone();
                        glib::idle_add_local_once(move || done());
                    }
                    return glib::ControlFlow::Break;
                };
                f.set_width_request((f64::from(b.width()) * part) as i32);
                glib::ControlFlow::Continue
            });
        })
    };
    let g = gtk4::GestureClick::builder()
        .propagation_phase(gtk4::PropagationPhase::Capture)
        .build();
    let s = start.clone();
    g.connect_pressed(move |_, _, _, _| s());
    let s = since.clone();
    g.connect_released(move |_, _, _, _| s.set(None));
    let s = since.clone();
    g.connect_cancel(move |_, _| s.set(None));
    b.add_controller(g);
    let k = gtk4::EventControllerKey::new();
    let is = |k: gdk::Key| matches!(k, gdk::Key::space | gdk::Key::Return | gdk::Key::KP_Enter);
    k.connect_key_pressed(move |_, k, _, _| {
        if is(k) {
            start();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    k.connect_key_released(move |_, k, _, _| {
        if is(k) {
            since.set(None);
        }
    });
    b.add_controller(k);
    b
}

/// A disk as every screen draws it.
fn picture(d: &Disk, size: i32) -> gtk4::Image {
    if d.phone {
        return sign("phone", size);
    }
    style::glyph(d.drive.icon(), style::Tone::Blue, size)
}

impl Finder {
    pub(super) fn draw_cart(self: &Rc<Self>) {
        let t = self.ctx.texts.clone();
        let (b, low) = (self.pane.inner.clone(), self.pane.low.clone());
        sheet::empty(&b);
        sheet::empty(&low);
        let total = self.picked_total();
        let head = row_box(8, &["fi-cart-head"]);
        let words = line(&t.t("files3.cart"), &["fi-cart-title"]);
        words.set_hexpand(true);
        head.append(&words);
        if total.files > 0 {
            head.append(&line(&total.words(&t), &["fi-cart-sum"]));
        }
        b.append(&head);
        if self.none_picked() {
            b.append(&self.no_ticks());
        } else {
            self.draw_lines(&b);
            low.append(&self.hold_to_clear());
        }
        if self.source() != Source::Import {
            self.draw_targets(&low);
        }
    }

    /// "Hold to deselect everything".
    pub(super) fn hold_to_clear(self: &Rc<Self>) -> gtk4::Button {
        let (w, t) = (Rc::downgrade(self), &self.ctx.texts);
        hold_button(
            &t.t("files3.cart.hold"),
            &t.t("files3.cart.hold.tip"),
            move || {
                if let Some(me) = w.upgrade() {
                    me.pick_nothing();
                }
            },
        )
    }

    fn no_ticks(&self) -> gtk4::Box {
        let t = &self.ctx.texts;
        let b = column_box(6, &["fi-cart-none"]);
        b.set_vexpand(true);
        b.set_valign(gtk4::Align::Center);
        let i = sign("check", 30);
        i.set_halign(gtk4::Align::Center);
        b.append(&i);
        b.append(&style::text(
            &t.t("files3.cart.none"),
            &["fi-cart-none-title"],
            true,
        ));
        b.append(&style::text(&t.t("files3.cart.none.sub"), &[], true));
        b
    }

    /// The ticked folders and files; of more than one disk each under its
    /// name.
    fn draw_lines(self: &Rc<Self>, to: &gtk4::Box) {
        let counts = self.counts.borrow();
        let disks: Vec<(String, Option<Disk>)> = if self.source() == Source::Import {
            (self.disks.borrow().iter())
                .map(|d| (d.id.clone(), Some(d.clone())))
                .collect()
        } else {
            vec![(String::new(), None)]
        };
        let named = counts.values().filter(|c| c.total.files > 0).count() > 1;
        for (id, disk) in disks {
            let Some(c) = counts.get(&id).filter(|c| c.total.files > 0) else {
                continue;
            };
            if let Some(d) = disk.filter(|_| named) {
                let h = row_box(7, &["fi-cart-disk"]);
                h.append(&picture(&d, 15));
                h.append(&line(&d.name, &[]));
                to.append(&h);
            }
            for l in &c.lines {
                to.append(&self.cart_line(&id, l));
            }
            if c.more > 0 {
                to.append(&line(
                    &many(&self.ctx.texts, "files3.cart.rest", c.more),
                    &["fi-cart-more"],
                ));
            }
        }
    }

    fn cart_line(self: &Rc<Self>, disk: &str, l: &Line) -> gtk4::Box {
        let t = &self.ctx.texts;
        let row = row_box(0, &["fi-cart-line"]);
        let inner = row_box(9, &[]);
        // A file of another disk has no small picture while that disk is not
        // the one that was read last.
        let here = disk == self.cart_key();
        let picture: gtk4::Widget = match &l.file {
            Some(f) => self.thumb(here.then_some(f), style::px(36), style::px(26), true),
            None => signs::folder(26).upcast(),
        };
        picture.set_size_request(style::px(36), style::px(26));
        inner.append(&picture);
        let words = column_box(0, &[]);
        words.set_hexpand(true);
        let name = l.name(t);
        words.append(&line(&name, &["fi-cart-name"]));
        words.append(&line(&l.sub(t), &["fi-small"]));
        inner.append(&words);
        let go = gtk4::Button::builder()
            .child(&inner)
            .tooltip_text(l.way(t))
            .css_classes(["tile-btn"])
            .hexpand(true)
            .build();
        let (w, l2, d) = (Rc::downgrade(self), l.clone(), disk.to_string());
        go.connect_clicked(move |_| {
            if let Some(me) = w.upgrade() {
                me.show_line(&d, &l2);
            }
        });
        row.append(&go);
        let x = gtk4::Button::builder()
            .child(&sign("close", 15))
            .css_classes(["fi-cart-x", "tile-btn"])
            .valign(gtk4::Align::Center)
            .build();
        style::name(&x, &t.fill("files3.cart.remove", &[("name", &name)]));
        let (w, l2, d) = (Rc::downgrade(self), l.clone(), disk.to_string());
        x.connect_clicked(move |_| {
            if let Some(me) = w.upgrade() {
                me.untick(&d, &l2);
            }
        });
        row.append(&x);
        row
    }

    /// Opens the folder a line of the list stands in, with it marked.
    fn show_line(self: &Rc<Self>, disk: &str, l: &Line) {
        let mut path = l.folder.clone();
        let what = match &l.file {
            Some(f) => Some(f.id.clone()),
            None => path.pop(),
        };
        if self.source() == Source::Import && disk != self.cart_key() {
            return self.tell(Out::Disk(disk.into()));
        }
        {
            let mut s = self.state.borrow_mut();
            let place = if s.source == Source::Import {
                s.place.clone()
            } else {
                ALL.into()
            };
            s.visit(&place);
            s.path = path;
            s.view = View::Folders;
        }
        self.unmark();
        self.seek.replace(what);
        self.load();
    }

    /// The disk an export goes to.
    pub fn target(&self) -> Option<Disk> {
        let id = self.target.borrow().clone()?;
        self.disks.borrow().iter().find(|d| d.id == id).cloned()
    }

    /// The ticked files fit on it.
    pub fn fits(&self) -> bool {
        self.target()
            .is_some_and(|d| d.free.is_none_or(|f| self.picked_total().bytes <= f))
    }

    fn draw_targets(self: &Rc<Self>, to: &gtk4::Box) {
        let t = &self.ctx.texts;
        let b = column_box(0, &["fi-targets"]);
        let head = row_box(6, &[]);
        head.append(&line(&t.t("export3.to"), &["fi-sg"]));
        let help = self.help.borrow();
        if !help.is_empty() {
            head.append(&style::Help::new(&help, &t.t("export3.help")).button);
        }
        b.append(&head);
        let disks = self.disks.borrow().clone();
        if disks.is_empty() {
            let n = row_box(9, &["fi-no-disk"]);
            n.append(&sign("usb", 20));
            n.append(&line(&t.t("export3.connect"), &[]));
            b.append(&n);
        }
        let now = self.target.borrow().clone();
        let mut first: Option<gtk4::ToggleButton> = None;
        for d in disks {
            let inner = row_box(10, &[]);
            inner.append(&picture(&d, 20));
            let words = column_box(0, &[]);
            words.set_hexpand(true);
            words.append(&line(&d.name, &["fi-cart-name"]));
            words.append(&line(&d.sub, &["fi-small"]));
            inner.append(&words);
            inner.append(
                &gtk4::Box::builder()
                    .css_classes(["fi-radio"])
                    .valign(gtk4::Align::Center)
                    .build(),
            );
            let x = gtk4::ToggleButton::builder()
                .child(&inner)
                .active(now.as_deref() == Some(&d.id))
                .css_classes(["fi-target", "tile-btn"])
                .build();
            x.set_group(first.as_ref());
            first.get_or_insert_with(|| x.clone());
            let w = Rc::downgrade(self);
            x.connect_clicked(move |_| {
                if let Some(me) = w.upgrade() {
                    me.target.replace(Some(d.id.clone()));
                    me.draw_pane();
                    me.tell(Out::Cart);
                }
            });
            b.append(&x);
        }
        if self.target().is_some() && !self.fits() {
            b.append(&style::text(
                &t.t("export3.full"),
                &["fi-red", "fi-full"],
                false,
            ));
        }
        to.append(&b);
    }

    /// Import: the disks that are connected, with how much is ticked on each.
    pub(super) fn draw_disks(self: &Rc<Self>, to: &gtk4::Box) {
        let t = &self.ctx.texts;
        to.append(&line(&t.t("import3.connected"), &["fi-sg"]));
        let disks = self.disks.borrow();
        if disks.is_empty() {
            to.append(&style::text(&t.t("import3.none_here"), &["fi-none"], true));
        }
        let here = self.state.borrow().place.clone();
        for d in disks.iter() {
            let inner = row_box(10, &[]);
            inner.append(&picture(d, 22));
            let words = column_box(0, &[]);
            words.set_hexpand(true);
            words.append(&line(&d.name, &["fi-cart-name"]));
            words.append(&line(&d.sub, &["fi-small"]));
            inner.append(&words);
            let n = (self.counts.borrow())
                .get(&d.id)
                .map_or(0, |c| c.total.files);
            if n > 0 {
                let l = gtk4::Label::builder()
                    .label(alp_screen::finder_view::number(n))
                    .css_classes(["fi-count"])
                    .valign(gtk4::Align::Center)
                    .build();
                let words = alp_screen::finder_view::files(t, n);
                l.set_tooltip_text(Some(&t.fill("files3.sort.selected", &[("what", &words)])));
                inner.append(&l);
            }
            let b = gtk4::Button::builder()
                .child(&inner)
                .tooltip_text(&d.name)
                .css_classes(["fi-sd", "tile-btn"])
                .build();
            if d.id == here {
                b.add_css_class("on");
            }
            let (w, id) = (Rc::downgrade(self), d.id.clone());
            b.connect_clicked(move |_| {
                if let Some(me) = w.upgrade() {
                    me.press_place(&id);
                }
            });
            self.side.add_place(&d.id, &b);
            to.append(&b);
        }
        for h in self.hints.borrow().iter() {
            to.append(&style::explained(h, &["fi-small", "fi-hint"], false));
        }
    }
}
