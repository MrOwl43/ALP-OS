// SPDX-License-Identifier: AGPL-3.0-or-later
//! The Import page (demo 0.70 `import`): the disks that are connected, what
//! is on them in the finder, and the copy into the archive. alpd reads one
//! disk at a time and copies from it; files ticked on several disks are
//! copied disk after disk. Leaving the page does not stop it.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Duration;

use alp_screen::api::ApiError;
use alp_screen::cable_view::{self, Phone};
use alp_screen::copy_course::{Card, Course, Job, Next};
use alp_screen::copy_view::{self, Copy, Look, Phase, name_of};
use alp_screen::finder_view::{Source, files, many};
use alp_screen::set::Media;
use gtk4::glib;
use gtk4::prelude::*;
use serde_json::{Value, json};

use crate::copy_page::CopyPage;
use crate::dialogs::Ctx;
use crate::finder::progress::Press;
use crate::finder::{Disk, Out, Owner};

/// The page's name in the stack.
pub const PAGE: &str = "import3";
/// Between two questions to a phone that shows nothing yet.
const ASK_AGAIN: Duration = Duration::from_millis(2500);

thread_local! {
    /// The page, for the gallery window's Upload.
    static PAGE_UI: RefCell<std::rc::Weak<ImportUi>> = const { RefCell::new(std::rc::Weak::new()) };
}

/// The gallery window's Upload: this page, for the archive (never the
/// Secret folder).
pub fn open_from_gallery() {
    if let Some(me) = PAGE_UI.with_borrow(std::rc::Weak::upgrade) {
        me.open(false);
    }
}

pub struct ImportUi {
    ctx: Ctx,
    page: CopyPage,
    disks: RefCell<Vec<Media>>,
    course: RefCell<Course>,
    look: RefCell<Look>,
    /// The look the finder shows.
    shown: Cell<u64>,
    /// Into the Secret folder.
    secret: Cell<bool>,
    /// The phones among the disks, and the names their photos go under.
    phones: RefCell<Vec<Phone>>,
    owners: RefCell<BTreeMap<String, String>>,
    /// This phone shows nothing yet: it is asked again and again.
    waiting: RefCell<Option<String>>,
    /// This disk could not be read.
    unread: RefCell<Option<String>>,
    on_back: Box<dyn Fn()>,
    on_folder: Box<dyn Fn(Vec<String>, bool)>,
}

impl ImportUi {
    pub fn new(
        ctx: &Ctx,
        on_back: impl Fn() + 'static,
        on_folder: impl Fn(Vec<String>, bool) + 'static,
    ) -> Rc<Self> {
        let me = Rc::new_cyclic(|weak: &std::rc::Weak<Self>| {
            let (a, b, c) = (weak.clone(), weak.clone(), weak.clone());
            let page = CopyPage::new(
                ctx,
                PAGE,
                Source::Import,
                move |o| {
                    if let Some(me) = a.upgrade() {
                        me.told(o);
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
            ImportUi {
                ctx: ctx.clone(),
                page,
                disks: RefCell::default(),
                course: RefCell::default(),
                look: RefCell::default(),
                shown: Cell::new(0),
                secret: Cell::new(false),
                phones: RefCell::default(),
                owners: RefCell::default(),
                waiting: RefCell::default(),
                unread: RefCell::default(),
                on_back: Box::new(on_back),
                on_folder: Box::new(on_folder),
            }
        });
        let w = Rc::downgrade(&me);
        me.page.go.connect_clicked(move |_| {
            if let Some(me) = w.upgrade() {
                me.start_ticked();
            }
        });
        let w = Rc::downgrade(&me);
        me.page.whole.connect_clicked(move |_| {
            if let Some(me) = w.upgrade() {
                me.start_whole();
            }
        });
        me.draw_buttons();
        PAGE_UI.set(Rc::downgrade(&me));
        me
    }

    /// Shows the page; the first disk is read at once, which changes nothing
    /// on it. `secret`: the files go into the open Secret folder.
    pub fn open(self: &Rc<Self>, secret: bool) {
        let other = self.secret.replace(secret) != secret;
        self.page.open(if secret {
            "import3.title.secret"
        } else {
            "import3.title"
        });
        if other {
            self.page.finder.wipe();
            self.shown.set(0);
        }
        self.read_if_needed();
    }

    fn leave(self: &Rc<Self>) {
        self.forget_end();
        (self.on_back)();
    }

    /// The Secret folder closed: nothing that was to go into it stays.
    pub fn secret_closed(self: &Rc<Self>) {
        if self.secret.replace(false) {
            self.page.finder.wipe();
            self.shown.set(0);
            self.course.borrow_mut().drop_queue();
        }
    }

    /// The card of a copy that ended goes once it was seen.
    fn forget_end(&self) {
        self.course.borrow_mut().forget_end();
        self.draw_card();
    }

    fn connected(&self, id: &str) -> bool {
        self.disks.borrow().iter().any(|m| m.id == id)
    }

    /// Reads a disk when none was read for this page yet.
    fn read_if_needed(self: &Rc<Self>) {
        let (idle, phase) = {
            let c = self.course.borrow();
            (c.idle(), c.phase())
        };
        if !idle || !self.page.on_screen() || self.waiting.borrow().is_some() {
            return;
        }
        let l = self.look.borrow().clone();
        if phase == Phase::Found && l.secret == self.secret.get() && self.connected(&l.media) {
            return self.show_found();
        }
        let was = self.page.finder.place();
        let first = self.disks.borrow().first().map(|m| m.id.clone());
        match Some(was).filter(|w| self.connected(w)).or(first) {
            // It could not be read: the page says why, until it is asked again.
            Some(id) if self.unread.borrow().as_ref() == Some(&id) => {}
            Some(id) => self.read(&id),
            None => self.page.finder.show_reading(None, ""),
        }
    }

    fn read(self: &Rc<Self>, media: &str) {
        self.waiting.take();
        self.unread.take();
        self.page
            .finder
            .show_reading(Some(media), &self.reading(media));
        self.shown.set(0);
        self.look_at(media);
    }

    fn phone(&self, id: &str) -> Option<Phone> {
        self.phones.borrow().iter().find(|p| p.id == id).cloned()
    }

    fn reading(&self, media: &str) -> String {
        self.ctx.t(match self.phone(media) {
            Some(_) => "import3.reading.phone",
            None => "import3.reading",
        })
    }

    fn look_at(self: &Rc<Self>, media: &str) {
        let into = self.secret.get().then_some("secret");
        let (me, id) = (self.clone(), media.to_string());
        let body = json!({"media": media, "into": into});
        self.ctx
            .post("live/media/import/look", body, move |r| match r {
                Ok(_) => {
                    me.waiting.take();
                    me.ctx.refresh();
                }
                Err(e) if e.key == cable_view::WAITS => me.wait_for(&id, e),
                Err(e) => me.cannot_read(&id, &e),
            });
    }

    /// The disk cannot be read: an import that was on its way to it ends, and
    /// the page says why.
    fn cannot_read(self: &Rc<Self>, id: &str, e: &ApiError) {
        self.waiting.take();
        self.unread.replace(Some(id.into()));
        let words = self.ctx.err_text(e);
        self.course.borrow_mut().refused(&e.key, &words);
        self.page.finder.show_unread(id, &words);
        self.draw_card();
        self.draw_buttons();
    }

    /// The phone shows nothing yet: the page says what to do on it, and asks
    /// again until it does, or another disk is chosen, or the page is left.
    fn wait_for(self: &Rc<Self>, id: &str, e: ApiError) {
        let Some(p) = self.phone(id) else {
            return self.cannot_read(id, &e);
        };
        if self.waiting.replace(Some(p.id.clone())).as_ref() != Some(&p.id) {
            self.page.finder.show_allow(&p);
            // What to do on the phone stands under the card.
            self.page.progress.show(None);
        }
        let (w, id) = (Rc::downgrade(self), p.id);
        glib::timeout_add_local_once(ASK_AGAIN, move || {
            let Some(me) = w.upgrade() else { return };
            let still = me.waiting.borrow().as_deref() == Some(&id);
            if !still {
                return;
            }
            if me.page.on_screen() && me.phone(&id).is_some() {
                me.look_at(&id);
            } else {
                me.cannot_read(&id, &e);
                // Asked again as soon as the page shows.
                me.unread.take();
            }
        });
    }

    /// The name the photos of this phone go under.
    fn owner(&self, p: &Phone) -> String {
        let chosen = self.owners.borrow().get(&p.id).cloned();
        chosen.unwrap_or_else(|| p.first_name(&self.ctx.texts))
    }

    /// "Whose phone?", when a phone is read. The Secret folder does not say
    /// whose a file is.
    fn tell_owner(self: &Rc<Self>) {
        let phone = self.phone(&self.look.borrow().media);
        let o = phone.filter(|_| !self.secret.get()).map(|phone| Owner {
            name: self.owner(&phone),
            phone,
        });
        self.page.finder.set_owner(o);
    }

    /// What the finder asks for.
    fn told(self: &Rc<Self>, o: Out) {
        match o {
            Out::Disk(id) if !self.busy() || self.waiting.borrow().is_some() => {
                {
                    // What was to go on from a phone that is waited for.
                    let mut c = self.course.borrow_mut();
                    c.drop_queue();
                    c.forget_end();
                }
                self.read(&id);
                self.draw_card();
            }
            Out::Whose(name) => {
                let media = self.look.borrow().media.clone();
                self.owners.borrow_mut().insert(media, name);
                self.tell_owner();
            }
            Out::Cart => self.draw_buttons(),
            _ => {}
        }
    }

    /// alpd's state changed (every few seconds).
    pub fn update(self: &Rc<Self>, state: &Value) {
        self.page.finder.fit();
        let phones = cable_view::phones(state);
        let mut now = copy_view::to_read(state);
        now.extend(phones.iter().map(|p| p.media(&self.ctx.texts)));
        self.phones.replace(phones);
        if *self.disks.borrow() != now {
            self.page
                .finder
                .set_disks(now.iter().map(|m| disk_of(&self.ctx, m)).collect());
            self.disks.replace(now);
        }
        let (v, t) = (&state["import"], &self.ctx.texts);
        let (phase, look) = (copy_view::phase(v), copy_view::look(v));
        let copy = Copy::read(t, state, true);
        let next = (self.course.borrow_mut()).update(phase, look.number, &look.media, copy);
        self.look.replace(look);
        match next {
            Next::Reading => self.looking(phase),
            Next::Show => self.show_found(),
            next => self.go_on(next),
        }
        self.draw_card();
        self.read_if_needed();
        self.draw_buttons();
    }

    fn go_on(self: &Rc<Self>, next: Next) {
        match next {
            Next::Start((id, picked)) => self.start(&id, picked),
            Next::Over { copied, read } => {
                self.shown.set(0);
                if let Some(id) = copied {
                    self.page.finder.drop_ticks(&id);
                }
                if let Some(id) = read {
                    self.read(&id);
                }
            }
            Next::Nothing | Next::Reading | Next::Show => {}
        }
    }

    fn looking(self: &Rc<Self>, phase: Phase) {
        let media = self.look.borrow().media.clone();
        let mut words = self.reading(&media);
        if let Phase::Looking(n) = phase
            && n > 0
        {
            words = format!("{words} {}", files(&self.ctx.texts, n));
        }
        self.page.finder.show_reading(Some(&media), &words);
    }

    fn show_found(self: &Rc<Self>) {
        let l = self.look.borrow().clone();
        if self.shown.replace(l.number) == l.number || l.secret != self.secret.get() {
            return;
        }
        let t = &self.ctx.texts;
        let mut hints = Vec::new();
        if l.known > 0 {
            hints.push(many(t, "import3.known", l.known));
        }
        if l.left > 0 {
            let key = match self.phone(&l.media) {
                Some(_) => "import3.left_out.phone",
                None => "import3.left_out",
            };
            hints.push(many(t, key, l.left));
        }
        self.page.finder.set_hints(hints);
        self.page.finder.show_disk(&l.media, l.number);
        self.tell_owner();
    }

    fn draw_card(&self) {
        let card = self.course.borrow().card();
        match card {
            Card::Keep => {}
            Card::None => self.page.progress.show(None),
            Card::Show(c) => self.page.progress.show(Some(&c)),
        }
    }

    // ---- the buttons ----

    fn busy(&self) -> bool {
        self.course.borrow().busy()
    }

    fn draw_buttons(&self) {
        let t = &self.ctx.texts;
        let (p, end) = (&self.page, self.course.borrow().at_end());
        let whole = self.look.borrow().files;
        let found = self.course.borrow().phase() == Phase::Found && !self.busy();
        let n = p.finder.picked_total().files;
        p.whole.set_visible(!end && !self.busy());
        CopyPage::say(
            &p.whole,
            // In a narrow page the number stands under the files only.
            &if found && whole > 0 && p.finder.shown().words {
                t.fill("import3.whole.n", &[("what", &files(t, whole))])
            } else {
                t.t("import3.whole.none")
            },
            found && whole > 0,
            n == 0,
        );
        p.go.set_visible(end || !self.busy());
        if end {
            return CopyPage::say(&p.go, &t.t("import3.more"), true, true);
        }
        CopyPage::say(
            &p.go,
            &if n > 0 {
                t.fill("import3.these", &[("what", &files(t, n))])
            } else {
                t.t("import3.these.none")
            },
            n > 0 && found,
            true,
        );
    }

    fn start_whole(self: &Rc<Self>) {
        let media = self.look.borrow().media.clone();
        self.begin(vec![(media, Value::Null)]);
    }

    fn start_ticked(self: &Rc<Self>) {
        let end = self.course.borrow().at_end();
        if end {
            // "Import more".
            self.forget_end();
            self.read_if_needed();
            return self.draw_buttons();
        }
        let f = &self.page.finder;
        let here = self.look.borrow().media.clone();
        let mut disks = f.picked_disks();
        // The disk that was read last begins.
        disks.sort_by_key(|d| *d != here);
        self.begin(disks.iter().map(|d| (d.clone(), f.picked_of(d))).collect());
    }

    fn begin(self: &Rc<Self>, jobs: Vec<Job>) {
        let found = self.look.borrow().media.clone();
        let next = self.course.borrow_mut().begin(jobs, &found);
        if let Some(next) = next {
            self.go_on(next);
        }
        self.draw_buttons();
    }

    fn start(self: &Rc<Self>, id: &str, picked: Value) {
        let mut body = json!({"look": self.look.borrow().number});
        if !picked.is_null() {
            body["picked"] = picked;
        }
        if let Some(p) = self.phone(id).filter(|_| !self.secret.get()) {
            body["whose"] = self.owner(&p).into();
        }
        let me = self.clone();
        self.ctx
            .post("live/media/import/start", body, move |r| match r {
                Ok(_) => me.ctx.refresh(),
                Err(e) => {
                    let words = me.ctx.err_text(&e);
                    me.course.borrow_mut().refused(&e.key, &words);
                    me.shown.set(0);
                    me.page.finder.failed(&e);
                    me.ctx.refresh();
                    me.draw_buttons();
                }
            });
    }

    /// A button of the card.
    fn press(self: &Rc<Self>, p: Press) {
        let shown = self.course.borrow().shown();
        let Some(c) = shown else { return };
        match p {
            Press::Stop => {
                let runs = self.course.borrow_mut().stop();
                if runs {
                    self.page.stop("live/media/import/stop");
                } else {
                    self.draw_card();
                    self.draw_buttons();
                }
            }
            Press::Eject => {
                let me = self.clone();
                self.page.eject(&c, move || {
                    me.forget_end();
                    me.page.finder.say(&me.ctx.t("import3.unplug"), None);
                    me.draw_buttons();
                });
            }
            Press::Enough => {
                self.course.borrow_mut().take_rest();
                self.forget_end();
                self.read_if_needed();
                self.draw_buttons();
            }
            Press::GoOn => {
                let rest = self.course.borrow_mut().take_rest();
                self.forget_end();
                self.begin(rest);
            }
            Press::Done => {
                self.forget_end();
                (self.on_folder)(c.folder, c.secret);
            }
        }
    }
}

/// A connected disk for the finder's side menu.
pub fn disk_of(ctx: &Ctx, m: &Media) -> Disk {
    Disk {
        id: m.id.clone(),
        name: name_of(&ctx.texts, m.label.as_deref()),
        drive: copy_view::drive(m),
        sub: copy_view::about(&ctx.texts, m),
        free: None,
        phone: copy_view::is_phone(m),
    }
}
