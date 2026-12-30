// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Gallery > People in photos (ADR 0052, decision 8), built only from the
//! 0.28 demo's Settings patterns: a row with Open,
//! a sub page with Back (as the demo's Disks manager), rows with an icon
//! square, a title, one line and small buttons, a switch row (as Easy mode),
//! and the password and the slide before anything is erased (as Easy mode
//! and Remove phone).
//!
//! The page draws [`alp_screen::people_view`] over alpd's `faces/review`;
//! every answer goes back to alpd and the lists are read again. Names come
//! from the family and the photo service, so rows show them as plain text.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use alp_screen::people_view::{self, Action, FaceBox, Group, Person, Reply, Review, State};
use gtk4::prelude::*;
use gtk4::{gdk, gdk_pixbuf, gio, glib};
use libadwaita as adw;
use libadwaita::prelude::*;

use zeroize::Zeroizing;

use crate::dialogs::{self, Confirm, Ctx, Danger};
use crate::pages::row;
use crate::style::{self, Tone};

/// Largest face picture read from alpd (a preview JPEG).
const PICTURE_MAX: usize = 4 * 1024 * 1024;

/// Most faces kept: about 31 MB at double scale.
const KEPT: usize = 1000;

/// The page's name in the window's stack.
const PAGE: &str = "people";

pub struct PeoplePage {
    ctx: Ctx,
    /// The sub page (title, Back, the rows).
    window: gtk4::Box,
    switch: adw::SwitchRow,
    about: adw::PreferencesGroup,
    question: adw::PreferencesGroup,
    groups: adw::PreferencesGroup,
    people: adw::PreferencesGroup,
    /// Rows drawn for the current lists, removed before the next draw.
    drawn: RefCell<Vec<(adw::PreferencesGroup, gtk4::Widget)>>,
    state: RefCell<Option<State>>,
    all_groups: Cell<bool>,
    /// Names typed and not saved yet, by group: the rows are drawn anew.
    typed: RefCell<HashMap<String, String>>,
    /// The switch is being set by the page, not by a person.
    quiet: Cell<bool>,
    /// Faces already cut, by photo, place in it and size.
    pictures: RefCell<HashMap<String, gdk::Texture>>,
    /// Pictures asked for, with the rows that wait for them.
    reading: RefCell<HashMap<String, Vec<ShowFace>>>,
    /// The last question for the lists.
    read: Cell<u32>,
    /// The row in Settings > Gallery, its line kept up to date.
    entry: adw::ActionRow,
}

type ShowFace = Box<dyn Fn(&gdk::Texture)>;

impl PeoplePage {
    /// `back` returns to Settings > Gallery.
    pub fn new(ctx: &Ctx, back: impl Fn() + 'static) -> Rc<Self> {
        let page = adw::PreferencesPage::new();
        page.set_vexpand(true);

        let top = adw::PreferencesGroup::new();
        let switch = adw::SwitchRow::builder()
            .title(ctx.t("people3.switch"))
            .subtitle(ctx.t("people3.off.sub"))
            .use_markup(false)
            .build();
        switch.add_prefix(&style::chip("alp:person", Tone::Blue, 20));
        top.add(&switch);
        page.add(&top);

        let about = adw::PreferencesGroup::new();
        for (k, icon, tone) in [
            ("people3.private", "alp:lockC", Tone::Ok),
            ("people3.slow", "alp:clock", Tone::Blue),
        ] {
            about.add(&row(&ctx.t(k), "", icon, tone));
        }
        page.add(&about);

        let question = adw::PreferencesGroup::builder()
            .title(ctx.t("people3.q.head"))
            .build();
        let groups = adw::PreferencesGroup::builder()
            .title(ctx.t("people3.groups.title"))
            .description(ctx.t("people3.groups.sub"))
            .build();
        style::group_more(&groups);
        let people = adw::PreferencesGroup::builder()
            .title(ctx.t("people3.people.title"))
            .build();
        for g in [&question, &groups, &people] {
            g.set_visible(false);
            page.add(g);
        }
        let window = dialogs::sub_window(
            ctx,
            &ctx.t("people3.title"),
            Some(&ctx.t("people3.sub")),
            None,
            back,
            &page,
        );

        let entry = row(
            &ctx.t("people3.title"),
            &ctx.t("people3.row.off"),
            "alp:person",
            Tone::Blue,
        );
        let open = style::button("go-next-symbolic", &ctx.t("set.open"), &[]);
        open.set_valign(gtk4::Align::Center);
        entry.add_suffix(&open);

        let me = Rc::new(PeoplePage {
            ctx: ctx.clone(),
            window,
            switch,
            about,
            question,
            groups,
            people,
            drawn: RefCell::new(Vec::new()),
            state: RefCell::new(None),
            all_groups: Cell::new(false),
            typed: RefCell::default(),
            quiet: Cell::new(false),
            pictures: RefCell::new(HashMap::new()),
            reading: RefCell::default(),
            read: Cell::new(0),
            entry,
        });
        let m = Rc::downgrade(&me);
        open.connect_clicked(move |_| {
            if let Some(m) = m.upgrade() {
                m.open();
            }
        });
        let m = Rc::downgrade(&me);
        me.switch.connect_active_notify(move |row| {
            if let Some(m) = m.upgrade()
                && !m.quiet.get()
            {
                m.switched(row.is_active());
            }
        });
        me
    }

    /// The row for Settings > Gallery: name, state, Open.
    pub fn row(&self) -> &adw::ActionRow {
        &self.entry
    }

    /// Shows the page and reads the lists.
    pub fn open(self: &Rc<Self>) {
        self.ctx.show_page(PAGE, &self.window);
        self.reload();
    }

    /// Reads the lists from alpd and draws them.
    pub fn reload(self: &Rc<Self>) {
        let me = self.clone();
        let my = self.read.get().wrapping_add(1);
        self.read.set(my);
        self.ctx.run(
            |c| c.get("live/faces/review").map(|v| people_view::parse(&v)),
            move |r| match r {
                // Asked again since: that answer counts.
                _ if me.read.get() != my => {}
                Ok(Ok(s)) => me.draw(s),
                Ok(Err(_)) => {
                    me.set_switch(false);
                    me.ctx.note.say("bad", &me.ctx.t("people3.unavailable"));
                }
                Err(e) => {
                    me.set_switch(false);
                    me.ctx.fail(&e);
                }
            },
        );
    }

    fn act(self: &Rc<Self>, a: Action) {
        let me = self.clone();
        // One answer to a question: the other buttons wait too.
        let hold = |on: bool| [&self.question, &self.groups].map(|g| g.set_sensitive(on));
        hold(false);
        self.ctx.post(a.path(), a.body(), move |r| {
            for g in [&me.question, &me.groups] {
                g.set_sensitive(true);
            }
            if let Err(e) = r {
                me.ctx.fail(&e);
            }
            me.reload();
        });
    }

    fn switched(self: &Rc<Self>, on: bool) {
        if on {
            let me = self.clone();
            return self
                .ctx
                .post(Action::TurnOn.path(), Action::TurnOn.body(), move |r| {
                    if let Err(e) = r {
                        // Not on: the switch goes back at once, whatever the
                        // list says after (QA 0.3.0 #2: it stayed on).
                        me.set_switch(false);
                        me.ctx.fail(&e);
                    }
                    me.reload();
                });
        }
        // Off erases every name: the password, then the slide (as the demo
        // does before anything is lost). The switch stays on until then.
        self.set_switch(true);
        let me = self.clone();
        dialogs::ask_password(&self.ctx, &self.switch, "people3.off.pw", move |pw| {
            me.erase_page(
                pw,
                me.ctx.t("people3.off.title"),
                me.ctx.t("people3.off.lead"),
                me.ctx.t("people3.off.lose"),
                me.ctx.t("people3.off.slide"),
                me.ctx.t("people3.off.done"),
                Action::TurnOff,
            );
        });
    }

    /// The demo's warning page with the slide, for turning off and for
    /// deleting a person. Back on the People page after it, either way.
    #[allow(clippy::too_many_arguments)]
    fn erase_page(
        self: &Rc<Self>,
        // alpd checks it again before anything is erased.
        password: Zeroizing<String>,
        title: String,
        lead: String,
        lose: String,
        slide: String,
        done: String,
        action: Action,
    ) {
        let ctx = &self.ctx;
        let (me1, me2) = (self.clone(), self.clone());
        let done = Rc::new(done);
        dialogs::danger(
            ctx,
            Danger {
                step: None,
                title,
                lead,
                lose: vec![lose],
                keep: vec![ctx.t("people3.keep")],
                warn: Some(ctx.t("people3.backups")),
                confirm: Confirm::Slide(slide),
                working: None,
                on_cancel: Rc::new(move || me1.open()),
                on_confirm: Rc::new(move |h| {
                    h.working();
                    let (me, done) = (me2.clone(), done.clone());
                    me2.ctx.post(
                        action.path(),
                        action.body_with_password(&password),
                        move |r| match r {
                            Ok(_) => {
                                let back = me.clone();
                                dialogs::done_page(&me.ctx, &done, None, None, move || back.open());
                            }
                            Err(e) => h.fail(&e),
                        },
                    );
                }),
                extra: None,
            },
        );
    }

    fn set_switch(&self, on: bool) {
        self.quiet.set(true);
        self.switch.set_active(on);
        self.quiet.set(false);
    }

    fn add(&self, g: &adw::PreferencesGroup, w: &impl IsA<gtk4::Widget>) {
        g.add(w);
        self.drawn
            .borrow_mut()
            .push((g.clone(), w.clone().upcast()));
    }

    fn draw(self: &Rc<Self>, s: State) {
        for (g, w) in self.drawn.borrow_mut().drain(..) {
            g.remove(&w);
        }
        let on = matches!(s, State::On(_));
        self.set_switch(on);
        let (key, values) = people_view::summary(&s);
        let values: Vec<(&str, &str)> = values.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let summary = self.ctx.fill(key, &values);
        let mut line = summary.clone();
        if let State::On(r) = &s
            && r.answered
        {
            line = format!("{line} {}", self.ctx.t("people3.answered"));
        }
        self.switch.set_subtitle(&line);
        self.entry.set_subtitle(&if on {
            summary
        } else {
            self.ctx.t("people3.row.off")
        });
        self.about.set_visible(!on);
        self.question.set_visible(false);
        self.groups.set_visible(false);
        self.people.set_visible(false);
        if let State::On(r) = &s {
            self.draw_question(r);
            self.draw_groups(r);
            self.draw_people(r);
        }
        *self.state.borrow_mut() = Some(s);
    }

    /// A demo row with a face picture in place of the icon square.
    fn face_row(
        self: &Rc<Self>,
        title: &str,
        sub: &str,
        face: Option<&FaceBox>,
        label: &str,
    ) -> adw::ActionRow {
        let r = adw::ActionRow::builder()
            .title(title)
            .use_markup(false)
            .build();
        if !sub.is_empty() {
            r.set_subtitle(sub);
        }
        r.add_prefix(&self.picture(face, 44, label));
        r
    }

    fn small(label: &str, classes: &[&str]) -> gtk4::Button {
        gtk4::Button::builder()
            .label(label)
            .valign(gtk4::Align::Center)
            .css_classes(classes.to_vec())
            .build()
    }

    fn draw_question(self: &Rc<Self>, r: &Review) {
        let Some((q, more)) = people_view::current_question(r) else {
            return;
        };
        self.question.set_visible(true);
        let mut lines = Vec::new();
        if q.faces > 1 {
            lines.push(
                self.ctx
                    .fill("people3.q.burst", &[("n", &q.faces.to_string())]),
            );
        }
        if more > 0 {
            lines.push(self.ctx.fill(
                people_view::counted("people3.q.more", more as u64),
                &[("n", &more.to_string())],
            ));
        }
        let row = self.face_row(
            &self.ctx.fill(
                "people3.q.title",
                &[("name", &people_view::isolate(&q.name))],
            ),
            &lines.join(" "),
            q.face.as_ref(),
            &self.ctx.fill(
                "people3.face.of",
                &[("name", &people_view::isolate(&q.name))],
            ),
        );
        for reply in Reply::ALL {
            let classes: &[&str] = if reply == Reply::Yes {
                &["suggested-action"]
            } else {
                &[]
            };
            let b = Self::small(&self.ctx.t(reply.label_key()), classes);
            let (me, key, person) = (self.clone(), q.key, q.person);
            b.connect_clicked(move |b| {
                b.set_sensitive(false);
                me.act(Action::Answer { key, person, reply });
            });
            row.add_suffix(&b);
        }
        self.add(&self.question, &row);
    }

    fn draw_groups(self: &Rc<Self>, r: &Review) {
        if r.groups.is_empty() && r.more_groups == 0 {
            return;
        }
        self.groups.set_visible(true);
        let (shown, more) = people_view::groups_shown(r, self.all_groups.get());
        for g in shown {
            self.group_row(g);
        }
        if more {
            let n = (r.groups.len() - shown.len()).to_string();
            let b = Self::small(
                &self.ctx.fill("people3.groups.more", &[("n", &n)]),
                &["flat"],
            );
            b.set_halign(gtk4::Align::Start);
            b.set_margin_top(style::px(8));
            let me = self.clone();
            b.connect_clicked(move |_| {
                me.all_groups.set(true);
                let taken = me.state.borrow_mut().take();
                if let Some(s) = taken {
                    me.draw(s);
                }
            });
            self.add(&self.groups, &b);
        }
        if r.more_groups > 0 {
            let later = self.ctx.fill(
                people_view::counted("people3.groups.later", r.more_groups),
                &[("n", &r.more_groups.to_string())],
            );
            self.add(&self.groups, &style::text(&later, &["dim-label"], false));
        }
    }

    fn group_row(self: &Rc<Self>, g: &Group) {
        let row = self.face_row(
            &self.ctx.t("people3.group.title"),
            &self.ctx.fill(
                people_view::counted("people3.group.count", g.faces),
                &[("n", &g.faces.to_string())],
            ),
            g.face.as_ref(),
            &self.ctx.t("people3.face.unknown"),
        );
        let name = gtk4::Entry::builder()
            .placeholder_text(self.ctx.t("people3.group.name"))
            .max_length(people_view::MAX_NAME as i32)
            .width_chars(16)
            .valign(gtk4::Align::Center)
            .build();
        style::name(&name, &self.ctx.t("people3.group.name"));
        let typed = self.typed.borrow().get(&g.id).cloned();
        if let Some(t) = typed {
            name.set_text(&t);
        }
        let (w, id) = (Rc::downgrade(self), g.id.clone());
        name.connect_changed(move |e| {
            if let Some(me) = w.upgrade() {
                me.typed
                    .borrow_mut()
                    .insert(id.clone(), e.text().to_string());
            }
        });
        let save = Self::small(&self.ctx.t("people3.group.save"), &[]);
        let (me, id, field) = (self.clone(), g.id.clone(), name.clone());
        save.connect_clicked(move |_| match people_view::clean_name(&field.text()) {
            Ok(n) => {
                me.typed.borrow_mut().remove(&id);
                field.set_sensitive(false);
                me.act(Action::NameGroup {
                    group: id.clone(),
                    name: n,
                });
            }
            Err(k) => me.ctx.note.say("bad", &me.ctx.t(k)),
        });
        // Weak: the button holds the entry.
        let press = save.downgrade();
        name.connect_activate(move |_| {
            if let Some(b) = press.upgrade() {
                b.emit_clicked();
            }
        });
        row.add_suffix(&name);
        row.add_suffix(&save);
        self.add(&self.groups, &row);
    }

    fn draw_people(self: &Rc<Self>, r: &Review) {
        self.people.set_visible(true);
        if r.people.is_empty() {
            let none = row(
                &self.ctx.t("people3.people.none"),
                &self.ctx.t("people3.people.none.d"),
                "alp:person",
                Tone::Grey,
            );
            self.add(&self.people, &none);
            return;
        }
        for p in &r.people {
            self.person_row(p);
        }
    }

    fn person_row(self: &Rc<Self>, p: &Person) {
        let sub = p.photos.map_or_else(String::new, |n| {
            self.ctx.fill(
                people_view::counted("people3.person.photos", n),
                &[("n", &n.to_string())],
            )
        });
        let row = self.face_row(
            &people_view::title(&p.name, rtl()),
            &sub,
            p.face.as_ref(),
            &self.ctx.fill(
                "people3.face.of",
                &[("name", &people_view::isolate(&p.name))],
            ),
        );
        let rename = Self::small(&self.ctx.t("people3.rename"), &[]);
        let delete = Self::small(&self.ctx.t("people3.delete"), &[]);
        row.add_suffix(&rename);
        row.add_suffix(&delete);
        let (me, person, name) = (self.clone(), p.id, p.name.clone());
        rename.connect_clicked(move |_| me.ask_rename(person, &name));
        let (me, person, name) = (self.clone(), p.id, p.name.clone());
        delete.connect_clicked(move |b| me.ask_delete(b, person, &name));
        self.add(&self.people, &row);
    }

    fn ask_rename(self: &Rc<Self>, person: u64, name: &str) {
        let d = adw::AlertDialog::new(
            Some(&self.ctx.fill(
                "people3.rename.title",
                &[("name", &people_view::isolate(name))],
            )),
            None,
        );
        let entry = gtk4::Entry::builder()
            .text(name)
            .max_length(people_view::MAX_NAME as i32)
            .activates_default(true)
            .build();
        style::name(&entry, &self.ctx.t("people3.group.name"));
        d.set_extra_child(Some(&entry));
        d.add_responses(&[
            ("cancel", &self.ctx.t("common.cancel")),
            ("save", &self.ctx.t("people3.group.save")),
        ]);
        d.set_response_appearance("save", adw::ResponseAppearance::Suggested);
        d.set_default_response(Some("save"));
        d.set_close_response("cancel");
        let me = self.clone();
        d.connect_response(None, move |_, r| {
            if r != "save" {
                return;
            }
            match people_view::clean_name(&entry.text()) {
                Ok(name) => me.act(Action::Rename { person, name }),
                Err(k) => me.ctx.note.say("bad", &me.ctx.t(k)),
            }
        });
        d.present(Some(&self.window));
    }

    fn ask_delete(self: &Rc<Self>, from: &gtk4::Button, person: u64, name: &str) {
        let me = self.clone();
        let name = people_view::isolate(name);
        dialogs::ask_password(&self.ctx, from, "people3.delete.pw", move |pw| {
            let v = [("name", name.as_str())];
            me.erase_page(
                pw,
                me.ctx.fill("people3.delete.title", &v),
                me.ctx.fill("people3.delete.lead", &v),
                me.ctx.fill("people3.delete.lose", &v),
                me.ctx.fill("people3.delete.slide", &v),
                me.ctx.fill("people3.delete.done", &v),
                Action::Delete {
                    person,
                    forget_faces: false,
                },
            );
        });
    }

    /// A square face picture of `size` points: a person icon until (or
    /// unless) the photo is read, then the face cut from it.
    fn picture(self: &Rc<Self>, face: Option<&FaceBox>, size: i32, label: &str) -> gtk4::Widget {
        let frame = gtk4::Box::builder()
            .halign(gtk4::Align::Start)
            .valign(gtk4::Align::Center)
            .css_classes(["card"])
            .overflow(gtk4::Overflow::Hidden)
            .build();
        frame.update_property(&[gtk4::accessible::Property::Label(label)]);
        // A person drawing in the middle of the square until the face is
        // read; then the face takes its place.
        let icon = style::glyph("alp:person", Tone::Grey, size / 2);
        icon.set_size_request(style::px(size), style::px(size));
        frame.append(&icon);
        let Some(face) = face.cloned() else {
            return frame.upcast();
        };
        let px = style::px(size) * self.groups.scale_factor();
        let key = format!("{face:?} {px}");
        let show = {
            // Weak: the row may be drawn anew before the photo is read.
            let frame = frame.downgrade();
            move |t: &gdk::Texture| {
                let Some(frame) = frame.upgrade() else { return };
                // A fixed square: the picture never stretches the row.
                let img = gtk4::Image::from_paintable(Some(t));
                img.set_pixel_size(style::px(size));
                frame.remove(&icon);
                frame.append(&img);
            }
        };
        let known = self.pictures.borrow().get(&key).cloned();
        if let Some(t) = known {
            show(&t);
            return frame.upcast();
        }
        // The same photo is read once for all rows that show it.
        let mut reading = self.reading.borrow_mut();
        let waiting = reading.entry(key.clone()).or_default();
        waiting.push(Box::new(show));
        if waiting.len() > 1 {
            return frame.upcast();
        }
        drop(reading);
        let me = self.clone();
        self.ctx.run(
            move |c| {
                let bytes = c.get_face_picture(&face.asset, PICTURE_MAX).ok()?;
                cut(bytes, &face, px)
            },
            move |t| {
                let waiting = me.reading.borrow_mut().remove(&key).unwrap_or_default();
                let Some(t) = t else { return };
                for show in waiting {
                    show(&t);
                }
                let mut kept = me.pictures.borrow_mut();
                if kept.len() >= KEPT {
                    kept.clear();
                }
                kept.insert(key, t);
            },
        );
        frame.upcast()
    }
}

/// The page's direction (the language's), for names shown alone.
fn rtl() -> bool {
    gtk4::Widget::default_direction() == gtk4::TextDirection::Rtl
}

/// The face's square, cut from the full picture and no larger than `px`.
/// On a worker.
fn cut(bytes: Vec<u8>, f: &FaceBox, px: i32) -> Option<gdk::Texture> {
    /// Unpacked one at a time: a page of whole previews at once would take
    /// the screen's memory.
    static UNPACK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = UNPACK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let s = gio::MemoryInputStream::from_bytes(&glib::Bytes::from_owned(bytes));
    let all = gdk_pixbuf::Pixbuf::from_stream(&s, gio::Cancellable::NONE).ok()?;
    let (w, h) = (all.width(), all.height());
    let (x, y, side) = people_view::crop(f, w as u32, h as u32);
    let (x, y, side) = (x as i32, y as i32, side as i32);
    let px = px.min(side);
    let face = all
        .new_subpixbuf(x, y, side.min(w - x), side.min(h - y))
        .scale_simple(px, px, gdk_pixbuf::InterpType::Bilinear)?;
    Some(gdk::Texture::for_pixbuf(&face))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_small_face_is_kept_of_a_picture() {
        let all =
            gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, false, 8, 1000, 500).unwrap();
        all.fill(0x0000_00ff);
        // The face's square is 160 wide, at 420, 170 (see `crop`'s test).
        all.new_subpixbuf(420, 170, 160, 160).fill(0xff00_00ff);
        let png = all.save_to_bufferv("png", &[]).unwrap();
        let f = FaceBox {
            asset: "a".into(),
            x: 0.45,
            y: 0.4,
            w: 0.1,
            h: 0.2,
        };
        let t = cut(png.clone(), &f, 88).unwrap();
        assert_eq!((t.width(), t.height()), (88, 88));
        let mut b = vec![0u8; 88 * 88 * 4];
        t.download(&mut b, 88 * 4);
        // Blue, green, red, alpha: all of it is the face.
        assert!(b.chunks(4).all(|p| p == [0, 0, 255, 255]));
        // A face smaller than its place is not made larger.
        assert_eq!(cut(png, &f, 400).unwrap().width(), 160);
        assert!(cut(vec![1, 2, 3], &f, 88).is_none());
    }
}
