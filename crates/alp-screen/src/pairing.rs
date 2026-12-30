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

use crate::Msg;
use crate::style::{self, Tone};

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
    /// "Check connection": what a phone meets on this network.
    Checked(u32, Result<Value, ApiError>),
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
    // QR page.
    qr: gtk4::DrawingArea,
    cells: Cells,
    left: gtk4::Label,
    again: gtk4::Button,
    qr_note: gtk4::Label,
    /// Under the QR: remote access (ADR 0033), put there by main.rs.
    pub remote_slot: gtk4::Box,
    secs: Cell<u64>,
    tick: RefCell<Option<glib::SourceId>>,
    // Approve page.
    title: gtk4::Label,
    code: gtk4::Label,
    slide: Rc<crate::dialogs::Slide>,
    approve_note: gtk4::Label,
    /// "This phone was paired before" (ADR 0033 §16).
    before_note: style::Note,
    /// The page the QR page was opened from (setup or Settings).
    qr_from: RefCell<String>,
    im: ImmichPage,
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
    pw_code: gtk4::Label,
    /// Counts the locks: a password asked for before one never shows after it.
    locks: Cell<u32>,
    /// Which visit of the free app's pages this is.
    visit: Cell<u32>,
    /// Its last question about the sign-in.
    immich_asked: Cell<u32>,
    /// On the "Phone connected" page: the line shown when the photo service
    /// cannot give a password yet.
    pw_wait: gtk4::Label,
    pw_title: gtk4::Label,
    /// The "?" and what it shows: only an older app asks for the password
    /// (owner, 2026-12-30).
    pw_ask: gtk4::Button,
    pw_more: gtk4::Box,
}

fn label(text: &str, classes: &[&str]) -> gtk4::Label {
    gtk4::Label::builder()
        .label(text)
        .wrap(true)
        .justify(gtk4::Justification::Center)
        .css_classes(classes.to_vec())
        .build()
}

impl PairUi {
    pub fn new(
        texts: Rc<Texts>,
        client: Arc<Client>,
        tx: mpsc::Sender<Msg>,
        stack: &gtk4::Stack,
        open: Rc<Cell<bool>>,
    ) -> Rc<Self> {
        let t = |k: &str| texts.t(k);

        // QR page.
        let cells: Cells = Rc::new(RefCell::new(None));
        let qr = qr_area(&cells);
        let left = label("", &["dim-label"]);
        let again = gtk4::Button::builder()
            .label(t("phone.qr.new"))
            .css_classes(["pill", "suggested-action"])
            .halign(gtk4::Align::Center)
            .visible(false)
            .build();
        let qr_note = label("", &["error"]);
        let back = style::button("go-previous-symbolic", &t("common.back"), &["pill"]);
        back.set_halign(gtk4::Align::Start);
        let qr_frame = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .css_classes(["paper", "qr"])
            .halign(gtk4::Align::Center)
            .build();
        qr_frame.append(&qr);
        qr_frame.append(&label(&t("pair.qr.of"), &["qr-of"]));
        qr.update_property(&[gtk4::accessible::Property::Label(&t("pair.qr.alt"))]);
        // The code at the left, what to do with it beside it (demo 0.28).
        let code_side = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(8))
            .valign(gtk4::Align::Start)
            .build();
        for w in [
            qr_frame.upcast_ref::<gtk4::Widget>(),
            left.upcast_ref(),
            again.upcast_ref(),
        ] {
            code_side.append(w);
        }
        let steps = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(12))
            .hexpand(true)
            .css_classes(["pair-steps"])
            .build();
        steps.append(&step(
            1,
            &[
                left_label(&t("pair.qr.step1"), &[]).upcast_ref(),
                left_label(&t("pair.temporary.screen"), &["dim-label"]).upcast_ref(),
            ],
        ));
        steps.append(&step(
            2,
            &[left_label(&t("pair.qr.step2"), &[]).upcast_ref()],
        ));
        steps.append(&step(
            3,
            &[left_label(&t("pair.qr.step3"), &[]).upcast_ref()],
        ));
        let grid = gtk4::Box::builder().spacing(style::px(22)).build();
        grid.append(&code_side);
        grid.append(&steps);
        let remote_slot = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .build();
        // Back stays in view under the code (a 768 px screen cut it off).
        let qr_foot = gtk4::Box::builder().build();
        qr_foot.append(&back);
        let qr_page = style::panel_pinned(
            &[
                phone_hero().upcast_ref(),
                label(&t("pair.app.own"), &["title-1"]).upcast_ref(),
                label(&t("pair.wifi"), &["lead"]).upcast_ref(),
                grid.upcast_ref(),
                qr_note.upcast_ref(),
                remote_slot.upcast_ref(),
            ],
            qr_foot.upcast_ref(),
            760,
        );
        stack.add_named(&qr_page, Some("pair-qr"));

        // Which app: ours with a code, or the free photo app (demo 0.28).
        let tile = |icon: &str, name: &str, sub: &str, class: &str| {
            let col = gtk4::Box::builder()
                .orientation(gtk4::Orientation::Vertical)
                .spacing(style::px(9))
                .build();
            let brand = gtk4::Box::builder()
                .css_classes(["app-brand", class])
                .halign(gtk4::Align::Center)
                .build();
            let i = style::glyph(icon, Tone::Blue, 40);
            i.set_hexpand(true);
            i.set_halign(gtk4::Align::Center);
            i.set_valign(gtk4::Align::Center);
            brand.append(&i);
            col.append(&brand);
            col.append(&label(name, &["app-name"]));
            col.append(&label(sub, &["dim-label"]));
            let b = gtk4::Button::builder()
                .child(&col)
                .hexpand(true)
                .css_classes(["app-tile", "tile-btn"])
                .build();
            style::name(&b, &format!("{name}. {sub}"));
            b
        };
        let own = tile("alp:alp", &t("pair.app.own"), &t("pair.app.own.d"), "own");
        let other_name = texts.fill("pair.app.other", &[("app", &t("phone.app.name"))]);
        let others = tile("alp:pics", &other_name, &t("pair.app.other.d"), "other");
        let apps = gtk4::Box::builder()
            .spacing(style::px(18))
            .homogeneous(true)
            .margin_top(style::px(16))
            .build();
        apps.append(&own);
        apps.append(&others);
        let leave = style::button("go-previous-symbolic", &t("common.back"), &["pill"]);
        let choose_foot = gtk4::Box::builder().build();
        choose_foot.append(&leave);
        let choose = style::panel_pinned(
            &[
                phone_hero().upcast_ref(),
                label(&t("phone.title"), &["title-1"]).upcast_ref(),
                label(&t("pair.wifi"), &["lead"]).upcast_ref(),
                apps.upcast_ref(),
            ],
            choose_foot.upcast_ref(),
            720,
        );
        stack.add_named(&choose, Some("pair-choose"));
        let im = ImmichPage::new(&texts, stack);

        // Approve page.
        let title = label("", &["title-1"]);
        let code = label("", &["title-1", "monospace"]);
        // The drag slide of the danger pages: a tap never approves.
        let me: Rc<RefCell<std::rc::Weak<PairUi>>> = Rc::default();
        let slide = {
            let me = me.clone();
            crate::dialogs::Slide::with_texts(&texts, &t("pair.approve.slide"), move || {
                if let Some(u) = me.borrow().upgrade() {
                    u.answer("live/pair/approve");
                }
            })
        };
        // A large Cancel: not connecting this phone (owner 2026-12-12).
        let refuse = style::button(
            "window-close-symbolic",
            &t("common.cancel"),
            &["pill", "cancel-big"],
        );
        refuse.set_halign(gtk4::Align::Center);
        let approve_note = label("", &["error"]);
        let before_note = style::Note::new("", "");
        let code_box = gtk4::Box::builder()
            .css_classes(["paper"])
            .halign(gtk4::Align::Center)
            .build();
        code.remove_css_class("title-1");
        code.add_css_class("word");
        code.add_css_class("code-big");
        code.set_wrap(false);
        code_box.append(&code);
        let ap = style::scroll(&style::panel(
            &[
                style::hero("phone-symbolic", Tone::Violet).upcast_ref(),
                title.upcast_ref(),
                label(&t("pair.approve.sub"), &["lead"]).upcast_ref(),
                code_box.upcast_ref(),
                before_note.root.upcast_ref(),
                slide.root.upcast_ref(),
                approve_note.upcast_ref(),
                refuse.upcast_ref(),
            ],
            560,
        ));
        stack.add_named(&ap, Some("pair-approve"));

        // After an approval: this phone's own password for the app (never
        // the ALP-OS Password; the app asks for it once).
        let pw_code = label("", &["word", "code-big"]);
        pw_code.set_wrap(false);
        pw_code.set_selectable(true);
        let pw_box = gtk4::Box::builder()
            .css_classes(["paper"])
            .halign(gtk4::Align::Center)
            .build();
        pw_box.append(&pw_code);
        let pw_done = style::button(
            "object-select-symbolic",
            &t("common.done"),
            &["suggested-action", "pill"],
        );
        pw_done.set_halign(gtk4::Align::Center);
        let pw_title = label(&t("pair.pw.title"), &["title-1"]);
        let pw_sub = label(&t("pair.pw.sub"), &["lead"]);
        let pw_wait = label("", &["lead"]);
        pw_wait.set_visible(false);
        let pw_ask = gtk4::Button::builder()
            .label("?")
            .halign(gtk4::Align::Center)
            .css_classes(["help-btn"])
            .build();
        style::name(&pw_ask, &t("pair.pw.help"));
        let pw_more = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(12))
            .visible(false)
            .build();
        pw_more.append(&pw_sub);
        pw_more.append(&pw_box);
        {
            let more = pw_more.clone();
            pw_ask.connect_clicked(move |_| more.set_visible(!more.is_visible()));
        }
        let pp = style::scroll(&style::panel(
            &[
                style::hero("object-select-symbolic", Tone::Ok).upcast_ref(),
                pw_title.upcast_ref(),
                pw_wait.upcast_ref(),
                pw_ask.upcast_ref(),
                pw_more.upcast_ref(),
                pw_done.upcast_ref(),
            ],
            560,
        ));
        stack.add_named(&pp, Some("pair-password"));

        let window = window_worker(client.clone(), tx.clone());
        let ui = Rc::new(PairUi {
            texts,
            client,
            tx,
            stack: stack.clone(),
            qr,
            cells,
            left,
            again: again.clone(),
            qr_note,
            remote_slot,
            secs: Cell::new(0),
            tick: RefCell::new(None),
            title,
            code,
            slide: slide.clone(),
            approve_note,
            before_note,
            qr_from: RefCell::new("settings".into()),
            im,
            current: RefCell::new(None),
            back_to: RefCell::new("home".into()),
            answered: RefCell::new(Vec::new()),
            asking: RefCell::new(None),
            open,
            window,
            pw_code,
            locks: Cell::new(0),
            visit: Cell::new(0),
            immich_asked: Cell::new(0),
            pw_wait,
            pw_title,
            pw_ask,
            pw_more,
        });
        *me.borrow_mut() = Rc::downgrade(&ui);
        {
            let u = ui.clone();
            back.connect_clicked(move |_| {
                u.close_qr();
                u.open();
            });
            let u = ui.clone();
            leave.connect_clicked(move |_| {
                let from = u.qr_from.borrow().clone();
                u.stack.set_visible_child_name(&from);
            });
            let u = ui.clone();
            own.connect_clicked(move |_| u.open_qr());
        }
        {
            let u = ui.clone();
            others.connect_clicked(move |_| u.open_immich());
        }
        ui.im.wire(&ui);
        {
            let u = ui.clone();
            again.connect_clicked(move |_| u.open_qr());
        }
        {
            let u = ui.clone();
            refuse.connect_clicked(move |_| u.answer("live/pair/reject"));
            let u = ui.clone();
            pw_done.connect_clicked(move |_| {
                u.pw_code.set_label("");
                let back = u.back_to.borrow().clone();
                u.stack.set_visible_child_name(&back);
            });
        }
        ui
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
            *self.qr_from.borrow_mut() = f;
        }
        self.stack.set_visible_child_name("pair-choose");
    }

    /// Shows a new pairing QR: the pairing window opens.
    fn open_qr(self: &Rc<Self>) {
        self.stop_tick();
        *self.cells.borrow_mut() = None;
        self.qr.queue_draw();
        // Never a blank square with no word (0.2.87 report: no QR shown).
        self.left.set_label(&self.texts.t("pair.qr.making"));
        self.qr_note.set_label("");
        self.again.set_visible(false);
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

    /// Leaves the QR page: the pairing window closes at once.
    fn close_qr(&self) {
        self.stop_tick();
        *self.cells.borrow_mut() = None;
        let _ = self.window.send(false);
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
            PairMsg::Opened(Ok(w)) => {
                self.stop_tick();
                let uri = w["uri"].as_str().unwrap_or_default();
                let cells = pairing::qr(uri);
                if cells.is_none() {
                    self.left.set_label("");
                    self.qr_note.set_label(&self.texts.t("pair.qr.none"));
                    self.again.set_visible(true);
                    return;
                }
                *self.cells.borrow_mut() = cells;
                self.qr.queue_draw();
                let lasts = w["expires_in"].as_u64().unwrap_or(300);
                self.secs.set(lasts);
                // By the clock: a screen that was busy for a while must not
                // show a code that has ended.
                let begun = std::time::Instant::now();
                self.show_left();
                let u = self.clone();
                let id = glib::timeout_add_seconds_local(1, move || {
                    let n = lasts.saturating_sub(begun.elapsed().as_secs());
                    u.secs.set(n);
                    u.show_left();
                    if n == 0 {
                        u.tick.borrow_mut().take();
                        *u.cells.borrow_mut() = None;
                        u.qr.queue_draw();
                        u.left.set_label(&u.texts.t("phone.qr.expired"));
                        u.again.set_visible(true);
                        return glib::ControlFlow::Break;
                    }
                    glib::ControlFlow::Continue
                });
                *self.tick.borrow_mut() = Some(id);
            }
            PairMsg::Opened(Err(e)) if pairing::waits(&e.key) => {
                // The gallery is not up yet: say so and ask again, so the
                // code shows by itself as soon as it can.
                if !self.on_qr() {
                    return;
                }
                self.left.set_label(&self.err(e));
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
                self.left.set_label("");
                self.qr_note.set_label(&self.err(e));
                self.again.set_visible(true);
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
                // The password shows only when alpd has the phone
                // password. Without it the page says why (the photo service
                // is down or still starting), never a silent return to the
                // phone step (owner's 0.2.92 test: a pairing "loop").
                let v = r.as_ref().ok();
                let pw = v.and_then(|v| {
                    v["password"]
                        .as_str()
                        .filter(|_| v["uses_main_password"] != json!(true))
                        .map(str::to_string)
                });
                let t = &self.texts;
                if let Some(pw) = pw {
                    self.pw_code.set_label(&pw);
                    self.pw_title.set_label(&t.t("pair.pw.title"));
                    self.pw_wait.set_visible(false);
                    self.pw_ask.set_visible(true);
                    self.pw_more.set_visible(false);
                } else {
                    let why = match &r {
                        Ok(v) => v["immich"]["reason"]
                            .as_str()
                            .unwrap_or_default()
                            .to_string(),
                        Err(e) => self.err(e.clone()),
                    };
                    self.pw_code.set_label("");
                    self.pw_title.set_label(&t.t("pair.pw.wait.title"));
                    self.pw_wait
                        .set_label(&t.fill("pair.pw.wait.sub", &[("why", &why)]));
                    self.pw_wait.set_visible(true);
                    self.pw_ask.set_visible(false);
                    self.pw_more.set_visible(false);
                }
                self.stack.set_visible_child_name("pair-password");
            }
            PairMsg::Answered(id, _, Err(e)) => {
                // Not answered after all: the phone still waits, and its page
                // stays with the reason.
                self.asking.borrow_mut().take_if(|a| *a == id);
                self.answered.borrow_mut().retain(|a| *a != id);
                self.approve_note.set_label(&self.err(e));
                self.slide.rearm();
            }
            // Of an earlier visit, or asked before the last question.
            PairMsg::Immich(n, _) if n != self.immich_asked.get() => {}
            PairMsg::Immich(_, r) => self.immich_answer(r),
            PairMsg::Checked(n, _) if n != self.visit.get() => {}
            PairMsg::Checked(_, r) => self.show_check(r),
        }
    }

    fn show_left(&self) {
        let (m, s) = pairing::left(self.secs.get());
        self.left
            .set_label(&self.texts.fill("pair.qr.left", &[("m", &m), ("s", &s)]));
    }

    fn leave_approve(&self) {
        *self.current.borrow_mut() = None;
        if self.stack.visible_child_name().as_deref() == Some("pair-approve") {
            let back = self.back_to.borrow().clone();
            self.stack.set_visible_child_name(&back);
        }
    }

    /// On every state read while signed in: a phone waiting for approval
    /// is shown at once, over whatever page is open; when alpd no longer
    /// lists it (approved, refused or timed out), the page goes away.
    pub fn show_pending(self: &Rc<Self>, list: &[Pending]) {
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
                            self.qr_from.borrow().clone()
                        }
                        Some(p) => p.to_string(),
                    };
                    *self.back_to.borrow_mut() = back;
                }
                if self.stack.visible_child_name().as_deref() == Some("pair-qr") {
                    self.close_qr();
                }
                self.im.stop();
                let name = if p.name.is_empty() {
                    self.texts.t("dev.unknown")
                } else {
                    p.name.clone()
                };
                self.title
                    .set_label(&self.texts.fill("pair.approve.title", &[("name", &name)]));
                self.code.set_label(&p.code);
                self.approve_note.set_label("");
                self.before_note.set(&if p.again {
                    self.texts.t("pair.approve.again")
                } else {
                    String::new()
                });
                self.slide.rearm();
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
        if self.stack.visible_child_name().as_deref() == Some("pair-qr") {
            self.close_qr();
        }
        self.im.stop();
        self.im.wipe();
        self.visit.set(self.visit.get().wrapping_add(1));
        self.immich_asked
            .set(self.immich_asked.get().wrapping_add(1));
        self.pw_code.set_label("");
        *self.current.borrow_mut() = None;
    }

    fn on_qr(&self) -> bool {
        self.open.get() && self.stack.visible_child_name().as_deref() == Some("pair-qr")
    }

    /// The free photo app's way: which app, the certificate once, then
    /// the address and the sign-in (0.2.7 phone step, T22/T23).
    pub fn open_immich(self: &Rc<Self>) {
        self.close_qr();
        self.im.wipe();
        self.visit.set(self.visit.get().wrapping_add(1));
        self.im.check.set_sensitive(true);
        // Which page comes next (the certificate or not) is in the answer.
        self.im.have.set_sensitive(false);
        self.im.stages.set_visible_child_name("app");
        self.stack.set_visible_child_name("pair-immich");
        self.ask_immich(None);
    }

    fn ask_immich(self: &Rc<Self>, password: Option<String>) {
        self.im.stop();
        let body = match password {
            Some(p) => json!({ "password": p }),
            None => json!({}),
        };
        let n = self.immich_asked.get().wrapping_add(1);
        self.immich_asked.set(n);
        self.call(move |c| PairMsg::Immich(n, c.post_slow("live/phone/pair", &body)));
    }

    fn immich_answer(self: &Rc<Self>, r: Result<Value, ApiError>) {
        if self.stack.visible_child_name().as_deref() != Some("pair-immich") {
            return;
        }
        let im = &self.im;
        im.have.set_sensitive(true);
        let v = match r {
            Ok(v) => v,
            Err(e) => {
                if matches!(e.key.as_str(), "password.wrong" | "password.wait") {
                    im.pw_note.set_label(&self.err(e));
                    im.stages.set_visible_child_name("pw");
                    return;
                }
                im.status.say("bad", &self.err(e));
                self.poll_immich();
                return;
            }
        };
        let t = &self.texts;
        // The certificate, once (only when the address is https).
        let cert_url = v["certificate_url"].as_str().unwrap_or_default();
        let https = v["server_url"]
            .as_str()
            .is_some_and(|u| u.starts_with("https:"));
        *im.cert_cells.borrow_mut() = (https && !cert_url.is_empty())
            .then(|| pairing::qr(cert_url))
            .flatten();
        im.cert_qr.queue_draw();
        im.cert_url.set_label(cert_url);
        im.has_cert.set(im.cert_cells.borrow().is_some());
        // The connect step.
        *im.cells.borrow_mut() = v["qr_text"].as_str().and_then(pairing::qr);
        im.qr.queue_draw();
        im.qr.set_visible(im.cells.borrow().is_some());
        let addrs: Vec<String> = v["addresses"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
            .filter(|a: &Vec<String>| !a.is_empty())
            .or_else(|| v["server_url"].as_str().map(|u| vec![u.to_string()]))
            .unwrap_or_default();
        if addrs.is_empty() {
            im.addrs.set_label(&t.t("phone.noaddress"));
        } else {
            im.addrs.set_label(&addrs.join("\n"));
        }
        im.email
            .set_label(v["email"].as_str().unwrap_or("family@alparchive.local"));
        let own_pw = v["password"]
            .as_str()
            .filter(|_| v["uses_main_password"] != json!(true));
        // Never the ALP-OS Password: a password for one phone, a new one as
        // soon as a phone has used it.
        im.password
            .set_label(&own_pw.map_or_else(|| t.t("phone.pw.later"), str::to_string));
        if v["needs_password"] == json!(true) {
            im.pw_note.set_label("");
            im.stages.set_visible_child_name("pw");
            im.pw_entry.grab_focus();
            return;
        }
        if im.stages.visible_child_name().as_deref() == Some("pw") {
            im.stages.set_visible_child_name("connect");
        }
        let reason = v["immich"]["reason"].as_str().unwrap_or_default();
        let (kind, key) = pairing::chip(&v);
        let line = if key.is_empty() {
            reason.to_string()
        } else {
            t.t(key)
        };
        im.status.say(kind, &line);
        // Also when it is ready: once a phone has used the password, the page
        // shows the next phone's.
        self.poll_immich();
    }

    /// "Check connection": asks alpd what a phone meets, line by line.
    fn check(self: &Rc<Self>) {
        let n = &self.im.check_note;
        n.wait(&self.texts.t("conn.checking"));
        while let Some(c) = self.im.check_lines.first_child() {
            self.im.check_lines.remove(&c);
        }
        self.im.check.set_sensitive(false);
        let n = self.visit.get();
        self.call(move |c| PairMsg::Checked(n, c.get("live/phone/connection")));
    }

    fn show_check(&self, r: Result<Value, ApiError>) {
        let im = &self.im;
        im.check.set_sensitive(true);
        let c = match r {
            Ok(c) => c,
            Err(e) => {
                im.check_note.say("bad", &self.err(e));
                return;
            }
        };
        im.check_note.set("");
        for l in pairing::connection_lines(&c) {
            let text = self.texts.fill(l.key, &[("a", &l.arg)]);
            let n = style::Note::new(if l.ok { "ok" } else { "bad" }, &text);
            im.check_lines.append(&n.root);
        }
    }

    /// Asks again in 5 s while the page is open (the photo service may
    /// still be starting).
    fn poll_immich(self: &Rc<Self>) {
        let u = self.clone();
        let id = glib::timeout_add_seconds_local_once(5, move || {
            u.im.poll.borrow_mut().take();
            if u.stack.visible_child_name().as_deref() == Some("pair-immich") {
                u.ask_immich(None);
            }
        });
        if let Some(old) = self.im.poll.borrow_mut().replace(id) {
            old.remove();
        }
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

/// The free photo app's pages (one stack page, "pair-immich", with steps).
struct ImmichPage {
    stages: gtk4::Stack,
    back: gtk4::Button,
    have: gtk4::Button,
    cert_next: gtk4::Button,
    /// The last stage: back to where the phone setup was opened.
    done: gtk4::Button,
    cert_cells: Cells,
    cert_qr: gtk4::DrawingArea,
    cert_url: gtk4::Label,
    has_cert: Cell<bool>,
    cells: Cells,
    qr: gtk4::DrawingArea,
    addrs: gtk4::Label,
    email: gtk4::Label,
    password: gtk4::Label,
    /// How far the gallery is (always shown: starting, ready, failed).
    status: style::Note,
    check: gtk4::Button,
    check_note: style::Note,
    check_lines: gtk4::Box,
    pw_entry: gtk4::PasswordEntry,
    pw_go: gtk4::Button,
    pw_note: gtk4::Label,
    poll: RefCell<Option<glib::SourceId>>,
}

fn left_label(text: &str, classes: &[&str]) -> gtk4::Label {
    let l = style::text(text, classes, false);
    l.set_hexpand(true);
    l
}

fn mono(text: &str) -> gtk4::Label {
    let l = left_label(text, &["monospace", "heading"]);
    l.set_selectable(true);
    l
}

/// The phone in its grey square, on each page of "Connect your phone".
fn phone_hero() -> gtk4::Image {
    let i = style::hero("alp:phone", Tone::Blue);
    i.add_css_class("plain");
    i
}

/// A numbered step: the number in a circle, then its content.
fn step(n: usize, parts: &[&gtk4::Widget]) -> gtk4::Box {
    let row = gtk4::Box::builder().spacing(14).build();
    let num = gtk4::Label::builder()
        .label(n.to_string())
        .css_classes(["step-num", "heading"])
        .valign(gtk4::Align::Start)
        .width_chars(2)
        .build();
    let col = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(6)
        .hexpand(true)
        .build();
    for p in parts {
        col.append(*p);
    }
    row.append(&num);
    row.append(&col);
    row
}

impl ImmichPage {
    fn new(texts: &Texts, stack: &gtk4::Stack) -> Self {
        let t = |k: &str| texts.t(k);
        let stages = gtk4::Stack::builder()
            .transition_type(gtk4::StackTransitionType::Crossfade)
            .vhomogeneous(false)
            .hhomogeneous(false)
            .build();

        // 1. Which app.
        let app = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(14)
            .build();
        app.append(&left_label(&t("phone.app.title"), &["title-3"]));
        for (os, store) in [("android", "Google Play"), ("iphone", "App Store")] {
            let n = style::Note::new(
                "",
                &format!(
                    "{}: {}",
                    t(&format!("phone.app.{os}")),
                    texts.fill(
                        "phone.app.store",
                        &[("store", store), ("app", &t("phone.app.name"))]
                    )
                ),
            );
            app.append(&n.root);
        }
        app.append(&left_label(&t("phone.app.which"), &["dim-label"]));
        let have = style::button(
            "go-next-symbolic",
            &t("phone.app.have"),
            &["pill", "suggested-action"],
        );
        have.set_halign(gtk4::Align::End);
        stages.add_named(&app, Some("app"));

        // 2. The certificate, once.
        let cert = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(14)
            .build();
        cert.append(&left_label(&t("phone.cert.title"), &["title-3"]));
        let cert_cells: Cells = Rc::new(RefCell::new(None));
        let cert_qr = qr_area(&cert_cells);
        cert_qr.update_property(&[gtk4::accessible::Property::Label(&t("phone.cert.qr.alt"))]);
        let cert_frame = gtk4::Box::builder()
            .css_classes(["paper", "qr"])
            .halign(gtk4::Align::Center)
            .build();
        cert_frame.append(&cert_qr);
        cert.append(&cert_frame);
        let cert_url = mono("");
        cert.append(&step(
            1,
            &[
                left_label(&t("phone.cert.step1"), &[]).upcast_ref(),
                cert_url.upcast_ref(),
            ],
        ));
        cert.append(&step(
            2,
            &[left_label(&t("phone.cert.android"), &[]).upcast_ref()],
        ));
        cert.append(&step(
            3,
            &[left_label(&t("phone.cert.ios"), &[]).upcast_ref()],
        ));
        let cert_next = style::button(
            "go-next-symbolic",
            &t("phone.cert.next"),
            &["pill", "suggested-action"],
        );
        cert_next.set_halign(gtk4::Align::End);
        stages.add_named(&cert, Some("cert"));

        // 3. Connect: the address (QR or typed), then the sign-in.
        let conn = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(14)
            .build();
        conn.append(&left_label(&t("phone.connect.title"), &["title-3"]));
        let cells: Cells = Rc::new(RefCell::new(None));
        let qr = qr_area(&cells);
        qr.update_property(&[gtk4::accessible::Property::Label(&t("phone.qr.alt"))]);
        let qr_frame = gtk4::Box::builder()
            .css_classes(["paper", "qr"])
            .halign(gtk4::Align::Center)
            .build();
        qr_frame.append(&qr);
        conn.append(&qr_frame);
        conn.append(&style::text(&t("phone.qr.caption"), &["dim-label"], true));
        let status = style::Note::new("warn", "");
        conn.append(&status.root);
        let addrs = mono("");
        let email = mono("");
        let password = mono("");
        conn.append(&step(
            1,
            &[style::with_more(&left_label(&t("phone.connect.open"), &[])).upcast_ref()],
        ));
        conn.append(&step(
            2,
            &[
                left_label(&t("phone.connect.address"), &[]).upcast_ref(),
                addrs.upcast_ref(),
            ],
        ));
        conn.append(&step(
            3,
            &[
                left_label(&t("phone.connect.signin"), &[]).upcast_ref(),
                left_label(&t("phone.email"), &["dim-label"]).upcast_ref(),
                email.upcast_ref(),
                left_label(&t("phone.password"), &["dim-label"]).upcast_ref(),
                password.upcast_ref(),
            ],
        ));
        conn.append(&step(
            4,
            &[left_label(&t("phone.connect.backup"), &[]).upcast_ref()],
        ));
        // "Check connection" (UX strategy 0.2.89): the same lines as the
        // web console's check, for when the app cannot find ALPArchive.
        let check = style::button("network-wired-symbolic", &t("phone.check"), &["pill"]);
        check.set_halign(gtk4::Align::Start);
        conn.append(&check);
        let check_note = style::Note::new("", "");
        conn.append(&check_note.root);
        let check_lines = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(6)
            .build();
        conn.append(&check_lines);
        stages.add_named(&conn, Some("connect"));

        // The ALP password once, so phones can sign in with it.
        let pwb = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(14)
            .build();
        pwb.append(&left_label(&t("phone.needs_pw"), &["lead"]));
        let pw_entry = gtk4::PasswordEntry::builder()
            .show_peek_icon(true)
            .hexpand(true)
            .build();
        pwb.append(&style::field(&t("pw.label"), &pw_entry));
        let pw_note = style::text("", &["error"], false);
        pwb.append(&pw_note);
        let pw_go = style::button(
            "go-next-symbolic",
            &t("confirm.go"),
            &["pill", "suggested-action"],
        );
        pw_go.set_halign(gtk4::Align::End);
        stages.add_named(&pwb, Some("pw"));

        let back = style::button("go-previous-symbolic", &t("common.back"), &["pill"]);
        back.set_halign(gtk4::Align::Start);
        // Back and each stage's main button stay in view under the
        // scrolling stage (the certificate stage is taller than a 768 px
        // screen; UX review 2026-11-29).
        let mains = gtk4::Stack::builder()
            .hhomogeneous(false)
            .vhomogeneous(false)
            .hexpand(true)
            .halign(gtk4::Align::End)
            .build();
        mains.add_named(&have, Some("app"));
        mains.add_named(&cert_next, Some("cert"));
        let done = style::button(
            "object-select-symbolic",
            &t("common.done"),
            &["pill", "suggested-action"],
        );
        done.set_halign(gtk4::Align::End);
        mains.add_named(&done, Some("connect"));
        mains.add_named(&pw_go, Some("pw"));
        {
            let mains = mains.clone();
            stages.connect_visible_child_name_notify(move |s| {
                if let Some(n) = s.visible_child_name() {
                    mains.set_visible_child_name(&n);
                    // The button, not the first copyable address, gets the
                    // keyboard (a focused address shows all selected).
                    if let Some(b) = mains.visible_child()
                        && b.is::<gtk4::Button>()
                    {
                        b.grab_focus();
                    }
                }
            });
        }
        let foot = gtk4::Box::builder().spacing(style::px(12)).build();
        foot.append(&back);
        foot.append(&mains);
        let page = style::panel_pinned(
            &[
                phone_hero().upcast_ref(),
                label(
                    &texts.fill("pair.app.other", &[("app", &t("phone.app.name"))]),
                    &["title-1"],
                )
                .upcast_ref(),
                label(&t("pair.wifi"), &["lead"]).upcast_ref(),
                stages.upcast_ref(),
            ],
            foot.upcast_ref(),
            640,
        );
        stack.add_named(&page, Some("pair-immich"));
        ImmichPage {
            stages,
            back,
            have,
            cert_next,
            done,
            cert_cells,
            cert_qr,
            cert_url,
            has_cert: Cell::new(false),
            cells,
            qr,
            addrs,
            email,
            password,
            status,
            check,
            check_note,
            check_lines,
            pw_entry,
            pw_go,
            pw_note,
            poll: RefCell::new(None),
        }
    }

    fn wire(&self, ui: &Rc<PairUi>) {
        let u = ui.clone();
        self.have.connect_clicked(move |_| {
            let next = if u.im.has_cert.get() {
                "cert"
            } else {
                "connect"
            };
            u.im.stages.set_visible_child_name(next);
        });
        let u = ui.clone();
        self.check.connect_clicked(move |_| u.check());
        let u = ui.clone();
        self.cert_next
            .connect_clicked(move |_| u.im.stages.set_visible_child_name("connect"));
        let u = ui.clone();
        self.back.connect_clicked(move |_| {
            let at = u.im.stages.visible_child_name();
            match at.as_deref() {
                Some("connect") if u.im.has_cert.get() => {
                    u.im.stages.set_visible_child_name("cert")
                }
                Some("connect" | "cert" | "pw") => u.im.stages.set_visible_child_name("app"),
                _ => {
                    u.im.stop();
                    u.im.wipe();
                    u.open();
                }
            }
        });
        let u = ui.clone();
        self.done.connect_clicked(move |_| {
            u.im.stop();
            u.im.wipe();
            let from = u.qr_from.borrow().clone();
            u.stack.set_visible_child_name(&from);
        });
        let u = ui.clone();
        let send = move || {
            let pw = u.im.pw_entry.text().to_string();
            u.im.pw_entry.set_text("");
            if !pw.is_empty() {
                u.im.pw_note.set_label("");
                u.ask_immich(Some(pw));
            }
        };
        let s2 = send.clone();
        self.pw_go.connect_clicked(move |_| s2());
        self.pw_entry.connect_activate(move |_| send());
    }

    fn stop(&self) {
        if let Some(id) = self.poll.borrow_mut().take() {
            id.remove();
        }
    }

    /// Forgets the address, the phone password and the typed password.
    fn wipe(&self) {
        self.pw_entry.set_text("");
        self.password.set_label("");
        self.email.set_label("");
        self.addrs.set_label("");
        *self.cells.borrow_mut() = None;
        *self.cert_cells.borrow_mut() = None;
        self.cert_url.set_label("");
        self.has_cert.set(false);
        self.status.set("");
        self.check_note.set("");
        while let Some(c) = self.check_lines.first_child() {
            self.check_lines.remove(&c);
        }
    }
}
