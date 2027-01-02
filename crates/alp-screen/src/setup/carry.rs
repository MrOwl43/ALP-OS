// SPDX-License-Identifier: AGPL-3.0-or-later
//! What "Ready to set up" starts, and only that page (or a restore whose
//! secret is right): the password is saved, the installer plans the disks
//! once more and prepares them only when they are still exactly what was
//! agreed to, then the archive is made. An installation on this computer
//! is installed first; its archive is prepared from the stick, and the
//! password goes to alpd only then (ADR 0034).

use std::cell::Cell;
use std::time::Instant;

use alp_screen::api::ApiError;
use alp_screen::disk_cards;
use alp_screen::making_view::{Making, Now};
use alp_screen::model::install::{self, Job};
use alp_screen::model::setup::{Prep, PwSave, SIGNED_OUT_GRACE};
use alp_screen::plan_view::flow::Saved;
use alp_screen::stopped_view::{self, Stop};
use serde_json::{Value, json};
use zeroize::Zeroizing;

use super::page::error_text;
use super::{FAILED, MAKING, SetupMsg, SetupUi, WORDS, wipe_secrets};
use crate::Msg;
use crate::plan::Answer;

/// What was started and is not in alpd's state yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Work {
    #[default]
    Idle,
    /// `password/setup` is out.
    Saving,
    /// The installer plans the disks again.
    Planning,
    /// `install/start` is out.
    Starting,
    /// It was taken on; the state was read this often since.
    Running(u32),
}

/// What the end of an installation on this computer still waits for.
#[derive(Default)]
pub(super) struct Target {
    prepare_sent: Cell<bool>,
    /// alpd would not prepare; the reason stays on the page.
    refused: Cell<bool>,
    finish_sent: Cell<bool>,
    /// It is done again from the first question.
    pub redo: Cell<bool>,
}

impl Target {
    fn reset(&self) {
        for c in [
            &self.prepare_sent,
            &self.refused,
            &self.finish_sent,
            &self.redo,
        ] {
            c.set(false);
        }
    }
}

/// The installer's body with the yes to what it deletes.
pub(crate) fn with_yes(mut body: Value, erase: &[String], token: &str) -> Value {
    body["confirm_erase"] = json!(erase);
    body["confirm_token"] = json!(token);
    body
}

/// An ALP-OS that an early version installed without asking for the archive's
/// disk: the archive goes beside it, in the room kept for it.
fn first_start() -> Value {
    json!({"first_start": true, "data": []})
}

/// `password/setup` and `install/prepare`: only an encrypted archive is
/// locked with the password; otherwise it only signs in here.
fn protection(pw: &str, encrypt: bool) -> Value {
    json!({"password": pw, "protection": if encrypt { "password" } else { "console" }})
}

impl SetupUi {
    /// Every answer is given: nothing was sent before this.
    pub(super) fn carry(&self) {
        if self.work.get() != Work::Idle {
            return;
        }
        let gone = self.spots().map(|s| s.gone).unwrap_or_default();
        *self.making.borrow_mut() = Making::new(gone);
        self.target.reset();
        self.making_page.at_work();
        match self.answer() {
            Some(Answer::Install(p, _)) => {
                // A stick with a password installs only ALP-OS: its first
                // start asks for the new archive's password.
                if !self.saved.get() {
                    let Some(pw) = self.held.take() else {
                        self.open_password();
                        return self.password.fail(&self.texts.t("restore.pw.missing"));
                    };
                    *self.setup_pw.borrow_mut() = Some(pw);
                }
                let mut body = with_yes(p.choice, &p.erase, &p.token);
                body["archive_name"] = self.new_name();
                self.start_installer(body);
            }
            _ if self.saved.get() => self.prepare_disks(),
            _ => self.save_password(),
        }
        self.show_work(Now::Start);
    }

    /// The name typed on "Ready to set up"; an old archive keeps its own.
    fn new_name(&self) -> Value {
        match self.restores() {
            true => Value::Null,
            false => self.ready.name().into(),
        }
    }

    /// "Setting up ALP-OS.", or the steps of a restore.
    fn show_work(&self, now: Now) {
        self.making.borrow_mut().now(now);
        if self.restores() {
            return self.show_restoring(0);
        }
        let rows = {
            let m = self.making.borrow();
            match self.saved.get() && matches!(self.answer(), Some(Answer::Install(..))) {
                true => m.installer_rows(&self.texts),
                false => m.rows(&self.texts),
            }
        };
        self.making_page.steps.show(&rows);
        self.stack.set_visible_child_name(MAKING);
    }

    fn save_password(&self) {
        let Some(pw) = self.held.take() else {
            return self.open_phase();
        };
        self.work.set(Work::Saving);
        self.pw_out.set(Some(Instant::now()));
        self.pw_answered.set(None);
        let encrypt = self.encrypt.get() == Some(true);
        // Kept for the recovery words or the old archive's disks.
        *self.setup_pw.borrow_mut() = encrypt.then(|| pw.clone());
        let mut body = protection(&pw, encrypt);
        body["archive_name"] = self.new_name();
        self.call(move |c| {
            let r = c.post_slow("live/password/setup", &body);
            wipe_secrets(&mut body);
            SetupMsg::Password(r, pw)
        });
    }

    pub(super) fn password_saved(&self, r: Result<Value, ApiError>, pw: Zeroizing<String>) {
        self.pw_out.set(None);
        match r {
            Ok(_) => self.after_password(),
            // No answer: alpd may have saved it. The next state tells.
            Err(e) if e.key == "api.unreachable" => {
                self.work.set(Work::Idle);
                *self.lost.borrow_mut() = Some(pw);
                let _ = self.tx.send(Msg::Refresh);
            }
            Err(e) => self.password_refused(pw, &error_text(&self.texts, &e)),
        }
    }

    /// The password is saved: on to the disks.
    pub(super) fn after_password(&self) {
        self.pw_answered.set(Some(Instant::now()));
        self.saved.set(true);
        self.prepare_disks();
    }

    /// It was not saved: its page again, with every answer kept.
    pub(super) fn password_refused(&self, pw: Zeroizing<String>, why: &str) {
        self.work.set(Work::Idle);
        self.setup_pw.take();
        if self.restoring.pre.get() {
            return self.restore_refused(why);
        }
        *self.held.borrow_mut() = Some(pw);
        self.open_password();
        self.password.fail(why);
    }

    /// Where the saving is, for [`alp_screen::model::setup::holds_signed_out`].
    pub fn pw_save(&self) -> PwSave {
        if self.work.get() == Work::Idle {
            return PwSave::Idle;
        }
        match (self.pw_out.get(), self.pw_answered.get()) {
            (Some(t), _) => PwSave::Out(t.elapsed()),
            (None, Some(t)) if t.elapsed() < SIGNED_OUT_GRACE => PwSave::Answered(t.elapsed()),
            _ => PwSave::Idle,
        }
    }

    /// The disks of the answer: planned again first, for the stick.
    fn prepare_disks(&self) {
        let body = match self.answer() {
            Some(Answer::Stick(p, _) | Answer::Restore(p)) => Some(disk_cards::stick_plan_body(&p)),
            _ => self.facts.borrow().choose.then(first_start),
        };
        match body {
            Some(body) => {
                self.work.set(Work::Planning);
                self.call(move |c| SetupMsg::Planned(c.post("live/install/plan", &body)));
            }
            // The disks were prepared before this system started.
            None => {
                self.work.set(Work::Running(0));
                let _ = self.tx.send(Msg::Refresh);
            }
        }
    }

    pub(super) fn planned(&self, r: Result<Value, ApiError>) {
        let plan = match r {
            Ok(v) => install::plan(&v),
            Err(e) => return self.stopped(&error_text(&self.texts, &e)),
        };
        let body = match self.answer() {
            Some(Answer::Stick(p, _)) => install::plan_starts_unasked(&plan, &p.disk, &p.token)
                .then(|| {
                    let erase = [p.disk.which.name.clone()];
                    with_yes(disk_cards::stick_plan_body(&p), &erase, &plan.confirm_token)
                }),
            Some(Answer::Restore(p)) => {
                install::reopen_starts_unasked(&plan, &p.old_names(), &p.token)
                    .then(|| with_yes(disk_cards::stick_plan_body(&p), &[], &plan.confirm_token))
            }
            // Nothing is deleted for the room this ALP-OS has already.
            _ => {
                install::only_adds(&plan).then(|| with_yes(first_start(), &[], &plan.confirm_token))
            }
        };
        match body {
            Some(b) => {
                // Without encryption it is open once its disks are.
                if self.encrypt.get() == Some(false) && self.restores() {
                    self.restoring.ran.set(true);
                }
                self.start_installer(b);
            }
            None => self.stopped(&self.texts.t("install.stick.changed")),
        }
    }

    fn start_installer(&self, body: Value) {
        self.work.set(Work::Starting);
        self.call(move |c| SetupMsg::Started(c.post("live/install/start", &body)));
    }

    pub(super) fn started(&self, r: Result<Value, ApiError>) {
        match r {
            Ok(_) => {
                self.work.set(Work::Running(0));
                let _ = self.tx.send(Msg::Refresh);
            }
            Err(e) => self.stopped(&error_text(&self.texts, &e)),
        }
    }

    /// What was deleted until now, as the page after a failure says it.
    pub(super) fn said_deleted(&self) -> String {
        stopped_view::deleted(&self.texts, &self.making.borrow().deleted())
    }

    fn show_stop(&self, stop: Stop, why: &str) {
        self.stack.set_visible_child_name(MAKING);
        self.making_page
            .stopped(&self.texts, stop, why, &self.said_deleted());
    }

    /// The disks could not be prepared.
    pub(super) fn stopped(&self, why: &str) {
        self.work.set(Work::Idle);
        self.restoring.ran.set(false);
        let asked = self.answer().is_some() && self.links().is_some();
        self.show_stop(Stop::Disks { asked }, why);
    }

    /// The disks are asked for again; everything else that was answered
    /// stays.
    fn choose_again(&self) {
        let encrypted = self.encrypt.get();
        let saved = |restore: bool| Saved {
            restore: Some(restore),
            encrypted,
        };
        let plan = self.links().map(|l| l.plan.clone());
        let was = self.answer.take();
        match (was, plan) {
            (Some(Answer::Install(..)), Some(plan)) => {
                let pw = self.setup_pw.take();
                *self.held.borrow_mut() = pw;
                plan.back_to_answer();
            }
            (Some(Answer::Stick(..)), Some(plan)) => {
                plan.open_after_password(saved(false), None);
            }
            (Some(Answer::Restore(..)), Some(plan)) => {
                plan.open_after_password(saved(true), None);
            }
            _ => self.open_phase(),
        }
    }

    /// The installer's job, as often as alpd is read.
    pub(super) fn follow_job(&self, job: Option<&Job>) {
        let Work::Running(reads) = self.work.get() else {
            return;
        };
        self.work.set(Work::Running(reads.saturating_add(1)));
        let Some(j) = job else { return };
        if j.running {
            self.show_work(Now::Job {
                key: &j.key,
                message: &j.message,
            });
            return;
        }
        // The first read may still tell of a job before this one.
        if j.result.as_deref().is_some_and(|r| r != "ok") && reads > 0 {
            // How far it came, when it failed between two reads.
            self.making.borrow_mut().now(Now::Job {
                key: &j.key,
                message: &j.message,
            });
            self.stopped(&j.detail);
        }
    }

    /// `archive.create` for the disks that are ready.
    pub(super) fn start_pool(&self) {
        self.pool_asked.set(true);
        self.pool_failed.set(false);
        self.making_page.at_work();
        if self.restoring.due() {
            self.show_restoring(0);
        }
        let body = json!({"without_lost": self.restoring.without_lost.get()});
        self.call(move |c| SetupMsg::PoolStarted(c.post("live/archive/create-pool", &body)));
    }

    pub(super) fn pool_started(&self, r: Result<Value, ApiError>) {
        // archive.busy: it runs already, and the state shows it.
        if let Err(e) = r
            && e.key != "archive.busy"
        {
            self.pool_stopped(&error_text(&self.texts, &e), false);
        }
    }

    fn pool_stopped(&self, why: &str, one_missing: bool) {
        self.pool_failed.set(true);
        if self.restoring.due() {
            if self.stack.visible_child_name().as_deref() != Some(FAILED) {
                let key = match one_missing {
                    true => alp_screen::restore_view::ONE_MISSING,
                    false => "",
                };
                self.restore_failed(key, why);
            }
            return;
        }
        let why = match one_missing {
            true => self.texts.t("restore.missing.one"),
            false => why.to_string(),
        };
        self.show_stop(Stop::Pool { one_missing }, &why);
    }

    /// The archive is made (or an old one without encryption opened).
    pub(super) fn pool_step(
        &self,
        start: bool,
        message: &str,
        failed: Option<&str>,
        one_missing: bool,
    ) {
        if let Some(why) = failed {
            if !self.restoring.due() {
                self.show_work(Now::Archive);
            }
            return self.pool_stopped(why, one_missing);
        }
        if start && !self.pool_asked.get() {
            self.start_pool();
        } else if start && self.pool_failed.get() {
            // Refused before it began: the reason stays.
            return;
        }
        if self.restoring.due() {
            self.show_restoring(alp_screen::restore_view::milestone(message));
        } else {
            self.show_work(Now::Archive);
        }
    }

    /// The archive of an installation on this computer, prepared from the
    /// stick. Returns whether the recovery words wait on their page.
    pub(super) fn preparing(&self, prep: &Prep) {
        match prep {
            Prep::Words => {
                self.words_of_install(true);
                self.words_page();
                return;
            }
            Prep::Installing { .. } => {
                self.target.prepare_sent.set(false);
                self.making_page.at_work();
                // The job itself is shown by `follow_job` and here after a
                // restart of the screen.
                if self.making.borrow().is_new() {
                    self.show_work(Now::Start);
                }
            }
            Prep::Start if self.target.refused.get() => {}
            Prep::Start if self.target.prepare_sent.get() => self.show_work(Now::Archive),
            Prep::Start => {
                self.show_work(Now::Archive);
                if self.setup_pw.borrow().is_some() {
                    self.send_prepare();
                } else {
                    // The screen restarted after the install: the password
                    // is gone (it is never written down).
                    self.target.refused.set(true);
                    self.show_stop(Stop::Prepare, &self.texts.t("setup.prep.lost"));
                }
            }
            Prep::Running(_) => self.show_work(Now::Archive),
            Prep::Failed(why) => {
                self.show_work(Now::Archive);
                self.show_stop(Stop::Prepare, why);
            }
            Prep::Ready => {
                self.show_work(Now::Done);
                if !self.target.finish_sent.replace(true) {
                    self.call(|c| {
                        SetupMsg::InstallFinished(c.post("live/install/finish", &json!({})))
                    });
                }
            }
        }
        if !matches!(
            self.stack.visible_child_name().as_deref(),
            Some(MAKING | WORDS)
        ) {
            self.stack.set_visible_child_name(MAKING);
        }
    }

    fn send_prepare(&self) {
        let Some(pw) = self.setup_pw.take() else {
            return;
        };
        self.target.prepare_sent.set(true);
        let mut body = protection(&pw, self.encrypt.get() == Some(true));
        self.call(move |c| {
            let r = c.post("live/install/prepare", &body);
            wipe_secrets(&mut body);
            SetupMsg::Prepared(r)
        });
    }

    pub(super) fn prepared(&self, r: Result<Value, ApiError>) {
        // install.busy, install.prepared: the state shows it.
        if let Err(e) = r
            && !matches!(e.key.as_str(), "install.busy" | "install.prepared")
        {
            self.target.refused.set(true);
            self.show_stop(Stop::Prepare, &error_text(&self.texts, &e));
        }
    }

    pub(super) fn install_finished(&self, r: Result<Value, ApiError>) {
        // No way back: the archive on the installed disk is ready, only the
        // end is asked for again.
        if let Err(e) = r {
            self.show_stop(Stop::End, &error_text(&self.texts, &e));
        }
    }

    /// The button of the page after a failure, or the one that opens the
    /// archive `without` the disk that is lost.
    pub(super) fn making_button(&self, without: bool) {
        let Some(stop) = self.making_page.stop() else {
            return;
        };
        if without {
            self.restoring.without_lost.set(true);
        }
        self.making_page.at_work();
        match stop {
            Stop::Disks { asked: true } | Stop::Kept { .. } => self.choose_again(),
            // Installed once more, from the first question.
            Stop::Prepare => {
                self.forget();
                self.target.reset();
                self.target.redo.set(true);
                self.open_phase();
            }
            Stop::End => {
                self.target.finish_sent.set(false);
                self.preparing(&Prep::Ready);
            }
            Stop::Disks { asked: false } | Stop::Pool { .. } if self.facts.borrow().choose => {
                self.show_work(Now::Start);
                self.prepare_disks();
            }
            Stop::Disks { asked: false } | Stop::Pool { .. } => self.start_pool(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_encrypted_archive_is_locked_with_the_password() {
        assert_eq!(protection("pw", true)["protection"], "password");
        assert_eq!(protection("pw", false)["protection"], "console");
    }

    #[test]
    fn the_installer_hears_exactly_what_was_agreed_to() {
        let b = with_yes(json!({"data": ["sda"]}), &["sda".into()], "t1");
        assert_eq!(
            b,
            json!({"data": ["sda"], "confirm_erase": ["sda"], "confirm_token": "t1"})
        );
    }
}
