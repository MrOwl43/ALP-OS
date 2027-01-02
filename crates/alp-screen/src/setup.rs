// SPDX-License-Identifier: AGPL-3.0-or-later
//! The setup after the first answers (demo 0.70): the password, the lock
//! question, "Ready to set up", the work itself, then the recovery words,
//! the phone and WELCOME HOME. Where ALP-OS and the archive go is asked
//! before these pages, in `plan.rs` (from the USB stick) or `install.rs`
//! (an installed ALP-OS).
//!
//! Which page shows comes from alpd's state ([`setup::step`]), so a restart
//! goes on where the setup stopped; while alpd still waits for the
//! password it comes from what was answered here ([`setup::password_page`]).
//! Nothing is sent before "Ready to set up" is left (`carry.rs`).

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, mpsc};
use std::time::Instant;

use alp_screen::api::{ApiError, Client};
use alp_screen::disk_cards::StickPick;
use alp_screen::i18n::Texts;
use alp_screen::making_view::Making;
use alp_screen::model::install;
use alp_screen::model::setup::{self, PwAnswers, PwPage, Step};
use alp_screen::plan_view::flow::{At, Saved};
use alp_screen::plan_view::spots::Spots;
use alp_screen::ready_view::{self, Change};
use alp_screen::restore_view::{First, Lost, Tab, first, lost_answer};
use alp_screen::start::{self, Net};
use serde_json::{Value, json};
use zeroize::{Zeroize, Zeroizing};

use crate::Msg;
use crate::plan::{Answer, PlanUi};
use crate::style;
use carry::{Target, Work};

pub(crate) mod carry;
mod end;
mod lock_page;
pub(crate) mod making;
pub(crate) mod page;
mod password;
pub(crate) mod ready;
mod restore;
mod restore_page;
mod words;

pub(crate) use page::error_text;
pub(crate) use ready::NAME_MAX;
pub(crate) use words::word_sheet;

const PASSWORD: &str = "setup-password";
const LOCK: &str = "setup-lock";
const ATTENTION: &str = "setup-attention";
const READY: &str = "setup-ready";
const MAKING: &str = "setup-making";
const WORDS: &str = "setup-recovery";
const CHECK: &str = "setup-confirm";
const PHONE: &str = "setup-phone";
const HOME: &str = "setup-home";
const INSTALLED: &str = "setup-installed";
const RESTORE: &str = "setup-restore";
const REMEMBER: &str = "setup-rpw";
const RESTORING: &str = "setup-restoring";
const RESTORED: &str = "setup-restored";
const FAILED: &str = "setup-restorefail";

pub enum SetupMsg {
    /// `password/setup`, with the password that was sent.
    Password(Result<Value, ApiError>, Zeroizing<String>),
    /// The installer's fresh plan, and its start.
    Planned(Result<Value, ApiError>),
    Started(Result<Value, ApiError>),
    PoolStarted(Result<Value, ApiError>),
    /// An installation on this computer: its archive, and its end.
    Prepared(Result<Value, ApiError>),
    InstallFinished(Result<Value, ApiError>),
    /// `archive/reopen-pool` was taken on (the state shows how far it is).
    Reopen(Result<Value, ApiError>),
    /// alpd let go of an old archive that did not open.
    Left(Result<Value, ApiError>),
    /// `archive/test-old` for the restore page's secret, with the disks as
    /// they are now.
    TestOld(
        Result<Value, ApiError>,
        Vec<install::Disk>,
        Tab,
        Zeroizing<String>,
    ),
    /// The installer's plan for every disk of that archive.
    PlannedOld(
        Result<Value, ApiError>,
        Box<StickPick>,
        Tab,
        Zeroizing<String>,
    ),
    /// `archive/test-old` for the old password after the recovery words.
    OldPassword(Result<Value, ApiError>, Zeroizing<String>),
    WordsMade(Result<Value, ApiError>),
    Committed(Result<Value, ApiError>),
    /// Words thrown away, or the setup finished: only a failure is told.
    Saved(Result<Value, ApiError>),
    Finished(Result<Value, ApiError>),
}

/// The pages that these ones lead to (main.rs).
pub struct Links {
    pub plan: Rc<PlanUi>,
    /// The network, and the time and language; their Back comes back here.
    pub network: Box<dyn Fn()>,
    pub zone: Box<dyn Fn()>,
}

/// What alpd's last state says about this computer.
struct Seen {
    net: Net,
    zone_seen: bool,
    on_stick: bool,
    /// An installed ALP-OS still waits for its archive's disks.
    choose: bool,
    /// An encrypted old archive was kept by the installer.
    reopen: bool,
    locked: bool,
}

pub struct SetupUi {
    texts: Rc<Texts>,
    client: Arc<Client>,
    tx: mpsc::Sender<Msg>,
    stack: gtk4::Stack,
    /// Signed in, as far as the last state says.
    open: Rc<Cell<bool>>,
    links: OnceCell<Links>,

    /// What was answered, until it is carried out.
    answer: RefCell<Option<Answer>>,
    held: RefCell<Option<Zeroizing<String>>>,
    encrypt: Cell<Option<bool>>,
    /// The card chosen on the lock page.
    lock_choice: Cell<bool>,
    /// A line of "Ready to set up" is changed: Back leads there.
    editing: Cell<bool>,
    /// alpd has the password already; only the disks are asked for.
    saved: Cell<bool>,
    /// "Skip setup", and the setup taken up again from Settings or Home.
    skipped: Cell<bool>,
    /// The setup ends with "Install on this computer".
    then_install: Cell<bool>,
    again: Cell<bool>,
    facts: RefCell<Seen>,

    work: Cell<Work>,
    making: RefCell<Making>,
    target: Target,
    pw_out: Cell<Option<Instant>>,
    pw_answered: Cell<Option<Instant>>,
    /// `password/setup` got no answer: the next state says whether it was
    /// saved.
    lost: RefCell<Option<Zeroizing<String>>>,
    /// The password of this setup, only while a later step needs it.
    setup_pw: RefCell<Option<Zeroizing<String>>>,
    pool_asked: Cell<bool>,
    pool_failed: Cell<bool>,
    making_words: Cell<bool>,
    words_failed: Cell<bool>,
    restoring: restore::State,

    password: password::Page,
    lock: lock_page::Page,
    ready: ready::Page,
    making_page: making::Page,
    words: words::Pages,
    restore_ui: restore_page::Pages,
    pub phone: end::Phone,
    home: end::Home,
    /// Settings opens its page again after the words.
    pub on_standalone_done: RefCell<Option<Rc<dyn Fn()>>>,
}

/// The text of `key`, or `fallback` while it is not in the file.
pub(crate) fn text(t: &Texts, key: &str, fallback: &str) -> String {
    let s = t.t(key);
    if s == key { fallback.to_string() } else { s }
}

pub(crate) fn app_note(t: &Texts) -> String {
    t.fill("phone.app.note", &[("app", &t.t("phone.app.name"))])
}

/// Overwrites the secrets of a request that was sent.
fn wipe_secrets(body: &mut Value) {
    for k in ["password", "words", "passphrase"] {
        if let Some(Value::String(s)) = body.get_mut(k) {
            s.zeroize();
        }
    }
}

/// A page where the person still answers, or reads before they do.
fn asks(page: &str) -> bool {
    page.starts_with("plan-")
        || matches!(
            page,
            PASSWORD | LOCK | ATTENTION | READY | "start-options" | "start-network" | "start-zone"
        )
}

const fn is_question(step: &Step) -> bool {
    matches!(step, Step::Password | Step::Where { .. } | Step::Disks)
}

impl SetupUi {
    pub fn new(
        texts: Rc<Texts>,
        client: Arc<Client>,
        tx: mpsc::Sender<Msg>,
        stack: &gtk4::Stack,
        open: Rc<Cell<bool>>,
    ) -> Rc<Self> {
        let restart = {
            let tx = tx.clone();
            move || {
                let _ = tx.send(Msg::PowerStart(true));
            }
        };
        let installed = end::installed(&texts, restart);
        let mut attention = None;
        let ui = Rc::new_cyclic(|me| {
            attention = Some(lock_page::attention(&texts, me));
            SetupUi {
                password: password::Page::new(&texts, me),
                lock: lock_page::Page::new(&texts, me),
                ready: ready::Page::new(&texts, me),
                making_page: making::Page::new(&texts, me),
                words: words::Pages::new(&texts, me),
                restore_ui: restore_page::Pages::new(&texts, me),
                phone: end::Phone::new(&texts, me),
                home: end::Home::new(&texts, me),
                texts,
                client,
                tx,
                stack: stack.clone(),
                open,
                links: OnceCell::new(),
                answer: RefCell::default(),
                held: RefCell::default(),
                encrypt: Cell::default(),
                lock_choice: Cell::default(),
                editing: Cell::default(),
                saved: Cell::default(),
                skipped: Cell::default(),
                then_install: Cell::default(),
                again: Cell::default(),
                facts: RefCell::new(Seen {
                    net: Net::None {
                        wifi_present: false,
                    },
                    zone_seen: false,
                    on_stick: false,
                    choose: false,
                    reopen: false,
                    locked: false,
                }),
                work: Cell::default(),
                making: RefCell::default(),
                target: Target::default(),
                pw_out: Cell::default(),
                pw_answered: Cell::default(),
                lost: RefCell::default(),
                setup_pw: RefCell::default(),
                pool_asked: Cell::default(),
                pool_failed: Cell::default(),
                making_words: Cell::default(),
                words_failed: Cell::default(),
                restoring: restore::State::new(),
                on_standalone_done: RefCell::default(),
            }
        });
        for (page, name) in [
            (&ui.password.root, PASSWORD),
            (&ui.lock.root, LOCK),
            (&ui.ready.root, READY),
            (&ui.making_page.root, MAKING),
            (&ui.words.root, WORDS),
            (&ui.words.check, CHECK),
            (&ui.phone.root, PHONE),
            (&ui.home.root, HOME),
            (&installed, INSTALLED),
            (&ui.restore_ui.form.root, RESTORE),
            (&ui.restore_ui.remember.root, REMEMBER),
            (&ui.restore_ui.restoring, RESTORING),
            (&ui.restore_ui.restored.root, RESTORED),
            (&ui.restore_ui.failed.root, FAILED),
        ] {
            stack.add_named(page, Some(name));
        }
        if let Some(page) = attention {
            stack.add_named(&page, Some(ATTENTION));
        }
        ui
    }

    /// Once, when the other pages are there.
    pub fn link(&self, l: Links) {
        let _ = self.links.set(l);
    }

    fn links(&self) -> Option<&Links> {
        self.links.get()
    }

    /// The dark around the name on "Ready to set up" covers the window.
    pub fn cover_all(&self, over: &gtk4::Overlay) {
        self.ready.cover_all(over);
    }

    fn call(&self, f: impl FnOnce(&Client) -> SetupMsg + Send + 'static) {
        let (c, tx) = (self.client.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Setup(f(&c)));
        });
    }

    // ----- the questions -----

    fn answers(&self) -> PwAnswers {
        let s = self.facts.borrow();
        PwAnswers {
            sent: self.work.get() != Work::Idle,
            chosen: self.answer.borrow().is_some() || !s.on_stick,
            held: self.saved.get() || self.held.borrow().is_some(),
            encrypt: self.encrypt.get().is_some(),
        }
    }

    /// The question that comes next.
    fn open_phase(&self) {
        match setup::password_page(self.answers()) {
            PwPage::Place => self.open_place(None),
            PwPage::Password => self.open_password(),
            PwPage::Lock => self.open_lock(),
            PwPage::Ready => self.open_ready(),
            PwPage::Making => {}
        }
    }

    /// Where ALP-OS and the archive go, from the start.
    fn open_place(&self, why: Option<&str>) {
        let Some(l) = self.links() else { return };
        if self.saved.get() {
            let saved = Saved {
                restore: None,
                encrypted: self.encrypt.get(),
            };
            l.plan.open_after_password(saved, why);
        } else {
            l.plan.open();
        }
    }

    /// The answer about the disks again, as it was given.
    fn back_to_answer(&self) {
        if let Some(l) = self.links() {
            l.plan.back_to_answer();
        }
    }

    /// Where ALP-OS and the archive go was answered.
    pub fn answered(&self, a: Answer) {
        let was_restore = self.restores();
        self.restoring.forget();
        let restore = match &a {
            Answer::Restore(p) => Some(p.encrypted),
            _ => None,
        };
        if let Answer::Restore(p) = &a {
            self.restoring.without_lost.set(p.without_lost);
        }
        *self.answer.borrow_mut() = Some(a);
        match restore {
            Some(encrypted) => {
                self.encrypt.set(Some(encrypted));
                self.editing.set(false);
                match first(encrypted, self.saved.get()) {
                    First::Secret => self.begin_restore(),
                    First::Password => self.open_password(),
                    First::Open => self.carry(),
                }
            }
            None => {
                if was_restore && !self.saved.get() {
                    self.encrypt.set(None);
                }
                if self.editing.get() || self.saved.get() {
                    self.open_phase();
                } else {
                    self.open_password();
                }
            }
        }
    }

    fn open_password(&self) {
        let held = self.held.borrow();
        let back = self.facts.borrow().on_stick || self.editing.get();
        self.password
            .open(held.as_ref().map(|p| p.as_str()), back, self.restores());
        self.stack.set_visible_child_name(PASSWORD);
        self.password.focus();
    }

    fn password_typed(&self) {
        let Some(pw) = self.password.take() else {
            return;
        };
        *self.held.borrow_mut() = Some(pw);
        if self.restores() {
            self.carry();
        } else if self.lock_asked() && !self.editing.get() {
            self.open_lock();
        } else {
            self.open_phase();
        }
    }

    /// An old archive, or one that alpd protects already, is as it is.
    fn lock_asked(&self) -> bool {
        !self.saved.get() && !self.facts.borrow().reopen && !self.restores()
    }

    fn answer(&self) -> Option<Answer> {
        self.answer.borrow().clone()
    }

    /// The answer is an old archive.
    fn restores(&self) -> bool {
        matches!(&*self.answer.borrow(), Some(Answer::Restore(_)))
    }

    /// The disks of a new archive, in words.
    fn spots(&self) -> Option<Spots> {
        match self.answer()? {
            Answer::Stick(_, s) | Answer::Install(_, s) => Some(s),
            Answer::Restore(_) => None,
        }
    }

    fn open_lock(&self) {
        if !self.lock_asked() {
            self.encrypt.set(Some(true));
            return self.open_ready();
        }
        self.lock_picked(self.encrypt.get().unwrap_or(false));
        self.stack.set_visible_child_name(LOCK);
        self.lock.focus();
    }

    fn lock_picked(&self, encrypt: bool) {
        self.lock_choice.set(encrypt);
        self.lock.show(&self.texts, self.spots().as_ref(), encrypt);
    }

    fn lock_answered(&self) {
        if self.lock_choice.get() {
            self.stack.set_visible_child_name(ATTENTION);
        } else {
            self.choose_lock(false);
        }
    }

    fn choose_lock(&self, encrypt: bool) {
        self.encrypt.set(Some(encrypt));
        self.open_phase();
    }

    fn open_ready(&self) {
        self.editing.set(false);
        self.draw_ready();
        self.stack.set_visible_child_name(READY);
        self.ready.focus();
    }

    fn draw_ready(&self) {
        let spots = self.spots();
        let (net, zone_seen) = {
            let seen = self.facts.borrow();
            (seen.net.clone(), seen.zone_seen)
        };
        let lines = ready_view::lines(
            &self.texts,
            &ready_view::Facts {
                spots: spots.as_ref(),
                net: &net,
                zone: format!(
                    "{} \u{b7} {}",
                    crate::welcome::zone_label(),
                    self.texts.t("lang.en")
                ),
                zone_seen,
                encrypt: self.encrypt.get() == Some(true),
                saved: self.saved.get(),
                computer: style::motion::computer(),
            },
        );
        let deletes = spots.and_then(|s| ready_view::warning(&self.texts, &s));
        self.ready.show(&self.texts, lines, deletes);
    }

    /// A line of "Ready to set up" was pressed.
    fn change(&self, c: Change) {
        let Some(l) = self.links() else { return };
        self.editing.set(true);
        self.ready.seen();
        match c {
            Change::Network => (l.network)(),
            Change::Zone => (l.zone)(),
            Change::Password => self.open_password(),
            Change::Lock => self.open_lock(),
            _ if self.saved.get() => l.plan.back_to_answer(),
            Change::Way => l.plan.open_from_ready(At::Welcome),
            Change::System | Change::Archive => l.plan.open_from_ready(At::Yours),
        }
    }

    /// "Ready to set up" again, with its answers as they were.
    pub fn back_to_ready(&self) {
        self.open_ready();
    }

    /// Back on one of these pages.
    fn back(&self) {
        let page = self.stack.visible_child_name().unwrap_or_default();
        if self.back_in_restore(&page) {
            return;
        }
        match page.as_str() {
            ATTENTION => self.open_lock(),
            _ if self.editing.get() => self.open_ready(),
            LOCK => self.open_password(),
            READY if self.lock_asked() => self.open_lock(),
            _ => {
                // What was typed and not gone on with is not kept.
                self.password.clear();
                self.back_to_answer();
            }
        }
    }

    /// Nothing that was answered is kept.
    fn forget(&self) {
        self.answer.take();
        self.held.take();
        self.setup_pw.take();
        self.lost.take();
        self.password.clear();
        self.editing.set(false);
        if !self.saved.get() {
            self.encrypt.set(None);
        }
        self.restoring.forget();
    }

    /// Continue on "Ready to set up".
    fn start(&self) {
        if !self.ready.name().is_empty() {
            self.carry();
        }
    }

    // ----- outside the questions -----

    /// "Skip setup": Home from the USB stick, with no archive. Nothing is
    /// saved, so the setup starts from its first page the next time.
    pub fn skip(&self) {
        self.forget();
        self.skipped.set(true);
        self.again.set(false);
        self.stack.set_visible_child_name("home");
        let _ = self.tx.send(Msg::Refresh);
    }

    /// The setup is taken up again.
    pub fn resume(&self) {
        self.skipped.set(false);
        self.again.set(true);
        let _ = self.tx.send(Msg::Refresh);
    }

    /// The setup step for alpd's state, as this screen takes it.
    pub fn step(&self, w: &Value) -> Option<Step> {
        use setup::Prep;
        match setup::step_again(w, self.again.get()) {
            Some(Step::Preparing(Prep::Start | Prep::Failed(_))) if self.target.redo.get() => {
                Some(Step::Password)
            }
            s => s,
        }
    }

    /// WELCOME HOME!, the last page.
    pub fn welcome_home(&self) {
        self.home
            .show(&self.texts, self.restoring.without_lost.get());
        self.stack.set_visible_child_name(HOME);
        self.home.focus();
    }

    /// "Open Home".
    fn finish(&self) {
        self.home.busy();
        self.end();
    }

    /// The setup is over: alpd is told, and its next state leaves it.
    fn end(&self) {
        self.call(|c| SetupMsg::Finished(c.post("live/setup/finish", &json!({}))));
    }

    // ----- alpd's state -----

    /// The state as it was read, before [`SetupUi::show`].
    pub fn note_state(&self, w: &Value) {
        let pool = w["pool"].as_str().unwrap_or_default();
        *self.facts.borrow_mut() = Seen {
            net: start::net(w),
            zone_seen: w["prefs"]["time_zone"].is_string(),
            on_stick: w["hardware"]["on_stick"].as_bool() == Some(true),
            choose: pool == "choose",
            reopen: pool == "reopen",
            locked: setup::locked_files(w),
        };
        self.follow_job(install::state(w).1.as_ref());
        self.home.state(w);
        self.phone.state(&self.texts, w);
        if self.stack.visible_child_name().as_deref() == Some(READY) {
            self.draw_ready();
        }
    }

    /// The page for the setup's step; `None` once the setup is over.
    /// Returns whether the setup shows (main.rs leaves the page alone then).
    pub fn show(&self, step: Option<&Step>) -> bool {
        if self.lost.borrow().is_some() {
            match lost_answer(step) {
                Lost::Retype => {
                    let pw = self.lost.take().unwrap_or_default();
                    self.password_refused(pw, &self.texts.err("api.unreachable", ""));
                    return true;
                }
                // Signed out: the sign-in page (main.rs); the answers stay.
                Lost::Wait => return false,
                Lost::Apply => {
                    self.lost.take();
                    self.after_password();
                }
            }
        }
        let visible = self.stack.visible_child_name().unwrap_or_default();
        let on_setup = visible.starts_with("setup-");
        if self.is_standalone() {
            if on_setup {
                return true;
            }
            self.end_standalone();
        }
        if self.work_goes_on(step) {
            return true;
        }
        // Why it stopped stays until the person goes on.
        if self.making_page.stop().is_some() && step.is_some_and(is_question) {
            return true;
        }
        self.keep_only_what(step);
        // The secret of an old archive is being checked: these pages stay
        // until alpd asks for it.
        if self.restoring.pre.get() && !matches!(step, None | Some(Step::Words { .. })) {
            return true;
        }
        let asked = step.is_some_and(is_question);
        if self.restoring.due()
            && !asked
            && !matches!(step, Some(Step::Words { .. } | Step::Pool { .. }))
        {
            self.show_restored();
            return true;
        }
        let Some(step) = step else {
            // Settings opens some of these pages too.
            let settings = visible.starts_with("start-")
                || self.links().is_some_and(|l| l.plan.is_from_settings());
            if on_setup || asks(&visible) && !settings {
                self.wipe_words();
                self.stack.set_visible_child_name("home");
            }
            if self.then_install.take()
                && let Some(l) = self.links()
            {
                l.plan.open_install();
            }
            return false;
        };
        if self.skipped.get() && asked {
            return false;
        }
        // The pairing pages opened from the phone step stay until they close.
        if visible.starts_with("pair-") {
            return true;
        }
        self.show_step(step, &visible);
        true
    }

    fn show_step(&self, step: &Step, visible: &str) {
        match step {
            Step::Password => {
                self.saved.set(false);
                if self.facts.borrow().reopen {
                    self.encrypt.set(Some(true));
                }
                if !asks(visible) {
                    self.open_phase();
                }
            }
            Step::Where { failed, locked } => {
                self.saved.set(true);
                self.encrypt.set(Some(*locked));
                if self.restoring.leaving.get() {
                    self.to_old_archives();
                } else if !asks(visible) {
                    self.open_place(failed.as_deref());
                }
            }
            Step::Disks => {
                self.saved.set(true);
                self.encrypt.set(Some(self.facts.borrow().locked));
                if !asks(visible) {
                    self.open_phase();
                }
            }
            Step::Installed => {
                self.words_of_install(false);
                self.stack.set_visible_child_name(INSTALLED);
            }
            Step::Preparing(prep) => self.preparing(prep),
            Step::Pool {
                start,
                message,
                failed,
                one_missing,
                ..
            } => self.pool_step(*start, message, failed.as_deref(), *one_missing),
            Step::Words {
                running,
                message,
                failed,
                ..
            } => self.restore_step(*running, message, failed.as_ref()),
            Step::Recovery => {
                self.words_page();
            }
            Step::Phone => {
                // No phone can back up to an archive that is only looked at.
                if visible != HOME && self.restoring.without_lost.get() {
                    self.welcome_home();
                } else if visible != HOME && visible != PHONE {
                    self.wipe_words();
                    self.stack.set_visible_child_name(PHONE);
                    self.phone.focus();
                }
            }
        }
    }

    /// Something was sent and alpd's state has not caught up: its page
    /// stays, and nothing is asked twice.
    fn work_goes_on(&self, step: Option<&Step>) -> bool {
        match self.work.get() {
            Work::Idle => false,
            Work::Saving | Work::Planning | Work::Starting => true,
            Work::Running(reads) => match step {
                // It can fail between two reads.
                Some(Step::Where {
                    failed: Some(why), ..
                }) if reads > 1 => {
                    self.stopped(why);
                    true
                }
                Some(s) if is_question(s) => true,
                // The old state of an installation that is done again.
                Some(Step::Preparing(_)) if reads == 0 => true,
                _ => {
                    self.work.set(Work::Idle);
                    false
                }
            },
        }
    }

    /// Secrets and answers live only as long as a step needs them.
    fn keep_only_what(&self, step: Option<&Step>) {
        if !step.is_some_and(is_question) {
            self.held.take();
            self.answer.take();
        }
        let needs_password = matches!(
            step,
            Some(
                Step::Password
                    | Step::Where { .. }
                    | Step::Disks
                    | Step::Pool { .. }
                    | Step::Recovery
                    | Step::Preparing(_)
                    | Step::Words { .. }
            )
        );
        if !needs_password {
            self.setup_pw.take();
        }
        if !matches!(step, Some(Step::Words { .. })) && !self.restoring.pre.get() {
            self.restore_ui.form.wipe();
        }
        if !matches!(step, Some(Step::Pool { .. })) {
            self.pool_asked.set(false);
            self.pool_failed.set(false);
        }
    }

    pub fn handle(&self, m: SetupMsg) {
        match m {
            SetupMsg::Password(r, pw) => self.password_saved(r, pw),
            SetupMsg::Planned(r) => self.planned(r),
            SetupMsg::Started(r) => self.started(r),
            SetupMsg::PoolStarted(r) => self.pool_started(r),
            SetupMsg::Prepared(r) => self.prepared(r),
            SetupMsg::InstallFinished(r) => self.install_finished(r),
            SetupMsg::Reopen(r) => self.reopened(r),
            SetupMsg::Left(r) => self.left(r),
            SetupMsg::TestOld(r, disks, tab, pw) => self.tested_old(r, &disks, tab, pw),
            SetupMsg::PlannedOld(r, p, tab, pw) => self.planned_old(r, &p, tab, pw),
            SetupMsg::OldPassword(r, pw) => self.old_password(r, pw),
            SetupMsg::WordsMade(r) => self.words_made(r),
            SetupMsg::Committed(r) => self.committed(r),
            SetupMsg::Saved(Ok(_)) => {}
            SetupMsg::Saved(Err(e)) => self.words_say(&error_text(&self.texts, &e)),
            SetupMsg::Finished(Ok(_)) => {
                self.again.set(false);
                if self.then_install.get() {
                    self.restoring.acked.set(true);
                }
                let _ = self.tx.send(Msg::Refresh);
            }
            SetupMsg::Finished(Err(e)) => {
                let why = error_text(&self.texts, &e);
                match self.then_install.take() {
                    true => self.restore_ui.restored.fail(&why),
                    false => self.home.fail(&why),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_is_named_in_the_phone_note() {
        let t = Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap();
        let s = app_note(&t);
        assert!(s.contains(&t.t("phone.app.name")));
        assert!(!s.contains('{'));
    }

    #[test]
    fn a_sent_request_keeps_no_secret() {
        let mut b = json!({"password": "pw", "words": "a b", "disk": "sda"});
        wipe_secrets(&mut b);
        assert_eq!(b, json!({"password": "", "words": "", "disk": "sda"}));
    }

    #[test]
    fn the_work_covers_the_questions_but_not_their_pages() {
        assert!(asks("plan-yours") && asks(READY) && asks("start-zone"));
        assert!(!asks(MAKING) && !asks("home") && !asks(WORDS));
        assert!(is_question(&Step::Disks) && !is_question(&Step::Phone));
    }
}
