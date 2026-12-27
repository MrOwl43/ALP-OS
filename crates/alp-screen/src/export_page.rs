// SPDX-License-Identifier: AGPL-3.0-or-later
//! The Export page (demo 0.28 `export`), drawn from the pure model
//! [`alp_screen::export_view`]. The copy itself runs in alpd; leaving the
//! page does not stop it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use alp_screen::export_view::{Choice, Stage, disks, stage};
use alp_screen::files_view::FileType;
use alp_screen::import_view::{self, count};
use alp_screen::picker_view::Mode;
use alp_screen::set::Media;
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};

use crate::dialogs::Ctx;
use crate::import_page::{boxed, row};
use crate::style::{self, Tone};
use picker::{Picker, Start};

pub mod picker;

/// The page's name in the stack.
pub const PAGE: &str = "export3";
/// Typing goes on: only the last words are looked for.
const TYPED: Duration = Duration::from_millis(400);

pub struct ExportUi {
    ctx: Ctx,
    list: gtk4::Box,
    foot: gtk4::Box,
    note: style::Note,
    choice: RefCell<Choice>,
    disks: RefCell<Vec<Media>>,
    devices: RefCell<Vec<String>>,
    stage: RefCell<Option<Stage>>,
    /// "Found 12 files" and "Copying…": the lines that change.
    found: RefCell<Option<adw::ActionRow>>,
    moving: RefCell<Option<adw::ActionRow>>,
    go: RefCell<Option<gtk4::Button>>,
    /// Files the last search found; `None` while it looks.
    files: Cell<Option<u64>>,
    /// Those are only so far: the list of phone photos is still being read.
    reading: Cell<bool>,
    /// Bumped on every new search: a late answer is dropped.
    seq: Cell<u32>,
    /// Out of the open Secret folder.
    secret: Cell<bool>,
    /// The person wants to choose again after an export.
    again: Cell<bool>,
    /// The search entry of the choice, while it is drawn.
    typing: RefCell<Option<gtk4::Entry>>,
    /// The last count failed: its line goes with the next good one.
    failed: Cell<bool>,
    on_back: Rc<dyn Fn()>,
    /// Finder and Gallery: files chosen one by one.
    picker: Rc<Picker>,
}

fn clear(b: &gtk4::Box) {
    while let Some(c) = b.first_child() {
        b.remove(&c);
    }
}

/// A list with nothing picked in it.
const NONE_PICKED: u32 = gtk4::INVALID_LIST_POSITION;

/// A row with a menu at its end.
pub fn menu_row(
    title: &str,
    sub: &str,
    words: &[String],
    on: u32,
) -> (adw::ActionRow, gtk4::DropDown) {
    let w: Vec<&str> = words.iter().map(String::as_str).collect();
    let d = gtk4::DropDown::from_strings(&w);
    d.set_selected(on);
    d.set_valign(gtk4::Align::Center);
    d.set_width_request(style::px(200));
    let tools = gtk4::Box::builder()
        .css_classes(["files-tools"])
        .valign(gtk4::Align::Center)
        .build();
    tools.append(&d);
    style::name(&d, title);
    let r = adw::ActionRow::builder()
        .use_markup(false)
        .title(title)
        .subtitle(sub)
        .build();
    r.add_suffix(&tools);
    (r, d)
}

impl ExportUi {
    pub fn new(ctx: &Ctx, on_back: impl Fn() + 'static) -> Rc<Self> {
        let list = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(8))
            .build();
        let foot = gtk4::Box::builder()
            .spacing(style::px(12))
            .halign(gtk4::Align::End)
            .build();
        let note = style::Note::new("bad", "");
        let page = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .build();
        page.append(&style::panel_pinned(
            &[
                style::hero("alp:up", Tone::Blue).upcast_ref(),
                style::text(&ctx.t("export3.title"), &["title-1"], true).upcast_ref(),
                style::text(&ctx.t("export3.sub"), &["lead"], true).upcast_ref(),
                note.root.upcast_ref(),
                list.upcast_ref(),
            ],
            foot.upcast_ref(),
            760,
        ));
        ctx.stack.add_named(&page, Some(PAGE));
        Rc::new_cyclic(|weak: &std::rc::Weak<Self>| ExportUi {
            picker: {
                let back = |done: bool| {
                    let w = weak.clone();
                    move || {
                        if let Some(me) = w.upgrade() {
                            me.back_from_picker(done);
                        }
                    }
                };
                Picker::new(ctx, "export3-picker", back(false), back(true))
            },
            ctx: ctx.clone(),
            list,
            foot,
            note,
            choice: RefCell::default(),
            disks: RefCell::default(),
            devices: RefCell::default(),
            stage: RefCell::new(None),
            found: RefCell::new(None),
            moving: RefCell::new(None),
            go: RefCell::new(None),
            files: Cell::new(None),
            reading: Cell::new(false),
            seq: Cell::new(0),
            secret: Cell::new(false),
            again: Cell::new(false),
            typing: RefCell::default(),
            failed: Cell::new(false),
            on_back: Rc::new(on_back),
        })
    }

    /// Shows the page for what is open on the Files page.
    pub fn open(
        self: &Rc<Self>,
        path: &[String],
        kind: Option<FileType>,
        search: &str,
        secret: bool,
    ) {
        self.note.set("");
        // The devices of one place are nobody's business in the other.
        if self.secret.replace(secret) != secret {
            self.devices.borrow_mut().clear();
        }
        let media = self.choice.borrow().media.clone();
        *self.choice.borrow_mut() = Choice {
            path: path.to_vec(),
            kind,
            search: search.trim().into(),
            device: None,
            media,
        };
        self.again.set(true);
        self.draw();
        self.find(Duration::ZERO);
        self.ctx.go(PAGE);
    }

    fn pick(self: &Rc<Self>, mode: Mode) {
        self.picker.set_disks(self.disk_words());
        self.picker.open(Start {
            look: None,
            mode,
            source: None,
            from: None,
            folders: Vec::new(),
            to: self.choice.borrow().media.clone(),
        });
    }

    /// `done`: the copy of what was chosen began.
    fn back_from_picker(self: &Rc<Self>, done: bool) {
        if let Some(d) = self.picker.disk() {
            self.choice.borrow_mut().media = Some(d);
        }
        self.again.set(!done);
        self.note.set("");
        self.draw();
        self.ctx.go(PAGE);
    }

    /// The disks to copy to, each with its words.
    fn disk_words(&self) -> Vec<picker::Disk> {
        let t = &self.ctx.texts;
        self.disks
            .borrow()
            .iter()
            .map(|m| {
                let name = m.label.clone().unwrap_or_else(|| t.t("import3.disk"));
                let words = match m.size_bytes.filter(|b| *b > 0) {
                    Some(b) => format!("{name} · {}", import_view::size(b)),
                    None => name,
                };
                (m.id.clone(), words)
            })
            .collect()
    }

    /// alpd's state changed (every few seconds).
    pub fn update(self: &Rc<Self>, state: &Value) {
        let now = disks(state);
        let disks_changed = *self.disks.borrow() != now;
        if disks_changed {
            let mut c = self.choice.borrow_mut();
            // One that was unplugged stays the choice until another is
            // picked: a copy never goes to a disk nobody chose.
            if c.media.is_none() {
                c.media = now.first().map(|m| m.id.clone());
            }
            *self.disks.borrow_mut() = now;
            self.picker.set_disks(self.disk_words());
        }
        let s = stage(state, &self.ctx.texts);
        let old = self.stage.replace(Some(s.clone()));
        if old.as_ref() == Some(&s) && !disks_changed {
            return;
        }
        if matches!(s, Stage::Copying { .. }) {
            // How it ends is shown then, also when the page was opened anew
            // meanwhile.
            self.again.set(false);
        }
        if let (Some(Stage::Copying { .. }), Stage::Copying { .. }) = (&old, &s) {
            let r = self.moving.borrow().clone();
            if let Some(r) = r {
                r.set_subtitle(&self.how_far(&s));
            }
            return;
        }
        self.draw();
    }

    fn how_far(&self, s: &Stage) -> String {
        let Stage::Copying {
            files,
            all,
            seconds_left,
            ..
        } = s
        else {
            return String::new();
        };
        let t = &self.ctx.texts;
        // Nothing to count yet: alpd reads the list of phone photos first.
        if *all == 0 {
            return t.t("export3.reading");
        }
        let of = t.fill(
            "import3.of",
            &[("n", &files.to_string()), ("all", &all.to_string())],
        );
        match import_view::left(t, *seconds_left) {
            Some(l) => format!("{of} · {l}"),
            None => of,
        }
    }

    fn button(&self, key: &str, main: bool, f: impl Fn() + 'static) -> gtk4::Button {
        let words = self.ctx.t(key);
        let b = if main {
            style::button("go-next-symbolic", &words, &["suggested-action", "pill"])
        } else {
            style::button("", &words, &["pill"])
        };
        b.set_valign(gtk4::Align::Center);
        b.connect_clicked(move |_| f());
        b
    }

    /// Draws the page again; someone typing goes on typing.
    fn draw(self: &Rc<Self>) {
        let at = {
            let e = self.typing.borrow_mut().take();
            e.filter(|e| e.delegate().is_some_and(|d| d.has_focus()))
                .map(|e| e.position())
        };
        self.draw_now();
        let typing = self.typing.borrow().clone();
        if let (Some(at), Some(e)) = (at, typing) {
            e.grab_focus_without_selecting();
            e.set_position(at);
        }
    }

    fn draw_now(self: &Rc<Self>) {
        let t = self.ctx.texts.clone();
        clear(&self.list);
        clear(&self.foot);
        *self.found.borrow_mut() = None;
        *self.moving.borrow_mut() = None;
        *self.go.borrow_mut() = None;
        let back = self.on_back.clone();
        self.foot
            .append(&self.button("import3.back", false, move || back()));
        let s = self.stage.borrow().clone().unwrap_or(Stage::Choose);
        let ended = |r: adw::ActionRow| {
            self.list.append(&boxed(&[r.upcast_ref()]));
            let me = self.clone();
            self.foot
                .append(&self.button("export3.again", true, move || {
                    me.again.set(true);
                    me.draw();
                    me.find(Duration::ZERO);
                }));
        };
        match &s {
            Stage::Copying { name, .. } => {
                let r = row(
                    "view-refresh-symbolic",
                    Tone::Blue,
                    &t.fill("export3.copying", &[("name", name)]),
                    &self.how_far(&s),
                );
                r.add_suffix(&gtk4::Spinner::builder().spinning(true).build());
                self.list.append(&boxed(&[r.upcast_ref()]));
                *self.moving.borrow_mut() = Some(r);
                self.list
                    .append(&style::text(&t.t("export3.leave"), &["dim-label"], false));
                let me = self.clone();
                let stop = self.button("import3.stop", false, || {});
                stop.connect_clicked(move |b| {
                    b.set_sensitive(false);
                    me.ask_from("live/files/export/stop", json!({}), Some(b.clone()));
                });
                self.foot.append(&stop);
            }
            _ if self.again.get() => self.draw_choice(),
            Stage::Choose => self.draw_choice(),
            Stage::Done {
                files,
                notes,
                whole,
            } => {
                let title = if *files == 0 && *whole {
                    t.t("export3.done.none")
                } else {
                    count(&t, "export3.done", *files)
                };
                let mut sub = vec![t.t("export3.done.sub")];
                sub.extend(notes.iter().cloned());
                ended(row(
                    "object-select-symbolic",
                    if *whole { Tone::Ok } else { Tone::Warn },
                    &title,
                    &sub.join(" "),
                ));
            }
            Stage::Stopped { key, why, files } => {
                let mut sub = vec![t.err(key, why)];
                if *files > 0 {
                    sub.push(count(&t, "export3.done", *files) + ".");
                }
                ended(row(
                    "dialog-warning-symbolic",
                    Tone::Warn,
                    &t.t("export3.stopped"),
                    &sub.join(" "),
                ));
            }
        }
    }

    fn draw_choice(self: &Rc<Self>) {
        let t = self.ctx.texts.clone();
        let c = self.choice.borrow().clone();
        let mut rows: Vec<gtk4::Widget> = Vec::new();
        // Files one by one, or the filters below.
        let two = gtk4::Box::builder()
            .spacing(style::px(8))
            .margin_top(style::px(10))
            .margin_bottom(style::px(10))
            .homogeneous(true)
            .build();
        for (icon, key, mode) in [
            ("alp:folder", "picker.finder", Mode::Finder),
            ("alp:pics", "picker.gallery", Mode::Gallery),
        ] {
            let inside = gtk4::Box::builder()
                .spacing(style::px(8))
                .halign(gtk4::Align::Center)
                .build();
            inside.append(&style::glyph(icon, Tone::Blue, 19));
            inside.append(&gtk4::Label::new(Some(&t.t(key))));
            let b = gtk4::Button::builder()
                .child(&inside)
                .css_classes(["pill", "two-ways"])
                .build();
            let me = self.clone();
            b.connect_clicked(move |_| me.pick(mode));
            two.append(&b);
        }
        // The picker shows the archive's files, never the Secret folder's.
        if !self.secret.get() {
            self.list.append(&two);
        }
        if !c.path.is_empty() {
            let r = row(
                "folder-symbolic",
                Tone::Warn,
                &t.t("export3.from"),
                &c.path.join(" › "),
            );
            let me = self.clone();
            r.add_suffix(&self.button("export3.from.all", false, move || {
                me.choice.borrow_mut().path.clear();
                me.draw();
                me.find(Duration::ZERO);
            }));
            rows.push(r.upcast());
        }
        let place = |n: Option<usize>| n.map_or(0, |n| n as u32 + 1);
        // Which device?
        let devices = self.devices.borrow().clone();
        let mut words = vec![t.t("export3.device.any")];
        words.extend(devices.iter().cloned());
        let (r, d) = menu_row(
            &t.t("export3.device"),
            "",
            &words,
            place(devices.iter().position(|x| Some(x) == c.device.as_ref())),
        );
        let me = self.clone();
        d.connect_selected_notify(move |d| {
            let n = (d.selected() as usize).checked_sub(1);
            me.choice.borrow_mut().device = n.and_then(|n| devices.get(n).cloned());
            me.find(Duration::ZERO);
        });
        rows.push(r.upcast());
        // What kind of files?
        let mut words = vec![t.t("files3.types.all")];
        words.extend(FileType::ALL.map(|k| t.t(k.label_key())));
        let (r, d) = menu_row(
            &t.t("export3.kind"),
            "",
            &words,
            place(FileType::ALL.iter().position(|k| Some(*k) == c.kind)),
        );
        let me = self.clone();
        d.connect_selected_notify(move |d| {
            let n = (d.selected() as usize).checked_sub(1);
            me.choice.borrow_mut().kind = n.and_then(|n| FileType::ALL.get(n).copied());
            me.find(Duration::ZERO);
        });
        rows.push(r.upcast());
        // What are you looking for?
        let e = gtk4::Entry::builder()
            .text(c.search.as_str())
            .valign(gtk4::Align::Center)
            .width_request(style::px(200))
            .build();
        style::name(&e, &t.t("export3.search"));
        let r = adw::ActionRow::builder()
            .use_markup(false)
            .title(t.t("export3.search"))
            .subtitle(t.t("export3.search.sub"))
            .build();
        r.add_suffix(&e);
        *self.typing.borrow_mut() = Some(e.clone());
        let me = self.clone();
        e.connect_changed(move |e| {
            me.choice.borrow_mut().search = e.text().to_string();
            me.find(TYPED);
        });
        rows.push(r.upcast());
        // Found so many.
        let r = row("system-search-symbolic", Tone::Blue, "", "");
        *self.found.borrow_mut() = Some(r.clone());
        rows.push(r.upcast());
        // Save to.
        let disks = self.disks.borrow().clone();
        let words: Vec<String> = if disks.is_empty() {
            vec![t.t("export3.to.none")]
        } else {
            self.disk_words().into_iter().map(|d| d.1).collect()
        };
        let on = disks
            .iter()
            .position(|m| Some(&m.id) == c.media.as_ref())
            .map_or(if disks.is_empty() { 0 } else { NONE_PICKED }, |n| n as u32);
        let (r, d) = menu_row(&t.t("export3.to"), "", &words, on);
        d.set_sensitive(!disks.is_empty());
        let me = self.clone();
        d.connect_selected_notify(move |d| {
            me.choice.borrow_mut().media = disks.get(d.selected() as usize).map(|m| m.id.clone());
            me.say_found();
        });
        rows.push(r.upcast());
        self.list
            .append(&boxed(&rows.iter().collect::<Vec<&gtk4::Widget>>()));
        self.list.append(&if self.secret.get() {
            style::Note::new("warn", &t.t("secret.export.note")).root
        } else {
            style::Note::new("", &t.t("export3.open")).root
        });
        let go = self.button("export3.go", true, || {});
        let me = self.clone();
        go.connect_clicked(move |b| {
            b.set_sensitive(false);
            let ask = me.choice.borrow().ask();
            let path = if me.secret.get() {
                "live/secret/out"
            } else {
                "live/files/export/start"
            };
            me.ask(path, ask);
        });
        self.foot.append(&go);
        *self.go.borrow_mut() = Some(go);
        self.say_found();
    }

    fn say_found(&self) {
        let t = &self.ctx.texts;
        let n = self.files.get();
        let r = self.found.borrow().clone();
        if let Some(r) = r {
            r.set_title(&match n {
                None => t.t("export3.finding"),
                Some(n) if self.reading.get() => {
                    t.fill("export3.reading.found", &[("n", &n.to_string())])
                }
                Some(0) => t.t("export3.found.none"),
                Some(n) => count(t, "export3.found", n),
            });
        }
        let b = self.go.borrow().clone();
        if let Some(b) = b {
            // While the list is read the copy waits for it.
            let some = n.is_some_and(|n| n > 0 || self.reading.get());
            let to = self.choice.borrow().media.clone();
            let there = self
                .disks
                .borrow()
                .iter()
                .any(|m| Some(&m.id) == to.as_ref());
            b.set_sensitive(some && there);
        }
    }

    /// Ask alpd how many files the choice finds, after `wait`.
    fn find(self: &Rc<Self>, wait: Duration) {
        let my = self.seq.get() + 1;
        self.seq.set(my);
        self.files.set(None);
        self.reading.set(false);
        let r = self.found.borrow().clone();
        if let Some(r) = r {
            r.set_subtitle("");
        }
        self.say_found();
        let me = self.clone();
        glib::timeout_add_local_once(wait, move || me.ask_found(my));
    }

    fn ask_found(self: &Rc<Self>, my: u32) {
        if self.seq.get() != my {
            return;
        }
        let ask = self.choice.borrow().ask();
        let me = self.clone();
        let path = if self.secret.get() {
            "live/secret/find"
        } else {
            "live/files/export/find"
        };
        self.ctx.post(path, ask, move |r| {
            if me.seq.get() != my {
                return;
            }
            match r {
                Ok(v) => {
                    if me.failed.replace(false) {
                        me.note.set("");
                    }
                    if !me.found_now(&v) {
                        return;
                    }
                    // Again, quietly, until the numbers are the whole ones.
                    if me.reading.get() {
                        glib::timeout_add_local_once(Duration::from_secs(3), move || {
                            me.ask_found(my);
                        });
                    }
                }
                Err(e) => {
                    me.failed.set(true);
                    me.note.say("bad", &me.ctx.err_text(&e));
                    // "Finding" stays true: once more while someone waits.
                    glib::timeout_add_local_once(Duration::from_secs(5), move || {
                        if me.ctx.stack.visible_child_name().as_deref() == Some(PAGE) {
                            me.ask_found(my);
                        }
                    });
                }
            }
        });
    }

    /// `false`: the chosen device is not there any more, and what is found
    /// without it is asked for.
    fn found_now(self: &Rc<Self>, v: &Value) -> bool {
        self.files.set(Some(v["files"].as_u64().unwrap_or(0)));
        self.reading.set(v["reading"] == true);
        let devices: Vec<String> = v["devices"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|d| d.as_str().map(str::to_string))
            .collect();
        // The menu of devices is known now (the first time).
        if *self.devices.borrow() != devices {
            let gone = {
                let mut c = self.choice.borrow_mut();
                let gone = c.device.as_ref().is_some_and(|d| !devices.contains(d));
                if gone {
                    c.device = None;
                }
                gone
            };
            *self.devices.borrow_mut() = devices;
            self.draw();
            if gone {
                self.find(Duration::ZERO);
                return false;
            }
        }
        self.say_found();
        let bytes = v["bytes"].as_u64().unwrap_or(0);
        let r = self.found.borrow().clone();
        if let Some(r) = r
            && bytes > 0
        {
            r.set_subtitle(&import_view::size(bytes));
        }
        true
    }

    fn ask(self: &Rc<Self>, path: &'static str, body: Value) {
        self.ask_from(path, body, None);
    }

    /// `b` was made grey by the press: a refused request gives it back.
    fn ask_from(self: &Rc<Self>, path: &'static str, body: Value, b: Option<gtk4::Button>) {
        self.note.set("");
        let me = self.clone();
        self.ctx.post(path, body, move |r| {
            if let Err(e) = r {
                if let Some(b) = b {
                    b.set_sensitive(true);
                }
                me.note.say("bad", &me.ctx.err_text(&e));
                me.say_found();
            }
            me.ctx.refresh();
        });
    }
}
