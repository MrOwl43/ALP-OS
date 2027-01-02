// SPDX-License-Identifier: AGPL-3.0-or-later
//! The setup's first pages (demo 0.70): Welcome, "Where should ALP-OS
//! run?", "Manual installation", the lists of disks, "Your setup" and the
//! window that finds the best option. Which page shows and what a press
//! leads to is [`alp_screen::plan_view::flow`]; each file here draws one
//! page. Nothing is written: the checked answer goes to the pages after
//! these ([`Answer`]), and everything happens after "Ready to set up".

mod assistant;
mod cards;
mod manual;
pub(crate) mod parts;
mod run;
mod second;
mod welcome;
mod yours;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, mpsc};

use alp_screen::api::{ApiError, Client};
use alp_screen::delete_wizard::Wizard;
use alp_screen::disk_cards::{self, StickPick};
use alp_screen::i18n::Texts;
use alp_screen::model::install;
use alp_screen::plan_view::flow::{At, Flow, Picked, Saved};
use alp_screen::plan_view::spots::Spots;
use alp_screen::plan_view::{self, Ask, For, Os, Plan, spots};
use alp_screen::restore_view;
use gtk4::prelude::*;
use serde_json::{Value, json};

use crate::Msg;

pub enum PlanMsg {
    /// The disks, the old archive that was looked at, and the plan: each
    /// with the number of its question.
    Disks(u64, Result<Value, ApiError>),
    Old(u64, Result<Value, ApiError>),
    Plan(u64, Result<Value, ApiError>),
}

/// An installation on this computer, as the installer's plan was agreed to.
#[derive(Clone)]
pub struct DisksPick {
    /// The `install/plan` body.
    pub choice: Value,
    /// The disks that are erased for it.
    pub erase: Vec<String>,
    /// The plan's `confirm_token`.
    pub token: String,
}

/// The person's answer, checked by the installer.
#[derive(Clone)]
pub enum Answer {
    /// ALP-OS stays on the USB stick, the archive goes on a whole disk.
    Stick(Box<StickPick>, Spots),
    /// An old archive is opened again; ALP-OS stays on the USB stick.
    Restore(Box<StickPick>),
    /// ALP-OS goes on a disk of this computer too.
    Install(DisksPick, Spots),
}

/// The pages these ones lead to (main.rs).
pub struct Hooks {
    pub answer: Box<dyn Fn(Answer)>,
    /// "Ready to set up" again, with its answer as it was.
    pub ready: Box<dyn Fn()>,
    pub options: Box<dyn Fn()>,
    pub time: Box<dyn Fn()>,
    /// "Skip setup": Home from the stick, with no archive.
    pub skip: Box<dyn Fn()>,
    /// "Install on this computer" of Settings: its answer, and Back.
    pub install: Box<dyn Fn(DisksPick, Spots)>,
    pub settings: Box<dyn Fn()>,
}

/// What waits for the installer's plan.
enum Waiting {
    Stick(Box<StickPick>, Plan),
    Restore(Box<StickPick>),
    Install(Plan),
}

pub struct PlanUi {
    texts: Rc<Texts>,
    client: Arc<Client>,
    tx: mpsc::Sender<Msg>,
    stack: gtk4::Stack,
    flow: RefCell<Flow>,
    /// The last state of alpd: the computer, its network and its clock.
    state: RefCell<Value>,
    hooks: RefCell<Option<Rc<Hooks>>>,
    /// Which question was the last one; an older answer is thrown away.
    disks_seq: Cell<u64>,
    plan_seq: Cell<u64>,
    looking: Cell<bool>,
    waiting: RefCell<Option<Waiting>>,
    /// A restore whose archive's disks are being looked for, or whose
    /// missing disk the person may call lost.
    old: RefCell<Option<StickPick>>,
    lost: RefCell<Option<(StickPick, Vec<String>)>>,
    /// Told on the page that shows, until the next press.
    failed: RefCell<Option<String>>,
    /// Why the disks could not be read: it holds on every page until they
    /// are read again, or "no disk" would stand where nothing was seen.
    unread: RefCell<Option<String>>,
    /// The page on view: a new one starts at its first thing.
    shown: Cell<Option<At>>,
    welcome: welcome::Page,
    run: run::Page,
    manual: manual::Page,
    yours: yours::Page,
    cards: cards::Page,
    second: second::Page,
    best: assistant::Page,
}

const fn page_name(at: At) -> &'static str {
    match at {
        At::Welcome => "plan-welcome",
        At::Run => "plan-run",
        At::Manual => "plan-manual",
        At::Yours => "plan-yours",
        At::System | At::Archive | At::Restore => "plan-disks",
        At::Second => "plan-second",
    }
}

impl PlanUi {
    pub fn new(
        texts: Rc<Texts>,
        client: Arc<Client>,
        tx: mpsc::Sender<Msg>,
        stack: &gtk4::Stack,
    ) -> Rc<Self> {
        let me = Rc::new_cyclic(|me| PlanUi {
            welcome: welcome::Page::new(&texts, me),
            run: run::Page::new(&texts, me),
            manual: manual::Page::new(&texts, me),
            yours: yours::Page::new(&texts, me),
            cards: cards::Page::new(&texts, me),
            second: second::Page::new(&texts, me),
            best: assistant::Page::new(&texts, me),
            texts,
            client,
            tx,
            stack: stack.clone(),
            flow: RefCell::default(),
            state: RefCell::default(),
            hooks: RefCell::default(),
            disks_seq: Cell::default(),
            plan_seq: Cell::default(),
            looking: Cell::default(),
            waiting: RefCell::default(),
            old: RefCell::default(),
            lost: RefCell::default(),
            failed: RefCell::default(),
            unread: RefCell::default(),
            shown: Cell::default(),
        });
        for (at, root) in [
            (At::Welcome, &me.welcome.root),
            (At::Run, &me.run.root),
            (At::Manual, &me.manual.root),
            (At::Yours, &me.yours.root),
            (At::Archive, &me.cards.root),
            (At::Second, &me.second.root),
        ] {
            stack.add_named(root, Some(page_name(at)));
        }
        stack.add_named(&me.best.root, Some("plan-best"));
        me
    }

    pub fn set_hooks(&self, h: Hooks) {
        *self.hooks.borrow_mut() = Some(Rc::new(h));
    }

    /// The warning pages cover the whole window, top bar included.
    pub fn cover_all(&self, over: &gtk4::Overlay) {
        self.cards.disks.set_host(over);
    }

    fn hook(&self, f: impl FnOnce(&Hooks)) {
        let hooks = self.hooks.borrow().clone();
        if let Some(h) = hooks {
            f(&h);
        }
    }

    /// One of these pages shows.
    pub fn is_shown(&self) -> bool {
        let name = self.stack.visible_child_name();
        name.is_some_and(|n| n.starts_with("plan-"))
    }

    /// Welcome, with no answer given yet.
    pub fn open(self: &Rc<Self>) {
        self.flow.borrow_mut().restart();
        self.load();
        self.show();
    }

    /// "Install on this computer" of Settings.
    pub fn open_install(self: &Rc<Self>) {
        self.flow.borrow_mut().install();
        self.load();
        self.show();
    }

    /// The pages show for Settings, not for the setup.
    pub fn is_from_settings(&self) -> bool {
        self.flow.borrow().is_from_settings() && self.is_shown()
    }

    /// The page that showed before "More options" or the time.
    pub fn open_again(self: &Rc<Self>) {
        self.show();
    }

    /// From the password page's Back: the page of the answer.
    pub fn back_to_answer(self: &Rc<Self>) {
        self.load();
        self.show();
    }

    /// A line of "Ready to set up" is changed.
    pub fn open_from_ready(self: &Rc<Self>, at: At) {
        self.flow.borrow_mut().from_ready(at);
        self.load();
        self.show();
    }

    /// The password is saved, and the archive is still to be made: its disk
    /// again. `why` is told there.
    pub fn open_after_password(self: &Rc<Self>, saved: Saved, why: Option<&str>) {
        self.flow.borrow_mut().after_password(saved);
        self.load();
        *self.failed.borrow_mut() = why.map(str::to_string);
        self.show();
    }

    /// The disks could not be prepared, or changed after "Ready to set up":
    /// the page of the answer, with the reason.
    pub fn open_stopped(self: &Rc<Self>, why: &str) {
        self.load();
        *self.failed.borrow_mut() = Some(why.to_string());
        self.show();
    }

    /// VM tests only: Continue (`next`) or Back, as a person presses it.
    pub fn test_press(&self, next: bool) -> bool {
        if !self.is_shown() {
            return false;
        }
        let at = self.flow.borrow().at();
        let foot = match at {
            At::Welcome => &self.welcome.foot,
            At::Run => &self.run.foot,
            At::Manual => &self.manual.foot,
            At::Yours => &self.yours.foot,
            At::System | At::Archive | At::Restore => &self.cards.foot,
            At::Second => &self.second.foot,
        };
        let b = if next { &foot.go } else { &foot.back };
        let on = b.is_sensitive() && b.is_visible();
        if on {
            b.emit_clicked();
        }
        on
    }

    /// Keyboard test (keywalk.rs): another page or answer, and the numbers
    /// of the questions that still count.
    #[cfg(test)]
    pub fn test_change(self: &Rc<Self>, f: impl FnOnce(&mut Flow)) -> (u64, u64) {
        self.change(f);
        (self.disks_seq.get(), self.plan_seq.get())
    }

    #[cfg(test)]
    pub fn test_plan_asked(&self) -> u64 {
        self.plan_seq.get()
    }

    fn show(self: &Rc<Self>) {
        self.sync();
        let name = match self.best.is_open() {
            true => "plan-best",
            false => page_name(self.flow.borrow().at()),
        };
        self.stack.set_visible_child_name(name);
        let at = (!self.best.is_open()).then(|| self.flow.borrow().at());
        // One page shows three lists: GTK would stay where the old list was.
        if at.is_some()
            && self.shown.replace(at) != at
            && let Some(page) = self.stack.visible_child()
        {
            crate::keynav::focus_first(&page);
        }
    }

    /// Draws the page that shows.
    fn sync(self: &Rc<Self>) {
        if self.best.is_open() {
            return self.best.show(self);
        }
        let at = self.flow.borrow().at();
        match at {
            At::Welcome => self.welcome.show(self),
            At::Run => self.run.show(self),
            At::Manual => self.manual.show(self),
            At::Yours => self.yours.show(self),
            At::System | At::Archive | At::Restore => self.cards.show(self),
            At::Second => self.second.show(self),
        }
    }

    /// An answer on the page that shows: what it leads to is shown.
    fn change(self: &Rc<Self>, f: impl FnOnce(&mut Flow)) {
        self.failed.take();
        self.lost.take();
        self.forget_plan();
        f(&mut self.flow.borrow_mut());
        self.show();
    }

    fn back(self: &Rc<Self>) {
        self.failed.take();
        self.lost.take();
        self.forget_plan();
        let stays = self.flow.borrow_mut().back();
        let settings = self.flow.borrow().is_from_settings();
        match stays {
            true => self.show(),
            false if settings => self.hook(|h| (h.settings)()),
            false => self.hook(|h| (h.ready)()),
        }
    }

    /// alpd's state, as often as it is read.
    pub fn state(self: &Rc<Self>, w: &Value) {
        *self.state.borrow_mut() = w.clone();
        let at = self.flow.borrow().at();
        if self.is_shown() && (at == At::Welcome || self.best.is_open()) {
            self.sync();
        }
    }

    fn call(&self, f: impl FnOnce(&Client) -> PlanMsg + Send + 'static) {
        let (c, tx) = (self.client.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Plan(f(&c)));
        });
    }

    /// The disks as they are now.
    fn load(self: &Rc<Self>) {
        let my = self.disks_seq.get().wrapping_add(1);
        self.disks_seq.set(my);
        self.looking.set(true);
        self.failed.take();
        self.unread.take();
        self.call(move |c| PlanMsg::Disks(my, c.get("live/install/disks")));
    }

    /// "Refresh hardware".
    fn refresh(self: &Rc<Self>) {
        self.forget_plan();
        self.load();
        self.sync();
    }

    /// What was asked about a plan comes too late.
    fn forget_plan(&self) -> u64 {
        self.waiting.take();
        self.old.take();
        let my = self.plan_seq.get().wrapping_add(1);
        self.plan_seq.set(my);
        my
    }

    /// Why the last thing could not be done.
    fn failed(&self) -> Option<String> {
        let failed = self.failed.borrow().clone();
        failed.or_else(|| self.unread.borrow().clone())
    }

    /// The disks could not be read: nothing may say that there is none.
    fn is_unread(&self) -> bool {
        self.unread.borrow().is_some()
    }

    fn busy(&self) -> bool {
        self.waiting.borrow().is_some() || self.old.borrow().is_some()
    }

    fn fail(self: &Rc<Self>, why: String) {
        self.forget_plan();
        *self.failed.borrow_mut() = Some(why);
        self.sync();
    }

    /// The disks are not as they showed: a new list, and why.
    fn changed(self: &Rc<Self>) {
        self.forget_plan();
        self.load();
        self.fail(self.texts.t("install.stick.changed"));
    }

    /// The button of "Your setup": what is still to be agreed to, then the
    /// installer's own check, then the pages after these.
    fn go(self: &Rc<Self>) {
        if self.busy() {
            return;
        }
        let (ask, notice) = {
            let f = self.flow.borrow();
            let ask = f
                .plan()
                .and_then(|p| plan_view::ask_for(f.disks(), p, f.agreed()));
            (ask, f.stick_notice())
        };
        if let Some(ask) = ask {
            self.ask(ask, |me, ask| {
                me.flow.borrow_mut().agree(ask);
                crate::refresh::tell(&me.texts.t("plan.later"));
                me.sync();
                me.go_if_agreed();
            });
            return;
        }
        if let Some(card) = notice {
            let me = self.clone();
            let w = Wizard::stick_notice(&card.said);
            self.cards
                .disks
                .ask(w, self.yours.root.upcast_ref(), move |ok| {
                    if ok {
                        me.flow.borrow_mut().told();
                        me.go();
                    }
                });
            return;
        }
        self.check();
    }

    /// Nothing is left to agree to: on without another press.
    fn go_if_agreed(self: &Rc<Self>) {
        let left = {
            let f = self.flow.borrow();
            let p = f.plan();
            p.is_none_or(|p| plan_view::ask_for(f.disks(), p, f.agreed()).is_some())
        };
        if !left {
            self.go();
        }
    }

    /// The warning pages of `ask`; `yes` runs once the last one is agreed
    /// to and the disk is still the same.
    fn ask(self: &Rc<Self>, ask: Ask, yes: impl Fn(&Rc<Self>, &Ask) + 'static) {
        let page = self.root_now();
        let me = self.clone();
        let mut card = ask.card.clone();
        plan_view::name_card(&self.texts, self.flow.borrow().disks(), &mut card);
        let action = ask.action.clone();
        let whole = ask.what != For::System;
        self.cards
            .disks
            .ask_delete(&card, &action, whole, &page, move |ok| {
                if ok {
                    yes(&me, &ask);
                }
            });
    }

    fn root_now(&self) -> gtk4::Widget {
        let at = self.flow.borrow().at();
        match at {
            At::Second => self.second.root.clone().upcast(),
            _ => self.yours.root.clone().upcast(),
        }
    }

    fn check(self: &Rc<Self>) {
        let (body, waiting) = {
            let f = self.flow.borrow();
            let Some(p) = f.plan().cloned() else { return };
            match &p.os {
                Os::Stick => match plan_view::stick_pick(f.disks(), &p) {
                    Some(s) => (
                        Some(disk_cards::stick_plan_body(&s)),
                        Waiting::Stick(Box::new(s), p),
                    ),
                    None => (None, Waiting::Install(p)),
                },
                Os::Disk(_) => (plan_view::full_body(f.disks(), &p), Waiting::Install(p)),
            }
        };
        match body {
            Some(b) => self.ask_plan(b, waiting),
            None => self.changed(),
        }
    }

    fn ask_plan(self: &Rc<Self>, body: Value, waiting: Waiting) {
        let my = self.forget_plan();
        *self.waiting.borrow_mut() = Some(waiting);
        self.failed.take();
        self.call(move |c| PlanMsg::Plan(my, c.post("live/install/plan", &body)));
        self.sync();
    }

    /// A card of a list, its warnings gone through.
    fn card_picked(self: &Rc<Self>, disk: &str, action: &Value) {
        self.failed.take();
        self.lost.take();
        if self.flow.borrow().misses_archive(&self.state.borrow()) {
            return self.fail(self.texts.t("err.install.keep_closed"));
        }
        let picked = {
            let mut f = self.flow.borrow_mut();
            let (cards, _) = f.cards();
            let card = cards
                .disks
                .into_iter()
                .chain(cards.old_archives)
                .find(|c| c.disk == disk);
            match card {
                Some(c) => f.pick_card(&c, action),
                None => Picked::Changed,
            }
        };
        match picked {
            Picked::Go(_) => self.show(),
            Picked::Restore(p) => self.restore(*p),
            Picked::Changed => self.changed(),
        }
    }

    /// An old archive is opened again. Without encryption its disks say
    /// themselves which archive they hold; an encrypted one says it once its
    /// secret is typed.
    fn restore(self: &Rc<Self>, p: StickPick) {
        if p.encrypted {
            let body = disk_cards::stick_plan_body(&p);
            self.ask_plan(body, Waiting::Restore(Box::new(p)));
            return;
        }
        let my = self.forget_plan();
        let body = json!({"disk": p.disk.which.name});
        *self.old.borrow_mut() = Some(p);
        self.call(move |c| PlanMsg::Old(my, c.post("live/archive/test-old", &body)));
        self.sync();
    }

    /// "Open without that disk": the missing one is lost for good.
    fn open_without(self: &Rc<Self>) {
        let Some((mut p, disks)) = self.lost.take() else {
            return;
        };
        p.without_lost = true;
        self.with_old(p, &disks);
    }

    fn with_old(self: &Rc<Self>, p: StickPick, disks: &[String]) {
        match p.with_old(disks) {
            Some(p) => {
                let body = disk_cards::stick_plan_body(&p);
                self.ask_plan(body, Waiting::Restore(Box::new(p)));
            }
            None => self.changed(),
        }
    }

    pub fn handle(self: &Rc<Self>, m: PlanMsg) {
        let err = |e: ApiError| self.texts.err(&e.key, &e.message);
        match m {
            PlanMsg::Disks(my, _) if my != self.disks_seq.get() => {}
            PlanMsg::Plan(my, _) | PlanMsg::Old(my, _) if my != self.plan_seq.get() => {}
            PlanMsg::Disks(_, r) => {
                self.looking.set(false);
                match r {
                    Ok(w) => {
                        self.flow.borrow_mut().now(install::disks(&w), &w["best"]);
                        self.best.read(&self.texts, true);
                    }
                    Err(e) => {
                        *self.unread.borrow_mut() = Some(err(e));
                        self.best.read(&self.texts, false);
                    }
                }
                // The plan may be gone with its disk: then another page.
                match self.is_shown() {
                    true => self.show(),
                    false => self.sync(),
                }
            }
            PlanMsg::Old(_, r) => {
                let Some(p) = self.old.take() else { return };
                match r.map(|v| restore_view::old_disks(&v)) {
                    Err(e) => self.fail(err(e)),
                    Ok(old) if old.missing > 0 => {
                        *self.lost.borrow_mut() = Some((p, old.disks));
                        self.fail(self.texts.t("restore.missing.plain"));
                    }
                    Ok(old) => self.with_old(p, &old.disks),
                }
            }
            PlanMsg::Plan(_, Err(e)) => self.fail(err(e)),
            PlanMsg::Plan(_, Ok(w)) => {
                let Some(waiting) = self.waiting.take() else {
                    return;
                };
                match self.checked(waiting, &install::plan(&w)) {
                    Some(a) => {
                        self.flow.borrow_mut().done();
                        let settings = self.flow.borrow().is_from_settings();
                        self.hook(|h| match a {
                            Answer::Install(pick, spots) if settings => (h.install)(pick, spots),
                            a => (h.answer)(a),
                        });
                        self.sync();
                    }
                    None => self.changed(),
                }
            }
        }
    }

    /// The answer, when the installer would do exactly this.
    fn checked(&self, waiting: Waiting, answer: &install::Plan) -> Option<Answer> {
        let p = match waiting {
            Waiting::Restore(p) => {
                let p = disk_cards::stick_plan_check(&p, answer)?;
                return Some(Answer::Restore(Box::new(p)));
            }
            Waiting::Stick(s, p) => {
                let s = disk_cards::stick_plan_check(&s, answer)?;
                let f = self.flow.borrow();
                let spots = spots::spots(&self.texts, f.disks(), &p)?;
                return Some(Answer::Stick(Box::new(s), spots));
            }
            Waiting::Install(p) => p,
        };
        let f = self.flow.borrow();
        let pick = DisksPick {
            choice: plan_view::full_body(f.disks(), &p)?,
            erase: plan_view::full_checked(f.disks(), &p, f.agreed(), answer)?,
            token: answer.confirm_token.clone(),
        };
        let spots = spots::spots(&self.texts, f.disks(), &p)?;
        Some(Answer::Install(pick, spots))
    }
}
