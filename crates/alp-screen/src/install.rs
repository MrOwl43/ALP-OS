// SPDX-License-Identifier: AGPL-3.0-or-later
//! "Install on this computer" from Settings, while ALP-OS runs from the USB
//! stick: after the disks were picked on the setup's own pages (`plan.rs`)
//! it says once more what is deleted, starts alpd's installer and shows how
//! far it is. The new system's own first start asks for the rest.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::{Arc, mpsc};

use alp_screen::api::{ApiError, Client};
use alp_screen::i18n::Texts;
use alp_screen::making_view::{Making, Now};
use alp_screen::model::install::Job;
use alp_screen::plan_view::spots::Spots;
use alp_screen::ready_view;
use alp_screen::stopped_view::{self, Stop, Way};
use gtk4::prelude::*;
use serde_json::Value;

use crate::Msg;
use crate::plan::DisksPick;
use crate::plan::parts::{self, Foot, act};
use crate::setup::making::{Steps, Stopped};
use crate::setup::page::{Deletes, Head, error_text};
use crate::setup::{carry, ready};
use crate::style::art::{Art, art};
use crate::style::{self, motion};

const CONFIRM: &str = "install-confirm";
const PROGRESS: &str = "install-progress";

pub enum InstallMsg {
    Started(Result<Value, ApiError>),
}

pub struct InstallUi {
    texts: Rc<Texts>,
    client: Arc<Client>,
    tx: mpsc::Sender<Msg>,
    stack: gtk4::Stack,
    /// What was agreed to; the same once more when nothing was written.
    pick: RefCell<Option<DisksPick>>,
    making: RefCell<Making>,
    /// Back from the last question.
    back: Box<dyn Fn()>,
    deletes: Deletes,
    rows: gtk4::Box,
    confirm: Foot,
    steps: Steps,
    work: gtk4::Box,
    /// It is installed; the button restarts.
    end: style::Note,
    /// Or why it is not; the button is then [`Way::Again`] or "Choose again".
    failed: Stopped,
    way: Cell<Option<Way>>,
    foot: Foot,
}

impl InstallUi {
    pub fn new(
        texts: Rc<Texts>,
        client: Arc<Client>,
        tx: mpsc::Sender<Msg>,
        stack: &gtk4::Stack,
        back: Box<dyn Fn()>,
    ) -> Rc<Self> {
        let t = texts.clone();
        let me = Rc::new(InstallUi {
            deletes: Deletes::new(),
            rows: gtk4::Box::builder()
                .orientation(gtk4::Orientation::Vertical)
                .margin_top(style::px(12))
                .overflow(gtk4::Overflow::Hidden)
                .css_classes(["plan-rows", "sum-table"])
                .build(),
            confirm: Foot::new(&t, &[]),
            steps: Steps::new(),
            work: parts::column(0),
            end: style::Note::new("ok", ""),
            failed: Stopped::new(&t),
            way: Cell::default(),
            foot: Foot::ahead(&t, ""),
            pick: RefCell::default(),
            making: RefCell::default(),
            stack: stack.clone(),
            back,
            texts,
            client,
            tx,
        });
        stack.add_named(&me.confirm_page(), Some(CONFIRM));
        stack.add_named(&me.progress_page(), Some(PROGRESS));
        me
    }

    fn confirm_page(self: &Rc<Self>) -> gtk4::Box {
        let inside = parts::column(0);
        inside.append(&Head::new(&self.texts.t("summary.title"), "").root);
        inside.append(&self.deletes.root);
        inside.append(&self.rows);
        // What it starts deletes: never with an Enter held down.
        style::mark_guarded(&self.confirm.go);
        let me: Weak<Self> = Rc::downgrade(self);
        let go = act(&me, |me| me.start());
        self.confirm.go.connect_clicked(move |_| go());
        let back = act(&me, |me| (me.back)());
        self.confirm.back.connect_clicked(move |_| back());
        parts::page(&inside, &self.confirm, 880, false)
    }

    fn progress_page(self: &Rc<Self>) -> gtk4::Box {
        let t = &self.texts;
        let inside = parts::column(0);
        let head = Head::new(&t.t("build.title"), &t.t("build.sub")).over(&art(Art::House, 94));
        self.work.append(&head.root);
        self.work.append(&self.steps.root);
        self.end.root.set_margin_top(style::px(14));
        self.work.append(&self.end.root);
        inside.append(&self.work);
        inside.append(&self.failed.root);
        let me = Rc::downgrade(self);
        let go = act(&me, |me| match me.way.get() {
            None => {
                let _ = me.tx.send(Msg::PowerStart(true));
            }
            Some(Way::Choose) => (me.back)(),
            Some(Way::Again | Way::Without) => me.start(),
        });
        self.foot.go.connect_clicked(move |_| go());
        let back = act(&me, |me| (me.back)());
        self.foot.back.connect_clicked(move |_| back());
        parts::page(&inside, &self.foot, style::SETUP_W, false)
    }

    /// The disks are picked and every warning was gone through.
    pub fn confirm(&self, pick: DisksPick, spots: &Spots) {
        *self.pick.borrow_mut() = Some(pick);
        *self.making.borrow_mut() = match spots.kept {
            Some(_) => Making::keeping(spots.gone.clone()),
            None => Making::new(spots.gone.clone()),
        };
        self.way.set(None);
        self.deletes.show(ready_view::warning(&self.texts, spots));
        parts::clear(&self.rows);
        for l in ready_view::disks(&self.texts, spots, motion::computer()) {
            self.rows.append(&ready::line(&self.texts, &l, false));
        }
        self.confirm.say("", false);
        self.confirm.go.set_sensitive(true);
        self.stack.set_visible_child_name(CONFIRM);
        self.confirm.back.grab_focus();
    }

    /// Starts what was agreed to. alpd refuses it when a disk is not what it
    /// was then.
    fn start(&self) {
        let Some(p) = self.pick.borrow().clone() else {
            return (self.back)();
        };
        self.confirm.go.set_sensitive(false);
        self.foot.go.set_sensitive(false);
        self.confirm.say("", true);
        let body = carry::with_yes(p.choice, &p.erase, &p.token);
        let (c, tx) = (self.client.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let r = c.post("live/install/start", &body);
            let _ = tx.send(Msg::Install(InstallMsg::Started(r)));
        });
    }

    pub fn handle(&self, m: InstallMsg) {
        let InstallMsg::Started(r) = m;
        match r {
            Ok(_) => {
                self.at_work();
                self.stack.set_visible_child_name(PROGRESS);
            }
            Err(e) => {
                self.foot.go.set_sensitive(true);
                let why = error_text(&self.texts, &e);
                match self.way.get() {
                    Some(_) => self.stopped(&why),
                    // Back plans the disks as they are now.
                    None => self.confirm.fail(&why),
                }
            }
        }
    }

    fn at_work(&self) {
        self.making.borrow_mut().restart();
        self.end.set("");
        self.way.set(None);
        self.work.set_visible(true);
        self.failed.root.set_visible(false);
        self.foot.go.set_sensitive(true);
        self.foot.go.set_visible(false);
        self.foot.back.set_visible(false);
        self.show_rows(Now::Start);
    }

    fn show_rows(&self, now: Now) {
        let rows = {
            let mut m = self.making.borrow_mut();
            m.now(now);
            m.installer_rows(&self.texts)
        };
        self.steps.show(&rows);
    }

    /// Nothing is installed: why, what was deleted, and the way on.
    fn stopped(&self, why: &str) {
        let t = &self.texts;
        let (written, said) = {
            let m = self.making.borrow();
            let gone = m.deleted();
            (m.has_begun(), stopped_view::deleted(t, &gone))
        };
        let way = Stop::Kept { written }.way();
        self.way.set(Some(way));
        self.work.set_visible(false);
        self.failed.root.set_visible(true);
        self.failed
            .show(why, &format!("{said} {}", t.t("stopped.kept")));
        style::set_button_text(&self.foot.go, &t.t(way.key()));
        self.foot.go.set_visible(true);
        self.foot.back.set_visible(way != Way::Choose);
    }

    /// The installer's job, as often as alpd is read after the setup.
    pub fn show_job(&self, job: Option<&Job>) {
        let Some(j) = job else { return };
        if self.stack.visible_child_name().as_deref() != Some(PROGRESS) {
            if !j.running {
                return;
            }
            // It ran already when this screen started.
            self.at_work();
            self.stack.set_visible_child_name(PROGRESS);
        }
        let t = &self.texts;
        match j.result.as_deref() {
            None => {
                if self.way.get().is_some() {
                    self.at_work();
                }
                self.show_rows(Now::Job {
                    key: &j.key,
                    message: &j.message,
                });
            }
            Some("ok") => {
                self.show_rows(Now::Archive);
                self.end.say("ok", &t.t("install.done"));
                style::set_button_text(&self.foot.go, &t.t("power.restart.yes"));
                self.foot.go.set_visible(true);
            }
            // Said once: the person may be trying again already.
            Some(_) if self.way.get().is_some() => {}
            Some(_) => {
                self.making.borrow_mut().now(Now::Job {
                    key: &j.key,
                    message: &j.message,
                });
                self.stopped(&j.detail);
            }
        }
    }
}
