// SPDX-License-Identifier: AGPL-3.0-or-later
//! The Import page (demo 0.70 `import`): the disks that are connected, what
//! is on them in the finder, and the copy into the archive. alpd reads one
//! disk at a time and copies from it; files ticked on several disks are
//! copied disk after disk. Leaving the page does not stop it.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;
use std::time::Duration;

use alp_screen::cable_view::{self, Phone};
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
    phase: Cell<Phase>,
    look: RefCell<Look>,
    /// The look the finder shows.
    shown: Cell<u64>,
    /// Into the Secret folder.
    secret: Cell<bool>,
    /// Still to be copied: the disk, and what is ticked on it.
    queue: RefCell<VecDeque<(String, Value)>>,
    /// The phones among the disks, and the names their photos go under.
    phones: RefCell<Vec<Phone>>,
    owners: RefCell<BTreeMap<String, String>>,
    /// This phone shows nothing yet: it is asked again and again.
    waiting: RefCell<Option<String>>,
    /// What a phone that was pulled out still owes.
    rest: RefCell<Vec<(String, Value)>>,
    /// The disk a copy was asked for, until alpd says that it runs.
    asked: RefCell<Option<String>>,
    /// The copies of this import that ended.
    before: RefCell<Option<Copy>>,
    now: RefCell<Option<Copy>>,
    /// The end of the last copy was seen.
    seen: Cell<bool>,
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
                phase: Cell::new(Phase::None),
                look: RefCell::default(),
                shown: Cell::new(0),
                secret: Cell::new(false),
                queue: RefCell::default(),
                phones: RefCell::default(),
                owners: RefCell::default(),
                waiting: RefCell::default(),
                rest: RefCell::default(),
                asked: RefCell::default(),
                before: RefCell::default(),
                now: RefCell::default(),
                seen: Cell::new(false),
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
            self.queue.take();
        }
    }

    /// The card of a copy that ended goes once it was seen.
    fn forget_end(&self) {
        if self.phase.get() == Phase::Ended && self.queue.borrow().is_empty() {
            self.seen.set(true);
            self.before.take();
            self.page.progress.show(None);
        }
    }

    fn connected(&self, id: &str) -> bool {
        self.disks.borrow().iter().any(|m| m.id == id)
    }

    /// Reads a disk when none was read for this page yet.
    fn read_if_needed(self: &Rc<Self>) {
        let busy = match self.phase.get() {
            Phase::Running | Phase::Looking(_) => true,
            Phase::Ended => !self.seen.get(),
            _ => false,
        };
        if busy || !self.page.on_screen() || self.waiting.borrow().is_some() {
            return;
        }
        let l = self.look.borrow().clone();
        if self.phase.get() == Phase::Found
            && l.secret == self.secret.get()
            && self.connected(&l.media)
        {
            return self.show_found();
        }
        let was = self.page.finder.place();
        let first = self.disks.borrow().first().map(|m| m.id.clone());
        match Some(was).filter(|w| self.connected(w)).or(first) {
            Some(id) => self.read(&id),
            None => self.page.finder.show_reading(None, ""),
        }
    }

    fn read(self: &Rc<Self>, media: &str) {
        self.waiting.take();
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
                Err(e) if e.key == cable_view::WAITS => me.wait_for(&id),
                Err(e) => {
                    me.waiting.take();
                    me.queue.take();
                    me.page.finder.show_reading(None, "");
                    me.page.finder.failed(&e);
                    me.draw_buttons();
                }
            });
    }

    /// The phone shows nothing yet: the page says what to do on it, and asks
    /// again until it does, or another disk is chosen, or the page is left.
    fn wait_for(self: &Rc<Self>, id: &str) {
        let Some(p) = self.phone(id) else {
            self.waiting.take();
            return;
        };
        if self.waiting.replace(Some(p.id.clone())).as_ref() != Some(&p.id) {
            self.page.finder.show_allow(&p);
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
                me.waiting.take();
                me.queue.take();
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
                // What was to go on from a phone that is waited for.
                self.queue.take();
                self.read(&id);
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
        let v = &state["import"];
        let phase = copy_view::phase(v);
        let old = self.phase.replace(phase);
        self.look.replace(copy_view::look(v));
        let copy = Copy::read(&self.ctx.texts, state, true);
        self.now.replace(copy);
        match phase {
            Phase::Looking(n) => self.looking(n),
            Phase::Found => self.found(),
            Phase::Running => {
                self.asked.take();
                self.seen.set(false);
                self.draw_copy();
            }
            Phase::Ended => self.ended(old),
            Phase::None => self.page.progress.show(None),
        }
        self.read_if_needed();
        self.draw_buttons();
    }

    fn looking(self: &Rc<Self>, n: u64) {
        if self.queue.borrow().is_empty() {
            self.page.progress.show(None);
        }
        let media = self.look.borrow().media.clone();
        let mut words = self.reading(&media);
        if n > 0 {
            words = format!("{words} {}", files(&self.ctx.texts, n));
        }
        self.page.finder.show_reading(Some(&media), &words);
    }

    fn found(self: &Rc<Self>) {
        let media = self.look.borrow().media.clone();
        // The next disk of an import that goes on by itself.
        let next = self.queue.borrow().front().cloned();
        if let Some((id, picked)) = next {
            if id == media && self.asked.borrow().is_none() {
                self.start(&id, Some(picked));
            }
            return;
        }
        self.page.progress.show(None);
        self.show_found();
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

    /// A copy ended: on to the next disk, or the card that says how.
    fn ended(self: &Rc<Self>, old: Phase) {
        let Some(c) = self.now.borrow().clone() else {
            return;
        };
        let good = c.end.as_ref().is_some_and(|e| e.why.is_none());
        if old == Phase::Running {
            self.shown.set(0);
            let id = c.media.first().cloned().unwrap_or_default();
            if good {
                self.page.finder.drop_ticks(&id);
            }
            let more = {
                let mut q = self.queue.borrow_mut();
                if c.phone_gone() {
                    self.rest.replace(q.iter().cloned().collect());
                }
                q.pop_front();
                if !good {
                    // Stop means all of it; what was not copied stays
                    // ticked.
                    q.clear();
                }
                q.front().map(|n| n.0.clone())
            };
            if let Some(next) = more {
                let sum = match self.before.take() {
                    Some(b) => c.after(&b),
                    None => c,
                };
                self.before.replace(Some(sum));
                return self.read(&next);
            }
        }
        // Another disk is on its way.
        if self.queue.borrow().is_empty() && !self.seen.get() {
            self.draw_copy();
        }
    }

    /// The disks that were copied before it count, too.
    fn with_before(&self, c: Copy) -> Copy {
        let before = self.before.borrow().clone();
        match before {
            Some(b) => c.after(&b),
            None => c,
        }
    }

    fn draw_copy(&self) {
        let Some(c) = self.now.borrow().clone() else {
            return;
        };
        let c = self.with_before(c);
        self.page.progress.show(Some(&c));
    }

    // ---- the buttons ----

    fn busy(&self) -> bool {
        self.phase.get() == Phase::Running
            || self.asked.borrow().is_some()
            || !self.queue.borrow().is_empty()
    }

    /// The card of the end is on the page.
    fn at_end(&self) -> bool {
        self.phase.get() == Phase::Ended && !self.seen.get() && !self.busy()
    }

    fn draw_buttons(&self) {
        let t = &self.ctx.texts;
        let (p, end) = (&self.page, self.at_end());
        let whole = self.look.borrow().files;
        let found = self.phase.get() == Phase::Found && !self.busy();
        let n = p.finder.picked_total().files;
        p.whole.set_visible(!end && !self.busy());
        CopyPage::say(
            &p.whole,
            &if found && whole > 0 {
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
        if self.at_end() {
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

    fn begin(self: &Rc<Self>, queue: Vec<(String, Value)>) {
        self.before.take();
        self.queue.replace(queue.into());
        let first = self.queue.borrow().front().cloned();
        let Some((id, picked)) = first else { return };
        // What a copy that ended had found is no list to copy from any more.
        let found = self.phase.get() == Phase::Found;
        if found && self.look.borrow().media == id {
            self.start(&id, Some(picked));
        } else {
            self.read(&id);
        }
        self.draw_buttons();
    }

    fn start(self: &Rc<Self>, id: &str, picked: Option<Value>) {
        self.asked.replace(Some(id.to_string()));
        let mut body = json!({"look": self.look.borrow().number});
        if let Some(p) = picked.filter(|p| !p.is_null()) {
            body["picked"] = p;
        }
        if let Some(p) = self.phone(id).filter(|_| !self.secret.get()) {
            body["whose"] = self.owner(&p).into();
        }
        let me = self.clone();
        self.page.ask("live/media/import/start", body, move |ok| {
            if !ok {
                me.asked.take();
                me.queue.take();
                me.shown.set(0);
                me.draw_buttons();
            }
        });
    }

    /// A button of the card.
    fn press(self: &Rc<Self>, p: Press) {
        let now = self.now.borrow().clone();
        let Some(c) = now else { return };
        match p {
            Press::Stop => {
                self.queue.borrow_mut().truncate(1);
                self.page.stop("live/media/import/stop");
            }
            Press::Eject => {
                let me = self.clone();
                let all = self.with_before(c);
                self.page.eject(&all, move || {
                    me.forget_end();
                    me.page.finder.say(&me.ctx.t("import3.unplug"), None);
                    me.draw_buttons();
                });
            }
            Press::Enough => {
                self.rest.take();
                self.forget_end();
                self.read_if_needed();
                self.draw_buttons();
            }
            Press::GoOn => {
                let rest = self.rest.take();
                self.forget_end();
                self.begin(rest);
            }
            Press::Done => {
                let (folder, secret) = (c.folder.clone(), c.secret);
                self.forget_end();
                (self.on_folder)(folder, secret);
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
