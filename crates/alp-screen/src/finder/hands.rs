// SPDX-License-Identifier: AGPL-3.0-or-later
//! The mouse, a finger and the keys (demo 0.70). One click marks a file, a
//! double click opens it on the whole screen, Space previews it; a folder
//! opens with one click. Ctrl, Shift, a long press, a frame drawn with the
//! mouse, or Select choose several.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use alp_screen::finder_view::menus::Act;
use alp_screen::finder_view::pick::Part;
use alp_screen::finder_view::rows::{Go, Item};
use alp_screen::finder_view::{Look, Source, View};
use gtk4::prelude::*;
use gtk4::{gdk, glib, graphene};

use super::sheet::{Hit, Sheet};
use super::{Finder, What};

/// A frame smaller than this is a click.
const FRAME: f64 = 6.0;

fn mods(c: &impl IsA<gtk4::EventController>) -> (bool, bool) {
    let m = c.current_event_state();
    (
        m.contains(gdk::ModifierType::CONTROL_MASK),
        m.contains(gdk::ModifierType::SHIFT_MASK),
    )
}

/// On something that has a press of its own.
fn on_button(s: &Sheet, x: f64, y: f64) -> bool {
    let mut w = s.scroll.pick(x, y, gtk4::PickFlags::DEFAULT);
    while let Some(x) = w {
        if x.is::<gtk4::Button>() || x.is::<gtk4::Scrollbar>() {
            return true;
        }
        w = x.parent();
    }
    false
}

/// The items a frame touches.
fn inside(s: &Sheet, r: &graphene::Rect) -> Vec<usize> {
    let mut v = Vec::new();
    s.each(&mut |item, w| {
        let b = w.compute_bounds(&s.scroll);
        if b.is_some_and(|b| b.intersection(r).is_some()) {
            v.push(item);
        }
    });
    v
}

impl Finder {
    pub(super) fn wire_hands(self: &Rc<Self>) {
        let k = gtk4::EventControllerKey::new();
        let w = Rc::downgrade(self);
        k.connect_key_pressed(move |_, key, _, m| {
            let done = w.upgrade().is_some_and(|me| me.key(key, m));
            if done {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        self.root.add_controller(k);
    }

    /// The hands on one list.
    pub(super) fn wire_sheet(self: &Rc<Self>, at: usize, s: &Rc<Sheet>) {
        // A long press already chose the file: its release is no click.
        let held = Rc::new(Cell::new(false));
        let click = gtk4::GestureClick::builder()
            .button(0)
            .propagation_phase(gtk4::PropagationPhase::Capture)
            .build();
        let (w, s2, h) = (Rc::downgrade(self), Rc::downgrade(s), held.clone());
        click.connect_pressed(move |g, _, x, y| {
            h.set(false);
            let (Some(me), Some(s)) = (w.upgrade(), s2.upgrade()) else {
                return;
            };
            if g.current_button() == gdk::BUTTON_SECONDARY {
                g.set_state(gtk4::EventSequenceState::Claimed);
                me.menu_at(at, &s, x, y);
            }
        });
        let (w, s2, h) = (Rc::downgrade(self), Rc::downgrade(s), held.clone());
        click.connect_released(move |g, n, x, y| {
            let (Some(me), Some(s)) = (w.upgrade(), s2.upgrade()) else {
                return;
            };
            if g.current_button() == gdk::BUTTON_PRIMARY && !h.take() && !on_button(&s, x, y) {
                me.click(at, s.hit(x, y), n, mods(g));
            }
        });
        s.scroll.add_controller(click);

        let long = gtk4::GestureLongPress::builder()
            .propagation_phase(gtk4::PropagationPhase::Capture)
            .build();
        let (w, s2) = (Rc::downgrade(self), Rc::downgrade(s));
        long.connect_pressed(move |g, x, y| {
            let (Some(me), Some(s)) = (w.upgrade(), s2.upgrade()) else {
                return;
            };
            let Some(hit) = s.hit(x, y) else { return };
            if me.picking.get() || me.chooser() || mods(g) != (false, false) {
                return;
            }
            held.set(true);
            if me.source().cart() {
                me.pick_mode(true);
            }
            if me.part_of(at, hit.item) != Part::All {
                me.pick_items(at, &[hit.item], true);
            }
        });
        s.scroll.add_controller(long);
        if !self.chooser() {
            self.wire_frame(at, s);
        }
    }

    /// A frame drawn with the mouse chooses what it touches.
    fn wire_frame(self: &Rc<Self>, at: usize, s: &Rc<Sheet>) {
        let band = self.band.clone();
        let from: Rc<Cell<Option<(f64, f64)>>> = Rc::default();
        let had: Rc<RefCell<Vec<usize>>> = Rc::default();
        let drag = gtk4::GestureDrag::new();
        let (f, s2, h) = (from.clone(), Rc::downgrade(s), had.clone());
        drag.connect_drag_begin(move |g, x, y| {
            let finger = g
                .current_event_device()
                .is_some_and(|d| d.source() == gdk::InputSource::Touchscreen);
            let free = s2
                .upgrade()
                .is_some_and(|s| !finger && s.hit(x, y).is_none() && !on_button(&s, x, y));
            f.set(free.then_some((x, y)));
            h.borrow_mut().clear();
            if !free {
                g.set_state(gtk4::EventSequenceState::Denied);
            }
        });
        let (w, s2, f, h, b) = (
            Rc::downgrade(self),
            Rc::downgrade(s),
            from.clone(),
            had.clone(),
            band.clone(),
        );
        drag.connect_drag_update(move |g, dx, dy| {
            let (Some(me), Some(s), Some((x, y))) = (w.upgrade(), s2.upgrade(), f.get()) else {
                return;
            };
            if dx.abs() + dy.abs() < FRAME {
                return;
            }
            g.set_state(gtk4::EventSequenceState::Claimed);
            let (x, y, wide, high) = (x.min(x + dx), y.min(y + dy), dx.abs(), dy.abs());
            let p = graphene::Point::new(x as f32, y as f32);
            if let Some(p) = s.scroll.compute_point(&me.root, &p) {
                b.set_margin_start(p.x().max(0.0) as i32);
                b.set_margin_top(p.y().max(0.0) as i32);
                b.set_size_request(wide as i32, high as i32);
                b.set_visible(true);
            }
            let r = graphene::Rect::new(x as f32, y as f32, wide as f32, high as f32);
            let now = inside(&s, &r);
            if *h.borrow() != now {
                h.replace(now.clone());
                // On the list beside Import only once the mouse lets go.
                if !me.source().cart() {
                    me.pick_items(at, &now, true);
                }
            }
        });
        let w = Rc::downgrade(self);
        drag.connect_drag_end(move |_, _, _| {
            band.set_visible(false);
            from.set(None);
            let items = had.take();
            if let Some(me) = w.upgrade().filter(|me| me.source().cart())
                && !items.is_empty()
            {
                me.pick_items(at, &items, false);
            }
        });
        s.scroll.add_controller(drag);
    }

    fn menu_at(self: &Rc<Self>, at: usize, s: &Sheet, x: f64, y: f64) {
        self.main.grab_focus();
        if self.chooser() {
            return;
        }
        let p = graphene::Point::new(x as f32, y as f32);
        let to = s
            .scroll
            .compute_point(&self.root, &p)
            .map_or((x, y), |p| (f64::from(p.x()), f64::from(p.y())));
        let Some(hit) = s.hit(x, y) else {
            return self.menu_of_page(to);
        };
        let ticked =
            !self.source().cart() && self.picking.get() && self.part_of(at, hit.item) == Part::All;
        if !ticked && !self.is_marked(at, hit.item) {
            if self.picking.get() && !self.source().cart() {
                // Another file than what is chosen: this one alone.
                self.pick_items(at, &[hit.item], true);
            } else {
                self.mark_one(at, hit.item);
            }
        }
        self.sure(move |me| me.menu_of_files(to));
    }

    /// Photos are chosen for something else: a click ticks, and there is no
    /// menu.
    pub(super) fn chooser(&self) -> bool {
        self.source() == Source::Photo
    }

    fn click(self: &Rc<Self>, at: usize, hit: Option<Hit>, n: i32, (ctrl, shift): (bool, bool)) {
        self.main.grab_focus();
        if self.chooser() {
            if let Some(h) = hit {
                self.tick_or_open(at, h.item, n);
            }
            return;
        }
        let Some(Hit { item, tick }) = hit else {
            self.unmark();
            if self.picking.get() && !self.source().cart() {
                self.pick_none();
            }
            return;
        };
        let cart = self.source().cart();
        let folder = matches!(self.item_at(at, item), Item::Folder(_));
        if shift {
            return self.pick_to(at, item, ctrl);
        }
        if ctrl {
            return self.flip_with_marked(at, item);
        }
        // On the list beside Import what is ticked shows its tick, so a click
        // takes it back.
        let ticks = self.picking.get() || cart && self.part_of(at, item) != Part::None;
        if tick && ticks || self.picking.get() && !(cart && folder) {
            return self.flip(at, item);
        }
        if n > 1 {
            if n == 2 && !folder && self.is_marked(at, item) {
                self.preview(true, false);
            }
            return;
        }
        self.go_in(at, item, folder);
    }

    /// The chooser: a click ticks, two open a folder.
    fn tick_or_open(self: &Rc<Self>, at: usize, item: usize, n: i32) {
        let folder = matches!(self.item_at(at, item), Item::Folder(_));
        match n {
            2 if folder => {
                self.untick_last();
                self.go_in(at, item, true);
            }
            n if n > 2 && folder => {}
            _ => self.tick(at, item),
        }
    }

    /// Opens a folder, or marks a file.
    fn go_in(self: &Rc<Self>, at: usize, item: usize, folder: bool) {
        let columns = self.state.borrow().columns();
        if !folder {
            if columns {
                self.shut_columns(at);
            }
            return self.mark_one(at, item);
        }
        let Item::Folder(n) = self.item_at(at, item) else {
            return;
        };
        // Its name is still on its way: nothing to open yet.
        let (Some(f), Some(l)) = (self.folder_at(at, n), self.list_at(at)) else {
            return;
        };
        if columns {
            self.unmark();
            self.cursor.set(Some((at, item)));
            return self.open_column(at, &f.name);
        }
        let mut path = l.path.clone();
        path.push(f.name);
        self.open_path(path);
    }

    /// Ctrl and a click: the file that was marked before is chosen too.
    fn flip_with_marked(self: &Rc<Self>, at: usize, item: usize) {
        let was = (self.marked.borrow().as_ref())
            .filter(|_| !self.picking.get() && !self.source().cart())
            .map(|m| (m.at, m.item))
            .filter(|m| *m != (at, item));
        if let Some((a, i)) = was {
            self.pick_items(a, &[i], true);
        }
        self.flip(at, item);
    }

    // ---- keys ----

    /// The list the keys are in, and the item.
    fn here(&self) -> (usize, Option<usize>) {
        match self.cursor.get() {
            Some((at, item)) => (at, Some(item)),
            None => (0, None),
        }
    }

    /// `true`: the key did something.
    fn key(self: &Rc<Self>, key: gdk::Key, m: gdk::ModifierType) -> bool {
        let ctrl = m.contains(gdk::ModifierType::CONTROL_MASK);
        let typing = self
            .root
            .root()
            .and_then(|r| r.focus())
            .is_some_and(|w| w.is::<gtk4::Text>());
        if ctrl && matches!(key, gdk::Key::f | gdk::Key::F) {
            self.tools.search.grab_focus();
            return true;
        }
        if key == gdk::Key::Escape {
            return self.escape();
        }
        if typing {
            // From the search down into the files.
            if matches!(key, gdk::Key::Down | gdk::Key::Return | gdk::Key::KP_Enter) {
                self.main.grab_focus();
                return true;
            }
            return false;
        }
        if ctrl {
            match key {
                gdk::Key::a | gdk::Key::A if !self.chooser() => self.pick_all(),
                gdk::Key::c | gdk::Key::C if self.copies() => self.act(Act::Copy),
                gdk::Key::v | gdk::Key::V if self.pastes() => self.act(Act::Paste),
                gdk::Key::i | gdk::Key::I if !self.chooser() => self.toggle_pane(),
                _ => return false,
            }
            return true;
        }
        if m.contains(gdk::ModifierType::ALT_MASK) {
            match key {
                gdk::Key::Left => self.go_back(true),
                gdk::Key::Right => self.go_back(false),
                _ => return false,
            }
            return true;
        }
        self.plain_key(key, m.contains(gdk::ModifierType::SHIFT_MASK))
    }

    /// Something is chosen that can be copied (Ctrl+C).
    fn copies(&self) -> bool {
        self.source() == Source::Files && !self.state.borrow().in_bin() && !self.none_chosen()
    }

    /// Files were copied, and the open folder takes them (Ctrl+V).
    fn pastes(&self) -> bool {
        self.copied.borrow().is_some() && self.state.borrow().takes()
    }

    fn escape(self: &Rc<Self>) -> bool {
        if self.state.borrow().searching() || !self.tools.search.text().is_empty() {
            self.search_for("");
            self.main.grab_focus();
        } else if self.picking.get() && !self.chooser() {
            self.pick_mode(false);
        } else if self.marked.borrow().is_some() {
            self.unmark();
        } else {
            return false;
        }
        true
    }

    fn plain_key(self: &Rc<Self>, key: gdk::Key, shift: bool) -> bool {
        let (at, item) = self.here();
        let folder = item.is_some_and(|i| matches!(self.item_at(at, i), Item::Folder(_)));
        match key {
            gdk::Key::space => {
                let Some(i) = item else { return true };
                if self.picking.get() || self.source().cart() && folder {
                    self.flip(at, i);
                } else {
                    self.preview(false, false);
                }
            }
            gdk::Key::Return | gdk::Key::KP_Enter => {
                let Some(i) = item else { return false };
                if folder {
                    self.seek.replace(Some(String::new()));
                    self.go_in(at, i, true);
                } else if self.chooser() {
                    self.tick(at, i);
                } else if self.is_marked(at, i) {
                    self.preview(true, false);
                }
            }
            gdk::Key::BackSpace => self.go_up(),
            gdk::Key::Delete | gdk::Key::KP_Delete => return self.delete_key(),
            gdk::Key::Left => self.arrow(Go::Left, shift),
            gdk::Key::Right => self.arrow(Go::Right, shift),
            gdk::Key::Up => self.arrow(Go::Up, shift),
            gdk::Key::Down => self.arrow(Go::Down, shift),
            _ => return false,
        }
        true
    }

    fn delete_key(self: &Rc<Self>) -> bool {
        if self.none_chosen() {
            return false;
        }
        match self.source() {
            Source::Files if self.state.borrow().in_bin() => self.act(Act::Delete),
            Source::Files => self.act(Act::Trash),
            Source::Secret if !self.look_only.get() => self.act(Act::Delete),
            _ => return false,
        }
        true
    }

    pub(super) fn arrow(self: &Rc<Self>, go: Go, shift: bool) {
        let s = self.state.borrow().clone();
        if !shift && s.columns() {
            return self.column_arrow(go);
        }
        let (at, item) = self.here();
        if !shift && s.view == View::Folders && s.look == Look::List {
            match go {
                Go::Right => {
                    let folder = matches!(
                        self.marked.borrow().as_ref().map(|m| &m.what),
                        Some(What::Folder(..))
                    );
                    if folder {
                        self.seek.replace(Some(String::new()));
                        self.open_marked();
                    }
                    return;
                }
                Go::Left if !s.path.is_empty() => return self.go_up(),
                Go::Left => return,
                _ => {}
            }
        }
        let (Some(leaf), Some(l)) = (self.leaf_at(at), self.list_at(at)) else {
            return;
        };
        let to = leaf.sheet.rows.borrow().go(item, go, l.items());
        let Some(to) = to else { return };
        if shift && !self.chooser() {
            self.pick_to(at, to, false);
        } else if self.picking.get() {
            self.cursor.set(Some((at, to)));
            self.dress_all();
        } else {
            self.mark_one(at, to);
        }
        self.reveal(at, to);
    }

    /// Up and down in a column, right into the folder, left back to the one
    /// it stands in.
    fn column_arrow(self: &Rc<Self>, go: Go) {
        let (at, item) = self.here();
        let to = match go {
            Go::Right => self
                .list_at(at + 1)
                .filter(|l| l.items() > 0 && item.is_some())
                .map(|_| (at + 1, 0)),
            Go::Left => at.checked_sub(1).and_then(|a| {
                let n = self.list_at(a)?.items();
                // The folder that is open there is in view.
                (0..n).find(|i| self.is_open(a, *i)).map(|i| (a, i))
            }),
            _ => {
                let n = self.list_at(at).map_or(0, |l| l.items());
                let next = match (item, go) {
                    (None, _) => Some(0),
                    (Some(i), Go::Up) => i.checked_sub(1),
                    (Some(i), _) => Some(i + 1),
                };
                next.filter(|i| *i < n).map(|i| (at, i))
            }
        };
        let Some((at, item)) = to else { return };
        let folder = matches!(self.item_at(at, item), Item::Folder(_));
        if self.picking.get() {
            self.cursor.set(Some((at, item)));
            self.dress_all();
        } else {
            self.go_in(at, item, folder);
        }
        self.reveal(at, item);
    }
}
