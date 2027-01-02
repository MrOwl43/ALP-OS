// SPDX-License-Identifier: AGPL-3.0-or-later
//! Phone pairing on the native screen (ADR 0017), the twin of the web
//! console's: a QR code the ALPArchive app scans (`pair/open`, valid for
//! the window alpd gives), and, when a phone has scanned it, an approval
//! page with the code the phone shows too and a slide to approve. Nothing
//! here decides: alpd checks every request again.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc;

use alp_screen::api::{ApiError, Client};
use alp_screen::i18n::Texts;
use alp_screen::model::pairing::{self, Pending};
use gtk4::glib;
use gtk4::prelude::*;
use serde_json::{Value, json};

#[cfg(test)]
#[path = "pairing_tests.rs"]
pub(crate) mod tests;

mod approve;
mod immich;
mod pages;

use crate::Msg;
use crate::plan::parts;
use crate::style;

/// The QR modules shown (side, cells), none while there is no code.
pub(crate) type Cells = Rc<RefCell<Option<(usize, Vec<bool>)>>>;

pub enum PairMsg {
    Opened(Result<Value, ApiError>),
    /// The request with this id was approved (`true`) or refused.
    Answered(String, bool, Result<Value, ApiError>),
    /// `phone/pair`: what the free photo app (Immich) needs to connect.
    Immich(u32, Result<Value, ApiError>),
    /// After an approval: this phone's own password to type in the app.
    /// With the count of locks when it was asked for.
    PhonePassword(u32, Result<Value, ApiError>),
    /// "Test the connection": what a phone meets on this network.
    Checked(u32, Result<Value, ApiError>),
    /// "Restart gallery", pressed while no phone can connect.
    Restarted(Result<Value, ApiError>),
}

/// A drawing area that paints the QR code held in `cells` (black on white,
/// with the quiet zone around it).
pub(crate) fn qr_area(cells: &Cells) -> gtk4::DrawingArea {
    let qr = gtk4::DrawingArea::builder()
        .content_width(260)
        .content_height(260)
        .halign(gtk4::Align::Center)
        .build();
    let cells = cells.clone();
    qr.set_draw_func(move |_, cr, w, h| {
        cr.set_source_rgb(1.0, 1.0, 1.0);
        cr.paint().ok();
        let Some((n, ref m)) = *cells.borrow() else {
            return;
        };
        // Four modules of quiet zone around the code.
        let side = f64::from(w.min(h));
        let unit = (side / (n as f64 + 8.0)).floor().max(1.0);
        let off_x = (f64::from(w) - unit * n as f64) / 2.0;
        let off_y = (f64::from(h) - unit * n as f64) / 2.0;
        cr.set_source_rgb(0.0, 0.0, 0.0);
        for (i, dark) in m.iter().enumerate() {
            if *dark {
                let (x, y) = ((i % n) as f64, (i / n) as f64);
                cr.rectangle(off_x + x * unit, off_y + y * unit, unit, unit);
            }
        }
        cr.fill().ok();
    });
    qr
}

pub struct PairUi {
    texts: Rc<Texts>,
    client: Arc<Client>,
    tx: mpsc::Sender<Msg>,
    stack: gtk4::Stack,
    choose: pages::Choose,
    code: CodePage,
    /// On the code's page: remote access (ADR 0033), put there by main.rs.
    pub remote_slot: gtk4::Box,
    secs: Cell<u64>,
    tick: RefCell<Option<glib::SourceId>>,
    approve: approve::Approve,
    connected: approve::Connected,
    im: immich::ImmichPage,
    /// Asks for the Immich app's page again.
    poll: RefCell<Option<glib::SourceId>>,
    /// The page the phone pages were opened from (setup or Settings).
    from: RefCell<String>,
    /// Ends the setup, when they were opened from there.
    end_setup: RefCell<Box<dyn Fn()>>,
    /// The request shown, and the page to go back to afterwards.
    current: RefCell<Option<Pending>>,
    back_to: RefCell<String>,
    /// Requests the user answered: not shown again while alpd catches up.
    answered: RefCell<Vec<String>>,
    /// The answered request alpd is still busy with: its page stays.
    asking: RefCell<Option<String>>,
    /// Signed in: nothing of a phone shows over the lock page.
    open: Rc<Cell<bool>>,
    /// Opens (`true`) and closes the pairing window, one after the other: a
    /// close never overtakes the open before it.
    window: mpsc::Sender<bool>,
    /// Counts the locks: a password asked for before one never shows after it.
    locks: Cell<u32>,
    /// Which visit of a page with "Test the connection" this is.
    visit: Cell<u32>,
    /// The last question about the Immich app's sign-in.
    immich_asked: Cell<u32>,
}

/// "ALP-Archive app": the code and what to do with it.
struct CodePage {
    shell: pages::Shell,
    test: pages::Tester,
    qr: gtk4::DrawingArea,
    cells: Cells,
    left: gtk4::Label,
    again: gtk4::Button,
    note: style::Note,
}

impl CodePage {
    fn new(t: &Texts, remote: &gtk4::Box) -> Self {
        let cells: Cells = Rc::new(RefCell::new(None));
        let qr = qr_area(&cells);
        qr.set_content_width(style::px(198));
        qr.set_content_height(style::px(198));
        qr.update_property(&[gtk4::accessible::Property::Label(&t.t("pair.qr.alt"))]);
        let frame = parts::column(0);
        frame.add_css_class("paper");
        frame.add_css_class("qr");
        // The white of the code stays inside the round corners.
        frame.set_overflow(gtk4::Overflow::Hidden);
        frame.append(&qr);
        frame.append(&style::text(&t.t("pair.qr.of"), &["qr-of"], true));
        let left = style::text("", &["dim-label"], true);
        let again = gtk4::Button::builder()
            .label(t.t("phone.qr.new"))
            .css_classes(["small-pill", "soft"])
            .halign(gtk4::Align::Center)
            .visible(false)
            .build();
        let side = parts::column(8);
        side.set_valign(gtk4::Align::Start);
        side.append(&frame);
        side.append(&left);
        side.append(&again);

        let steps = pages::steps();
        for (i, key) in ["pair.qr.step1", "pair.qr.step2", "pair.qr.step3"]
            .iter()
            .enumerate()
        {
            let l = style::text("", &[], false);
            style::set_strong(&l, &t.t(key));
            steps.append(&pages::step(i + 1, &[l.upcast_ref()]));
        }
        let test = pages::Tester::new(t);
        steps.append(&test.root);
        let grid = gtk4::Box::builder().spacing(style::px(22)).build();
        grid.append(&side);
        grid.append(&steps);
        let note = style::Note::new("bad", "");
        let body = parts::column(12);
        body.append(&grid);
        body.append(&note.root);
        body.append(remote);
        Self {
            shell: pages::Shell::new(t, &t.t("pair.app.own"), &body),
            test,
            qr,
            cells,
            left,
            again,
            note,
        }
    }

    /// No code is shown, and `left` says why not yet.
    fn blank(&self, left: &str) {
        *self.cells.borrow_mut() = None;
        self.qr.queue_draw();
        self.left.set_label(left);
        self.note.set("");
        self.again.set_visible(false);
    }
}

impl PairUi {
    pub fn new(
        texts: Rc<Texts>,
        client: Arc<Client>,
        tx: mpsc::Sender<Msg>,
        stack: &gtk4::Stack,
        open: Rc<Cell<bool>>,
    ) -> Rc<Self> {
        let window = window_worker(client.clone(), tx.clone());
        let ui = Rc::new_cyclic(|me| {
            let remote_slot = parts::column(0);
            let yes = parts::act(me, |u: &Rc<PairUi>| u.answer("live/pair/approve"));
            PairUi {
                choose: pages::Choose::new(&texts),
                code: CodePage::new(&texts, &remote_slot),
                approve: approve::Approve::new(&texts, yes),
                connected: approve::Connected::new(&texts),
                im: immich::ImmichPage::new(&texts),
                texts,
                client,
                tx,
                stack: stack.clone(),
                remote_slot,
                secs: Cell::new(0),
                tick: RefCell::new(None),
                poll: RefCell::new(None),
                from: RefCell::new("settings".into()),
                end_setup: RefCell::new(Box::new(|| {})),
                current: RefCell::new(None),
                back_to: RefCell::new("home".into()),
                answered: RefCell::new(Vec::new()),
                asking: RefCell::new(None),
                open,
                window,
                locks: Cell::new(0),
                visit: Cell::new(0),
                immich_asked: Cell::new(0),
            }
        });
        for (root, name) in [
            (&ui.choose.root, "pair-choose"),
            (&ui.code.shell.root, "pair-qr"),
            (&ui.im.shell.root, "pair-immich"),
            (&ui.approve.root, "pair-approve"),
            (&ui.connected.root, "pair-password"),
        ] {
            stack.add_named(root, Some(name));
        }
        ui.wire();
        ui
    }

    fn wire(self: &Rc<Self>) {
        let me = Rc::downgrade(self);
        let on = |b: &gtk4::Button, f: fn(&Rc<PairUi>)| {
            let go = parts::act(&me, f);
            b.connect_clicked(move |_| go());
        };
        on(&self.choose.foot.back, |u| {
            let from = u.from.borrow().clone();
            u.stack.set_visible_child_name(&from);
        });
        on(&self.choose.own, |u| u.open_qr());
        on(&self.choose.immich, |u| u.open_immich());
        on(&self.choose.skip, |u| u.finish());
        for s in [&self.code.shell, &self.im.shell] {
            on(&s.foot.back, |u| u.choose_again());
            on(&s.skip, |u| u.finish());
            on(&s.foot.go, |u| u.finish());
            on(&s.wait.restart, |u| u.restart());
        }
        on(&self.code.test.button, |u| u.test());
        on(&self.im.test.button, |u| u.test());
        on(&self.code.again, |u| u.open_qr());
        on(&self.approve.refuse, |u| u.answer("live/pair/reject"));
        on(&self.connected.done, |u| {
            u.connected.code.set_label("");
            let back = u.back_to.borrow().clone();
            match back.starts_with("setup-") {
                true => u.end_setup.borrow()(),
                false => u.stack.set_visible_child_name(&back),
            }
        });
    }

    /// What ends the setup when the phone pages were opened from there.
    pub fn set_end_setup(&self, f: impl Fn() + 'static) {
        *self.end_setup.borrow_mut() = Box::new(f);
    }

    fn call(&self, f: impl FnOnce(&Client) -> PairMsg + Send + 'static) {
        let (c, tx) = (self.client.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Pair(f(&c)));
        });
    }

    /// "Connect your phone": which app. No phone can pair from here yet.
    pub fn open(self: &Rc<Self>) {
        let from = self.stack.visible_child_name().map(|s| s.to_string());
        if let Some(f) = from.filter(|f| !f.starts_with("pair-")) {
            let words = self.texts.t(match f.starts_with("setup-") {
                true => "phone.step.later",
                false => "common.cancel",
            });
            for b in [
                &self.choose.skip,
                &self.code.shell.skip,
                &self.im.shell.skip,
            ] {
                b.set_label(&words);
            }
            *self.from.borrow_mut() = f;
        }
        self.stack.set_visible_child_name("pair-choose");
    }

    /// Back from an app's page: which app.
    fn choose_again(self: &Rc<Self>) {
        self.leave();
        self.stack.set_visible_child_name("pair-choose");
    }

    /// "Continue", "Skip for now" and "Cancel": the setup goes on, or
    /// Settings is back.
    fn finish(self: &Rc<Self>) {
        self.leave();
        let from = self.from.borrow().clone();
        match from.starts_with("setup-") {
            true => self.end_setup.borrow()(),
            false => self.stack.set_visible_child_name(&from),
        }
    }

    /// Nothing of an app's page goes on or is kept behind another page.
    fn leave(&self) {
        if self.stack.visible_child_name().as_deref() == Some("pair-qr") {
            self.close_qr();
        }
        self.stop_poll();
        self.im.wipe();
        self.code.shell.wait.clear();
        self.visit.set(self.visit.get().wrapping_add(1));
        self.immich_asked
            .set(self.immich_asked.get().wrapping_add(1));
    }

    /// Shows a new pairing QR: the pairing window opens.
    fn open_qr(self: &Rc<Self>) {
        self.stop_tick();
        // Never a blank square with no word (0.2.87 report: no QR shown).
        self.code.blank(&self.texts.t("pair.qr.making"));
        self.code.test.clear();
        self.visit.set(self.visit.get().wrapping_add(1));
        self.code.shell.ready(&self.texts);
        self.stack.set_visible_child_name("pair-qr");
        let _ = self.window.send(true);
    }

    /// Remote access was saved: the code on the page lacks it, so a new one.
    pub fn remote_changed(self: &Rc<Self>) {
        if self.on_qr() {
            self.open_qr();
        }
    }

    fn stop_tick(&self) {
        if let Some(id) = self.tick.borrow_mut().take() {
            id.remove();
        }
    }

    fn stop_poll(&self) {
        let id = self.poll.borrow_mut().take();
        if let Some(id) = id {
            id.remove();
        }
    }

    /// Leaves the QR page: the pairing window closes at once.
    fn close_qr(&self) {
        self.stop_tick();
        *self.code.cells.borrow_mut() = None;
        let _ = self.window.send(false);
    }

    /// The gallery did not start: once more.
    fn restart(self: &Rc<Self>) {
        for s in [&self.code.shell, &self.im.shell] {
            s.wait.restart.set_sensitive(false);
        }
        self.call(|c| PairMsg::Restarted(c.post("live/gallery/restart", &json!({}))));
    }

    fn answer(self: &Rc<Self>, path: &'static str) {
        let Some(p) = self.current.borrow().clone() else {
            return;
        };
        // One answer at a time: a second press while alpd is busy is none.
        if self.asking.borrow().is_some() {
            return;
        }
        self.answered.borrow_mut().push(p.id.clone());
        *self.asking.borrow_mut() = Some(p.id.clone());
        let id = p.id;
        self.call(move |c| {
            let r = c.post(path, &json!({ "id": id }));
            PairMsg::Answered(id, path == "live/pair/approve", r)
        });
    }

    /// The catalog's text, else alpd's words; never a raw key.
    fn err(&self, e: ApiError) -> String {
        self.texts.err(&e.key, &e.message)
    }

    pub fn handle(self: &Rc<Self>, m: PairMsg) {
        match m {
            // Left (or locked) before the code came: nobody sees it.
            PairMsg::Opened(Ok(_)) if !self.on_qr() => {
                let _ = self.window.send(false);
            }
            PairMsg::Opened(Ok(w)) => self.show_code(&w),
            PairMsg::Opened(Err(_)) if !self.on_qr() => {}
            PairMsg::Opened(Err(e)) if pairing::waits(&e.key) => {
                // The gallery is not up yet: say so and ask again, so the
                // code shows by itself as soon as it can.
                let key = e.key.clone();
                self.code.shell.waits(&self.texts, &key, &self.err(e), true);
                self.stop_tick();
                let u = self.clone();
                let id = glib::timeout_add_seconds_local_once(3, move || {
                    u.tick.borrow_mut().take();
                    if u.on_qr() {
                        let _ = u.window.send(true);
                    }
                });
                *self.tick.borrow_mut() = Some(id);
            }
            PairMsg::Opened(Err(e)) => {
                self.code.shell.ready(&self.texts);
                self.code.blank("");
                self.code.note.say("bad", &self.err(e));
                self.code.again.set_visible(true);
            }
            PairMsg::Answered(id, approved, Ok(v)) => {
                self.asking.borrow_mut().take_if(|a| *a == id);
                self.leave_approve();
                // Nobody is there to read the phone's password.
                if approved && self.open.get() {
                    let body = json!({ "serial": v["device"]["serial"] });
                    let locks = self.locks.get();
                    self.call(move |c| {
                        PairMsg::PhonePassword(locks, c.post_slow("live/phone/pair", &body))
                    });
                }
            }
            // It came after the lock: never over the lock page.
            PairMsg::PhonePassword(n, _) if !self.open.get() || n != self.locks.get() => {}
            PairMsg::PhonePassword(_, r) => {
                let password = match &r {
                    Ok(v) => match v["password"].as_str() {
                        Some(pw) => Ok(pw.to_string()),
                        None => Err(v["immich"]["reason"]
                            .as_str()
                            .unwrap_or_default()
                            .to_string()),
                    },
                    Err(e) => Err(self.err(e.clone())),
                };
                let password = password.as_deref().map_err(String::as_str);
                self.connected.show(&self.texts, password);
                self.stack.set_visible_child_name("pair-password");
            }
            PairMsg::Answered(id, _, Err(e)) => {
                // Not answered after all: the phone still waits, and its page
                // stays with the reason.
                self.asking.borrow_mut().take_if(|a| *a == id);
                self.answered.borrow_mut().retain(|a| *a != id);
                self.approve.note.set_label(&self.err(e));
                self.approve.slide.rearm();
            }
            // Of an earlier visit, or asked before the last question.
            PairMsg::Immich(n, _) if n != self.immich_asked.get() => {}
            PairMsg::Immich(_, r) => self.immich_answer(r),
            PairMsg::Checked(n, _) if n != self.visit.get() => {}
            PairMsg::Checked(_, r) => match r {
                Ok(c) => {
                    let lines = pairing::connection_lines(&c);
                    self.tester().show(&self.texts, &lines);
                }
                Err(e) => self.tester().failed(&self.err(e)),
            },
            PairMsg::Restarted(r) => {
                let why = r.err().map(|e| self.err(e)).unwrap_or_default();
                for s in [&self.code.shell, &self.im.shell] {
                    s.wait.restarted(&why);
                }
            }
        }
    }

    /// The code came: shown with the time it is good for.
    fn show_code(self: &Rc<Self>, w: &Value) {
        self.stop_tick();
        self.code.shell.ready(&self.texts);
        let cells = pairing::qr(w["uri"].as_str().unwrap_or_default());
        if cells.is_none() {
            self.code.blank("");
            self.code.note.say("bad", &self.texts.t("pair.qr.none"));
            self.code.again.set_visible(true);
            return;
        }
        *self.code.cells.borrow_mut() = cells;
        self.code.qr.queue_draw();
        let lasts = w["expires_in"].as_u64().unwrap_or(300);
        self.secs.set(lasts);
        // By the clock: a screen that was busy for a while must not show a
        // code that has ended.
        let begun = std::time::Instant::now();
        self.show_left();
        let u = self.clone();
        let id = glib::timeout_add_seconds_local(1, move || {
            let n = lasts.saturating_sub(begun.elapsed().as_secs());
            u.secs.set(n);
            u.show_left();
            if n == 0 {
                u.tick.borrow_mut().take();
                u.code.blank(&u.texts.t("phone.qr.expired"));
                u.code.again.set_visible(true);
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
        *self.tick.borrow_mut() = Some(id);
    }

    fn show_left(&self) {
        let (m, s) = pairing::left(self.secs.get());
        self.code
            .left
            .set_label(&self.texts.fill("pair.qr.left", &[("m", &m), ("s", &s)]));
    }

    fn leave_approve(&self) {
        *self.current.borrow_mut() = None;
        if self.stack.visible_child_name().as_deref() == Some("pair-approve") {
            let back = self.back_to.borrow().clone();
            self.stack.set_visible_child_name(&back);
        }
    }

    /// A phone waiting for approval is shown at once, over whatever page is open; when alpd no longer
    /// lists it (approved, refused or timed out), the page goes away.
    fn show_pending(self: &Rc<Self>, list: &[Pending]) {
        self.answered
            .borrow_mut()
            .retain(|id| list.iter().any(|p| p.id == *id));
        let next = list
            .iter()
            .find(|p| !self.answered.borrow().contains(&p.id))
            .cloned();
        let shown = self.current.borrow().clone();
        // alpd is still busy with the answer to the phone shown.
        if shown.is_some() && shown.as_ref().map(|p| &p.id) == self.asking.borrow().as_ref() {
            return;
        }
        match (shown, next) {
            (Some(a), Some(b)) if a.id == b.id => {}
            (_, Some(p)) => {
                let page = self.stack.visible_child_name().map(|s| s.to_string());
                if page.as_deref() != Some("pair-approve") {
                    let back = match page.as_deref() {
                        // A phone that scanned the QR: afterwards to Settings.
                        Some("pair-qr" | "pair-immich" | "pair-choose") | None => {
                            self.from.borrow().clone()
                        }
                        Some(p) => p.to_string(),
                    };
                    *self.back_to.borrow_mut() = back;
                }
                self.leave();
                self.approve.show(&self.texts, &p);
                *self.current.borrow_mut() = Some(p);
                self.stack.set_visible_child_name("pair-approve");
            }
            (Some(_), None) => self.leave_approve(),
            (None, None) => {}
        }
    }

    /// The screen locked: no approval page and no open window behind it.
    pub fn locked(&self) {
        self.locks.set(self.locks.get().wrapping_add(1));
        self.leave();
        self.connected.code.set_label("");
        *self.current.borrow_mut() = None;
    }

    fn on_qr(&self) -> bool {
        self.open.get() && self.stack.visible_child_name().as_deref() == Some("pair-qr")
    }

    /// The Immich app's way: an address and a sign-in to type.
    fn open_immich(self: &Rc<Self>) {
        self.leave();
        self.im
            .shell
            .waits(&self.texts, "pair.gallery_starting", "", false);
        self.stack.set_visible_child_name("pair-immich");
        self.ask_immich();
    }

    fn ask_immich(self: &Rc<Self>) {
        let n = self.immich_asked.get().wrapping_add(1);
        self.immich_asked.set(n);
        self.call(move |c| PairMsg::Immich(n, c.post_slow("live/phone/pair", &json!({}))));
    }

    fn immich_answer(self: &Rc<Self>, r: Result<Value, ApiError>) {
        if self.stack.visible_child_name().as_deref() != Some("pair-immich") {
            return;
        }
        match r {
            Ok(v) => self.im.show(&self.texts, &v),
            Err(e) => {
                let words = self.err(e);
                self.im.shell.waits(&self.texts, "", &words, false);
            }
        }
        // Also when it is ready: once a phone has used the password, the page
        // shows the next phone's.
        let u = self.clone();
        let id = glib::timeout_add_seconds_local_once(5, move || {
            u.poll.borrow_mut().take();
            if u.stack.visible_child_name().as_deref() == Some("pair-immich") {
                u.ask_immich();
            }
        });
        let old = self.poll.borrow_mut().replace(id);
        if let Some(old) = old {
            old.remove();
        }
    }

    /// The test on the page that shows.
    fn tester(&self) -> &pages::Tester {
        match self.stack.visible_child_name().as_deref() {
            Some("pair-immich") => &self.im.test,
            _ => &self.code.test,
        }
    }

    /// "Test the connection": asks alpd what a phone meets.
    fn test(self: &Rc<Self>) {
        self.tester().busy(&self.texts);
        let n = self.visit.get();
        self.call(move |c| PairMsg::Checked(n, c.get("live/phone/connection")));
    }

    /// On every state read while signed in.
    pub fn update(self: &Rc<Self>, w: &Value) {
        let strict = alp_screen::set::Phones::from_state(w).strict;
        self.choose.allow_immich(&self.texts, !strict);
        self.show_pending(&pairing::pending(w));
    }
}

/// Carries out [`PairUi::window`]'s orders in their order.
fn window_worker(c: Arc<Client>, tx: mpsc::Sender<Msg>) -> mpsc::Sender<bool> {
    let (order, orders) = mpsc::channel();
    std::thread::spawn(move || {
        for open in orders {
            if open {
                let r = c.post("live/pair/open", &json!({}));
                let _ = tx.send(Msg::Pair(PairMsg::Opened(r)));
            } else {
                let _ = c.post("live/pair/close", &json!({}));
            }
        }
    });
    order
}
