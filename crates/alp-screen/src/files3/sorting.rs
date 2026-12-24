// SPDX-License-Identifier: AGPL-3.0-or-later
//! Photos under the phone that sent them (demo 0.42, ADR 0077): photos are
//! chosen on a phone's page and in Other files, then moved to a phone or
//! tagged, and that can be undone. alpd changes only their place on the
//! Files page, never the photos.

use super::*;
use alp_screen::files_view::{FOLDER_MOST, MOVE_FOLDERS, Marks, TAG_MOST, how_many, tag_choices};

/// What was done goes by itself after this long.
const SAID: Duration = Duration::from_secs(60);

type Changed = Rc<dyn Fn(&FileItem) -> bool>;

/// Which photos are chosen, and the ticks that show it.
#[derive(Default)]
pub(super) struct Marking {
    /// The page lets photos be chosen.
    on: Cell<bool>,
    marks: RefCell<Marks>,
    /// The ticks of the rows there are, with their file.
    ticks: RefCell<Vec<(glib::WeakRef<gtk4::CheckButton>, String)>>,
    /// The ticks are being set, not used.
    setting: Cell<bool>,
    changed: RefCell<Option<Changed>>,
}

impl Marking {
    pub(super) fn is_on(&self) -> bool {
        self.on.get()
    }

    /// A tick for the row of `f`, and a press anywhere on `row` ticks it
    /// (a double press opens the file and leaves the tick as it was).
    pub(super) fn tick(self: &Rc<Self>, row: &gtk4::Box, f: &FileItem, name: &str) -> gtk4::Widget {
        let b = gtk4::CheckButton::builder()
            .active(self.marks.borrow().has(&f.id))
            // A press goes to the row; from the keyboard it is reached.
            .can_target(false)
            .valign(gtk4::Align::Center)
            .css_classes(["files-ck"])
            .build();
        style::say(&b, name);
        dress(&b, row);
        let w = Rc::downgrade(self);
        let (file, r) = (f.clone(), row.downgrade());
        b.connect_toggled(move |b| {
            if let Some(r) = r.upgrade() {
                dress(b, &r);
            }
            if let Some(me) = w.upgrade()
                && !me.setting.get()
            {
                let to = me.changed.borrow().clone();
                if to.is_some_and(|to| !to(&file)) {
                    me.setting.set(true);
                    b.set_active(false);
                    me.setting.set(false);
                }
            }
        });
        let click = gtk4::GestureClick::new();
        let t = b.downgrade();
        click.connect_pressed(move |_, _, _, _| {
            if let Some(b) = t.upgrade() {
                b.set_active(!b.is_active());
            }
        });
        row.add_controller(click);
        let mut l = self.ticks.borrow_mut();
        l.retain(|(w, _)| w.upgrade().is_some());
        l.push((b.downgrade(), f.id.clone()));
        b.upcast()
    }

    /// Every tick as the choice is now.
    fn show(&self) {
        self.setting.set(true);
        let l: Vec<_> = self.ticks.borrow().clone();
        for (b, id) in l {
            if let Some(b) = b.upgrade() {
                b.set_active(self.marks.borrow().has(&id));
            }
        }
        self.setting.set(false);
    }

    fn set(&self, m: Marks) {
        self.marks.replace(m);
        self.show();
    }
}

fn dress(b: &gtk4::CheckButton, row: &gtk4::Box) {
    if b.is_active() {
        row.add_css_class("files-marked");
    } else {
        row.remove_css_class("files-marked");
    }
}

/// The tags of a file, each in a small pill.
pub(super) fn tag_pills(tags: &[String]) -> gtk4::Box {
    let b = gtk4::Box::builder()
        .halign(gtk4::Align::Center)
        .valign(gtk4::Align::Center)
        .build();
    style::wrap(&b, 4);
    for t in tags {
        let l = line(t, &["files-tag"], 0);
        l.set_max_width_chars(14);
        b.append(&l);
    }
    b
}

/// The words at the top of a page, and the bar under its files. After a change
/// the bar says what was done and has Undo, until something is chosen again:
/// so it covers no photo and moves nothing.
pub(super) struct Bar {
    pub(super) info: gtk4::Box,
    info_words: gtk4::Label,
    pub(super) act: gtk4::Box,
    count: gtk4::Label,
    all: gtk4::Button,
    clear: gtk4::Button,
    tag: gtk4::Button,
    go: gtk4::Button,
    said: gtk4::Box,
    said_words: gtk4::Label,
    undo: gtk4::Button,
    close: gtk4::Button,
    /// What Undo takes back; its message is that of `said_no`.
    undo_no: Cell<u64>,
    said_no: Cell<u32>,
    /// There is something said.
    says: Cell<bool>,
}

impl Bar {
    pub(super) fn new(ctx: &Ctx) -> Self {
        let info = col(2);
        info.add_css_class("files-info");
        info.set_visible(false);
        let info_words = style::text("", &[], false);
        info_words.set_max_width_chars(-1);
        info.append(&info_words);
        let act = gtk4::Box::builder()
            .css_classes(["files-act"])
            .visible(false)
            .build();
        let button = |key: &str, classes: &[&str]| {
            gtk4::Button::builder()
                .label(ctx.t(key))
                .css_classes(classes.to_vec())
                .valign(gtk4::Align::Center)
                .build()
        };
        act.set_spacing(style::px(10));
        let count = line("", &["files-act-count"], 0);
        let all = button("files3.sort.all", &["flat", "files-tool"]);
        let clear = button("files3.sort.clear", &["flat", "files-tool"]);
        let tag = button("files3.sort.tag", &["flat", "files-tool"]);
        let go = button("files3.sort.move", &["suggested-action", "files-act-go"]);
        let said = gtk4::Box::builder()
            .spacing(style::px(6))
            .accessible_role(gtk4::AccessibleRole::Status)
            .visible(false)
            .build();
        let said_words = line("", &["files-act-count"], 0);
        said_words.set_wrap(true);
        said_words.set_lines(2);
        let undo = button("files3.sort.undo", &["flat", "files-tool", "files-undo"]);
        let close = button("files3.sort.close", &["flat", "files-tool"]);
        close.set_label("✕");
        style::name(&close, &ctx.t("files3.sort.close"));
        said.append(&said_words);
        said.append(&undo);
        said.append(&close);
        act.append(&count);
        act.append(&said);
        act.append(&all);
        act.append(&clear);
        act.append(&gtk4::Box::builder().hexpand(true).build());
        act.append(&tag);
        act.append(&go);
        Self {
            info,
            info_words,
            act,
            count,
            all,
            clear,
            tag,
            go,
            said,
            said_words,
            undo,
            close,
            undo_no: Cell::new(0),
            said_no: Cell::new(0),
            says: Cell::new(false),
        }
    }

    fn say(&self, words: &str, undo: Option<u64>) {
        self.said_words.set_label(words);
        self.undo.set_visible(undo.is_some());
        self.undo_no.set(undo.unwrap_or(0));
        self.says.set(true);
        let my = self.said_no.get().wrapping_add(1);
        self.said_no.set(my);
    }
}

/// A row of round choices, one of them chosen; pressed, it empties `own`.
fn chips(names: &[String], first: Option<&str>, own: &gtk4::Entry) -> (gtk4::Box, Chosen) {
    let b = gtk4::Box::builder().build();
    style::wrap(&b, 8);
    let mut all: Vec<gtk4::ToggleButton> = Vec::new();
    for n in names {
        let l = line(n, &[], 0);
        l.set_max_width_chars(24);
        let c = gtk4::ToggleButton::builder()
            .child(&l)
            .active(first == Some(n.as_str()))
            .css_classes(["flat", "files-chip"])
            .build();
        if let Some(a) = all.first() {
            c.set_group(Some(a));
        }
        let own = own.clone();
        c.connect_clicked(move |c| {
            c.set_active(true);
            own.set_text("");
        });
        b.append(&c);
        all.push(c);
    }
    let names = names.to_vec();
    let (typed, l) = (own.clone(), all.clone());
    let chosen: Chosen = Rc::new(move || {
        let t = typed.text().trim().to_string();
        if !t.is_empty() {
            return Some(t);
        }
        let n = l.iter().position(|c| c.is_active())?;
        Some(names[n].clone())
    });
    // One's own name wins, and is seen to.
    own.connect_changed(move |e| {
        if !e.text().trim().is_empty() {
            all.iter().for_each(|c| c.set_active(false));
        }
    });
    (b, chosen)
}

type Chosen = Rc<dyn Fn() -> Option<String>>;

impl FilesUi {
    /// Once, when the page is made.
    pub(super) fn wire_sorting(self: &Rc<Self>) {
        let w = Rc::downgrade(self);
        self.marking.changed.replace(Some(Rc::new(move |f| {
            let Some(me) = w.upgrade() else { return true };
            let taken = me.marking.marks.borrow_mut().flip(f);
            if !taken {
                me.note.say("warn", &me.ctx.t("files3.sort.most"));
            }
            me.draw_act();
            taken
        })));
        let on = |b: &gtk4::Button, f: fn(&Rc<Self>)| {
            let w = Rc::downgrade(self);
            b.connect_clicked(move |_| {
                if let Some(me) = w.upgrade() {
                    f(&me);
                }
            });
        };
        on(&self.bar.all, |me| {
            let m = Marks::all(&me.query.borrow());
            me.marking.set(m);
            me.draw_act();
        });
        on(&self.bar.clear, |me| {
            me.marking.set(Marks::default());
            me.draw_act();
        });
        on(&self.bar.tag, |me| me.ask_tag());
        on(&self.bar.go, |me| me.ask_place());
        on(&self.bar.undo, |me| me.undo());
        on(&self.bar.close, |me| me.unsay());
    }

    /// Before the rows of a folder are drawn. Another folder or question:
    /// nothing is chosen there yet. True: the rows get ticks, or lose them.
    pub(super) fn sorting_here(self: &Rc<Self>, q: &Query, s: &Shown) -> bool {
        let on = !self.inside.get() && s.sorts(q);
        let was = self.marking.on.replace(on);
        let mut place = q.ask(0);
        place["sort"] = Value::Null;
        if self.marked_at.replace(place.clone()) != place {
            self.marking.set(Marks::default());
        }
        for v in [
            self.grid.upcast_ref::<gtk4::Widget>(),
            self.list.upcast_ref(),
            self.last_col.upcast_ref(),
        ] {
            if on {
                v.add_css_class("marking");
            } else {
                v.remove_css_class("marking");
            }
        }
        was != on
    }

    /// The words at the top and the bar under the files.
    pub(super) fn draw_sorting(&self, q: &Query, s: &Shown) {
        let (t, b) = (&self.ctx.texts, &self.bar);
        let on = self.marking.on.get();
        let top = q.path.len() == 2 || q.device.is_some();
        let other = on && q.other_files();
        let waits = other && s.device_count(files_view::OTHER_FILES).unwrap_or(0) > 0;
        if waits {
            let n = s.device_count(files_view::OTHER_FILES).unwrap_or(0);
            let title = count(t, "files3.other.info.title", n);
            b.info_words.set_markup(&format!(
                "<b>{}</b> {}",
                glib::markup_escape_text(&title),
                glib::markup_escape_text(&t.t("files3.other.info"))
            ));
            b.info.add_css_class("warn");
        } else {
            b.info.remove_css_class("warn");
            b.info_words.set_label(&t.t(if other {
                "files3.other.none"
            } else {
                "files3.phone.info"
            }));
        }
        b.info.set_visible(on && top && s.reading.is_none());
        // The bar takes the place of the line and the note under the files,
        // so that the photos keep theirs.
        self.status_row.set_visible(!on);
        self.about.set_visible(!on && !self.inside.get());
        self.draw_act();
    }

    /// Nothing of it: the recycle bin and the Secret folder.
    pub(super) fn hide_sorting(&self) {
        self.bar.says.set(false);
        self.bar.info.set_visible(false);
        self.bar.act.set_visible(false);
    }

    fn chosen_words(&self) -> (u64, String) {
        let (m, s) = (self.marking.marks.borrow(), self.shown.borrow());
        let n = m.count(s.all);
        (n, how_many(&self.ctx.texts, n, m.photos(&s)))
    }

    fn draw_act(&self) {
        let (t, b) = (&self.ctx.texts, &self.bar);
        let (n, what) = self.chosen_words();
        let (all, other) = (self.shown.borrow().all, self.query.borrow().other_files());
        let says = b.says.get() && n == 0;
        b.act
            .set_visible(self.marking.on.get() && (says || !(other && all == 0)));
        b.count.set_visible(!says);
        b.said.set_visible(says);
        b.count.set_label(&if n == 0 {
            t.t("files3.sort.pick")
        } else {
            t.fill("files3.sort.selected", &[("what", &what)])
        });
        // Only where every photo is on the page itself, in no folder.
        b.all.set_visible(other && n < all);
        b.clear.set_visible(n > 0);
        b.tag.set_sensitive(n > 0);
        b.go.set_sensitive(n > 0);
    }

    fn sort_dialog(
        &self,
        title: &str,
        sub: &str,
        inside: &gtk4::Box,
        go: &str,
    ) -> adw::AlertDialog {
        let d = adw::AlertDialog::new(Some(title), Some(sub));
        d.set_extra_child(Some(inside));
        d.add_responses(&[("cancel", &self.ctx.t("common.cancel")), ("go", go)]);
        d.set_response_appearance("go", adw::ResponseAppearance::Suggested);
        d.set_default_response(Some("go"));
        d.set_close_response("cancel");
        self.asking.replace(Some(d.downgrade()));
        d
    }

    /// "Move to a phone…"
    fn ask_place(self: &Rc<Self>) {
        let t = &self.ctx.texts;
        let (n, what) = self.chosen_words();
        if n == 0 {
            return;
        }
        let s = self.shown.borrow().clone();
        let usual = self.marking.marks.borrow().usual(&s);
        let inside = col(6);
        let phones = col(6);
        let mut all: Vec<gtk4::ToggleButton> = Vec::new();
        for p in &s.phones {
            let row = gtk4::Box::builder().spacing(style::px(10)).build();
            row.append(&style::glyph("alp:phone", Tone::Bad, 18));
            row.append(&line(p, &["files-opt-name"], 0));
            let b = gtk4::ToggleButton::builder()
                .child(&row)
                .active(s.phones.len() == 1)
                .css_classes(["flat", "files-opt"])
                .build();
            if let Some(a) = all.first() {
                b.set_group(Some(a));
            }
            b.connect_clicked(|b| b.set_active(true));
            phones.append(&b);
            all.push(b);
        }
        if all.is_empty() {
            phones.append(&style::text(&t.t("files3.move.nophone"), &[], false));
        }
        let scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(style::px(190))
            .child(&phones)
            .build();
        inside.append(&scroll);
        inside.append(&style::text(
            &t.t("files3.move.folder"),
            &["files-opt-name"],
            false,
        ));
        let own = gtk4::Entry::builder()
            .placeholder_text(t.t("files3.move.own"))
            .max_length(FOLDER_MOST)
            .activates_default(true)
            .build();
        style::say(&own, &t.t("files3.move.own"));
        // The first of its kind, else "Other", as alpd would name it.
        let names = MOVE_FOLDERS.map(String::from);
        let first = if names.contains(&usual) {
            &usual
        } else {
            &names[2]
        };
        let (row, folder) = chips(&names, Some(first.as_str()), &own);
        inside.append(&row);
        inside.append(&own);
        let d = self.sort_dialog(
            &t.fill("files3.move.title", &[("what", &what)]),
            &t.t("files3.move.sub"),
            &inside,
            &t.fill("files3.move.go", &[("what", &what)]),
        );
        d.set_response_enabled("go", all.iter().any(|b| b.is_active()));
        for b in &all {
            let d = d.downgrade();
            b.connect_toggled(move |b| {
                if b.is_active()
                    && let Some(d) = d.upgrade()
                {
                    d.set_response_enabled("go", true);
                }
            });
        }
        let me = self.clone();
        d.connect_response(None, move |_, r| {
            let to = all.iter().position(|b| b.is_active());
            // An emptied name of one's own: where they would stand by
            // themselves.
            let folder = folder().unwrap_or_else(|| MOVE_FOLDERS[2].to_string());
            if let (Some(n), "go") = (to, r) {
                let phone = s.phones[n].clone();
                let ask = json!({"picked": me.marking.marks.borrow().picked(),
                    "device": phone, "folder": folder});
                me.change("live/files/place", ask, move |t, what| {
                    t.fill(
                        "files3.move.done",
                        &[("what", what), ("phone", &phone), ("folder", &folder)],
                    )
                });
            }
        });
        d.present(Some(&self.ctx.stack));
    }

    /// "Add a tag…"
    fn ask_tag(self: &Rc<Self>) {
        let t = &self.ctx.texts;
        let (n, what) = self.chosen_words();
        if n == 0 {
            return;
        }
        let inside = col(10);
        let own = gtk4::Entry::builder()
            .placeholder_text(t.t("files3.tag.own"))
            .max_length(TAG_MOST)
            .activates_default(true)
            .build();
        style::say(&own, &t.t("files3.tag.own"));
        let names = tag_choices(t, &self.shown.borrow().tags);
        let (row, tag) = chips(&names, None, &own);
        inside.append(&row);
        inside.append(&own);
        let d = self.sort_dialog(
            &t.fill("files3.tag.title", &[("what", &what)]),
            &t.t("files3.tag.sub"),
            &inside,
            &t.t("files3.tag.go"),
        );
        d.set_response_enabled("go", false);
        // Something to tag with first.
        let check: Rc<dyn Fn()> = {
            let (d, tag) = (d.downgrade(), tag.clone());
            Rc::new(move || {
                if let Some(d) = d.upgrade() {
                    d.set_response_enabled("go", tag().is_some());
                }
            })
        };
        let c = check.clone();
        own.connect_changed(move |_| c());
        let mut chip = row.first_child();
        while let Some(w) = chip {
            chip = w.next_sibling();
            if let Some(b) = w.downcast_ref::<gtk4::ToggleButton>() {
                let c = check.clone();
                b.connect_toggled(move |_| c());
            }
        }
        let me = self.clone();
        d.connect_response(None, move |_, r| {
            if let (Some(tag), "go") = (tag(), r) {
                let ask = json!({"picked": me.marking.marks.borrow().picked(), "tag": tag});
                me.change("live/files/tag", ask, move |t, what| {
                    t.fill("files3.tag.done", &[("tag", &tag), ("what", what)])
                });
            }
        });
        d.present(Some(&self.ctx.stack));
    }

    /// Ask alpd for the change, then say what was done and offer Undo.
    fn change(
        self: &Rc<Self>,
        path: &'static str,
        ask: Value,
        words: impl Fn(&alp_screen::i18n::Texts, &str) -> String + 'static,
    ) {
        let photos = self.marking.marks.borrow().photos(&self.shown.borrow());
        self.bar.act.set_sensitive(false);
        let me = self.clone();
        self.ctx.post(path, ask, move |r| {
            me.bar.act.set_sensitive(true);
            match r {
                Ok(v) => {
                    let t = &me.ctx.texts;
                    let n = v["files"].as_u64().unwrap_or(0);
                    me.said(&words(t, &how_many(t, n, photos)), v["undo"].as_u64());
                    me.marking.set(Marks::default());
                    me.load(true);
                }
                Err(e) => me.note.say("bad", &me.ctx.err_text(&e)),
            }
        });
    }

    fn said(self: &Rc<Self>, words: &str, undo: Option<u64>) {
        self.bar.say(words, undo);
        let my = self.bar.said_no.get();
        let w = Rc::downgrade(self);
        glib::timeout_add_local_once(SAID, move || {
            if let Some(me) = w.upgrade()
                && me.bar.said_no.get() == my
            {
                me.unsay();
            }
        });
        self.draw_act();
    }

    fn unsay(&self) {
        self.bar.says.set(false);
        self.draw_act();
    }

    fn undo(self: &Rc<Self>) {
        self.bar.undo.set_sensitive(false);
        let (me, n) = (self.clone(), self.bar.undo_no.get());
        self.ctx
            .post("live/files/undo", json!({"undo": n}), move |r| {
                me.bar.undo.set_sensitive(true);
                match r {
                    Ok(_) => {
                        me.said(&me.ctx.t("files3.sort.undone"), None);
                        me.marking.set(Marks::default());
                        me.load(true);
                    }
                    Err(e) => {
                        me.unsay();
                        me.note.say("bad", &me.ctx.err_text(&e));
                    }
                }
            });
    }
}
