// SPDX-License-Identifier: AGPL-3.0-or-later
//! The Export page (demo 0.70 `export`): the archive in the finder, what is
//! ticked beside it, the disk it goes to, and the copy. Files of the open
//! Secret folder are exported on the same page. Leaving it does not stop a
//! copy.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use alp_screen::api::ApiError;
use alp_screen::copy_view::{self, Copy, Phase};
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
    phase: Cell<Phase>,
    now: RefCell<Option<Copy>>,
    /// Out of the open Secret folder.
    secret: Cell<bool>,
    /// A copy was asked for; alpd does not say yet that it runs.
    asked: Cell<bool>,
    /// The end of the last copy was seen.
    seen: Cell<bool>,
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
                phase: Cell::new(Phase::None),
                now: RefCell::default(),
                secret: Cell::new(false),
                asked: Cell::new(false),
                seen: Cell::new(false),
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
            f.take_ticks(p);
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
        if !self.page.on_screen() || self.phase.get() == Phase::Running || self.asked.get() {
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
        if self.phase.get() == Phase::Ended {
            self.seen.set(true);
            self.page.progress.show(None);
        }
    }

    /// alpd's state changed (every few seconds).
    pub fn update(self: &Rc<Self>, state: &Value) {
        let now = copy_view::to_write(state);
        if *self.disks.borrow() != now {
            let here = |id: &String| now.iter().any(|m| m.id == *id);
            self.rooms.borrow_mut().retain(|id, _| here(id));
            self.disks.replace(now);
            self.tell_disks();
        }
        let phase = copy_view::phase(&state["export"]);
        let old = self.phase.replace(phase);
        let c = Copy::read(&self.ctx.texts, state, false);
        if phase == Phase::Running {
            self.asked.set(false);
            self.seen.set(false);
        }
        if phase == Phase::Ended
            && old == Phase::Running
            && c.as_ref()
                .and_then(|c| c.end.as_ref())
                .is_some_and(|e| e.why.is_none())
        {
            self.page.finder.drop_ticks("");
        }
        if old == Phase::Running && phase != Phase::Running {
            self.rooms.take();
        }
        self.look_at_rooms();
        let hidden = phase == Phase::Ended && self.seen.get();
        self.page.progress.show(c.as_ref().filter(|_| !hidden));
        self.now.replace(c);
        self.draw_buttons();
    }

    fn at_end(&self) -> bool {
        self.phase.get() == Phase::Ended && !self.seen.get()
    }

    fn draw_buttons(&self) {
        let t = &self.ctx.texts;
        let p = &self.page;
        let running = self.phase.get() == Phase::Running || self.asked.get();
        p.go.set_visible(!running);
        if self.at_end() {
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
        if self.at_end() {
            // "Export more".
            self.forget_end();
            return self.draw_buttons();
        }
        let Some(d) = self.page.finder.target() else {
            return;
        };
        self.asked.set(true);
        self.draw_buttons();
        let path = if self.secret.get() {
            "live/secret/out"
        } else {
            "live/files/export/start"
        };
        let body = json!({"media": d.id, "picked": self.page.finder.picked_of("")});
        let me = self.clone();
        self.page.ask(path, body, move |ok| {
            if !ok {
                me.asked.set(false);
                me.draw_buttons();
            }
        });
    }

    /// A button of the card.
    fn press(self: &Rc<Self>, p: Press) {
        let now = self.now.borrow().clone();
        let Some(c) = now else { return };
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
