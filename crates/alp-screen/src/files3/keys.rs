// SPDX-License-Identifier: AGPL-3.0-or-later
//! The arrow keys in Files, as in a Mac's Finder (owner 2026-12-25): in
//! Icons up and down go by rows, in Columns left and right go between the
//! columns, Enter opens, Backspace goes to the folder around.
//!
//! The page keeps by itself which row the keys are on (the chosen one) and
//! which column. GTK's own movement went by what had the focus, and that is
//! gone each time the rows are read again.

use alp_screen::files_view::{Layout, step};
use gtk4::prelude::*;
use gtk4::{gdk, glib};

use super::{FilesUi, PAGE, Rc, Row};

/// The cells of the longest row, by where they stand.
fn across(grid: &gtk4::GridView) -> u32 {
    let mut rows: std::collections::HashMap<i32, u32> = Default::default();
    let mut c = grid.first_child();
    while let Some(w) = c {
        if w.is_mapped()
            && let Some(b) = w.compute_bounds(grid)
            && b.width() > 1.0
        {
            *rows.entry(b.y().round() as i32).or_default() += 1;
        }
        c = w.next_sibling();
    }
    rows.into_values().max().unwrap_or(1)
}

fn in_words(w: &gtk4::Widget) -> bool {
    w.is::<gtk4::Text>() || w.is::<gtk4::Editable>()
}

impl FilesUi {
    /// The keys come here first, whatever part of the files has the focus.
    pub(super) fn wire_keys(self: &Rc<Self>) {
        self.main.set_focusable(true);
        self.main.add_css_class("files-keys");
        let keys = gtk4::EventControllerKey::new();
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let w = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, mods| match w.upgrade() {
            Some(me) if me.files_key(key, mods) => glib::Propagation::Stop,
            _ => glib::Propagation::Proceed,
        });
        self.main.add_controller(keys);
        let click = gtk4::GestureClick::new();
        click.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let w = Rc::downgrade(self);
        click.connect_pressed(move |g, _, _, _| {
            g.set_state(gtk4::EventSequenceState::None);
            if let Some(me) = w.upgrade() {
                me.by_keys.set(false);
            }
        });
        self.main.add_controller(click);
    }

    fn focused(&self) -> Option<gtk4::Widget> {
        self.main.root().and_then(|r| r.focus())
    }

    /// The files have the keys, or nothing has them, or a button that is
    /// drawn again with the files (the list at the side, the path).
    pub(super) fn has_keys(&self) -> bool {
        if self.ctx.stack.visible_child_name().as_deref() != Some(PAGE) {
            return false;
        }
        self.focused().is_none_or(|f| {
            !f.is_mapped()
                || f == *self.main.upcast_ref::<gtk4::Widget>()
                || (f.is_ancestor(&self.main) && !f.is_ancestor(&self.pane_scroll))
                || [&self.icons_btn, &self.list_btn, &self.cols_btn]
                    .iter()
                    .any(|b| f == **b)
                || f.is_ancestor(&self.side)
                || f.is_ancestor(&self.crumbs)
        })
    }

    /// The focus waits here while the rows are drawn again: a key pressed
    /// meanwhile still comes to the files.
    pub(super) fn hold_keys(&self) {
        if let Some(r) = self.main.root() {
            r.set_focus(Some(&self.main));
        }
    }

    /// The focus to the chosen row, or to the files as a whole.
    pub(super) fn focus_files(&self) {
        let (view, at): (gtk4::Widget, u32) = match self.layout.get() {
            Layout::Icons => (self.grid.clone().upcast(), self.picked.selected()),
            Layout::List => (self.list.clone().upcast(), self.picked.selected()),
            Layout::Columns => {
                let k = self.column();
                match self.col_view(k) {
                    Some((v, s)) => {
                        let at = s.selected();
                        (v.upcast(), at)
                    }
                    None => (self.last_col.clone().upcast(), gtk4::INVALID_LIST_POSITION),
                }
            }
        };
        if at == gtk4::INVALID_LIST_POSITION || !view.is_mapped() {
            self.hold_keys();
            return;
        }
        let flags = gtk4::ListScrollFlags::FOCUS;
        if let Some(g) = view.downcast_ref::<gtk4::GridView>() {
            g.scroll_to(at, flags, None);
        } else if let Some(l) = view.downcast_ref::<gtk4::ListView>() {
            l.scroll_to(at, flags, None);
        }
        // The list only noted the row; now its row takes the focus, with its
        // ring when keys were used.
        let win = self.main.root().and_downcast::<gtk4::Window>();
        let ring = win
            .as_ref()
            .is_some_and(|w| self.by_keys.get() || w.gets_focus_visible());
        view.grab_focus();
        if let Some(w) = win {
            w.set_focus_visible(ring);
        }
    }

    /// [`Self::focus_files`] once new rows have their places: before that a
    /// list has none that could take the focus.
    pub(super) fn focus_files_soon(self: &Rc<Self>) {
        let (me, frames) = (Rc::downgrade(self), std::cell::Cell::new(0u8));
        self.main.add_tick_callback(move |_, _| {
            frames.set(frames.get() + 1);
            if frames.get() < 3 {
                return glib::ControlFlow::Continue;
            }
            if let Some(me) = me.upgrade()
                && me.has_keys()
            {
                me.focus_files();
            }
            glib::ControlFlow::Break
        });
    }

    /// The column the keys are in.
    pub(super) fn column(&self) -> usize {
        self.active.get().min(self.depth())
    }

    /// How many columns stand before the last.
    fn depth(&self) -> usize {
        let q = self.query.borrow();
        if q.flat() { 0 } else { q.path.len() }
    }

    fn col_view(&self, k: usize) -> Option<(gtk4::ListView, gtk4::SingleSelection)> {
        if k == self.depth() {
            return Some((self.last_col.clone(), self.picked.clone()));
        }
        let v = self.col_views.borrow().get(k).cloned()?;
        let s = v.model().and_downcast::<gtk4::SingleSelection>()?;
        Some((v, s))
    }

    /// `true`: the key was used.
    pub(super) fn files_key(self: &Rc<Self>, key: gdk::Key, mods: gdk::ModifierType) -> bool {
        use gdk::ModifierType as M;
        // The chosen row shows its ring from now on, also after a click.
        self.by_keys.set(true);
        let page = self.main.visible_child_name();
        if !matches!(page.as_deref(), Some("files" | "nothing"))
            || self.focused().is_some_and(|f| {
                in_words(&f) || f.is::<gtk4::Scale>() || f.is_ancestor(&self.pane_scroll)
            })
        {
            return false;
        }
        let up = matches!(key, gdk::Key::Up | gdk::Key::KP_Up);
        let held =
            mods & (M::CONTROL_MASK | M::ALT_MASK | M::SHIFT_MASK | M::SUPER_MASK | M::META_MASK);
        // Ctrl and + or -: larger or smaller pictures, as on a Mac.
        if held.contains(M::CONTROL_MASK) && self.layout.get() == Layout::Icons {
            let by = match key {
                gdk::Key::plus | gdk::Key::equal | gdk::Key::KP_Add => 1.0,
                gdk::Key::minus | gdk::Key::KP_Subtract => -1.0,
                _ => 0.0,
            };
            if by != 0.0 {
                self.tiles.set_value(self.tiles.value() + by);
                return true;
            }
        }
        if !held.is_empty() {
            // The Finder's Command and Up; Alt and Up elsewhere.
            return up && !held.contains(M::SHIFT_MASK) && self.folder_up();
        }
        // A photo's tick: Space and Enter are its own.
        let press = matches!(
            key,
            gdk::Key::space | gdk::Key::KP_Space | gdk::Key::Return | gdk::Key::KP_Enter
        );
        if press && self.on_a_tick() {
            return false;
        }
        if key == gdk::Key::BackSpace {
            return self.folder_up();
        }
        if matches!(key, gdk::Key::space | gdk::Key::KP_Space) {
            self.preview_picked(false);
            return true;
        }
        if self.layout.get() == Layout::Columns {
            return self.columns_key(key);
        }
        if press {
            let n = self.picked.selected();
            if n != gtk4::INVALID_LIST_POSITION {
                self.press(n);
            }
            return true;
        }
        let cols = match self.layout.get() {
            Layout::Icons => across(&self.grid),
            _ => 0,
        };
        let Some(way) = way(key) else { return false };
        let n = self.picked.selected();
        let at = (n != gtk4::INVALID_LIST_POSITION).then_some(n);
        if let Some(to) = step(self.rows.n_items(), cols, at, way) {
            self.picked.set_selected(to);
            self.focus_files();
        }
        true
    }

    /// Out of the open folder, which is then the chosen one.
    fn folder_up(self: &Rc<Self>) -> bool {
        if self.query.borrow().flat() {
            return false;
        }
        if self.layout.get() == Layout::Columns {
            let k = self.column();
            if k > 0 {
                self.column_left(k);
            }
            return true;
        }
        let left = self.query.borrow_mut().path.pop();
        if let Some(name) = left {
            self.pending.replace(Some(name));
            self.walk();
        }
        true
    }

    fn columns_key(self: &Rc<Self>, key: gdk::Key) -> bool {
        use alp_screen::files_view::Way;
        let k = self.column();
        let open = matches!(key, gdk::Key::Return | gdk::Key::KP_Enter);
        let way = way(key);
        if !open && way.is_none() {
            return false;
        }
        let Some((_, sel)) = self.col_view(k) else {
            return true;
        };
        let n = sel.selected();
        let at = (n != gtk4::INVALID_LIST_POSITION).then_some(n);
        match way {
            Some(Way::Left) if k > 0 => self.column_left(k),
            Some(Way::Left) => {}
            None | Some(Way::Right) => {
                if k < self.depth() {
                    self.into_column(k + 1);
                } else {
                    match at.and_then(|n| self.row(n)) {
                        // It is being opened: its first row once it is there.
                        Some(Row::Folder(..)) => self.go_in.set(true),
                        Some(Row::File(_)) if open => {
                            self.press(n);
                        }
                        Some(Row::File(_)) => {}
                        None => self.into_column(k),
                    }
                }
            }
            Some(w) => {
                self.go_in.set(false);
                if let Some(to) = step(sel.n_items(), 0, at, w) {
                    // What it opens follows from the choice.
                    self.active.set(k);
                    sel.set_selected(to);
                    self.focus_files();
                }
            }
        }
        true
    }

    /// Back to the column before `k`; what stood after `k` closes.
    fn column_left(self: &Rc<Self>, k: usize) {
        self.go_in.set(false);
        self.active.set(k - 1);
        if self.depth() > k {
            self.query.borrow_mut().path.truncate(k);
            self.pending.replace(None);
            self.walk();
        } else {
            self.picked.set_selected(gtk4::INVALID_LIST_POSITION);
        }
        self.focus_files();
        self.columns_in_sight();
    }

    /// Into column `k`: its chosen row, else its first one.
    fn into_column(self: &Rc<Self>, k: usize) {
        self.active.set(k);
        if k == self.depth() {
            if *self.cols_path.borrow() != self.query.borrow().path {
                // Its rows are still being read.
                self.go_in.set(true);
                return;
            }
            self.first_of_last();
        }
        self.focus_files();
        self.columns_in_sight();
    }

    /// The first row of the last column is chosen, when none is.
    pub(super) fn first_of_last(&self) {
        if self.picked.selected() == gtk4::INVALID_LIST_POSITION && self.rows.n_items() > 0 {
            self.picked.set_selected(0);
        }
    }

    /// The column with the keys and the one after it are in sight. Once
    /// they have their places: before that the width is the old one.
    pub(super) fn columns_in_sight(self: &Rc<Self>) {
        let Some(s) = self
            .cols_box
            .ancestor(gtk4::ScrolledWindow::static_type())
            .and_downcast::<gtk4::ScrolledWindow>()
        else {
            return;
        };
        let (me, frames) = (Rc::downgrade(self), std::cell::Cell::new(0u8));
        s.add_tick_callback(move |s, _| {
            frames.set(frames.get() + 1);
            if frames.get() < 3 {
                return glib::ControlFlow::Continue;
            }
            if let Some(me) = me.upgrade() {
                let a = s.hadjustment();
                let all = me.depth() + 1;
                let to = (me.column() + 2).min(all);
                let end = a.upper() * to as f64 / all as f64;
                a.set_value((end - a.page_size()).max(0.0));
            }
            glib::ControlFlow::Break
        });
    }
}

fn way(key: gdk::Key) -> Option<alp_screen::files_view::Way> {
    use alp_screen::files_view::Way;
    Some(match key {
        gdk::Key::Left | gdk::Key::KP_Left => Way::Left,
        gdk::Key::Right | gdk::Key::KP_Right => Way::Right,
        gdk::Key::Up | gdk::Key::KP_Up => Way::Up,
        gdk::Key::Down | gdk::Key::KP_Down => Way::Down,
        gdk::Key::Home | gdk::Key::KP_Home => Way::First,
        gdk::Key::End | gdk::Key::KP_End => Way::Last,
        _ => return None,
    })
}
