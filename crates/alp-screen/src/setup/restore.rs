// SPDX-License-Identifier: AGPL-3.0-or-later
//! What follows a press on the pages that open an old archive.
//!
//! An encrypted one picked on the USB stick: its secret is checked first,
//! without changing anything on its disks (`archive/test-old`); only then
//! this computer gets its password, and once alpd asks for the archive it
//! is opened at once with the same secret (`archive/reopen-pool`). After
//! the recovery words the person is asked about the password first.

use std::cell::{Cell, RefCell};

use alp_screen::api::ApiError;
use alp_screen::disk_cards::{self, StickPick};
use alp_screen::model::install;
use alp_screen::plan_view::flow::Saved;
use alp_screen::restore_view::{self, Failure, Tab, Whole, failure, milestone};
use serde_json::{Value, json};
use zeroize::Zeroizing;

use super::page::error_text;
use super::{FAILED, REMEMBER, RESTORE, RESTORED, RESTORING, SetupMsg, SetupUi, wipe_secrets};
use crate::Msg;
use crate::plan::Answer;
use gtk4::prelude::*;

/// `archive/test-old`'s answer, the tab and the typed password.
type Held = (Value, Tab, Zeroizing<String>);

pub(super) struct State {
    /// The secret is checked before this computer has a password.
    pub pre: Cell<bool>,
    /// Checked: once alpd asks for the archive it is opened at once.
    pub at_once: Cell<bool>,
    /// The password from before stays the one.
    kept_old: Cell<bool>,
    /// The archive was opened in this setup; the restored page waits for
    /// its button (`acked`).
    pub ran: Cell<bool>,
    pub acked: Cell<bool>,
    /// A question to alpd is out.
    busy: Cell<bool>,
    /// Back after it failed: alpd is letting go of the archive, and its list
    /// shows once the state says so.
    pub leaving: Cell<bool>,
    /// The last failure is told already.
    told: Cell<bool>,
    pub tab: Cell<Tab>,
    /// How the last try opened it, and whether this computer's password
    /// went along with the words; `None`: an archive without encryption.
    sent: Cell<Option<Tab>>,
    /// "Yes, I remember it".
    pub remembers: Cell<bool>,
    /// The person said that a disk of the archive is lost for good.
    pub without_lost: Cell<bool>,
    /// What was right although a disk is missing, until they say so.
    held: RefCell<Option<Held>>,
}

impl State {
    pub fn new() -> Self {
        State {
            pre: Cell::default(),
            at_once: Cell::default(),
            kept_old: Cell::default(),
            ran: Cell::default(),
            acked: Cell::default(),
            busy: Cell::default(),
            leaving: Cell::default(),
            told: Cell::default(),
            tab: Cell::new(Tab::Password),
            sent: Cell::new(None),
            remembers: Cell::new(true),
            without_lost: Cell::default(),
            held: RefCell::default(),
        }
    }

    /// Another answer was given: nothing of this one is kept.
    pub fn forget(&self) {
        for c in [
            &self.pre,
            &self.at_once,
            &self.kept_old,
            &self.ran,
            &self.acked,
            &self.busy,
            &self.leaving,
            &self.told,
            &self.without_lost,
        ] {
            c.set(false);
        }
        self.tab.set(Tab::Password);
        self.sent.set(None);
        self.held.take();
    }

    /// The restored page is still to be seen.
    pub fn due(&self) -> bool {
        self.ran.get() && !self.acked.get()
    }
}

impl SetupUi {
    /// An encrypted old archive was picked before this computer has a
    /// password.
    pub(super) fn begin_restore(&self) {
        self.restoring.pre.set(true);
        self.restore_ui.form.wipe();
        self.show_restore_form(None);
    }

    /// The form, with why the last try was not good.
    fn show_restore_form(&self, why: Option<&str>) {
        let (form, tab) = (&self.restore_ui.form, self.restoring.tab.get());
        form.foot.back.set_visible(self.can_leave());
        form.foot.say("", false);
        form.root.set_sensitive(true);
        form.sync(tab);
        form.without
            .set_visible(self.restoring.held.borrow().is_some());
        self.stack.set_visible_child_name(RESTORE);
        match why {
            Some(w) => form.note.say("bad", w),
            None => form.note.set(""),
        }
        form.focus(tab);
    }

    pub(super) fn restore_tab(&self, tab: Tab) {
        self.restoring.tab.set(tab);
        self.restoring.held.take();
        self.show_restore_form(None);
    }

    /// A step of the restore: a ring turns on it.
    pub(super) fn show_restoring(&self, at: usize) {
        self.restore_ui
            .work(&self.texts, at, self.facts.borrow().on_stick);
        self.stack.set_visible_child_name(RESTORING);
    }

    fn old_disk(&self) -> Option<StickPick> {
        match self.answer() {
            Some(Answer::Restore(p)) => Some(*p),
            _ => None,
        }
    }

    /// Restore: opens the archive with the secret of the tab.
    pub(super) fn restore_go(&self) {
        let (r, form) = (&self.restoring, &self.restore_ui.form);
        if r.busy.get() {
            return;
        }
        r.held.take();
        let tab = r.tab.get();
        let held = self.setup_pw.borrow().clone();
        let (password, (words, pp)) = match tab {
            Tab::Password => {
                let typed = form.take_password();
                let p = match typed.is_empty() {
                    true => held,
                    false => Some(typed),
                };
                let Some(p) = p else {
                    let why = self.texts.t("restore.pw.missing");
                    return self.show_restore_form(Some(&why));
                };
                (Some(p), Default::default())
            }
            Tab::Words => (held, form.read_words()),
        };
        r.busy.set(true);
        r.told.set(false);
        self.show_restoring(0);
        if r.pre.get() {
            return self.test_old(tab, words, pp, password.unwrap_or_default());
        }
        r.sent.set(Some(tab));
        let without_lost = r.without_lost.get();
        self.call(move |c| {
            let pw = password.as_deref().map(String::as_str);
            let mut body = restore_view::body(tab, &words, &pp, pw);
            body["without_lost"] = without_lost.into();
            let r = c.post_slow("live/archive/reopen-pool", &body);
            wipe_secrets(&mut body);
            SetupMsg::Reopen(r)
        });
    }

    /// Is the secret right? A check that reads the old archive's disks and
    /// changes nothing. The words stay on the form for the real opening; a
    /// typed password comes back with the answer.
    fn test_old(
        &self,
        tab: Tab,
        words: Zeroizing<String>,
        pp: Zeroizing<String>,
        pw: Zeroizing<String>,
    ) {
        let Some(p) = self.old_disk() else {
            self.restoring.busy.set(false);
            return self.open_phase();
        };
        self.call(move |c| {
            let mut body = restore_view::test_body(&p.disk.which.name, tab, &words, &pp, &pw);
            let r = c.post_slow("live/archive/test-old", &body);
            wipe_secrets(&mut body);
            // A disk that was missing at the last try may be there now.
            let disks = match &r {
                Ok(_) => c.get("live/install/disks").map(|v| install::disks(&v)),
                Err(_) => Ok(Vec::new()),
            };
            SetupMsg::TestOld(r, disks.unwrap_or_default(), tab, pw)
        });
    }

    pub(super) fn tested_old(
        &self,
        r: Result<Value, ApiError>,
        disks: &[install::Disk],
        tab: Tab,
        pw: Zeroizing<String>,
    ) {
        self.restoring.busy.set(false);
        if !self.restoring.pre.get() {
            return;
        }
        if let Some(p) = self.old_disk() {
            *self.answer.borrow_mut() = Some(Answer::Restore(Box::new(p.seen_in(disks))));
        }
        let t = &self.texts;
        match r {
            Ok(v) if restore_view::opens(&v) => self.plan_whole(v, tab, pw),
            Ok(_) => self.secret_refused(
                tab,
                &t.t(match tab {
                    Tab::Password => "restore.pw.wrong.pre",
                    Tab::Words => "reopen.wrong",
                }),
            ),
            Err(e) if e.key == "restore.no_password_slot" => {
                self.secret_refused(Tab::Words, &t.t("restore.pw.none"));
            }
            Err(e) => self.secret_refused(tab, &error_text(t, &e)),
        }
    }

    /// The form again, and nothing was saved or changed.
    fn secret_refused(&self, to: Tab, why: &str) {
        self.restoring.tab.set(to);
        self.show_restore_form(Some(why));
    }

    /// The secret is right: the installer plans every disk of the archive
    /// before this computer gets a password.
    fn plan_whole(&self, answer: Value, tab: Tab, pw: Zeroizing<String>) {
        let Some(p) = self.old_disk() else {
            return self.open_phase();
        };
        let t = &self.texts;
        match restore_view::whole(p, &answer, self.restoring.without_lost.get()) {
            Whole::Missing => {
                *self.restoring.held.borrow_mut() = Some((answer, tab, pw));
                self.secret_refused(tab, &t.t("restore.missing"));
            }
            Whole::Changed => self.secret_refused(tab, &t.t("install.stick.changed")),
            Whole::All(p) => {
                self.restoring.busy.set(true);
                self.show_restoring(0);
                self.call(move |c| {
                    let r = c.post("live/install/plan", &disk_cards::stick_plan_body(&p));
                    SetupMsg::PlannedOld(r, p, tab, pw)
                });
            }
        }
    }

    pub(super) fn planned_old(
        &self,
        r: Result<Value, ApiError>,
        p: &StickPick,
        tab: Tab,
        pw: Zeroizing<String>,
    ) {
        self.restoring.busy.set(false);
        if !self.restoring.pre.get() {
            return;
        }
        let t = &self.texts;
        let checked = match r {
            Ok(v) => disk_cards::stick_plan_check(p, &install::plan(&v)),
            Err(e) => return self.secret_refused(tab, &error_text(t, &e)),
        };
        let Some(p) = checked else {
            return self.secret_refused(tab, &t.t("install.stick.changed"));
        };
        *self.answer.borrow_mut() = Some(Answer::Restore(Box::new(p)));
        let known = self.setup_pw.borrow().clone().filter(|_| self.saved.get());
        match tab {
            // This computer has another password: the words open the
            // archive, and its disks take that password.
            Tab::Password if known.is_some_and(|k| *k != *pw) => {
                self.secret_refused(Tab::Words, &t.t("restore.pw.wrong"));
            }
            // It becomes this computer's password too.
            Tab::Password => {
                self.restoring.kept_old.set(true);
                self.restore_with(pw);
            }
            Tab::Words if self.saved.get() => self.open_at_once(),
            Tab::Words => self.ask_remembers(None),
        }
    }

    /// "Do you remember your ALP-OS Password?"
    fn ask_remembers(&self, why: Option<&str>) {
        self.stack.set_visible_child_name(REMEMBER);
        self.remembers(true);
        if let Some(w) = why {
            self.restore_ui.remember.note.say("bad", w);
        }
    }

    pub(super) fn remembers(&self, yes: bool) {
        if self.restoring.busy.get() {
            return;
        }
        self.restoring.remembers.set(yes);
        self.restore_ui.remember.show(yes);
        self.restore_ui.remember.focus(yes);
    }

    /// Continue: the old password is checked on the disks, a new one goes
    /// to them once the archive is open.
    pub(super) fn remember_go(&self) {
        if self.restoring.busy.get() || !self.restoring.pre.get() {
            return;
        }
        let page = &self.restore_ui.remember;
        let yes = self.restoring.remembers.get();
        let pw = page.take(yes);
        if !yes {
            self.restoring.kept_old.set(false);
            return self.restore_with(pw);
        }
        let Some(p) = self.old_disk() else {
            return self.open_phase();
        };
        self.restoring.busy.set(true);
        page.wait(&self.texts.t("restore.checking.pw"));
        self.call(move |c| {
            let mut body = restore_view::test_body(&p.disk.which.name, Tab::Password, "", "", &pw);
            let r = c.post_slow("live/archive/test-old", &body);
            wipe_secrets(&mut body);
            SetupMsg::OldPassword(r, pw)
        });
    }

    pub(super) fn old_password(&self, r: Result<Value, ApiError>, pw: Zeroizing<String>) {
        self.restoring.busy.set(false);
        if !self.restoring.pre.get() {
            return;
        }
        let (t, page) = (&self.texts, &self.restore_ui.remember);
        match r {
            Ok(v) if restore_view::opens(&v) => {
                self.restoring.kept_old.set(true);
                self.restore_with(pw);
            }
            Ok(_) => {
                self.remembers(true);
                page.note.say("bad", &t.t("rpw.old.wrong"));
            }
            // Made before 0.3: no old password on the disks to check.
            Err(e) if e.key == "restore.no_password_slot" => {
                self.remembers(false);
                page.note.say("warn", &t.t("rpw.old.none"));
            }
            Err(e) => {
                self.remembers(true);
                page.note.say("bad", &error_text(t, &e));
            }
        }
    }

    /// The secret is right and the password is known: this computer is set
    /// up with it, then the archive is opened.
    fn restore_with(&self, pw: Zeroizing<String>) {
        match self.saved.get() {
            true => *self.setup_pw.borrow_mut() = Some(pw),
            false => *self.held.borrow_mut() = Some(pw),
        }
        self.open_at_once();
    }

    fn open_at_once(&self) {
        self.restoring.at_once.set(true);
        self.carry();
    }

    /// The password could not be saved: its page again.
    pub(super) fn restore_refused(&self, why: &str) {
        self.restoring.at_once.set(false);
        match self.restoring.tab.get() {
            Tab::Password => self.show_restore_form(Some(why)),
            Tab::Words => self.ask_remembers(Some(why)),
        }
    }

    /// Back from the form or from the question after it. `true`: it was
    /// for these pages.
    pub(super) fn back_in_restore(&self, page: &str) -> bool {
        if self.restoring.busy.get() {
            return matches!(page, RESTORE | REMEMBER | FAILED);
        }
        match page {
            RESTORE | FAILED if !self.restoring.pre.get() => self.leave_old(),
            RESTORE => {
                self.restore_ui.form.wipe();
                self.forget();
                self.back_to_answer();
            }
            REMEMBER => {
                self.restore_ui.remember.wipe();
                self.restoring.tab.set(Tab::Words);
                self.show_restore_form(None);
            }
            _ => return false,
        }
        true
    }

    /// An installed ALP-OS has one archive to open and no list of others.
    fn can_leave(&self) -> bool {
        self.restoring.pre.get() || self.facts.borrow().on_stick
    }

    /// Back after an old archive did not open: another disk is chosen.
    /// Nothing on this one is changed.
    fn leave_old(&self) {
        self.restoring.busy.set(true);
        self.restoring.leaving.set(true);
        for foot in self.restore_ui.feet() {
            foot.say("", true);
            foot.back.set_sensitive(false);
            foot.go.set_sensitive(false);
        }
        self.call(|c| SetupMsg::Left(c.post_slow("live/archive/reopen-pool/cancel", &json!({}))));
    }

    pub(super) fn left(&self, r: Result<Value, ApiError>) {
        let why = match r {
            // The state leads on ([`SetupUi::to_old_archives`]).
            Ok(_) => return drop(self.tx.send(Msg::Refresh)),
            Err(e) => error_text(&self.texts, &e),
        };
        self.restoring.busy.set(false);
        self.restoring.leaving.set(false);
        for foot in self.restore_ui.feet() {
            foot.back.set_sensitive(true);
            foot.go.set_sensitive(true);
            foot.fail(&why);
        }
        self.restore_ui.form.sync(self.restoring.tab.get());
    }

    /// alpd let go of the archive: the list of old archives again.
    pub(super) fn to_old_archives(&self) {
        self.restoring.forget();
        self.restore_ui.form.wipe();
        for foot in self.restore_ui.feet() {
            foot.say("", false);
            foot.back.set_sensitive(true);
            foot.go.set_sensitive(true);
        }
        if let Some(l) = self.links() {
            let saved = Saved {
                restore: Some(true),
                encrypted: self.encrypt.get(),
            };
            l.plan.open_after_password(saved, None);
        }
    }

    pub(super) fn reopened(&self, r: Result<Value, ApiError>) {
        self.restoring.busy.set(false);
        match r {
            // The state shows how far it is. The restored page follows even
            // when it ends between two reads (review S4).
            Ok(_) => {
                self.restoring.ran.set(true);
                self.restoring.acked.set(false);
            }
            Err(e) => {
                self.restoring.told.set(true);
                if failure(&e.key, "") == Failure::WrongPassword {
                    // Not this computer's: never sent along with the words.
                    self.setup_pw.take();
                }
                self.show_restore_form(Some(&error_text(&self.texts, &e)));
                if let Some(n) = e.index {
                    self.restore_ui.form.mark_word(n);
                }
            }
        }
    }

    /// alpd waits for the secret of an old archive, or opens it.
    pub(super) fn restore_step(
        &self,
        running: bool,
        message: &str,
        failed: Option<&(String, String)>,
    ) {
        let r = &self.restoring;
        if running {
            r.ran.set(true);
            r.acked.set(false);
            r.told.set(false);
            return self.show_restoring(milestone(message));
        }
        if r.busy.get() {
            return;
        }
        if r.at_once.replace(false) {
            r.pre.set(false);
            return self.restore_go();
        }
        let page = self.stack.visible_child_name();
        let here = matches!(page.as_deref(), Some(RESTORE | FAILED));
        match failed {
            Some((key, why)) if !r.told.replace(true) => {
                r.ran.set(false);
                self.restore_failed(key, why);
            }
            _ if !here => {
                r.pre.set(false);
                self.show_restore_form(None);
            }
            _ => {}
        }
    }

    pub(super) fn restore_failed(&self, key: &str, why: &str) {
        let (t, r) = (&self.texts, &self.restoring);
        let f = failure(key, why);
        if f.stays() {
            r.tab.set(f.tab(r.tab.get()));
            self.show_restore_form(Some(&t.t(match f {
                Failure::WrongPassword => "restore.pw.wrong",
                Failure::NoPasswordSlot => "restore.pw.none",
                _ => "reopen.wrong",
            })));
            return;
        }
        let one = key == restore_view::ONE_MISSING;
        let page = &self.restore_ui.failed;
        page.without.set_visible(one);
        page.foot.back.set_visible(self.can_leave());
        page.show(t, why, one, &self.said_deleted());
        self.stack.set_visible_child_name(FAILED);
    }

    /// "Try again" after it failed: with the same words, else the form.
    pub(super) fn restore_again(&self) {
        if self.pool_failed.get() {
            return self.start_pool();
        }
        if self.restoring.tab.get() == Tab::Words || self.setup_pw.borrow().is_some() {
            self.restore_go();
        } else {
            self.show_restore_form(None);
        }
    }

    /// "Open without that disk": it is lost for good.
    pub(super) fn open_without(&self) {
        self.restoring.without_lost.set(true);
        match self.restoring.held.take() {
            Some((answer, tab, pw)) => self.plan_whole(answer, tab, pw),
            None => self.restore_again(),
        }
    }

    pub(super) fn show_restored(&self) {
        if self.stack.visible_child_name().as_deref() == Some(RESTORED) {
            return;
        }
        let r = &self.restoring;
        let without = r.without_lost.get();
        let pw = r.sent.get().map(|by| {
            self.texts
                .t(restore_view::password_line(by, r.kept_old.get(), without))
        });
        let stick = self.facts.borrow().on_stick;
        let page = &self.restore_ui.restored;
        page.show(&self.texts, pw.as_deref(), stick, without);
        self.stack.set_visible_child_name(RESTORED);
        page.focus();
    }

    /// The restored page's button: the end of the setup.
    pub(super) fn restored_go(&self) {
        self.restoring.acked.set(true);
        self.restore_ui.form.wipe();
        self.welcome_home();
    }

    /// "Install on this computer": the setup is over, then the same pages
    /// as from Settings.
    pub(super) fn restored_install(&self) {
        self.restore_ui.form.wipe();
        self.restore_ui.restored.waits(true);
        self.then_install.set(true);
        self.end();
    }
}
