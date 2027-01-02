// SPDX-License-Identifier: AGPL-3.0-or-later
//! The Export page (demo 0.70 `export`): the archive in the finder, what is
//! ticked beside it, the disk it goes to, and the copy. Files of the open
//! Secret folder are exported on the same page. Leaving it does not stop a
//! copy.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use alp_screen::api::ApiError;
use alp_screen::copy_course::{Card, Course, Next};
use alp_screen::copy_view::{self, Copy};
use alp_screen::finder_view::{Source, files};
use alp_screen::set::Media;
use gtk4::prelude::*;
use serde_json::{Value, json};

use crate::copy_page::CopyPage;
use crate::dialogs::Ctx;
use crate::finder::progress::Press;
use crate::finder::{Disk, Out};
use crate::import_page::disk_of;

/// The page's name in the stack.
pub const PAGE: &str = "export3";

pub struct ExportUi {
    ctx: Ctx,
    page: CopyPage,
    disks: RefCell<Vec<Media>>,
    /// The free bytes of each disk, once alpd looked; `None`: not yet.
    rooms: RefCell<HashMap<String, Option<u64>>>,
    course: RefCell<Course>,
    /// Out of the open Secret folder.
    secret: Cell<bool>,
    on_back: Box<dyn Fn()>,
}

impl ExportUi {
    pub fn new(ctx: &Ctx, on_back: impl Fn() + 'static) -> Rc<Self> {
        let me = Rc::new_cyclic(|weak: &std::rc::Weak<Self>| {
            let (a, b, c) = (weak.clone(), weak.clone(), weak.clone());
            let page = CopyPage::new(
                ctx,
                PAGE,
                Source::Export,
                move |o| {
                    if let (Some(me), Out::Cart) = (a.upgrade(), o) {
                        me.draw_buttons();
                    }
                },
                move |p| {
                    if let Some(me) = b.upgrade() {
                        me.press(p);
                    }
                },
                move || {
                    if let Some(me) = c.upgrade() {
                        me.leave();
                    }
                },
            );
            page.whole.set_visible(false);
            ExportUi {
                ctx: ctx.clone(),
                page,
                disks: RefCell::default(),
                rooms: RefCell::default(),
                course: RefCell::default(),
                secret: Cell::new(false),
                on_back: Box::new(on_back),
            }
        });
        let w = Rc::downgrade(&me);
        me.page.go.connect_clicked(move |_| {
            if let Some(me) = w.upgrade() {
                me.start();
            }
        });
        me.draw_buttons();
        me
    }

    /// Shows the page. `picked`: what was chosen on the Files page comes
    /// along.
    pub fn open(self: &Rc<Self>, picked: Option<&Value>, secret: bool) {
        self.secret.set(secret);
        let f = &self.page.finder;
        f.turn(if secret {
            Source::SecretOut
        } else {
            Source::Export
        });
        f.set_help(&self.ctx.t(if secret {
            "secret.export.note"
        } else {
            "export3.open"
        }));
        if let Some(p) = picked {
            f.add_ticks(p);
        }
        self.page.open(if secret {
            "export3.title.secret"
        } else {
            "export3.title"
        });
        f.open();
        self.look_at_rooms();
        self.draw_buttons();
    }

    /// How much room the disks have: asked once for each while the page is
    /// open, and again after something was copied.
    fn look_at_rooms(self: &Rc<Self>) {
        if !self.page.on_screen() || self.course.borrow().busy() {
            return;
        }
        let new: Vec<String> = (self.disks.borrow().iter())
            .map(|m| m.id.clone())
            .filter(|id| !self.rooms.borrow().contains_key(id))
            .collect();
        for id in new {
            self.rooms.borrow_mut().insert(id.clone(), None);
            let (w, body) = (Rc::downgrade(self), json!({ "media": id }));
            self.ctx.run(
                move |c| c.post("live/media/open", &body),
                move |r: Result<Value, ApiError>| {
                    // Not known: the export itself says when the disk is full.
                    if let (Some(me), Ok(v)) = (w.upgrade(), r) {
                        me.rooms.borrow_mut().insert(id, v["free_bytes"].as_u64());
                        me.tell_disks();
                    }
                },
            );
        }
    }

    fn tell_disks(&self) {
        let rooms = self.rooms.borrow();
        let disk = |m: &Media| {
            let free = rooms.get(&m.id).copied().flatten();
            Disk {
                sub: copy_view::room(&self.ctx.texts, m, free),
                free,
                ..disk_of(&self.ctx, m)
            }
        };
        let all = self.disks.borrow().iter().map(disk).collect();
        drop(rooms);
        self.page.finder.set_disks(all);
    }

    fn leave(self: &Rc<Self>) {
        self.forget_end();
        (self.on_back)();
    }

    /// The Secret folder closed: nothing of it stays on the page.
    pub fn secret_closed(self: &Rc<Self>) {
        if self.secret.replace(false) {
            self.page.finder.turn(Source::Export);
            self.draw_buttons();
        }
    }

    fn forget_end(&self) {
        self.course.borrow_mut().forget_end();
        self.draw_card();
    }

    /// alpd's state changed (every few seconds).
    pub fn update(self: &Rc<Self>, state: &Value) {
        self.page.finder.fit();
        let now = copy_view::to_write(state);
        if *self.disks.borrow() != now {
            let here = |id: &String| now.iter().any(|m| m.id == *id);
            self.rooms.borrow_mut().retain(|id, _| here(id));
            self.disks.replace(now);
            self.tell_disks();
        }
        let v = &state["export"];
        let number = v["number"].as_u64().unwrap_or(0);
        let copy = Copy::read(&self.ctx.texts, state, false);
        let next = (self.course.borrow_mut()).update(copy_view::phase(v), number, "", copy);
        if let Next::Over { copied, .. } = next {
            // The disk has less room by now.
            self.rooms.take();
            if copied.is_some() {
                self.page.finder.drop_ticks("");
            }
        }
        self.look_at_rooms();
        self.draw_card();
        self.draw_buttons();
    }

    fn draw_card(&self) {
        let card = self.course.borrow().card();
        match card {
            Card::Keep => {}
            Card::None => self.page.progress.show(None),
            Card::Show(c) => self.page.progress.show(Some(&c)),
        }
    }

    fn draw_buttons(&self) {
        let t = &self.ctx.texts;
        let p = &self.page;
        let (busy, end) = {
            let c = self.course.borrow();
            (c.busy(), c.at_end())
        };
        p.go.set_visible(!busy);
        if end {
            return CopyPage::say(&p.go, &t.t("export3.more"), true, true);
        }
        let n = p.finder.picked_total().files;
        CopyPage::say(
            &p.go,
            &if n > 0 {
                t.fill("export3.these", &[("what", &files(t, n))])
            } else {
                t.t("export3.these.none")
            },
            n > 0 && p.finder.fits(),
            true,
        );
    }

    fn start(self: &Rc<Self>) {
        let end = self.course.borrow().at_end();
        if end {
            // "Export more".
            self.forget_end();
            return self.draw_buttons();
        }
        let Some(d) = self.page.finder.target() else {
            return;
        };
        self.course.borrow_mut().ask();
        self.draw_buttons();
        let path = if self.secret.get() {
            "live/secret/out"
        } else {
            "live/files/export/start"
        };
        let body = json!({"media": d.id, "picked": self.page.finder.picked_of("")});
        let me = self.clone();
        self.ctx.post(path, body, move |r| {
            if let Err(e) = &r {
                me.course.borrow_mut().refused(&e.key, "");
                me.page.finder.failed(e);
                me.draw_buttons();
            }
            me.ctx.refresh();
        });
    }

    /// A button of the card.
    fn press(self: &Rc<Self>, p: Press) {
        let shown = self.course.borrow().shown();
        let Some(c) = shown else { return };
        match p {
            Press::Stop => self.page.stop("live/files/export/stop"),
            Press::Eject => {
                let me = self.clone();
                self.page.eject(&c, move || {
                    me.forget_end();
                    me.page.finder.say(&me.ctx.t("import3.unplug"), None);
                    me.draw_buttons();
                });
            }
            // An export goes to no phone.
            Press::Done | Press::Enough | Press::GoOn => self.leave(),
        }
    }
}
