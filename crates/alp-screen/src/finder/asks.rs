// SPDX-License-Identifier: AGPL-3.0-or-later
//! What is done with the files: each menu entry, the questions before some of
//! them, and what is said afterwards, with Undo where there is one.

use std::rc::Rc;
use std::time::Duration;

use alp_screen::api::ApiError;
use alp_screen::files_view::FileType;
use alp_screen::finder_view::menus::{self, Act};
use alp_screen::finder_view::{self, File, Source, View, files, many};
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};

use super::cell::{column_box, line};
use super::signs::sign;
use super::{Finder, Out, What, menu, sheet};
use crate::dialogs::{Confirm, Danger, danger};
use crate::style;

/// What was said stands this long.
const SAID: Duration = Duration::from_secs(9);
/// Letters of it that always have room.
const SAID_MOST: usize = 70;
/// Letters of a tag, a folder and a file's name.
const TAG_MOST: i32 = 30;
const FOLDER_MOST: i32 = 40;
const NAME_MOST: i32 = 200;
/// The folders of a phone that are offered.
const FOLDERS: [&str; 3] = ["Screenshots", "WhatsApp", "Other"];
/// The tags that are offered before the person made any.
const TAGS: [&str; 4] = [
    "files3.tag.family",
    "files3.tag.work",
    "files3.tag.holiday",
    "files3.tag.receipts",
];

/// What takes the last change back.
#[derive(Debug, Clone, Copy)]
pub enum Undo {
    Trash(u64),
    Place(u64),
}

/// Answers the one of a few that is chosen, or what was typed instead.
type Choice = Rc<dyn Fn() -> Option<String>>;

/// Round buttons, one of them chosen; a word typed in `own` wins over them.
/// `changed` is told of both.
fn chips(
    names: &[String],
    first: Option<&str>,
    own: Option<&gtk4::Entry>,
    changed: &Rc<dyn Fn()>,
) -> (gtk4::Box, Choice) {
    let b = gtk4::Box::builder().build();
    style::wrap(&b, 8);
    let mut all: Vec<gtk4::ToggleButton> = Vec::new();
    for n in names {
        let l = line(n, &[]);
        l.set_max_width_chars(24);
        let c = gtk4::ToggleButton::builder()
            .child(&l)
            .active(first == Some(n.as_str()))
            .css_classes(["fi-choice", "tile-btn"])
            .build();
        c.set_group(all.first());
        let (own, changed) = (own.cloned(), changed.clone());
        c.connect_clicked(move |c| {
            c.set_active(true);
            if let Some(e) = &own {
                e.set_text("");
            }
            changed();
        });
        b.append(&c);
        all.push(c);
    }
    let (names, typed, l) = (names.to_vec(), own.cloned(), all.clone());
    let chosen: Choice = Rc::new(move || {
        let t = typed
            .as_ref()
            .map(|e| e.text().trim().to_string())
            .unwrap_or_default();
        if !t.is_empty() {
            return Some(t);
        }
        l.iter()
            .position(|c| c.is_active())
            .map(|n| names[n].clone())
    });
    if let Some(e) = own {
        let changed = changed.clone();
        e.connect_changed(move |e| {
            if !e.text().trim().is_empty() {
                all.iter().for_each(|c| c.set_active(false));
            }
            changed();
        });
    }
    (b, chosen)
}

fn entry(hint: &str, most: i32) -> gtk4::Entry {
    let e = gtk4::Entry::builder()
        .placeholder_text(hint)
        .max_length(most)
        .activates_default(true)
        .build();
    style::say(&e, hint);
    e
}

impl Finder {
    /// The menu of what is chosen, at a place of the finder.
    pub(super) fn menu_of_files(self: &Rc<Self>, at: (f64, f64)) {
        let entries = menus::of_files(
            &self.ctx.texts,
            &self.state.borrow(),
            &self.chosen(),
            self.picking.get(),
            self.look_only.get(),
        );
        self.show_menu(at, &entries);
    }

    pub(super) fn menu_of_page(self: &Rc<Self>, at: (f64, f64)) {
        let entries = menus::of_page(
            &self.ctx.texts,
            &self.state.borrow(),
            menus::Page {
                picking: self.picking.get(),
                pane: self.shown().pane,
                words: self.shown().words.then(|| self.words.get()),
                copied: self.copied.borrow().as_ref().map(|c| c.1),
            },
        );
        self.show_menu(at, &entries);
    }

    /// The three dots: of the choice, or of the page.
    pub(super) fn menu_here(self: &Rc<Self>, at: (f64, f64)) {
        if self.source().cart() || self.none_chosen() {
            self.menu_of_page(at);
        } else {
            self.sure(move |me| me.menu_of_files(at));
        }
    }

    fn show_menu(self: &Rc<Self>, at: (f64, f64), entries: &[menus::Entry]) {
        let w = Rc::downgrade(self);
        menu::show(&self.root, &self.main, at, entries, move |a| {
            if let Some(me) = w.upgrade() {
                me.act(a);
            }
        });
    }

    /// One entry of a menu, or its key.
    pub(super) fn act(self: &Rc<Self>, a: Act) {
        match a {
            Act::OpenFolder => self.open_marked(),
            Act::Open => self.preview(true, false),
            Act::Preview => self.preview(false, false),
            Act::Details => self.preview(false, true),
            Act::Select => self.select_marked(),
            Act::Deselect => self.flip_marked(),
            Act::Favourite(on) => self.say_of("live/files/favourite", on),
            Act::Archive(on) => self.say_of("live/files/archive", on),
            Act::Wallpaper => self.wallpaper(),
            Act::Tag => self.ask_tag(),
            Act::Move => self.ask_place(),
            Act::Rename => self.ask_name(),
            Act::Export => self.tell(Out::ExportThese(self.chosen_steps())),
            Act::Hide => self.tell(Out::Hide(self.chosen_steps(), self.chosen_total())),
            Act::Copy => self.sure(Self::copy),
            Act::Paste => self.paste(),
            Act::NewFolder => self.new_folder(),
            Act::Trash => self.trash(),
            Act::Restore => self.restore(),
            Act::Delete => self.delete(),
            Act::SelectAll => self.pick_all(),
            Act::Show(v) => self.show_as(v),
            Act::SortMenu => {
                let x = f64::from(self.root.width()) / 2.0;
                let y = menu::under(&self.tools.way, &self.root).1;
                self.order_menu((x, y));
            }
            Act::Sort(o) => {
                self.state.borrow_mut().set_order(o);
                self.load();
            }
            Act::Down(down) => {
                self.state.borrow_mut().down = down;
                self.load();
            }
            Act::Pane => self.toggle_pane(),
            Act::Words => self.toggle_words(),
        }
    }

    /// Export in the tools: what is marked or ticked comes along. Nothing of
    /// the recycle bin is exported.
    pub(super) fn export(self: &Rc<Self>) {
        let bin = self.state.borrow().in_bin();
        self.tell(if bin || self.none_chosen() {
            Out::Export
        } else {
            Out::ExportThese(self.chosen_steps())
        });
    }

    fn marked_file(&self) -> Option<File> {
        match self.marked_now() {
            Some(What::File(f)) => Some(*f),
            _ => None,
        }
    }

    pub(super) fn open_marked(self: &Rc<Self>) {
        if let Some(What::Folder(path, _)) = self.marked_now() {
            self.open_path(path);
        }
    }

    fn select_marked(self: &Rc<Self>) {
        let m = self.marked.borrow().as_ref().map(|m| (m.at, m.item));
        if self.source().cart() {
            self.pick_mode(true);
        }
        match m {
            Some((at, item)) => self.pick_items(at, &[item], false),
            None => self.pick_mode(true),
        }
    }

    fn flip_marked(self: &Rc<Self>) {
        let m = self.marked.borrow().as_ref().map(|m| (m.at, m.item));
        if let Some((at, item)) = m {
            self.flip(at, item);
        }
    }

    /// The large preview of the marked file, with the list's others beside
    /// it.
    pub(super) fn preview(self: &Rc<Self>, full: bool, info: bool) {
        let Some(m) = self.marked.borrow().clone() else {
            return;
        };
        let (Some(l), What::File(f)) = (self.list_at(m.at), &m.what) else {
            return;
        };
        let first = match l.view() {
            View::Gallery => 0,
            View::Folders => l.list.borrow().all_folders,
        };
        let inside = self.source().secret();
        let act = match self.source() {
            Source::Secret => (!self.look_only.get()).then_some("secret.remove"),
            Source::Files if !self.state.borrow().in_bin() => Some("secret.move"),
            _ => None,
        };
        let place = crate::quicklook::Place {
            inside,
            disk: self.disk(),
            act,
            play: f.kind == FileType::Video && full,
            full,
            info,
            kinds: (self.offer.borrow().devices.iter())
                .map(|d| (d.name.clone(), d.kind.clone()))
                .collect(),
        };
        let (w, at) = (Rc::downgrade(self), m.at);
        let files = crate::quicklook::Files {
            count: l.list.borrow().shown,
            get: Box::new(move |n| w.upgrade()?.file_of(at, n)),
        };
        let w = Rc::downgrade(self);
        let follow = move |n: usize| {
            if let Some(me) = w.upgrade() {
                me.mark_one(at, first + n);
                me.reveal(at, first + n);
            }
        };
        let w = Rc::downgrade(self);
        let on_act = move |f: &File| {
            let Some(me) = w.upgrade() else { return };
            if inside {
                me.tell(Out::Remove(f.key.clone(), f.name.clone()));
            } else {
                me.act(Act::Hide);
            }
        };
        let look = crate::quicklook::show(
            &self.ctx,
            &self.main,
            files,
            m.item - first,
            place,
            follow,
            on_act,
        );
        if let Some(q) = look {
            let w = Rc::downgrade(self);
            // The keys go on from the file that was shown last.
            q.when_gone(move || {
                if let Some(me) = w.upgrade() {
                    me.main.grab_focus();
                }
            });
        }
    }

    // ---- changes ----

    /// Sends a change of the choice; `done` says what it did.
    fn change(
        self: &Rc<Self>,
        path: &'static str,
        body: Value,
        done: impl FnOnce(&Rc<Self>, &Value) + 'static,
    ) {
        if !self.begin_work(path) {
            return;
        }
        let me = self.clone();
        self.ctx.post_slow(path, body, move |r| {
            me.end_work();
            match r {
                Ok(v) => done(&me, &v),
                Err(e) => me.failed(&e),
            }
        });
    }

    /// alpd is asked to change something: one thing at a time, and when it
    /// lasts the page says what. `false`: it is at one already.
    fn begin_work(self: &Rc<Self>, path: &str) -> bool {
        if self.working.replace(true) {
            return false;
        }
        let words = self.ctx.t(finder_view::working(path));
        let my = self.work_no.get().wrapping_add(1);
        self.work_no.set(my);
        let w = Rc::downgrade(self);
        glib::timeout_add_local_once(super::PATIENCE, move || {
            let still = |me: &Rc<Self>| me.working.get() && me.work_no.get() == my;
            if let Some(me) = w.upgrade().filter(still) {
                me.work.wait(&words);
            }
        });
        true
    }

    fn end_work(&self) {
        self.working.set(false);
        self.work.set("");
    }

    /// Afterwards: nothing is chosen, and the list is another.
    fn done(self: &Rc<Self>, words: &str, undo: Option<Undo>) {
        self.pick_end();
        self.say(words, undo);
        self.load();
        self.load_places();
    }

    /// A favourite, or in the Archive, or neither.
    fn say_of(self: &Rc<Self>, path: &'static str, on: bool) {
        let archive = path.ends_with("archive");
        let body = json!({"picked": self.chosen_steps(), "on": on});
        self.change(path, body, move |me, v| {
            let t = &me.ctx.texts;
            let n = v["files"].as_u64().unwrap_or(0);
            let words = match (archive, on) {
                (false, true) => t.t("files3.fav.added"),
                (false, false) => t.t("files3.fav.removed"),
                (true, true) => many(t, "files3.archive.added", n),
                (true, false) => many(t, "files3.archive.removed", n),
            };
            if archive {
                me.done(&words, None);
            } else {
                // The same file stays marked: the star is pressed again.
                me.say(&words, None);
                me.load();
            }
        });
    }

    fn wallpaper(self: &Rc<Self>) {
        let Some(f) = self.marked_file() else { return };
        self.change("live/home/background", json!({"photo": f.key}), |me, _| {
            me.ctx.refresh();
            me.say(&me.ctx.t("files3.wallpaper.set"), None);
        });
    }

    fn trash(self: &Rc<Self>) {
        let body = json!({"picked": self.chosen_steps()});
        self.change("live/files/trash", body, |me, v| {
            let t = &me.ctx.texts;
            let n = |k: &str| v[k].as_u64().unwrap_or(0);
            let words = match (n("files"), n("taken_out")) {
                (0, 0) => t.t("files3.folder.deleted"),
                (0, out) => many(t, "files3.taken_out", out),
                (n, _) => many(t, "files3.trashed", n),
            };
            me.done(&words, v["undo"].as_u64().map(Undo::Trash));
        });
    }

    // ---- folders of the person's own ----

    /// The choice is kept until it is pasted.
    fn copy(self: &Rc<Self>) {
        let n = self.chosen_files();
        self.copied.replace(Some((self.chosen_steps(), n)));
        // A click opens a folder again, to paste in.
        self.pick_end();
        let words = many(&self.ctx.texts, "files3.copied", n);
        self.say(&words, None);
    }

    /// The folder that takes something new: in the columns the last one.
    fn taking(&self) -> Value {
        json!({"place": self.state.borrow().place, "path": self.deep()})
    }

    fn paste(self: &Rc<Self>) {
        let Some((picked, _)) = self.copied.borrow().clone() else {
            return;
        };
        let mut body = self.taking();
        body["picked"] = picked;
        self.change("live/files/paste", body, |me, v| {
            me.copied.take();
            let words = match v["files"].as_u64().unwrap_or(0) {
                0 => me.ctx.t("files3.pasted.none"),
                n => many(&me.ctx.texts, "files3.pasted", n),
            };
            me.done(&words, None);
        });
    }

    fn new_folder(self: &Rc<Self>) {
        let mut body = self.taking();
        body["name"] = self.ctx.t("files3.folder.new").into();
        self.change("live/files/folder", body, |me, v| {
            let name = v["name"].as_str().unwrap_or_default();
            me.state.borrow_mut().view = View::Folders;
            me.pick_end();
            me.seek.replace(Some(name.into()));
            me.done(&me.ctx.fill("files3.folder.made", &[("name", name)]), None);
        });
    }

    pub(super) fn restore(self: &Rc<Self>) {
        let body = json!({"picked": self.chosen_steps()});
        self.change("live/files/restore", body, |me, v| {
            let n = v["files"].as_u64().unwrap_or(0);
            me.done(&many(&me.ctx.texts, "files3.restored", n), None);
        });
    }

    /// For good: out of the recycle bin with the slide and the password, out
    /// of the Secret folder one file at a time.
    pub(super) fn delete(self: &Rc<Self>) {
        if self.source() == Source::Secret {
            if let Some(f) = self.marked_file() {
                self.tell(Out::Remove(f.key, f.name));
            }
            return;
        }
        if self.none_chosen() {
            return;
        }
        // As the bin is now: the question is about exactly these files.
        let picked = self.chosen_steps();
        let now = json!({"place": "bin", "now": true, "picked": picked});
        self.change("live/files/chosen", now, move |me, v| {
            match v["files"].as_u64().unwrap_or(0) {
                0 => me.load(),
                n => me.ask_delete(n, json!({"picked": picked, "these": v["these"]})),
            }
        });
    }

    fn ask_delete(self: &Rc<Self>, n: u64, these: Value) {
        let t = &self.ctx.texts;
        let words = many(t, "files3.delete.title", n);
        let back = {
            let w = Rc::downgrade(self);
            move || {
                if let Some(me) = w.upgrade() {
                    me.ctx.go(crate::files3::PAGE);
                }
            }
        };
        let (w, b2) = (Rc::downgrade(self), back.clone());
        danger(
            &self.ctx,
            Danger {
                step: None,
                title: words,
                lead: t.t("files3.delete.sub"),
                lose: Vec::new(),
                keep: Vec::new(),
                warn: None,
                working: None,
                extra: None,
                confirm: Confirm::Slide(t.t("files3.delete.slide")),
                on_cancel: Rc::new(back),
                on_confirm: Rc::new(move |_| {
                    b2();
                    if let Some(me) = w.upgrade() {
                        me.delete_with_password(&these);
                    }
                }),
            },
        );
    }

    fn delete_with_password(self: &Rc<Self>, these: &Value) {
        let (w, these) = (Rc::downgrade(self), these.clone());
        crate::dialogs::ask_password(&self.ctx, &self.root, "files3.delete.pw", move |pw| {
            let Some(me) = w.upgrade() else { return };
            if !me.begin_work("live/files/delete") {
                return;
            }
            let (me2, mut body) = (me.clone(), these.clone());
            me.ctx.run(
                move |c| {
                    body["password"] = pw.as_str().into();
                    c.post_slow("live/files/delete", &body)
                },
                move |r| me2.deleted(r),
            );
        });
    }

    fn deleted(self: &Rc<Self>, r: Result<Value, ApiError>) {
        self.end_work();
        match r {
            Ok(v) => {
                let n = |k: &str| v[k].as_u64().unwrap_or(0);
                let t = &self.ctx.texts;
                let mut words = many(t, "files3.deleted.n", n("files"));
                if n("failed") > 0 {
                    words += " ";
                    words += &many(t, "files3.undeleted", n("failed"));
                }
                self.done(&words, None);
            }
            Err(e) => {
                if e.key == "files.bin_changed" {
                    // What was chosen is not what is there.
                    self.pick_end();
                    self.load();
                }
                self.failed(&e);
            }
        }
    }

    // ---- questions ----

    fn dialog(&self, title: &str, sub: &str, inside: &gtk4::Box, go: &str) -> adw::AlertDialog {
        let d = adw::AlertDialog::new(Some(title), Some(sub));
        d.set_extra_child(Some(inside));
        d.add_responses(&[("cancel", &self.ctx.t("common.cancel")), ("go", go)]);
        d.set_response_appearance("go", adw::ResponseAppearance::Suggested);
        d.set_default_response(Some("go"));
        d.set_close_response("cancel");
        d
    }

    fn ask_tag(self: &Rc<Self>) {
        let t = &self.ctx.texts;
        let n = files(t, self.chosen_files());
        let own = entry(&t.t("files3.tag.own"), TAG_MOST);
        let d = Rc::new(std::cell::OnceCell::<glib::WeakRef<adw::AlertDialog>>::new());
        let choice: Rc<std::cell::OnceCell<Choice>> = Rc::default();
        let changed: Rc<dyn Fn()> = {
            let (d, choice) = (d.clone(), choice.clone());
            Rc::new(move || {
                let d = d.get().and_then(glib::WeakRef::upgrade);
                if let (Some(d), Some(c)) = (d, choice.get()) {
                    d.set_response_enabled("go", c().is_some());
                }
            })
        };
        let mut names = self.menu.borrow().tag_names(&self.offer.borrow());
        for k in TAGS {
            let w = t.t(k);
            if !names.contains(&w) {
                names.push(w);
            }
        }
        let (row, tag) = chips(&names, None, Some(&own), &changed);
        let _ = choice.set(tag.clone());
        let inside = column_box(10, &[]);
        inside.append(&row);
        inside.append(&own);
        let a = self.dialog(
            &t.fill("files3.tag.title", &[("what", &n)]),
            &t.t("files3.tag.sub"),
            &inside,
            &t.t("files3.tag.go"),
        );
        a.set_response_enabled("go", false);
        let _ = d.set(a.downgrade());
        let (w, picked) = (Rc::downgrade(self), self.chosen_steps());
        a.connect_response(None, move |_, r| {
            let (Some(me), Some(tag), "go") = (w.upgrade(), tag(), r) else {
                return;
            };
            let body = json!({"picked": picked, "tag": tag});
            me.change("live/files/tag", body, move |me, v| {
                let t = &me.ctx.texts;
                let n = files(t, v["files"].as_u64().unwrap_or(0));
                let words = t.fill("files3.tag.done", &[("tag", &tag), ("what", &n)]);
                me.done(&words, v["undo"].as_u64().map(Undo::Place));
            });
        });
        a.present(Some(&self.root));
    }

    fn ask_place(self: &Rc<Self>) {
        let t = &self.ctx.texts;
        let n = files(t, self.chosen_files());
        let phones = self.offer.borrow().phones.clone();
        let nothing: Rc<dyn Fn()> = Rc::new(|| {});
        let inside = column_box(8, &[]);
        let (row, phone) = chips(&phones, phones.first().map(String::as_str), None, &nothing);
        if phones.is_empty() {
            inside.append(&style::text(&t.t("files3.move.nophone"), &[], false));
        }
        inside.append(&row);
        inside.append(&line(&t.t("files3.move.folder"), &["fi-ask-head"]));
        let own = entry(&t.t("files3.move.own"), FOLDER_MOST);
        // Where the phone itself would keep it comes first.
        let usual = self.marked_file().map(|f| f.usual).unwrap_or_default();
        let mut names = FOLDERS.map(String::from).to_vec();
        if !usual.is_empty() && !names.contains(&usual) {
            names.insert(0, usual.clone());
        }
        let first = if usual.is_empty() { FOLDERS[2] } else { &usual };
        let (row, folder) = chips(&names, Some(first), Some(&own), &nothing);
        inside.append(&row);
        inside.append(&own);
        let a = self.dialog(
            &t.fill("files3.move.title", &[("what", &n)]),
            &t.t("files3.move.sub"),
            &inside,
            &t.fill("files3.move.go", &[("what", &n)]),
        );
        a.set_response_enabled("go", !phones.is_empty());
        let (w, picked) = (Rc::downgrade(self), self.chosen_steps());
        a.connect_response(None, move |_, r| {
            let (Some(me), Some(phone), "go") = (w.upgrade(), phone(), r) else {
                return;
            };
            let folder = folder().unwrap_or_else(|| FOLDERS[2].into());
            let body = json!({"picked": picked, "device": phone, "folder": folder});
            me.change("live/files/place", body, move |me, v| {
                let t = &me.ctx.texts;
                let n = files(t, v["files"].as_u64().unwrap_or(0));
                let words = t.fill(
                    "files3.move.done",
                    &[("what", &n), ("phone", &phone), ("folder", &folder)],
                );
                me.done(&words, v["undo"].as_u64().map(Undo::Place));
            });
        });
        a.present(Some(&self.root));
    }

    fn ask_name(self: &Rc<Self>) {
        let Some(f) = self.marked_file() else { return };
        let t = &self.ctx.texts;
        let own = entry(&t.t("files3.sort.name"), NAME_MOST);
        own.set_text(&f.name);
        let inside = column_box(8, &[]);
        inside.append(&own);
        let a = self.dialog(
            &t.t("files3.rename.title"),
            &t.t("files3.rename.sub"),
            &inside,
            &t.t("files3.rename.go"),
        );
        let (d, old) = (a.downgrade(), f.name.clone());
        own.connect_changed(move |e| {
            if let Some(d) = d.upgrade() {
                let w = e.text();
                d.set_response_enabled("go", !w.trim().is_empty() && w.trim() != old);
            }
        });
        a.set_response_enabled("go", false);
        let w = Rc::downgrade(self);
        let e = own.clone();
        a.connect_response(None, move |_, r| {
            if let (Some(me), "go") = (w.upgrade(), r) {
                let body = json!({"id": f.id, "name": e.text().trim()});
                me.change("live/files/rename", body, |me, _| {
                    me.say(&me.ctx.t("files3.renamed"), None);
                    me.load();
                });
            }
        });
        a.present(Some(&self.root));
        own.grab_focus();
    }

    /// A name for a phone that Files does not know yet.
    pub(super) fn ask_phone(self: &Rc<Self>) {
        let t = &self.ctx.texts;
        let own = entry(&t.t("import3.whose.name"), TAG_MOST);
        let inside = column_box(8, &[]);
        inside.append(&own);
        let a = self.dialog(
            &t.t("import3.whose.title"),
            &t.t("import3.whose.help"),
            &inside,
            &t.t("import3.whose.go"),
        );
        let d = a.downgrade();
        own.connect_changed(move |e| {
            if let Some(d) = d.upgrade() {
                d.set_response_enabled("go", !e.text().trim().is_empty());
            }
        });
        a.set_response_enabled("go", false);
        let (w, e) = (Rc::downgrade(self), own.clone());
        a.connect_response(None, move |_, r| {
            let Some(me) = w.upgrade() else { return };
            if r == "go" {
                me.tell(Out::Whose(e.text().trim().into()));
            } else {
                // The chooser says the old one again.
                me.draw_filters();
            }
        });
        a.present(Some(&self.root));
        own.grab_focus();
    }

    // ---- what was done ----

    pub fn say(self: &Rc<Self>, words: &str, undo: Option<Undo>) {
        let b = &self.said;
        sheet::empty(b);
        let l = line(words, &[]);
        if words.chars().count() <= SAID_MOST {
            l.set_ellipsize(gtk4::pango::EllipsizeMode::None);
        }
        b.append(&l);
        if let Some(u) = undo {
            let x = gtk4::Button::builder()
                .label(self.ctx.t("files3.sort.undo"))
                .css_classes(["fi-undo", "tile-btn"])
                .build();
            let w = Rc::downgrade(self);
            x.connect_clicked(move |x| {
                x.set_sensitive(false);
                if let Some(me) = w.upgrade() {
                    me.undo(u);
                }
            });
            b.append(&x);
        }
        let x = gtk4::Button::builder()
            .child(&sign("close", 13))
            .css_classes(["fi-hush", "tile-btn"])
            .build();
        style::name(&x, &self.ctx.t("files3.sort.close"));
        let w = Rc::downgrade(self);
        x.connect_clicked(move |_| {
            if let Some(me) = w.upgrade() {
                me.hush();
            }
        });
        b.append(&x);
        b.set_visible(true);
        // Else it keeps the width of the words before, when they stood there
        // while another page was open.
        let b2 = b.clone();
        glib::idle_add_local_once(move || b2.queue_resize());
        let my = self.said_no.get().wrapping_add(1);
        self.said_no.set(my);
        let w = Rc::downgrade(self);
        glib::timeout_add_local_once(SAID, move || {
            if let Some(me) = w.upgrade().filter(|me| me.said_no.get() == my) {
                me.hush();
            }
        });
    }

    pub(super) fn hush(&self) {
        self.said.set_visible(false);
    }

    fn undo(self: &Rc<Self>, u: Undo) {
        let (path, n) = match u {
            Undo::Trash(n) => ("live/files/restore", n),
            Undo::Place(n) => ("live/files/undo", n),
        };
        self.change(path, json!({ "undo": n }), |me, _| {
            me.done(&me.ctx.t("files3.sort.undone"), None);
        });
    }
}
