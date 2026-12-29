// SPDX-License-Identifier: AGPL-3.0-or-later
//! Coming back to a folder or a search shows it where the person left it
//! (owner, 2026-12-29: "back" must not jump to the top). alpd is asked for a
//! list from its start each time, so the rows are new and the place is found
//! again here, with the rows "More" had brought.

use super::*;

/// So many places are kept; the oldest goes first.
const MOST: usize = 50;
/// A list has its height a few frames after its rows are in.
const FRAMES: u32 = 60;
/// GTK puts a grid on a row of its own choice, less than half a row off.
pub(super) const NEAR: f64 = 40.0;

/// Where a list was left: how far down, and how many files were in it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Left {
    at: f64,
    files: usize,
}

type Question = (bool, Query);

#[derive(Default)]
pub(super) struct Places {
    left: RefCell<Vec<(Question, Left)>>,
    /// Where the list on its way must stand.
    to: Cell<Option<Left>>,
    /// Counts the lists: an older one's waiting ends.
    turn: Cell<u32>,
}

impl Places {
    /// Nothing about the Secret folder stays after the lock.
    pub(super) fn forget_inside(&self) {
        self.left.borrow_mut().retain(|((inside, _), _)| !inside);
        self.to.set(None);
        self.turn.set(self.turn.get() + 1);
    }

    /// The list `old` was left at `was`, and `new` comes: its place, unless
    /// it is a folder opened from the one before it, which starts at the top.
    fn turn_to(&self, old: &Question, was: Left, new: &Question) {
        self.turn.set(self.turn.get() + 1);
        if old == new {
            self.to.set(Some(was));
            return;
        }
        let mut left = self.left.borrow_mut();
        left.retain(|(q, _)| q != old);
        left.push((old.clone(), was));
        if left.len() > MOST {
            left.remove(0);
        }
        let deeper = new.0 == old.0
            && new.1.path.len() > old.1.path.len()
            && new.1.path.starts_with(&old.1.path);
        self.to.set(
            left.iter()
                .find(|(q, _)| !deeper && q == new)
                .map(|(_, l)| *l),
        );
    }
}

impl FilesUi {
    /// The window the rows of Icons or List scroll in.
    fn rows_window(&self) -> Option<gtk4::ScrolledWindow> {
        (self.layout.get() != Layout::Columns)
            .then(|| self.looks.visible_child().and_downcast())
            .flatten()
    }

    #[cfg(test)]
    pub(super) fn places_found(&self) -> bool {
        self.places.to.get().is_none()
    }

    /// Before the rows of the open list are taken away.
    pub(super) fn leave_place(&self, old: &Shown, q: &Query) {
        let at = self.rows_window().map_or(0.0, |w| w.vadjustment().value());
        // Still on its way to its place: that is where it was left.
        let was = self.places.to.get().filter(|l| l.at > at).unwrap_or(Left {
            at,
            files: old.files.len(),
        });
        self.places.turn_to(
            &self.drawn_query.borrow(),
            was,
            &(self.inside.get(), q.clone()),
        );
        if let Some(w) = self
            .rows_window()
            .filter(|_| self.places.to.get().is_none())
        {
            w.vadjustment().set_value(0.0);
        }
    }

    /// After new rows: the list goes to its place, once enough rows are in.
    pub(super) fn find_place(self: &Rc<Self>, s: &Shown) {
        let Some(to) = self.places.to.get() else {
            return;
        };
        if s.more && s.files.len() < to.files {
            self.load(false);
            return;
        }
        let Some(w) = self.rows_window().filter(|_| to.at > 0.0) else {
            self.places.to.set(None);
            return;
        };
        let (me, turn, frames) = (Rc::downgrade(self), self.places.turn.get(), Cell::new(0u32));
        let stays = Cell::new(0u32);
        w.add_tick_callback(move |w, _| {
            let Some(me) = me.upgrade().filter(|m| m.places.turn.get() == turn) else {
                return glib::ControlFlow::Break;
            };
            frames.set(frames.get() + 1);
            let a = w.vadjustment();
            let room = a.upper() - a.page_size();
            let there = (a.value() - to.at).abs() <= NEAR;
            // The list itself may still move while its rows get their
            // sizes: it is there once it stays.
            stays.set(if there { stays.get() + 1 } else { 0 });
            if stays.get() >= 3 || frames.get() >= FRAMES {
                me.places.to.set(None);
                return glib::ControlFlow::Break;
            }
            if !there && room >= to.at || frames.get() == FRAMES - 1 {
                a.set_value(to.at.min(room.max(0.0)));
            }
            glib::ControlFlow::Continue
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(path: &[&str], search: &str) -> Question {
        let q = Query {
            path: path.iter().map(|s| s.to_string()).collect(),
            search: search.into(),
            ..Query::default()
        };
        (false, q)
    }

    #[test]
    fn a_place_is_found_on_the_way_back_only() {
        let p = Places::default();
        let l = |at: f64| Left { at, files: 9 };
        let (top, sub) = (q(&["Photos"], ""), q(&["Photos", "2025"], ""));
        p.turn_to(&top, l(700.0), &sub);
        assert_eq!(p.to.get(), None);
        p.turn_to(&sub, l(300.0), &top);
        assert_eq!(p.to.get(), Some(l(700.0)));
        // In again: from its start.
        p.turn_to(&top, l(650.0), &sub);
        assert_eq!(p.to.get(), None);
        // A search and its end.
        let found = q(&["Photos", "2025"], "dog");
        p.turn_to(&sub, l(120.0), &found);
        assert_eq!(p.to.get(), None);
        p.turn_to(&found, l(40.0), &sub);
        assert_eq!(p.to.get(), Some(l(120.0)));
        // The same list read again stays.
        p.turn_to(&sub, l(121.0), &sub);
        assert_eq!(p.to.get(), Some(l(121.0)));
    }

    #[test]
    fn the_secret_folder_leaves_no_place() {
        let p = Places::default();
        let secret = (true, q(&["Hidden trip"], "").1);
        p.turn_to(&secret, Left { at: 5.0, files: 1 }, &q(&[], ""));
        p.forget_inside();
        assert!(p.left.borrow().is_empty());
        assert_eq!(p.to.get(), None);
    }
}
