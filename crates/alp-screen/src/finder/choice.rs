// SPDX-License-Identifier: AGPL-3.0-or-later
//! What is marked with one click, what is ticked, and the line that says how
//! much that is. alpd counts; the marks show at once.

use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use alp_screen::finder_view::menus::{self, Chosen, One};
use alp_screen::finder_view::pick::{Count, Part, Steps, between};
use alp_screen::finder_view::rows::Item;
use alp_screen::finder_view::{self, Look, Source, Total, View, files, size};
use gtk4::glib;
use gtk4::prelude::*;
use serde_json::{Value, json};

use super::{Finder, Marked, Out, What};
use crate::style;

/// Ticks that follow each other are counted once.
const SETTLED: Duration = Duration::from_millis(120);

impl Finder {
    /// Whose list the ticks are on: a disk of Import, else the archive.
    pub(super) fn cart_key(&self) -> String {
        self.disk().unwrap_or_default()
    }

    fn with_steps<T>(&self, f: impl FnOnce(&mut Steps) -> T) -> T {
        let mut s = self.steps.borrow_mut();
        f(s.entry(self.cart_key()).or_default())
    }

    /// Nothing is ticked.
    pub(super) fn none_picked(&self) -> bool {
        self.steps.borrow().values().all(Steps::is_empty)
    }

    /// The ticks of `disk` (empty: the archive), for alpd.
    pub fn picked_of(&self, disk: &str) -> Value {
        (self.steps.borrow())
            .get(disk)
            .map_or_else(|| json!([]), Steps::json)
    }

    /// The disks with ticks, in the order of the side menu.
    pub fn picked_disks(&self) -> Vec<String> {
        let s = self.steps.borrow();
        (self.disks.borrow().iter())
            .filter(|d| s.get(&d.id).is_some_and(|s| !s.is_empty()))
            .map(|d| d.id.clone())
            .collect()
    }

    /// Files and bytes that are ticked.
    pub fn picked_total(&self) -> Total {
        let mut t = Total::default();
        for c in self.counts.borrow().values() {
            t.files += c.total.files;
            t.bytes += c.total.bytes;
        }
        t
    }

    /// What the page begins with is ticked.
    pub fn take_ticks(self: &Rc<Self>, picked: &Value) {
        let s = Steps::read(picked);
        self.steps.borrow_mut().insert(String::new(), s);
        self.picked_changed();
    }

    /// Ticks for Export that were chosen in Files: what stands on the list
    /// already stays.
    pub fn add_ticks(self: &Rc<Self>, picked: &Value) {
        let taken = self.with_steps(|s| s.add(&Steps::read(picked)));
        if !taken {
            self.too_many();
        }
        self.picked_changed();
    }

    /// What was copied leaves the list.
    pub fn drop_ticks(self: &Rc<Self>, disk: &str) {
        self.steps.borrow_mut().remove(disk);
        self.counts.borrow_mut().remove(disk);
        if disk == self.cart_key() {
            self.each_marks(|m| m.none());
        }
        self.picked_changed();
    }

    // ---- one click ----

    pub(super) fn is_marked(&self, at: usize, item: usize) -> bool {
        (self.marked.borrow().as_ref()).is_some_and(|m| (m.at, m.item) == (at, item))
    }

    pub fn unmark(self: &Rc<Self>) {
        self.then.take();
        self.cursor.set(None);
        self.anchor.set(None);
        if self.marked.take().is_some() {
            self.dress_all();
            self.draw_pane();
            self.draw_status();
        }
    }

    fn what_is(&self, at: usize, item: usize) -> Option<What> {
        match self.item_at(at, item) {
            Item::File(_) => Some(What::File(Box::new(self.file_at(at, item)?))),
            Item::Folder(n) => {
                let f = self.folder_at(at, n)?;
                let mut path = self.list_at(at)?.path.clone();
                path.push(f.name.clone());
                Some(What::Folder(path, f))
            }
        }
    }

    pub(super) fn mark_one(self: &Rc<Self>, at: usize, item: usize) {
        self.cursor.set(Some((at, item)));
        self.anchor.set(Some((at, item)));
        let what = self.what_is(at, item);
        self.then.take();
        self.counted.set(false);
        self.marked
            .replace(what.map(|what| Marked { at, item, what }));
        self.dress_all();
        self.draw_pane();
        self.draw_status();
    }

    /// The list came again: the same file may stand elsewhere on it.
    pub(super) fn find_marked(self: &Rc<Self>, at: usize) {
        let Some(m) = self.marked.borrow().clone().filter(|m| m.at == at) else {
            return;
        };
        let Some(l) = self.list_at(at) else { return };
        let item = match &m.what {
            What::File(f) => l.place_of_file(&f.id).map(|n| match l.view() {
                View::Gallery => n,
                View::Folders => l.list.borrow().all_folders + n,
            }),
            What::Folder(_, f) => l.place_of(&f.name),
        };
        let now = item.and_then(|item| {
            let what = self.what_is(at, item)?;
            Some(Marked { at, item, what })
        });
        self.cursor.set(now.as_ref().map(|m| (m.at, m.item)));
        self.marked.replace(now);
        self.draw_pane();
        self.draw_status();
    }

    // ---- ticks ----

    pub(super) fn part_of(&self, at: usize, item: usize) -> Part {
        let Some(l) = self.list_at(at) else {
            return Part::None;
        };
        let m = l.marks.borrow();
        match l.item(item) {
            Item::Folder(n) => l
                .folder_here(n)
                .map_or(Part::None, |f| m.of_folder(n, &f.name, f.files)),
            Item::File(n) => match l.file_here(n) {
                Some(f) if m.file(n, &f) => Part::All,
                _ => Part::None,
            },
        }
    }

    /// The days of the group that begins with day `start`, and the places of
    /// their pictures.
    fn group_of(&self, start: usize, month: bool) -> Option<(Range<usize>, Range<usize>, String)> {
        self.front()?.list.borrow().days_of(start, month)
    }

    pub(super) fn part_of_days(&self, start: usize, month: bool) -> Part {
        let (Some((days, r, _)), Some(l)) = (self.group_of(start, month), self.front()) else {
            return Part::None;
        };
        l.marks.borrow().of_days(days, r.start, r.len())
    }

    /// A press on the name of a day or month: all of it, or none.
    pub(super) fn pick_days(self: &Rc<Self>, start: usize, month: bool) {
        let Some((_, r, word)) = self.group_of(start, month) else {
            return;
        };
        let on = self.part_of_days(start, month) != Part::All;
        self.begin_picking();
        let g = self.state.borrow().days(&word);
        if !self.with_steps(|s| s.group(g, on)) {
            return self.too_many();
        }
        if let Some(l) = self.front() {
            l.marks.borrow_mut().files(r, on);
        }
        self.picked_changed();
    }

    /// Select, or Done.
    pub(super) fn pick_mode(self: &Rc<Self>, on: bool) {
        if !self.source().cart() {
            self.clear_steps();
        }
        self.marked.take();
        self.picking.set(on);
        self.picked_changed();
    }

    /// The choice ends with the place it was made in.
    pub(super) fn pick_end(self: &Rc<Self>) {
        if self.picking.get() {
            self.pick_mode(false);
        }
    }

    /// Ticks show from now on; the one marked file is no tick.
    pub(super) fn begin_picking(self: &Rc<Self>) {
        if self.source().cart() || self.picking.get() {
            return;
        }
        self.clear_steps();
        self.marked.take();
        self.picking.set(true);
    }

    fn clear_steps(&self) {
        self.steps.borrow_mut().remove(&self.cart_key());
        self.counts.borrow_mut().remove(&self.cart_key());
        self.each_marks(|m| m.none());
    }

    fn each_marks(&self, f: impl Fn(&mut alp_screen::finder_view::pick::Marks)) {
        for l in self.leaves.borrow().iter() {
            l.now
                .borrow()
                .iter()
                .for_each(|l| f(&mut l.marks.borrow_mut()));
        }
    }

    /// The chooser: a click ticks a photo or folder.
    pub(super) fn tick(self: &Rc<Self>, at: usize, item: usize) {
        let now = self.with_steps(|s| s.clone());
        self.before.replace(now);
        self.flip(at, item);
    }

    /// The second of two clicks: it opens a folder, and the first one ticked
    /// nothing.
    pub(super) fn untick_last(self: &Rc<Self>) {
        let was = self.before.take();
        self.with_steps(|s| *s = was);
        self.picked_changed();
    }

    pub fn pick_none(self: &Rc<Self>) {
        self.clear_steps();
        self.picked_changed();
    }

    /// Import and Export: nothing on any disk.
    pub(super) fn pick_nothing(self: &Rc<Self>) {
        self.steps.take();
        self.counts.take();
        self.each_marks(|m| m.none());
        self.picked_changed();
    }

    /// Everything the page shows.
    pub(super) fn pick_all(self: &Rc<Self>) {
        self.begin_picking();
        let g = self.state.borrow().group();
        if !self.source().cart() {
            self.clear_steps();
        }
        if !self.with_steps(|s| s.group(g, true)) {
            return self.too_many();
        }
        self.each_marks(|m| m.all(true));
        self.picked_changed();
    }

    fn too_many(self: &Rc<Self>) {
        self.note.say("warn", &self.ctx.t("files.too_many"));
    }

    /// One more file or folder, or one less. `false`: alpd takes no more.
    fn step(&self, at: usize, item: usize, on: bool) -> bool {
        let Some(l) = self.list_at(at) else {
            return true;
        };
        match l.item(item) {
            Item::File(n) => {
                // Not here yet: nothing to tick.
                let Some(f) = l.file_here(n) else { return true };
                let taken = self.with_steps(|s| s.file(&f.id, on));
                if taken {
                    l.marks.borrow_mut().one(&f.id, on);
                }
                taken
            }
            Item::Folder(n) => {
                let Some(f) = l.folder_here(n) else {
                    return true;
                };
                let mut path = l.path.clone();
                path.push(f.name.clone());
                let g = self.state.borrow().folder(&path);
                let taken = self.with_steps(|s| s.group(g, on));
                if taken {
                    l.marks.borrow_mut().folder(&f.name, on);
                }
                taken
            }
        }
    }

    /// A press on a tick.
    pub(super) fn flip(self: &Rc<Self>, at: usize, item: usize) {
        self.begin_picking();
        let on = self.part_of(at, item) != Part::All;
        self.cursor.set(Some((at, item)));
        self.anchor.set(Some((at, item)));
        if !self.step(at, item, on) {
            self.too_many();
        }
        self.picked_changed();
    }

    /// Items that are ticked together (a frame drawn with the mouse).
    pub(super) fn pick_items(self: &Rc<Self>, at: usize, items: &[usize], only: bool) {
        self.begin_picking();
        if only && !self.source().cart() {
            self.clear_steps();
        }
        let all = items.iter().all(|i| self.step(at, *i, true));
        if !all {
            self.too_many();
        }
        self.picked_changed();
    }

    /// Everything between the last click and this one. `more`: what was
    /// ticked before stays.
    pub(super) fn pick_to(self: &Rc<Self>, at: usize, item: usize, more: bool) {
        let from = self.anchor.get().filter(|a| a.0 == at);
        let (Some((_, from)), Some(l)) = (from, self.list_at(at)) else {
            return self.flip(at, item);
        };
        self.begin_picking();
        if !more && !self.source().cart() {
            self.clear_steps();
        }
        self.cursor.set(Some((at, item)));
        self.anchor.set(Some((at, from)));
        let folders = match l.view() {
            View::Gallery => 0,
            View::Folders => l.list.borrow().all_folders,
        };
        let (dirs, r) = between(from, item, folders);
        let taken = dirs.into_iter().all(|i| self.step(at, i, true));
        if !taken || r.len() > finder_view::pick::SINGLES {
            self.too_many();
            return self.picked_changed();
        }
        self.picked_changed();
        if r.is_empty() {
            return;
        }
        let (me, my) = (self.clone(), self.seq.get());
        let l2 = l.clone();
        l.ids(r.clone(), move |ids| match ids {
            Ok(ids) if me.seq.get() == my => {
                if me.with_steps(|s| s.files(&ids, true)) {
                    l2.marks.borrow_mut().files(r, true);
                } else {
                    me.too_many();
                }
                me.picked_changed();
            }
            Ok(_) => {}
            Err(e) => me.failed(&e),
        });
    }

    /// Takes a line out of the list beside the files.
    pub(super) fn untick(self: &Rc<Self>, disk: &str, l: &finder_view::pick::Line) {
        let taken = {
            let mut s = self.steps.borrow_mut();
            let s = s.entry(disk.into()).or_default();
            match &l.file {
                Some(f) => s.file(&f.id, false),
                None => {
                    let mut g = serde_json::Map::new();
                    if self.source() != Source::Import {
                        g.insert("place".into(), finder_view::ALL.into());
                    }
                    if !l.folder.is_empty() {
                        g.insert("path".into(), json!(l.folder));
                    }
                    s.group(Value::Object(g), false)
                }
            }
        };
        if !taken {
            return self.too_many();
        }
        if disk == self.cart_key()
            && let Some(f) = &l.file
        {
            self.each_marks(|m| m.one(&f.id, false));
        }
        self.recount(true);
    }

    // ---- what a change of the choice shows ----

    fn picked_changed(self: &Rc<Self>) {
        self.then.take();
        self.frame.remove_css_class("picking");
        if self.picking.get() {
            self.frame.add_css_class("picking");
        }
        self.dress_all();
        self.draw_way();
        self.draw_status();
        self.draw_pane();
        self.count_soon();
    }

    pub(super) fn count_soon(self: &Rc<Self>) {
        self.recount(false);
    }

    /// alpd counts what is ticked, for every list on the page. `again`: the
    /// files themselves are marked anew, too.
    fn recount(self: &Rc<Self>, again: bool) {
        let my = self.another_count();
        let w = Rc::downgrade(self);
        glib::timeout_add_local_once(SETTLED, move || {
            if let Some(me) = w.upgrade().filter(|me| me.counting.get() == my) {
                me.count(my, again);
            }
        });
    }

    fn another_count(&self) -> u32 {
        let my = self.counting.get().wrapping_add(1);
        self.counting.set(my);
        self.counted.set(false);
        my
    }

    /// Does `f` once what is chosen was counted, so it is never about the
    /// choice before; one file needs no count. Another choice meanwhile
    /// calls it off.
    pub(super) fn sure(self: &Rc<Self>, f: impl FnOnce(&Rc<Self>) + 'static) {
        let folder = matches!(
            self.marked.borrow().as_ref().map(|m| &m.what),
            Some(What::Folder(..))
        );
        let needs = !self.source().cart() && (self.picking.get() || folder);
        if !needs || self.counted.get() {
            return f(self);
        }
        self.then.replace(Some(Box::new(f)));
        let my = self.another_count();
        self.count(my, false);
    }

    fn count(self: &Rc<Self>, my: u32, again: bool) {
        let key = self.cart_key();
        let picked = self.picked_of(&key);
        let cart = self.source().cart();
        let folder = match self.marked_now() {
            Some(What::Folder(p, _)) if !cart => {
                Some(json!([["+", self.state.borrow().folder(&p)]]))
            }
            _ => None,
        };
        // What is marked only: how much a folder is, for its menu.
        let ask = if self.picking.get() || cart {
            picked
        } else if let Some(f) = folder {
            f
        } else {
            self.counts.borrow_mut().remove(&key);
            self.counted.set(true);
            return;
        };
        for at in 0..self.leaves.borrow().len() {
            let Some(l) = self.list_at(at) else { continue };
            let (me, key, l2) = (self.clone(), key.clone(), l.clone());
            l.count(ask.clone(), cart && at == 0, move |r| {
                if me.counting.get() != my || me.cart_key() != key {
                    return;
                }
                match r {
                    Ok(v) => {
                        if me.picking.get() || me.source().cart() {
                            l2.marks.borrow_mut().counted(&v);
                        }
                        if at == 0 {
                            me.counts.borrow_mut().insert(key, Count::read(&v));
                            me.counted.set(true);
                            me.draw_pane();
                            me.draw_status();
                            me.after_count(again);
                        }
                        me.dress_all();
                    }
                    Err(e) if e.key == "files.changed" => me.load(),
                    Err(e) => {
                        me.then.take();
                        me.failed(&e);
                    }
                }
            });
        }
    }

    fn after_count(self: &Rc<Self>, again: bool) {
        if self.source().cart() {
            self.tell(Out::Cart);
            if self.source() == Source::Import {
                self.draw_side();
            }
        }
        if self.state.borrow().in_bin() {
            self.draw_filters();
        }
        if again {
            self.load();
        }
        let then = self.then.take();
        if let Some(f) = then {
            f(self);
        }
    }

    pub(super) fn dress_all(&self) {
        for l in self.leaves.borrow().iter() {
            l.sheet.each(&mut |item, w| self.dress(l.at, item, w));
        }
        if let Some(l) = self.leaf_at(0) {
            l.sheet.named('m', &mut |_, w| self.dress_days(w, true));
            l.sheet.named('d', &mut |_, w| self.dress_days(w, false));
        }
    }

    // ---- what an action is about ----

    /// The steps for alpd: the ticks, else the one marked file or folder.
    pub(super) fn chosen_steps(&self) -> Value {
        if self.picking.get() && !self.source().cart() {
            return self.picked_of(&self.cart_key());
        }
        match self.marked_now() {
            Some(What::File(f)) => json!([["+", f.id]]),
            Some(What::Folder(p, _)) => json!([["+", self.state.borrow().folder(&p)]]),
            None => json!([]),
        }
    }

    /// Nothing is marked and nothing ticked.
    pub(super) fn none_chosen(&self) -> bool {
        self.chosen_steps().as_array().is_none_or(Vec::is_empty)
    }

    pub(super) fn chosen_count(&self) -> Count {
        (self.counts.borrow())
            .get(&self.cart_key())
            .cloned()
            .unwrap_or_default()
    }

    /// The one file or folder that is marked.
    pub(super) fn marked_now(&self) -> Option<What> {
        self.marked.borrow().as_ref().map(|m| m.what.clone())
    }

    /// Looks at the one file or folder that is marked, while nothing is
    /// ticked.
    fn with_one<T>(&self, f: impl FnOnce(Option<One>) -> T) -> T {
        let marked = self.marked.borrow();
        let ticks = self.picking.get() && !self.source().cart();
        f(match marked.as_ref().filter(|_| !ticks).map(|m| &m.what) {
            Some(What::File(x)) => Some(One::File(x)),
            Some(What::Folder(_, x)) => Some(One::Folder(x)),
            None => None,
        })
    }

    pub(super) fn chosen_total(&self) -> Total {
        let count = self.now_counted();
        self.with_one(|one| menus::total(one, &count))
    }

    /// Nothing is marked and nothing ticked: no count of it either.
    fn now_counted(&self) -> Count {
        let any = self.picking.get() && !self.source().cart() || self.marked.borrow().is_some();
        if any {
            self.chosen_count()
        } else {
            Count::default()
        }
    }

    pub(super) fn chosen_files(&self) -> u64 {
        self.chosen_total().files
    }

    /// For the menu of what is chosen.
    pub(super) fn chosen(&self) -> Chosen {
        let count = self.now_counted();
        let ticked = (self.marked.borrow().as_ref())
            .is_some_and(|m| self.source().cart() && self.part_of(m.at, m.item) == Part::All);
        self.with_one(|one| Chosen::of(one, &count, ticked))
    }

    // ---- the line under the files ----

    pub(super) fn draw_slider(&self) {
        let s = self.state.borrow();
        self.slider
            .set_visible(s.view == View::Gallery || s.look == Look::Icons);
        // In the foot of Files it ends where the files do, if there is room.
        let r = self.shown();
        let beside = s.source == Source::Files && r.pane && r.side;
        self.slider
            .set_margin_end(if beside { style::px(super::PANE_W) } else { 0 });
        if matches!(s.source, Source::Files | Source::Secret) {
            // And what is on the page begins where they do.
            let from = if r.words { super::SIDE_W } else { 20 };
            self.status.set_margin_start(style::px(from));
        }
    }

    pub(super) fn draw_status(&self) {
        let t = &self.ctx.texts;
        let all = self.front().map(|l| l.list.borrow().total);
        let (cart, keeps) = (self.source().cart(), self.source().keeps());
        let picked = if cart {
            self.picked_total()
        } else {
            self.chosen_count().total
        };
        let words = match (all, self.marked_now()) {
            (None, _) => String::new(),
            (Some(_), Some(What::File(f))) if cart => [
                f.name.clone(),
                t.t(f.kind_key()),
                size(f.bytes),
                finder_view::day(t, &f.day),
            ]
            .join(" · "),
            (Some(_), _) if !keeps && self.picking.get() && !self.none_picked() => format!(
                "{} · {}",
                t.fill("files3.sort.selected", &[("what", &files(t, picked.files))]),
                size(picked.bytes)
            ),
            (Some(a), _) if a.files > 0 => {
                format!("{} · {}", self.source().count(t, a.files), size(a.bytes))
            }
            _ => String::new(),
        };
        // Without the list beside them, how much is ticked stands here.
        let r = self.shown();
        let hidden = cart && !r.pane && picked.files > 0;
        self.status_hold.set_visible(hidden && r.words);
        self.status_words.set_label(&if hidden {
            let n = files(t, picked.files);
            format!(
                "{words} · {}",
                t.fill("files3.sort.selected", &[("what", &n)])
            )
        } else {
            words
        });
        self.status_clear
            .set_visible(!keeps && self.picking.get() && !self.none_picked());
        if self.chooser() {
            self.tell(Out::Cart);
        }
        self.draw_slider();
        style::name(&self.status_clear, &t.t("files3.sort.clear"));
    }
}
