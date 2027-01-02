// SPDX-License-Identifier: AGPL-3.0-or-later
//! The Files page (demo 0.70 `files`): the finder in a window of its own,
//! and around it what the finder does not know: the Secret folder, which
//! opens in the same finder once its password was given, and the ways to
//! Import and Export.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use alp_screen::finder_view::{Source, Total, files, many};
use alp_screen::search_view;
use alp_screen::secret_view::{Moving, Phase, SecretView};
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};

use crate::dialogs::Ctx;
use crate::export_page::ExportUi;
use crate::finder::{Finder, Out};
use crate::import_page::ImportUi;
use crate::secret_page::{self, SecretUi};
use crate::style;

/// The page's name in the stack.
pub const PAGE: &str = "files3";

/// Deletes the photos that came back from a phone for good.
const RETURNED: &str = "live/secret/returned/delete";

/// What waits for the Secret folder to be opened: the choice, and how much
/// it is.
type Waiting = (Value, Total);

pub struct FilesUi {
    ctx: Ctx,
    finder: Rc<Finder>,
    import: Rc<ImportUi>,
    export: Rc<ExportUi>,
    secret: Rc<SecretUi>,
    /// The gallery's own button opened the Secret folder: its Back leads to
    /// the gallery again.
    from_gallery: Cell<bool>,
    on_gallery: RefCell<Option<Rc<dyn Fn()>>>,
    /// The page shows what is in the open Secret folder.
    inside: Cell<bool>,
    to_move: RefCell<Option<Waiting>>,
    /// The question that is on the screen.
    asking: RefCell<Option<glib::WeakRef<adw::AlertDialog>>>,
    /// The Secret folder's band, its lines, and "Change password".
    band: gtk4::Box,
    lines: gtk4::Box,
    change: gtk4::Button,
    note: style::Note,
    on_back: Box<dyn Fn()>,
}

/// The Secret folder's band: whose files these are, Change and Lock.
fn band(ctx: &Ctx) -> (gtk4::Box, gtk4::Box, gtk4::Button, gtk4::Button) {
    let b = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(style::px(8))
        .css_classes(["secret-band"])
        .visible(false)
        .build();
    b.append(&secret_page::tape());
    let row = gtk4::Box::builder().spacing(style::px(8)).build();
    let words = style::text(&ctx.t("secret.band"), &[], false);
    words.set_hexpand(true);
    row.append(&words);
    let button = |key: &str| {
        gtk4::Button::builder()
            .label(ctx.t(key))
            .valign(gtk4::Align::Center)
            .build()
    };
    let (change, lock) = (button("secret.change"), button("secret.lock"));
    row.append(&change);
    row.append(&lock);
    b.append(&row);
    let lines = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(style::px(6))
        .build();
    b.append(&lines);
    (b, lines, change, lock)
}

impl FilesUi {
    pub fn new(ctx: &Ctx, on_back: impl Fn() + 'static) -> Rc<Self> {
        Rc::new_cyclic(|weak: &std::rc::Weak<Self>| {
            let go = |f: fn(&Rc<Self>)| {
                let w = weak.clone();
                move || {
                    if let Some(me) = w.upgrade() {
                        f(&me);
                    }
                }
            };
            let w = weak.clone();
            let import = ImportUi::new(ctx, go(Self::back_here), move |at, secret| {
                if let Some(me) = w.upgrade() {
                    me.show_import(at, secret);
                }
            });
            let export = ExportUi::new(ctx, go(Self::back_here));
            let secret = SecretUi::new(ctx, go(Self::back_from_secret), go(Self::enter_secret));
            let w = weak.clone();
            let finder = Finder::new(ctx, Source::Files, move |o| {
                if let Some(me) = w.upgrade() {
                    me.told(o);
                }
            });
            let (band, lines, change, lock) = band(ctx);
            let s = secret.clone();
            change.connect_clicked(move |_| s.open_change());
            let f = go(Self::lock_secret);
            lock.connect_clicked(move |_| f());
            let note = style::Note::new("bad", "");
            let inside = gtk4::Box::builder()
                .orientation(gtk4::Orientation::Vertical)
                .build();
            inside.append(&band);
            inside.append(&note.root);
            inside.append(&finder.root);
            let back = style::button("go-previous-symbolic", &ctx.t("common.back"), &["pill"]);
            let f = go(Self::back);
            back.connect_clicked(move |_| f());
            let page = style::sheet_window(&inside, &back, &[finder.slider().upcast_ref()]);
            page.add_css_class("full");
            // What is on the page stands beside the way back.
            if let Some(row) = back.parent().and_downcast::<gtk4::Box>() {
                row.insert_child_after(&finder.status, Some(&back));
            }
            ctx.stack.add_named(&page, Some(PAGE));
            FilesUi {
                ctx: ctx.clone(),
                finder,
                import,
                export,
                secret,
                from_gallery: Cell::new(false),
                on_gallery: RefCell::default(),
                inside: Cell::new(false),
                to_move: RefCell::default(),
                asking: RefCell::default(),
                band,
                lines,
                change,
                note,
                on_back: Box::new(on_back),
            }
        })
    }

    /// What the finder asks for.
    fn told(self: &Rc<Self>, o: Out) {
        match o {
            Out::Import => self.import.open(self.inside.get()),
            Out::Export => self.export.open(None, self.inside.get()),
            Out::ExportThese(picked) => self.export.open(Some(&picked), self.inside.get()),
            Out::Secret => self.open_secret(),
            Out::Hide(picked, total) => self.want_move(picked, total),
            Out::Remove(key, name) => self.ask_remove(&key, &name),
            Out::EmptyBin => self.empty_bin(),
            Out::Disk(_) | Out::Whose(_) | Out::Cart | Out::Close => {}
        }
    }

    // ---- ways in and out ----

    /// The archive's files (Home, and Back from a page of ours).
    pub fn open(self: &Rc<Self>) {
        self.leave_secret();
        self.ctx.go(PAGE);
        self.finder.open();
    }

    /// From Settings: photos that suit a background.
    pub fn open_best(self: &Rc<Self>) {
        self.leave_secret();
        self.ctx.go(PAGE);
        self.finder.open_best();
    }

    fn back(self: &Rc<Self>) {
        if self.inside.get() {
            self.back_from_secret();
        } else {
            (self.on_back)();
        }
    }

    /// Out of the Secret folder: to the gallery that opened it, else Files.
    fn back_from_secret(self: &Rc<Self>) {
        let to = self.on_gallery.borrow().clone();
        match to {
            Some(f) if self.from_gallery.replace(false) => {
                self.leave_secret();
                f();
            }
            _ => self.open(),
        }
    }

    /// The Secret folder, from Files.
    pub fn open_secret(&self) {
        self.from_gallery.set(false);
        self.secret.set_back("import3.back");
        self.to_move.take();
        self.secret.open();
    }

    /// The Secret folder, from the gallery's own button: Back returns there.
    pub fn open_secret_from_gallery(&self) {
        self.open_secret();
        if self.on_gallery.borrow().is_some() {
            self.from_gallery.set(true);
            self.secret.set_back("secret.back.gallery");
        }
    }

    /// How to open the gallery again.
    pub fn set_on_gallery(&self, f: impl Fn() + 'static) {
        self.on_gallery.replace(Some(Rc::new(f)));
    }

    /// Back from Import or Export: to where the person came from.
    fn back_here(self: &Rc<Self>) {
        if self.inside.get() {
            self.enter_secret();
        } else {
            self.open();
        }
    }

    /// The folder the imported files went into.
    fn show_import(self: &Rc<Self>, at: Vec<String>, secret: bool) {
        if !secret {
            self.leave_secret();
        } else if self.secret.view().phase == Phase::Open {
            self.enter_secret();
        } else {
            return self.secret.open();
        }
        self.ctx.go(PAGE);
        self.finder.open_at(alp_screen::finder_view::ALL, at);
    }

    /// The Secret folder is open: its files, or first the move that waited
    /// for it.
    fn enter_secret(self: &Rc<Self>) {
        self.ctx.go(PAGE);
        if let Some((picked, total)) = self.to_move.take() {
            self.finder.open();
            return self.ask_move(picked, total);
        }
        if !self.inside.replace(true) {
            self.finder.turn(Source::Secret);
        }
        self.dress();
        self.finder.open();
    }

    /// Nothing of the Secret folder stays on the page.
    fn leave_secret(self: &Rc<Self>) {
        if !self.inside.replace(false) {
            return;
        }
        // A question that names one of its files.
        let asking = self.asking.take();
        if let Some(d) = asking.and_then(|d| d.upgrade()) {
            d.force_close();
        }
        // One of its pictures, in its window or in full screen.
        crate::quicklook::forget();
        self.finder.turn(Source::Files);
        self.note.set("");
        self.dress();
    }

    /// The band, for where the page is.
    fn dress(self: &Rc<Self>) {
        let inside = self.inside.get();
        self.band.set_visible(inside);
        let v = self.secret.view();
        self.finder.only_look(inside && v.look_only.is_some());
        if inside {
            self.draw_band(&v);
        } else {
            clear(&self.lines);
        }
    }

    fn lock_secret(self: &Rc<Self>) {
        let gallery = self.from_gallery.get();
        self.leave_secret();
        let me = self.clone();
        self.ctx
            .post("live/secret/lock", json!({"stop": false}), move |r| {
                me.ctx.refresh();
                me.say_if_bad(r.map(|_| ()));
            });
        if gallery {
            self.back_from_secret();
        } else {
            self.finder.open();
        }
    }

    fn say_if_bad(&self, r: Result<(), alp_screen::api::ApiError>) {
        if let Err(e) = r {
            self.note.say("bad", &self.ctx.err_text(&e));
        }
    }

    // ---- the band of the Secret folder ----

    /// The move and the photos that came back, in the band.
    fn draw_band(self: &Rc<Self>, v: &SecretView) {
        clear(&self.lines);
        self.change.set_visible(v.look_only.is_none());
        let t = &self.ctx.texts;
        if let Some(k) = v.look_only {
            self.band_line(&t.t(k), None);
        }
        if let Some(words) = v.move_line(t) {
            let act = match &v.moving {
                Some(Moving::Running { .. }) => Some(("import3.stop", "live/secret/move/stop")),
                // Stopped by the person: there is nothing to go on with.
                Some(Moving::Stopped { key, .. }) if key != "secret.move_stopped" => {
                    Some(("secret.move.again", "live/secret/move/go-on"))
                }
                _ => None,
            };
            self.band_line(&words, act);
        }
        if v.returned > 0 {
            self.band_line(
                &many(t, "secret.returned", v.returned),
                Some(("secret.returned.go", RETURNED)),
            );
        }
        self.lines.set_visible(self.lines.first_child().is_some());
    }

    fn band_line(self: &Rc<Self>, words: &str, act: Option<(&str, &'static str)>) {
        let b = gtk4::Box::builder().spacing(style::px(8)).build();
        let l = style::text(words, &[], false);
        l.set_hexpand(true);
        b.append(&l);
        if let Some((key, path)) = act {
            let go = gtk4::Button::builder()
                .label(self.ctx.t(key))
                .valign(gtk4::Align::Center)
                .build();
            let me = Rc::downgrade(self);
            go.connect_clicked(move |b| {
                if let Some(me) = me.upgrade() {
                    me.band_press(path, b);
                }
            });
            b.append(&go);
        }
        self.lines.append(&b);
    }

    fn band_press(self: &Rc<Self>, path: &'static str, b: &gtk4::Button) {
        let (me, b) = (self.clone(), b.clone());
        let send = move || {
            b.set_sensitive(false);
            let me2 = me.clone();
            me.ctx.post(path, json!({}), move |r| {
                me2.ctx.refresh();
                me2.say_if_bad(r.map(|_| ()));
            });
        };
        if path == RETURNED {
            let t = &self.ctx.texts;
            self.confirm(
                &t.t("secret.returned.ask"),
                &t.t("secret.returned.sub"),
                "secret.returned.go",
                send,
            );
        } else {
            send();
        }
    }

    // ---- into the Secret folder, and out ----

    /// Opens the Secret folder first when it is not open.
    fn want_move(self: &Rc<Self>, picked: Value, total: Total) {
        if self.secret.view().phase == Phase::Open {
            self.ask_move(picked, total);
        } else {
            self.from_gallery.set(false);
            self.secret.set_back("import3.back");
            self.to_move.replace(Some((picked, total)));
            self.secret.open();
        }
    }

    /// First how many files that are: more than were chosen can belong to
    /// them.
    fn ask_move(self: &Rc<Self>, picked: Value, total: Total) {
        let (me, ask) = (self.clone(), json!({ "picked": picked }));
        self.ctx
            .post("live/secret/move/find", ask.clone(), move |r| match r {
                Ok(v) => me.ask_move_of(ask, &total, v["files"].as_u64().unwrap_or(0)),
                Err(e) => me.say_if_bad(Err(e)),
            });
    }

    fn ask_move_of(self: &Rc<Self>, ask: Value, total: &Total, found: u64) {
        let t = &self.ctx.texts;
        let n = found.max(total.files);
        let title = t.fill("files3.hide.title", &[("what", &files(t, n))]);
        let mut body = vec![t.t("files3.hide.sub")];
        if found > total.files {
            body.push(t.fill("secret.move.with", &[("n", &found.to_string())]));
        }
        body.push(t.t(if self.secret.view().encrypted {
            "secret.move.sub.lists"
        } else {
            "secret.move.sub.plain"
        }));
        let me = self.clone();
        self.confirm(&title, &body.join("\n\n"), "secret.move.go", move || {
            let me2 = me.clone();
            me.ctx.post("live/secret/move", ask.clone(), move |r| {
                me2.ctx.refresh();
                match r {
                    Ok(_) => me2.enter_secret(),
                    Err(e) => me2.say_if_bad(Err(e)),
                }
            });
        });
    }

    fn ask_remove(self: &Rc<Self>, key: &Value, name: &str) {
        let title = self.ctx.fill("secret.remove.ask", &[("name", name)]);
        let (me, at) = (self.clone(), key["at"].clone());
        self.confirm(
            &title,
            &self.ctx.t("secret.remove.sub"),
            "secret.remove",
            move || {
                let me2 = me.clone();
                me.ctx
                    .post("live/secret/remove", json!({"at": at}), move |r| {
                        if r.is_ok() {
                            me2.finder.load();
                        }
                        me2.say_if_bad(r.map(|_| ()));
                    });
            },
        );
    }

    /// A question that starts on "no".
    fn confirm(&self, title: &str, body: &str, yes: &str, go: impl Fn() + 'static) {
        let d = adw::AlertDialog::new(Some(title), Some(body));
        d.add_responses(&[
            ("cancel", &self.ctx.t("common.cancel")),
            ("go", &self.ctx.t(yes)),
        ]);
        d.set_response_appearance("go", adw::ResponseAppearance::Destructive);
        d.set_default_response(Some("cancel"));
        d.set_close_response("cancel");
        d.connect_response(None, move |_, r| {
            if r == "go" {
                go();
            }
        });
        d.present(Some(&self.ctx.stack));
        self.asking.replace(Some(d.downgrade()));
    }

    fn empty_bin(self: &Rc<Self>) {
        let (back, done) = (self.clone(), self.clone());
        crate::advanced::empty_bin(
            &self.ctx,
            self.finder.root.clone().upcast(),
            move || back.ctx.go(PAGE),
            move |r| {
                done.say_if_bad(r);
                done.finder.open();
            },
        );
    }

    /// alpd's state changed (every few seconds).
    pub fn update(self: &Rc<Self>, state: &Value) {
        crate::finder::smart_is(search_view::on(state));
        self.finder.fit();
        self.import.update(state);
        self.export.update(state);
        let old = self.secret.view();
        self.secret.update(state);
        let v = self.secret.view();
        if self.inside.get() && v.phase != Phase::Open {
            // Locked meanwhile: nothing of it stays to be seen.
            self.leave_secret();
            // Import and Export name its files too.
            self.import.secret_closed();
            self.export.secret_closed();
            if matches!(
                self.ctx.stack.visible_child_name().as_deref(),
                Some(PAGE | crate::export_page::PAGE | crate::import_page::PAGE)
            ) {
                self.secret.open();
            }
            return;
        }
        if self.inside.get() && v != old {
            self.dress();
            let moves = |v: &SecretView| matches!(v.moving, Some(Moving::Running { .. }));
            let here = self.ctx.stack.visible_child_name().as_deref() == Some(PAGE);
            if moves(&old) && !moves(&v) && here {
                self.finder.load();
            }
        }
    }
}

fn clear(b: &gtk4::Box) {
    while let Some(c) = b.first_child() {
        b.remove(&c);
    }
}
